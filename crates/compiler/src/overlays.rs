use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use glam::DVec3;
use map_core::overlay_projection::Frame;
use source_formats::bsp::{self, Overlay, OverlayData, OverlayFade};
use source_formats::vmf::{Entity, Vmf, format_vec3};

use crate::map::Map;
use crate::{Control, Diagnostic, Report};

mod water;

pub(super) const MAX_SOURCE_REFERENCES: usize = 65_536;
const MAX_SPLIT_PROJECTION_WORK: usize = 16_000_000;

struct Receiver {
    id: u32,
    split_from: Option<u32>,
}

struct LiquidPiece {
    id: u32,
    vertices: Vec<DVec3>,
}

#[derive(Default)]
struct Receivers {
    ordinary: BTreeSet<u32>,
    split: BTreeMap<u32, Vec<LiquidPiece>>,
    work: usize,
}

impl Receivers {
    fn resolve(&mut self, entity: u32, side: u32, frame: &Frame) -> Result<Receiver, String> {
        if self.ordinary.contains(&side) {
            return Ok(Receiver {
                id: side,
                split_from: None,
            });
        }
        let Some(pieces) = self.split.get(&side) else {
            return Err(format!(
                "Overlay side {side} is absent, hidden, non-rendering or belongs to an unsupported brush model; choose world, detail or terrain surfaces"
            ));
        };
        let mut selected = None;
        for piece in pieces {
            self.work = self.work.saturating_add(piece.vertices.len());
            if self.work > MAX_SPLIT_PROJECTION_WORK {
                return Err(format!(
                    "Compile region split liquid overlays exceed the projection work limit (entity:{entity}, side:{side})"
                ));
            }
            if !frame.covers(&piece.vertices) {
                continue;
            }
            if selected.is_some() {
                return Err(format!(
                    "Compile region overlay spans separate liquid pieces (entity:{entity}, side:{side}). Include the complete projection in one piece"
                ));
            }
            selected = Some(piece.id);
        }
        let id = selected.ok_or_else(|| format!(
            "Compile region overlay misses every retained liquid piece (entity:{entity}, side:{side}). Include the complete projection"
        ))?;
        Ok(Receiver {
            id,
            split_from: Some(side),
        })
    }
}

pub(crate) struct Source {
    pub entity: u32,
    sides: Vec<Receiver>,
    frame: Frame,
}

pub(crate) struct Definition {
    pub source: Source,
    pub record: Overlay,
    pub fade: OverlayFade,
    pub accessor: Option<Vec<(String, String)>>,
}

#[derive(Default)]
pub(crate) struct Plan {
    pub definitions: Vec<Definition>,
    water: Vec<water::Definition>,
    membership: BTreeMap<u32, Arc<[usize]>>,
}

impl Plan {
    pub(crate) fn check_liquid_cuts(
        &self,
        discarded: &BTreeMap<u32, Vec<Vec<DVec3>>>,
        control: &Control,
    ) -> Result<(), String> {
        for source in self
            .definitions
            .iter()
            .map(|item| &item.source)
            .chain(self.water.iter().map(|item| &item.source))
        {
            control.checkpoint()?;
            for receiver in &source.sides {
                if let Some(fragments) = discarded.get(&receiver.id)
                    && fragments.iter().any(|face| source.frame.covers(face))
                {
                    let side = receiver.split_from.unwrap_or(receiver.id);
                    return Err(format!(
                        "Compile region liquid cut clips an overlay projection (entity:{}, side:{side}). Include the complete projection",
                        source.entity
                    ));
                }
            }
        }
        Ok(())
    }

    pub fn membership(&self, source: Option<u32>) -> Arc<[usize]> {
        source
            .and_then(|source| self.membership.get(&source))
            .cloned()
            .unwrap_or_default()
    }

    pub fn data(
        &self,
        bindings: &Bindings,
        report: &mut Report,
        control: &Control,
        covers: &impl Fn(u16, &Frame) -> bool,
    ) -> Result<OverlayData, String> {
        let mut data = OverlayData::default();
        for definition in &self.definitions {
            control.checkpoint()?;
            let targets =
                bindings.targets(&definition.source, bsp::MAX_OVERLAY_FACES, report, covers)?;
            let mut record = definition
                .record
                .with_face_count(targets.len())
                .map_err(|error| error.to_string())
                .inspect_err(|message| helper_error(report, definition, message))?;
            for (slot, target) in record.faces.iter_mut().zip(targets) {
                *slot = i32::from(target);
            }
            data.overlays.push(record);
            data.fades.push(definition.fade);
        }
        Ok(data)
    }
}

