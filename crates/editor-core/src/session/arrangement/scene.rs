use std::collections::BTreeMap;
use std::sync::Arc;

use compiler::Control;
use compiler::asset_sources::{AssetSourceGuard, BuildMaterialSources};
use glam::{DAffine3, DVec3};
use map_core::arrangement::{self, Body, Joint};
use map_core::{BrushGeometry, Document, EditError, ObjectId, Transaction, query, ragdoll};
use source_formats::gamefs::GameFs;
use source_formats::model::PhysicsRig;
use source_formats::vmf::{Entity, Solid, format_vec3, parse_vec3};

use super::{Change, MAX_PROPS};

struct Model {
    path: String,
    rig: PhysicsRig,
    source: [u8; 32],
    collision: Option<[u8; 32]>,
}

#[derive(Clone)]
pub(super) struct Prop {
    model: Arc<Model>,
    pub origin: DVec3,
    pub angles: Vec<DVec3>,
    pub changed: bool,
}

#[derive(Clone)]
pub(super) struct Scene {
    pub props: BTreeMap<u32, Prop>,
    pub supports: Arc<[Body]>,
    pub sources: Arc<AssetSourceGuard>,
}

fn load_model(fs: &GameFs, sources: &BuildMaterialSources, path: &str) -> Result<Model, String> {
    let stem = path.strip_suffix(".mdl").ok_or("Expected a .mdl path")?;
    let read = |path: &str, limit| {
        sources
            .read_asset(fs, path, limit)
            .map_err(|error| format!("{path}: {error}"))?
            .ok_or_else(|| format!("Missing {path}"))
    };
    let mdl = read(path, source_formats::mdl::MAX_MODEL_BYTES)?;
    let vvd = read(&format!("{stem}.vvd"), source_formats::mdl::MAX_MODEL_BYTES)?;
    let vtx = read(
        &format!("{stem}.dx90.vtx"),
        source_formats::mdl::MAX_MODEL_BYTES,
    )?;
    let phy = read(&format!("{stem}.phy"), source_formats::model::MAX_PHY_BYTES)?;
    let rig =
        PhysicsRig::read(mdl.bytes(), phy.bytes()).map_err(|error| format!("{path}: {error}"))?;
    let source = render::models::source_identity(mdl.bytes(), vvd.bytes(), vtx.bytes());
    let collision = (rig.parts.len() > 1).then(|| render::models::physics_identity(phy.bytes()));
    Ok(Model {
        path: path.into(),
        rig,
        source,
        collision,
    })
}

fn support(solid: &Solid) -> Result<Body, String> {
    if solid.hidden
        || solid.sides.len() > 128
        || solid.sides.iter().any(|side| side.displacement.is_some())
    {
        return Err(format!(
            "Select a visible, flat support brush with at most 128 faces instead of solid:{}",
            solid.id
        ));
    }
    let geometry =
        BrushGeometry::from_solid(solid).map_err(|error| format!("solid:{}: {error}", solid.id))?;
    let center = geometry.center();
    let points = vertices(
        geometry
            .faces
            .into_iter()
            .flat_map(|face| face.vertices)
            .map(|p| p - center),
    )?;
    Ok(Body {
        pose: DAffine3::from_translation(center),
        mass: None,
        joint: None,
        hulls: vec![points],
    })
}

fn vertices(points: impl Iterator<Item = DVec3>) -> Result<Vec<DVec3>, String> {
    let mut unique = Vec::new();
    for p in points {
        if !unique.contains(&p) {
            if unique.len() == arrangement::MAX_VERTICES_PER_HULL {
                return Err(format!(
                    "A convex part exceeds {} vertices",
                    arrangement::MAX_VERTICES_PER_HULL
                ));
            }
            unique.push(p);
        }
    }
    Ok(unique)
}