fn helper_error(report: &mut Report, definition: &Definition, message: &str) {
    report.diagnostics.push(Diagnostic::error(
        message,
        Some(format!("entity:{}", definition.source.entity)),
        Some(DVec3::from_array(definition.record.origin.map(f64::from))),
    ));
}

#[derive(Default)]
pub(crate) struct Bindings {
    faces: BTreeMap<u32, Vec<u16>>,
    references: usize,
}

impl Bindings {
    fn targets(
        &self,
        source: &Source,
        maximum: usize,
        report: &mut Report,
        covers: &impl Fn(u16, &Frame) -> bool,
    ) -> Result<BTreeSet<u16>, String> {
        let object = || Some(format!("entity:{}", source.entity));
        let position = Some(source.frame.origin());
        let mut targets = BTreeSet::new();
        let mut missing = Vec::new();
        for receiver in &source.sides {
            let faces = self.faces.get(&receiver.id);
            if let Some(side) = receiver.split_from
                && !faces.is_some_and(|faces| faces.iter().any(|&face| covers(face, &source.frame)))
            {
                let error = format!(
                    "Compile region overlay has no exposed projection on split liquid side {side} (entity:{})",
                    source.entity
                );
                report
                    .diagnostics
                    .push(Diagnostic::error(&error, object(), position));
                return Err(error);
            }
            let Some(faces) = faces else {
                missing.push(receiver.id);
                continue;
            };
            for &face in faces {
                targets.insert(face);
                if targets.len() > maximum {
                    let error = format!(
                        "Overlay exceeds its {maximum} compiled-face budget; use fewer surfaces or a larger lightmap scale"
                    );
                    report
                        .diagnostics
                        .push(Diagnostic::error(&error, object(), position));
                    return Err(error);
                }
            }
        }
        if targets.is_empty() {
            let error =
                format!("Overlay sides {missing:?} have no exposed world, detail or terrain faces");
            report
                .diagnostics
                .push(Diagnostic::error(&error, object(), position));
            return Err(error);
        }
        if !missing.is_empty() {
            if !targets.iter().any(|&face| covers(face, &source.frame)) {
                let error = format!(
                    "Overlay sides {missing:?} have no exposed final faces and its projection misses the remaining faces"
                );
                report
                    .diagnostics
                    .push(Diagnostic::error(&error, object(), position));
                return Err(error);
            }
            report.diagnostics.push(Diagnostic::warning(
                format!("Overlay sides {missing:?} produced no exposed final faces; the projection uses its remaining faces"),
                object(),
                position,
            ));
        }
        Ok(targets)
    }

    pub fn add(
        &mut self,
        sources: &[u32],
        face: u16,
        map: &Map,
        report: &mut Report,
    ) -> Result<(), String> {
        let plan = &map.overlays;
        for source in sources {
            let Some(membership) = plan.membership.get(source) else {
                continue;
            };
            self.references += 1;
            if self.references > MAX_SOURCE_REFERENCES {
                return Err("Overlay face bindings exceed their 65,536-reference budget".into());
            }
            let faces = self.faces.entry(*source).or_default();
            let maximum = if membership.iter().any(|&index| index >= bsp::MAX_OVERLAYS) {
                bsp::MAX_WATER_OVERLAY_FACES
            } else {
                bsp::MAX_OVERLAY_FACES
            };
            if faces.len() >= maximum {
                let side = map
                    .split_liquid_sides
                    .get(source)
                    .map_or(*source, |&(original, _)| original);
                let message = format!(
                    "Overlay side {side} exceeds its {} compiled-face budget; increase its lightmap scale",
                    maximum
                );
                if maximum == bsp::MAX_OVERLAY_FACES
                    && let Some(definition) = membership
                        .iter()
                        .find_map(|&index| plan.definitions.get(index))
                {
                    helper_error(report, definition, &message);
                }
                return Err(message);
            }
            faces.push(face);
        }
        Ok(())
    }
}