fn prop_path(entity: &Entity) -> Result<String, String> {
    let props = &entity.properties;
    let class = props
        .unique("classname")?
        .ok_or("Missing prop class")?
        .to_ascii_lowercase();
    if entity.hidden
        || !entity.solids.is_empty()
        || !matches!(
            class.as_str(),
            "prop_static"
                | "prop_dynamic"
                | "prop_dynamic_override"
                | "prop_physics"
                | "prop_physics_override"
                | "prop_physics_multiplayer"
                | "prop_ragdoll"
        )
    {
        return Err(format!(
            "Select a visible model prop or a support brush instead of {class}"
        ));
    }
    if props.unique("parentname")?.is_some_and(|s| !s.is_empty())
        || !source_formats::model_scale::is_unit_f64(entity)?
    {
        return Err("Use unparented props with model scale 1".into());
    }
    source_formats::mdl::model_path(props.unique("model")?.ok_or("Missing prop model")?)
}

impl Prop {
    fn from_entity(entity: &Entity, model: Arc<Model>) -> Result<Self, String> {
        let origin = entity
            .properties
            .unique("origin")?
            .and_then(parse_vec3)
            .filter(|v| {
                v.is_finite() && v.abs().max_element() <= map_core::checks::SOURCE_COORDINATE_LIMIT
            })
            .ok_or("Set a finite prop origin within ±16384")?;
        let parts = &model.rig.parts;
        let mut origin = origin;
        let orientation = query::native_model_angles(entity)?;
        let angles = if ragdoll::is_ragdoll(entity) {
            if parts.len() < 2 {
                return Err("Choose an articulated physics model for prop_ragdoll".into());
            }
            if let Some(angles) = ragdoll::overrides(entity)? {
                ragdoll::frames(&model.rig, origin, &angles)?;
                angles
            } else {
                let rotation = query::source_angle_basis(orientation);
                origin += rotation * parts[0].bind.translation;
                parts
                    .iter()
                    .map(|part| {
                        map_core::transform::angles_from_frame(
                            rotation
                                * glam::DMat3::from_quat(
                                    glam::DQuat::from_mat3(&part.bind.matrix3).normalize(),
                                ),
                        )
                        .map_err(|error| error.to_string())
                    })
                    .collect::<Result<Vec<_>, _>>()?
            }
        } else {
            if parts.len() != 1 {
                return Err("An articulated model requires prop_ragdoll".into());
            }
            vec![orientation]
        };
        Ok(Self {
            model,
            origin,
            angles,
            changed: false,
        })
    }

    fn pose(&mut self, part: usize, angles: DVec3) -> Result<(), String> {
        let previous = *self
            .angles
            .get(part)
            .ok_or("Choose a physics body from this model")?;
        if !angles.as_vec3().is_finite() {
            return Err("Enter finite pitch, yaw and roll".into());
        }
        let angles = angles.map(|a| a % 360.);
        let delta =
            query::source_angle_rotation(angles) * query::source_angle_rotation(previous).inverse();
        self.angles[part] = angles;
        let mut moves = vec![false; self.angles.len()];
        moves[part] = true;
        for (i, bone) in self.model.rig.parts.iter().enumerate().skip(part + 1) {
            if bone.joint.as_ref().is_some_and(|j| moves[j.parent]) {
                moves[i] = true;
                let rotation = delta * query::source_angle_rotation(self.angles[i]);
                self.angles[i] =
                    map_core::transform::angles_from_frame(glam::DMat3::from_quat(rotation))
                        .map_err(|e| e.to_string())?;
            }
        }
        self.changed = true;
        Ok(())
    }

    fn bodies(&self, bodies: &mut Vec<Body>, fixed: bool) -> Result<(), String> {
        let rig = &self.model.rig;
        let base = bodies.len();
        let frames = ragdoll::frames(rig, self.origin, &self.angles)?;
        for (index, (part, pose)) in rig.parts.iter().zip(frames).enumerate() {
            let hulls = part
                .hulls
                .iter()
                .map(|hull| vertices(hull.triangles.iter().flatten().map(|v| v.as_dvec3())))
                .collect::<Result<_, _>>()?;
            let joint = if fixed {
                None
            } else {
                part.joint.as_ref().map(|joint| Joint {
                    parent: base + joint.parent,
                    bind: ragdoll::relative_bind(rig, index, joint.parent),
                    min_degrees: joint.min_degrees,
                    max_degrees: joint.max_degrees,
                })
            };
            bodies.push(Body {
                pose,
                hulls,
                joint,
                mass: (!fixed).then_some(part.mass),
            });
        }
        Ok(())
    }

    fn write(&self, entity: &mut Entity) -> Result<(), EditError> {
        let properties = &mut entity.properties;
        properties.set("origin", format_vec3(self.origin));
        properties.remove("angle");
        properties.set("angles", format_vec3(self.angles[0]));
        if self.angles.len() > 1 {
            properties.set(
                ragdoll::OVERRIDE,
                ragdoll::encode(&self.angles).map_err(EditError::Invalid)?,
            );
        }
        Ok(())
    }

    pub fn path(&self) -> &str {
        &self.model.path
    }
    pub fn parts(&self) -> impl Iterator<Item = &str> {
        self.model.rig.parts.iter().map(|part| part.name.as_str())
    }
}

impl Scene {
    pub fn prepare(
        document: &Document,
        selection: &[ObjectId],
        game: &GameFs,
        control: &Control,
    ) -> Result<Self, String> {
        let sources = BuildMaterialSources::bounded(128 * 1024 * 1024, MAX_PROPS * 4, 4096, 65536);
        let mut props = BTreeMap::new();
        let mut supports = Vec::new();
        let mut assets = BTreeMap::<String, Arc<Model>>::new();
        let mut dynamic = 0;
        let mut triangles = 0;
        for &object in selection {
            control.checkpoint()?;
            match object {
                ObjectId::Solid(id) => supports.push(support(
                    document.solid(id).ok_or("Missing selected brush")?,
                )?),
                ObjectId::Entity(id) => {
                    let entity = document.entity(id).ok_or("Missing selected entity")?;
                    if map_core::brush::is_detail(entity)
                        && !entity.hidden
                        && !entity.solids.is_empty()
                    {
                        if entity.solids.len() + supports.len() > arrangement::MAX_BODIES {
                            return Err("Too many support brushes".into());
                        }
                        for brush in &entity.solids {
                            control.checkpoint()?;
                            supports.push(support(brush)?);
                        }
                        continue;
                    }
                    if props.len() >= MAX_PROPS {
                        return Err(format!("Select at most {MAX_PROPS} props"));
                    }
                    let path = prop_path(entity).map_err(|error| format!("{object}: {error}"))?;
                    let model = match assets.get(&path) {
                        Some(model) => model.clone(),
                        None => {
                            let model = Arc::new(load_model(game, &sources, &path)?);
                            assets.insert(path, model.clone());
                            model
                        }
                    };
                    dynamic += model.rig.parts.len();
                    triangles += model
                        .rig
                        .parts
                        .iter()
                        .flat_map(|p| &p.hulls)
                        .map(|h| h.triangles.len())
                        .sum::<usize>();
                    if dynamic > arrangement::MAX_DYNAMIC_BODIES || triangles > 131072 {
                        return Err(format!(
                            "Select at most {} prop bodies and 131072 collision triangles",
                            arrangement::MAX_DYNAMIC_BODIES
                        ));
                    }
                    let prop =
                        Prop::from_entity(entity, model).map_err(|e| format!("{object}: {e}"))?;
                    props.insert(id, prop);
                }
            }
        }
        if props.is_empty() {
            return Err("Select at least one prop".into());
        }
        if supports.len() + dynamic > arrangement::MAX_BODIES {
            return Err("Too many physics bodies in the selection".into());
        }
        let sources = Arc::new(
            sources
                .source_guard(game, control)
                .map_err(|e| e.to_string())?,
        );
        Ok(Self {
            props,
            supports: supports.into(),
            sources,
        })
    }