pub(crate) fn load(
    vmf: &Vmf,
    map: &mut Map,
    report: &mut Report,
    control: &Control,
) -> Result<(), String> {
    if !vmf.entities.iter().any(|entity| {
        !entity.hidden
            && entity.classname().is_some_and(|class| {
                class.eq_ignore_ascii_case("info_overlay")
                    || class.eq_ignore_ascii_case("info_overlay_transition")
            })
    }) {
        return Ok(());
    }
    let entities = vmf.entities.iter().filter(|entity| {
        !entity.hidden
            && entity
                .classname()
                .is_some_and(|class| class.eq_ignore_ascii_case("info_overlay"))
    });
    let mut sources = Receivers::default();
    for brush in &map.brushes {
        control.checkpoint()?;
        if brush.entity != 0 {
            continue;
        }
        for side in brush.sides.iter().filter(|side| side.visible) {
            let Some(id) = side.source_id else {
                continue;
            };
            if let Some(&(original, _)) = map.split_liquid_sides.get(&id) {
                let winding = side.winding.as_ref().ok_or_else(|| {
                    format!("Compile region split liquid side {original} has no surface winding")
                })?;
                let vertices = winding
                    .0
                    .iter()
                    .copied()
                    .map(crate::emit::stored_vertex)
                    .collect();
                sources
                    .split
                    .entry(original)
                    .or_default()
                    .push(LiquidPiece { id, vertices });
            } else {
                sources.ordinary.insert(id);
            }
        }
    }
    sources
        .ordinary
        .extend(map.terrains.iter().map(|terrain| terrain.side));
    let mut membership = BTreeMap::<u32, Vec<usize>>::new();
    let mut references = 0;
    for entity in entities {
        control.checkpoint()?;
        let definition = if map.overlays.definitions.len() >= bsp::MAX_OVERLAYS {
            Err(format!(
                "Overlays exceed their {}-record allocation budget",
                bsp::MAX_OVERLAYS
            ))
        } else {
            parse(entity, map, &mut sources, map.overlays.definitions.len())
        };
        match definition {
            Ok(definition) => {
                references += definition.source.sides.len();
                if references > MAX_SOURCE_REFERENCES {
                    return Err("Overlay sources exceed their 65,536-reference budget".into());
                }
                let index = map.overlays.definitions.len();
                for side in &definition.source.sides {
                    membership.entry(side.id).or_default().push(index);
                }
                map.overlays.definitions.push(definition);
            }
            Err(error) => report.diagnostics.push(Diagnostic::error(
                error,
                Some(format!("entity:{}", entity.id)),
                entity.origin(),
            )),
        }
    }
    water::load(
        vmf,
        map,
        report,
        control,
        &mut sources,
        &mut membership,
        &mut references,
    )?;
    map.overlays.membership = membership
        .into_iter()
        .map(|(side, scope)| (side, scope.into()))
        .collect();
    Ok(())
}

fn parse(
    entity: &Entity,
    map: &mut Map,
    sources: &mut Receivers,
    id: usize,
) -> Result<Definition, String> {
    let projection = map_core::overlay::parse(entity)?;
    lower_projection(entity.id, projection, map, sources, id)
}

fn lower_projection(
    entity: u32,
    projection: map_core::overlay::Definition,
    map: &mut Map,
    sources: &mut Receivers,
    id: usize,
) -> Result<Definition, String> {
    let frame = Frame::new(&projection)?;
    let sides = projection
        .sides
        .iter()
        .map(|&side| sources.resolve(entity, side, &frame))
        .collect::<Result<_, _>>()?;
    let normal = DVec3::from_array(projection.basis_normal);
    let u = DVec3::from_array(projection.basis_u);
    let v = DVec3::from_array(projection.basis_v);
    let origin = DVec3::from_array(projection.basis_origin);
    let mut points = projection
        .uv_points
        .map(|point| [point[0] as f32, point[1] as f32, 0.0]);
    for index in 0..3 {
        points[index][2] = u[index] as f32;
    }
    points[3][2] = u8::from(normal.cross(u).dot(v) < 0.0) as f32;
    let [min_distance_squared, max_distance_squared] = projection.fade_squared()?;
    let fade = OverlayFade {
        min_distance_squared,
        max_distance_squared,
    };
    let options = &projection.options;
    let material = map.materials.load(&options.material)?;
    let texdata = map.texture_data(material);
    let texinfo = map.texinfos.add(bsp::TexInfo {
        texture_vecs: [[0.0, 0.0, 0.0, -99999.0]; 2],
        lightmap_vecs: [[0.0, 0.0, 0.0, -99999.0]; 2],
        flags: 0,
        texdata: i32::try_from(texdata).map_err(|_| "Overlay texture data limit exceeded")?,
    });
    let record = Overlay {
        id: id as i32,
        texinfo: i16::try_from(texinfo).map_err(|_| "Overlay texture info limit exceeded")?,
        u: options.u,
        v: options.v,
        uv_points: points,
        origin: origin.as_vec3().to_array(),
        basis_normal: normal.as_vec3().to_array(),
        ..Overlay::default()
    }
    .with_render_order(options.render_order)
    .map_err(|error| error.to_string())?;
    let accessor = options.targetname.as_ref().map(|name| {
        vec![
            ("classname".into(), "info_overlay_accessor".into()),
            ("targetname".into(), name.to_owned()),
            ("origin".into(), format_vec3(origin)),
            ("OverlayID".into(), id.to_string()),
            ("hammerid".into(), entity.to_string()),
        ]
    });
    Ok(Definition {
        source: Source {
            entity,
            frame,
            sides,
        },
        record,
        fade,
        accessor,
    })
}