    pub fn change(&mut self, change: &Change, control: &Control) -> Result<(), String> {
        match change {
            Change::Prepare => Ok(()),
            Change::Pose {
                entity,
                body,
                angles,
            } => self
                .props
                .get_mut(entity)
                .ok_or("Choose a prepared prop")?
                .pose(*body, *angles),
            Change::Simulate { seconds, fixed } => {
                if fixed.iter().any(|id| !self.props.contains_key(id)) {
                    return Err("Only prepared props can be fixed".into());
                }
                let mut bodies = self.supports.to_vec();
                let mut offsets = Vec::new();
                for (&id, prop) in &self.props {
                    control.checkpoint()?;
                    if !fixed.contains(&id) {
                        offsets.push((id, bodies.len()));
                    }
                    prop.bodies(&mut bodies, fixed.contains(&id))
                        .map_err(|e| format!("entity:{id}: {e}"))?;
                }
                if offsets.is_empty() {
                    return Err("Choose at least one moving prop".into());
                }
                let frames = arrangement::simulate(&bodies, *seconds, || control.cancelled())?;
                for (id, offset) in offsets {
                    let prop = self.props.get_mut(&id).unwrap();
                    prop.origin = frames[offset].translation;
                    for (angle, frame) in prop.angles.iter_mut().zip(&frames[offset..]) {
                        *angle = map_core::transform::angles_from_frame(frame.matrix3)
                            .map_err(|e| e.to_string())?;
                    }
                    prop.changed = true;
                }
                Ok(())
            }
        }
    }

    pub fn install(
        &self,
        tx: &mut Transaction,
        ids: &std::collections::BTreeSet<u32>,
    ) -> Result<(), EditError> {
        for id in ids {
            self.props[id].write(tx.entity_mut(*id)?)?;
        }
        Ok(())
    }

    pub fn validate_result(
        &self,
        document: &Document,
        change: &Change,
        control: &Control,
    ) -> Result<(), String> {
        let mut bodies = match change {
            Change::Prepare => return Ok(()),
            Change::Pose { .. } => Vec::new(),
            Change::Simulate { .. } => self.supports.to_vec(),
        };
        for (&id, prop) in &self.props {
            let fixed = match change {
                Change::Pose { entity, .. } if *entity == id => false,
                Change::Simulate { fixed, .. } => fixed.contains(&id),
                _ => continue,
            };
            control.checkpoint()?;
            let entity = document.entity(id).ok_or("Missing prepared prop")?;
            Prop::from_entity(entity, prop.model.clone())?
                .bodies(&mut bodies, fixed)
                .map_err(|e| format!("entity:{id}: {e}"))?;
        }
        if matches!(change, Change::Pose { .. }) {
            arrangement::validate_pose(&bodies)
        } else {
            arrangement::validate_placement(&bodies, || control.cancelled())
        }
    }

    pub fn validate_models(
        &self,
        document: &Document,
        game: &GameFs,
        control: &Control,
    ) -> Result<Vec<Arc<render::models::Asset>>, String> {
        let mut assets = Vec::new();
        let mut library = render::models::Library::default();
        let mut vertices = 0;
        let mut indices = 0;
        for (&id, prop) in &self.props {
            control.checkpoint()?;
            let entity = document.entity(id).ok_or("Missing prop")?;
            let asset = library.get_for_entity(game, prop.path(), entity, false)?;
            if asset.source_identity() != Some(prop.model.source)
                || (ragdoll::overrides(entity)?.is_some()
                    && asset.physics_identity() != prop.model.collision)
            {
                return Err(format!("Model changed while preparing entity:{id}"));
            }
            let instance = render::models::Instance::new(entity, asset)?;
            if !instance.has_geometry() {
                return Err(format!("entity:{id} has no visible model geometry"));
            }
            assets.push(instance.asset.clone());
            vertices += instance.asset.model.vertices.len();
            indices += instance
                .asset
                .model
                .parts_for_body(instance.body)
                .map(|p| p.indices.len())
                .sum::<usize>();
            if vertices > render::models::MAX_SCENE_VERTICES
                || indices > render::models::MAX_SCENE_INDICES
            {
                return Err("Selected physics models exceed the viewport geometry budget".into());
            }
        }
        Ok(assets)
    }
}
