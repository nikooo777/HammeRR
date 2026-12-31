use std::collections::BTreeMap;
use std::sync::Arc;

use glam::DVec3;
use map_core::ObjectId;
use map_core::overlay::{self, Definition, Options, Placement, Surfaces};
use map_core::surface::FaceId;
use serde_json::{Value, json};
use source_formats::vmt::{CompileSemantics, material_path};

use super::{Actor, SelectMode, Session, clipping::context::Context as TerrainContext};

mod handles;

#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub source: FaceId,
    pub options: Options,
    pub water_transition: bool,
    pub placement: Option<Placement>,
}

#[derive(Default)]
pub(super) struct State {
    serial: u64,
    context_serial: u64,
    draft: Option<Draft>,
}

impl State {
    pub(super) fn clear_document_draft(&mut self) {
        if self.draft.take().is_some() {
            self.serial += 1;
        }
    }

    pub(super) fn context_changed(&mut self) {
        self.context_serial += 1;
    }
}

struct Draft {
    token: u64,
    generation: u64,
    revision: u64,
    selection: String,
    owner: Actor,
    sources: Vec<FaceId>,
    previous_sources: Vec<FaceId>,
    visibility: Option<(u64, u64, bool)>,
    terrain: Option<Arc<TerrainContext>>,
    definition: Definition,
    /// The definition that the map has already.
    stored: Option<Definition>,
    operation: Operation,
    handles: Option<handles::Handles>,
}

#[derive(Clone, Copy)]
enum Operation {
    Create { water_transition: bool },
    Place(Placement),
    Corners(u32),
    Refit(u32),
    Rebind { id: u32, previous: FaceId },
}

impl Operation {
    fn label(self) -> &'static str {
        match self {
            Self::Create { .. } | Self::Place(_) => "create",
            Self::Corners(_) => "corners",
            Self::Refit(_) => "refit",
            Self::Rebind { .. } => "rebind",
        }
    }

    fn entity(self) -> Option<u32> {
        match self {
            Self::Create { .. } | Self::Place(_) => None,
            Self::Refit(id) | Self::Corners(id) | Self::Rebind { id, .. } => Some(id),
        }
    }

    fn water_transition(self, session: &Session) -> bool {
        match self {
            Self::Create { water_transition } => water_transition,
            _ => self
                .entity()
                .is_some_and(|id| session.is_water_transition(id)),
        }
    }
}

fn options_json(options: &Options) -> Value {
    json!({
        "material":options.material,"targetname":options.targetname,
        "render_order":options.render_order,"u":options.u,"v":options.v,
        "fade_min":options.fade_min,"fade_max":options.fade_max,
    })
}

fn sources_json(sources: &[FaceId]) -> Value {
    json!(
        sources
            .iter()
            .map(|source| json!({"solid":source.solid,"side":source.side}))
            .collect::<Vec<_>>()
    )
}

fn source_budget(count: usize) -> Result<(), String> {
    if count > source_formats::bsp::MAX_OVERLAY_FACES {
        return Err(format!(
            "Overlay sources exceed their {}-side allocation budget",
            source_formats::bsp::MAX_OVERLAY_FACES
        ));
    }
    Ok(())
}

fn bounds_json(definition: &Definition) -> Value {
    let (mins, maxs) = definition
        .corners()
        .into_iter()
        .map(DVec3::from_array)
        .fold((DVec3::MAX, DVec3::MIN), |(mins, maxs), point| {
            (mins.min(point), maxs.max(point))
        });
    json!({"mins":mins.to_array(),"maxs":maxs.to_array()})
}

#[derive(Default)]
struct Assembly {
    context: Option<Arc<TerrainContext>>,
}

impl Assembly {
    fn surfaces<'a>(&'a mut self, session: &'a Session) -> Surfaces<'a> {
        let vmf = session.document.vmf();
        Surfaces::resolve_terrain(vmf, move || {
            if !compiler::instances::requires_source(vmf) {
                return Ok(vmf);
            }
            session.require_saved_instance_sources()?;
            let context = if let Some(draft) = session.overlay.draft.as_ref()
                && let Some(context) = &draft.terrain
                && draft.generation == session.document_generation
                && draft.revision == session.document.revision()
                && context.current(session).is_ok()
            {
                context.clone()
            } else {
                TerrainContext::resolve(session)?
            };
            Ok(self.context.insert(context).vmf())
        })
    }

    fn verified(self) -> Result<Option<Arc<TerrainContext>>, String> {
        if let Some(context) = &self.context {
            context.verify()?;
        }
        Ok(self.context)
    }
}

impl Session {
    fn overlay_selection_stamp(&self) -> String {
        self.selection_stamp_in(self.overlay.context_serial)
    }

    pub fn overlay_stamp(&self) -> String {
        format!(
            "{}:{}:{}:{}:{}",
            self.document_generation,
            self.document.revision(),
            self.overlay.serial,
            self.overlay_selection_stamp(),
            self.overlay_context().is_ok() && !self.is_overlay_unusable()
        )
    }

    fn overlay_context(&self) -> Result<(), String> {
        if self.closing {
            return Err("The editor is closing".into());
        }
        if !std::ptr::eq(self.render_document(), &self.document) {
            return Err(
                "Apply or cancel the geometry preview before creating or editing an overlay".into(),
            );
        }
        Ok(())
    }

    fn overlay_visibility_stamp(&self) -> (u64, u64, bool) {
        (
            self.working_region.serial,
            self.materials.generation(),
            self.view.tool_textures,
        )
    }

    fn validate_overlay_sources(
        &self,
        sources: &[FaceId],
        water_transition: bool,
    ) -> Result<(), String> {
        if !water_transition && !self.overlay_sources_need_validation(sources) {
            return Ok(());
        }
        self.validate_overlay_source_set(sources)
    }

    fn overlay_sources_need_validation(&self, sources: &[FaceId]) -> bool {
        sources.len() > 1
            || sources
                .iter()
                .any(|source| overlay::is_terrain(self.document.vmf(), *source))
    }

    fn validate_overlay_source_set(&self, sources: &[FaceId]) -> Result<(), String> {
        let mut materials = BTreeMap::new();
        for source in sources {
            if !self.working_solid_visible(&self.document, source.solid) {
                return Err(format!(
                    "Overlay brush {} face {} is hidden or outside the working region",
                    source.solid, source.side
                ));
            }
            let side = map_core::surface::side(&self.document, *source)
                .ok_or("Overlay face does not belong to the target brush")?;
            let path = material_path(&side.material);
            if let std::collections::btree_map::Entry::Vacant(entry) = materials.entry(path.clone())
            {
                let material = render::materials::resolved_material_limited(
                    self.game(),
                    &path,
                    compiler::materials::MAX_GEOMETRY_MATERIAL_BYTES,
                )?
                .ok_or_else(|| format!("Overlay source material {path} is unavailable"))?;
                let semantics = CompileSemantics::checked_from_material(&material)?;
                let tool = material.is_tool()
                    || matches!(
                        path.as_str(),
                        "materials/tools/toolsskybox.vmt" | "materials/tools/toolsskybox2d.vmt"
                    );
                entry.insert((tool, semantics));
            }
            let (tool, semantics) = materials.get(&path).unwrap();
            if side.displacement.is_some() {
                map_core::displacement::native::validate_material(
                    semantics.draws,
                    semantics.contents,
                    semantics.surface,
                )?;
            }
            if !semantics.draws || !semantics.unsupported_flags.is_empty() {
                return Err(format!(
                    "Overlay brush {} face {} requires a known rendering material with supported compile flags",
                    source.solid, source.side
                ));
            }
            if *tool && !self.view.tool_textures {
                return Err(format!(
                    "Overlay brush {} face {} is hidden by the tool-texture display setting",
                    source.solid, source.side
                ));
            }
        }
        Ok(())
    }

    fn selected_overlay_source(
        &self,
        surfaces: &Surfaces<'_>,
    ) -> Result<(Vec<FaceId>, Definition), String> {
        if !self.face_mode || self.face_selection.is_empty() {
            return Err("Select faces or terrain that lie in one plane".into());
        }
        self.overlay_context()?;
        source_budget(self.face_selection.len())?;
        let mut sources = self.face_selection.iter().copied().collect::<Vec<_>>();
        let options = Options {
            material: "dev/dev_measuregeneric01".into(),
            ..Options::default()
        };
        if sources.len() > 1
            && let Some(index) = sources
                .iter()
                .position(|source| overlay::fit(surfaces, *source, options.clone()).is_ok())
        {
            let first = sources.remove(index);
            sources.insert(0, first);
        }
        let definition = overlay::fit_faces(surfaces, &sources, options)?;
        self.validate_overlay_sources(&sources, false)?;
        Ok((sources, definition))
    }

    fn selected_overlay_refit_report(&self, surfaces: &Surfaces<'_>) -> Result<Value, String> {
        self.overlay_context()?;
        let ids = self.selected_ids();
        let [map_core::ObjectId::Entity(id)] = ids.as_slice() else {
            return Err("Select one visible overlay to fit it again".into());
        };
        let multiple = self
            .document
            .entity(*id)
            .map(overlay::parse_editable)
            .transpose()?
            .is_some_and(|definition| definition.sides.len() > 1);
        if !multiple {
            let id = *id;
            let (source, definition) = overlay::fit_existing(surfaces, id)?;
            self.validate_overlay_sources(&[source], self.is_water_transition(id))?;
            return Ok(
                json!({"id":id,"entity":format!("entity:{id}"),"water_transition":self.is_water_transition(id),"source":{"solid":source.solid,"side":source.side},"corners":definition.corners()}),
            );
        }
        let bound = overlay::checked_bound_sources(surfaces, *id)?;
        self.validate_overlay_sources(&bound.faces, self.is_water_transition(*id))?;
        Ok(
            json!({"id":id,"entity":format!("entity:{id}"),"water_transition":self.is_water_transition(*id),"sources":sources_json(&bound.faces),
            "source_count":bound.faces.len(),"reference_required":true,"references":sources_json(&bound.references),"corners":null}),
        )
    }

    fn selected_overlay_corners(
        &self,
        surfaces: &Surfaces<'_>,
    ) -> Result<(u32, Vec<FaceId>, Definition), String> {
        self.overlay_context()?;
        let ids = self.selected_ids();
        let [map_core::ObjectId::Entity(id)] = ids.as_slice() else {
            return Err("Select one visible overlay to fit it again".into());
        };
        let (sources, definition) = overlay::editable_corner_faces(surfaces, *id)?;
        self.validate_overlay_sources(&sources, self.is_water_transition(*id))?;
        Ok((*id, sources, definition))
    }

    pub(super) fn is_overlay_unusable(&self) -> bool {
        let draft = self.overlay.draft.as_ref();
        draft.is_some_and(|draft| self.checked_overlay(draft.token).is_err())
    }

    fn checked_overlay(&self, token: u64) -> Result<&Draft, String> {
        let draft = self
            .overlay
            .draft
            .as_ref()
            .filter(|draft| draft.token == token)
            .ok_or("Overlay draft was closed or replaced")?;
        if draft.generation != self.document_generation
            || draft.revision != self.document.revision()
            || draft.selection != self.overlay_selection_stamp()
            || draft
                .visibility
                .is_some_and(|stamp| stamp != self.overlay_visibility_stamp())
        {
            return Err("Map or selection changed; preview the overlay again".into());
        }
        self.overlay_context()?;
        if let Some(terrain) = &draft.terrain {
            self.require_saved_instance_sources()?;
            terrain.current(self)?;
        }
        Ok(draft)
    }

    fn is_water_transition(&self, id: u32) -> bool {
        self.document
            .entity(id)
            .is_some_and(overlay::water::is_transition)
    }

    pub fn overlay_at(&self, hit: &map_core::query::Hit) -> Option<u32> {
        let document = self.render_document();
        let entities = document.vmf().entities.iter().filter(|entity| {
            !entity.hidden && self.working_object_visible(document, ObjectId::Entity(entity.id))
        });
        overlay::topmost_at(entities, hit.side?, hit.point)
    }

    pub fn get_overlay_state(&self) -> Value {
        let mut assembly = Assembly::default();
        let surfaces = assembly.surfaces(self);
        let (selected_overlay, refit_error) = match self.selected_overlay_refit_report(&surfaces) {
            Ok(report) => (report, Value::Null),
            Err(error) => (Value::Null, json!(error)),
        };
        let (selected_corners, corners_error) = match self.selected_overlay_corners(&surfaces) {
            Ok((id, sources, definition)) => {
                let source = sources[0];
                let mut report = json!({
                    "id":id,"entity":format!("entity:{id}"),"water_transition":self.is_water_transition(id),"source":{"solid":source.solid,"side":source.side},
                    "options":options_json(&definition.options),"corners":definition.corners(),
                    "local_corners":definition.uv_points.map(|point|[point[0],point[1]]),
                    "basis_origin":definition.basis_origin,"basis_u":definition.basis_u,"basis_v":definition.basis_v,
                });
                if sources.len() > 1 {
                    report["sources"] = sources_json(&sources);
                    report["source_count"] = json!(sources.len());
                }
                (report, Value::Null)
            }
            Err(error) => (Value::Null, json!(error)),
        };
        let (selected_source, selection_error) = match self.selected_overlay_source(&surfaces) {
            Ok((sources, definition)) => {
                let source = sources[0];
                let mut report =
                    json!({"solid":source.solid,"side":source.side,"corners":definition.corners()});
                if sources.len() > 1 {
                    report["sources"] = sources_json(&sources);
                    report["source_count"] = json!(sources.len());
                }
                (report, Value::Null)
            }
            Err(error) => (Value::Null, json!(error)),
        };
        let draft = self.overlay.draft.as_ref().map(|draft| {
            let error = self.checked_overlay(draft.token).err();
            let mut report = json!({
                "token":draft.token,"owner":draft.owner.label(),
                "operation":draft.operation.label(),
                "entity":draft.operation.entity().map(|id|format!("entity:{id}")),
                "water_transition":draft.operation.water_transition(self),
                "previous_source":match draft.operation { Operation::Rebind { previous, .. } => Some(json!({"solid":previous.solid,"side":previous.side})), _ => None },
                "valid":error.is_none(),"error":error,
                "source":{"solid":draft.sources[0].solid,"side":draft.sources[0].side},
                "options":options_json(&draft.definition.options),
                "local_corners":draft.definition.uv_points.map(|point|[point[0],point[1]]),
                "corners":draft.definition.corners(),"bounds":bounds_json(&draft.definition),
                "basis_origin":draft.definition.basis_origin,"basis_normal":draft.definition.basis_normal,
                "basis_u":draft.definition.basis_u,"basis_v":draft.definition.basis_v,
                "handles":self.overlay_corner_handles_report(),
            });
            let rebinding_many = draft.previous_sources.len() > 1
                || (!draft.previous_sources.is_empty() && draft.sources.len() > 1);
            if draft.sources.len() > 1 || rebinding_many {
                report["sources"] = sources_json(&draft.sources);
                report["source_count"] = json!(draft.sources.len());
                if matches!(draft.operation, Operation::Refit(_)) {
                    report["reference"] = report["source"].clone();
                }
            }
            if rebinding_many {
                report["previous_sources"] = sources_json(&draft.previous_sources);
                report["previous_source_count"] = json!(draft.previous_sources.len());
            }
            report
        });
        json!({
            "snapshot":self.overlay_stamp(),"generation":self.document_generation,
            "revision":self.document.revision(),"selected_source":selected_source,
            "selection_error":selection_error,"draft":draft,
            "selected_overlay":selected_overlay,"refit_error":refit_error,
            "selected_corners":selected_corners,"corners_error":corners_error,
            "policy":"Fit up to 64 visible same-facing world/detail faces, including terrain, using an eligible quad as the reference. Flat and planar terrain can share their actual plane. Sculpted terrain uses the native base plane and can bind with joined terrain or flat faces sharing that plane. Terrain requires an unambiguous native support and finite nonfolded samples. Saved instances contribute terrain topology. Bind only parent faces. Overlapping supports, terrain cage faces and brush models are unavailable. Multi-face refit needs an explicit reference from the existing bindings. Corners edit four convex native-representable local U/V positions in the stored projection frame. Explicit rebind changes the bindings and uses the destination reference. Refit, corners and rebind preserve authored settings, connections and metadata on the same entity. Preview leaves the map, selection and history unchanged. Review transfers ownership and Apply is one Undo step.",
        })
    }

    pub fn preview_overlay(
        &mut self,
        actor: Actor,
        request: Request,
        snapshot: &str,
    ) -> Result<Value, String> {
        self.preview_overlay_faces(actor, request, &[], snapshot)
    }

    pub fn preview_overlay_faces(
        &mut self,
        actor: Actor,
        request: Request,
        additional_sources: &[FaceId],
        snapshot: &str,
    ) -> Result<Value, String> {
        self.overlay_context()?;
        if snapshot != self.overlay_stamp() {
            return Err("Map, selection or overlay draft changed; inspect overlays again".into());
        }
        if let Some(placement) = request.placement {
            if !additional_sources.is_empty() || request.water_transition {
                return Err("A centered overlay finds its faces by itself and cannot be a water transition. Leave out additional_sources and water_transition.".into());
            }
            return self.preview_placed_overlay(actor, request, placement);
        }
        source_budget(additional_sources.len().saturating_add(1))?;
        let sources = std::iter::once(request.source)
            .chain(additional_sources.iter().copied())
            .collect::<Vec<_>>();
        if request.water_transition {
            overlay::water::validate_options(&request.options)?;
        }
        let mut assembly = Assembly::default();
        let definition = overlay::fit_faces(&assembly.surfaces(self), &sources, request.options)?;
        self.validate_overlay_sources(&sources, request.water_transition)?;
        Ok(self.set_overlay_draft(
            actor,
            assembly.verified()?,
            sources,
            definition,
            Operation::Create {
                water_transition: request.water_transition,
            },
            &[],
        ))
    }

    fn preview_placed_overlay(
        &mut self,
        actor: Actor,
        request: Request,
        placement: Placement,
    ) -> Result<Value, String> {
        let mut assembly = Assembly::default();
        let (sources, definition) = overlay::place(
            &assembly.surfaces(self),
            request.source,
            request.options,
            placement,
            |face| self.validate_overlay_source_set(&[face]).is_ok(),
        )?;
        self.validate_overlay_sources(&sources, false)?;
        Ok(self.set_overlay_draft(
            actor,
            assembly.verified()?,
            sources,
            definition,
            Operation::Place(placement),
            &[],
        ))
    }

    /// Where the overlay of the draft was placed, unless it covers whole faces.
    pub fn overlay_placement(&self) -> Option<(FaceId, Placement, Options)> {
        let draft = self.overlay.draft.as_ref()?;
        match draft.operation {
            Operation::Place(placement) => Some((
                draft.sources[0],
                placement,
                draft.definition.options.clone(),
            )),
            _ => None,
        }
    }

    pub fn owns_overlay(&self, actor: Actor, token: Option<u64>) -> bool {
        token
            .and_then(|token| self.checked_overlay(token).ok())
            .is_some_and(|draft| draft.owner == actor)
    }

    pub fn foreign_overlay(&self, actor: Actor) -> Option<u64> {
        let draft = self.overlay.draft.as_ref()?;
        (draft.owner != actor && self.checked_overlay(draft.token).is_ok()).then_some(draft.token)
    }

    pub fn preview_overlay_refit(
        &mut self,
        actor: Actor,
        id: u32,
        snapshot: &str,
    ) -> Result<Value, String> {
        self.preview_overlay_refit_reference(actor, id, None, snapshot)
    }

    pub fn preview_overlay_refit_reference(
        &mut self,
        actor: Actor,
        id: u32,
        reference: Option<FaceId>,
        snapshot: &str,
    ) -> Result<Value, String> {
        self.overlay_context()?;
        if snapshot != self.overlay_stamp() {
            return Err("Map, selection or overlay draft changed; inspect overlays again".into());
        }
        let mut assembly = Assembly::default();
        let (sources, definition) =
            overlay::fit_existing_refit(&assembly.surfaces(self), id, reference)?;
        self.validate_overlay_sources(&sources, self.is_water_transition(id))?;
        Ok(self.set_overlay_draft(
            actor,
            assembly.verified()?,
            sources,
            definition,
            Operation::Refit(id),
            &[],
        ))
    }

    pub fn preview_overlay_corners(
        &mut self,
        actor: Actor,
        id: u32,
        corners: [[f64; 2]; 4],
        snapshot: &str,
    ) -> Result<Value, String> {
        self.overlay_context()?;
        if snapshot != self.overlay_stamp() {
            return Err("Map, selection or overlay draft changed; inspect overlays again".into());
        }
        let mut assembly = Assembly::default();
        let (sources, definition) =
            overlay::with_corner_faces(&assembly.surfaces(self), id, corners)?;
        self.validate_overlay_sources(&sources, self.is_water_transition(id))?;
        let (_, stored) = overlay::refit_sources(self.document.vmf(), id)?;
        let report = self.set_overlay_draft(
            actor,
            assembly.verified()?,
            sources,
            definition,
            Operation::Corners(id),
            &[],
        );
        if let Some(draft) = &mut self.overlay.draft {
            draft.stored = Some(stored);
        }
        Ok(report)
    }

    pub fn browse_overlay_targets(
        &self,
        query: &str,
        offset: usize,
        limit: usize,
    ) -> Result<Value, String> {
        if query.len() > 256 || !(1..=50).contains(&limit) {
            return Err("Use an overlay search up to 256 bytes and a page of 1 to 50 rows".into());
        }
        let query = query.to_ascii_lowercase();
        let words = query.split_whitespace().collect::<Vec<_>>();
        let matches = self
            .document
            .vmf()
            .entities
            .iter()
            .filter_map(|entity| {
                let water_transition = overlay::water::is_transition(entity);
                if !water_transition
                    && !entity
                        .classname()
                        .is_some_and(|name| name.eq_ignore_ascii_case("info_overlay"))
                {
                    return None;
                }
                let material = if water_transition {
                    overlay::water::parse(entity)
                        .ok()
                        .and_then(|projections| projections.into_iter().next())
                        .map(|projection| projection.options.material)
                        .unwrap_or_default()
                } else {
                    entity.properties.get("material").unwrap_or("").to_owned()
                };
                let label = format!(
                    "entity:{} {} {material} {}",
                    entity.id,
                    entity.properties.get("targetname").unwrap_or(""),
                    if water_transition {
                        "water transition"
                    } else {
                        ""
                    }
                )
                .to_ascii_lowercase();
                words.iter().all(|word| label.contains(word)).then_some((
                    entity,
                    water_transition,
                    material,
                ))
            })
            .collect::<Vec<_>>();
        let mut assembly = Assembly::default();
        let surfaces = assembly.surfaces(self);
        let entries = matches.iter().skip(offset).take(limit).map(|(entity, water_transition, material)| {
            let checked = overlay::rebind_sources(&surfaces, entity.id).and_then(|(sources, definition)| {
                self.validate_overlay_sources(&sources, *water_transition)?;
                Ok((sources, definition))
            });
            let (sources, options, error) = match checked {
                Ok((sources, definition)) => (sources, Some(options_json(&definition.options)), None),
                Err(error) => (Vec::new(), None, Some(error)),
            };
            let mut report = json!({"id":entity.id,"entity":format!("entity:{}",entity.id),"name":entity.properties.get("targetname").unwrap_or(""),"material":material,"water_transition":water_transition,"source":sources.first().map(|source|json!({"solid":source.solid,"side":source.side})),"options":options,"eligible":error.is_none(),"error":error});
            if sources.len() > 1 { report["sources"] = sources_json(&sources); report["source_count"] = json!(sources.len()); }
            report
        }).collect::<Vec<_>>();
        Ok(
            json!({"snapshot":self.overlay_stamp(),"query":query,"offset":offset,"limit":limit,"total":matches.len(),"entries":entries}),
        )
    }

    pub fn preview_overlay_rebind(
        &mut self,
        actor: Actor,
        id: u32,
        source: FaceId,
        snapshot: &str,
    ) -> Result<Value, String> {
        self.preview_overlay_rebind_faces(actor, id, source, &[], snapshot)
    }

    pub fn preview_overlay_rebind_faces(
        &mut self,
        actor: Actor,
        id: u32,
        source: FaceId,
        additional_sources: &[FaceId],
        snapshot: &str,
    ) -> Result<Value, String> {
        self.overlay_context()?;
        if snapshot != self.overlay_stamp() {
            return Err("Map, selection or overlay draft changed; inspect overlays again".into());
        }
        source_budget(additional_sources.len().saturating_add(1))?;
        let sources = std::iter::once(source)
            .chain(additional_sources.iter().copied())
            .collect::<Vec<_>>();
        let mut assembly = Assembly::default();
        let (previous, definition) =
            overlay::fit_rebind_faces(&assembly.surfaces(self), id, &sources)?;
        if self.is_water_transition(id)
            || self.overlay_sources_need_validation(&previous)
            || self.overlay_sources_need_validation(&sources)
        {
            self.validate_overlay_source_set(&previous)?;
            self.validate_overlay_source_set(&sources)?;
        }
        Ok(self.set_overlay_draft(
            actor,
            assembly.verified()?,
            sources,
            definition,
            Operation::Rebind {
                id,
                previous: previous[0],
            },
            &previous,
        ))
    }

    fn set_overlay_draft(
        &mut self,
        actor: Actor,
        terrain: Option<Arc<TerrainContext>>,
        sources: Vec<FaceId>,
        definition: Definition,
        operation: Operation,
        previous_sources: &[FaceId],
    ) -> Value {
        let water_transition = operation.water_transition(self);
        self.overlay.serial += 1;
        self.scene_serial += 1;
        self.overlay.draft = Some(Draft {
            token: self.overlay.serial,
            generation: self.document_generation,
            revision: self.document.revision(),
            selection: self.overlay_selection_stamp(),
            owner: actor,
            visibility: (water_transition
                || self.overlay_sources_need_validation(&sources)
                || self.overlay_sources_need_validation(previous_sources))
            .then(|| self.overlay_visibility_stamp()),
            sources,
            previous_sources: previous_sources.to_vec(),
            definition,
            stored: None,
            terrain,
            operation,
            handles: None,
        });
        self.view_serial += 1;
        if actor == Actor::User {
            return self.get_overlay_state();
        }
        self.log(
            actor,
            match operation {
                Operation::Create { .. } | Operation::Place(_) => "Preview overlay creation",
                Operation::Corners(_) => "Preview overlay corners",
                Operation::Refit(_) => "Preview overlay refit",
                Operation::Rebind { .. } => "Preview overlay rebind",
            },
        );
        self.get_overlay_state()
    }

    pub fn review_overlay(&mut self, actor: Actor, token: u64) -> Result<Value, String> {
        let draft = self.checked_overlay(token)?;
        let had_handles = draft.handles.is_some();
        self.overlay.serial += 1;
        let draft = self.overlay.draft.as_mut().unwrap();
        draft.token = self.overlay.serial;
        draft.owner = actor;
        draft.handles = None;
        if had_handles {
            self.scene_serial += 1;
        }
        self.view_serial += 1;
        self.log(actor, "Review overlay");
        Ok(self.get_overlay_state())
    }

    pub fn apply_overlay(&mut self, actor: Actor, token: u64) -> Result<Value, String> {
        let draft = self.checked_overlay(token)?;
        if draft.owner != actor {
            return Err("Review the current overlay draft before applying it".into());
        }
        if draft.handles.is_some() {
            return Err("Finish or cancel viewport corner handles before Apply corners".into());
        }
        let terrain = draft.terrain.clone();
        let sources = draft.sources.clone();
        let source = sources[0];
        let options = draft.definition.options.clone();
        let operation = draft.operation;
        let definition = draft.definition.clone();
        let water_transition = operation.water_transition(self);
        let previous_sources = draft.previous_sources.clone();
        let corners = draft.definition.uv_points.map(|point| [point[0], point[1]]);
        if !previous_sources.is_empty()
            && (water_transition
                || self.overlay_sources_need_validation(&previous_sources)
                || self.overlay_sources_need_validation(&sources))
        {
            self.validate_overlay_source_set(&previous_sources)?;
            self.validate_overlay_source_set(&sources)?;
        } else {
            self.validate_overlay_sources(&sources, water_transition)?;
        }
        let label = match operation {
            Operation::Create {
                water_transition: true,
            } => "Create water transition",
            Operation::Create { .. } | Operation::Place(_) => "Create overlay",
            Operation::Corners(_) => "Edit overlay corners",
            Operation::Refit(_) => "Refit overlay",
            Operation::Rebind { .. } => "Rebind overlay",
        };
        self.applied_draft = Some("overlay");
        let id = self.edit(actor, label, |tx| {
            let resolved = terrain.as_deref().map(TerrainContext::vmf);
            let id = match operation {
                Operation::Place(_) => overlay::create_placed(tx, &definition),
                Operation::Corners(id) => overlay::edit_corners(tx, resolved, id, corners),
                Operation::Refit(id) => {
                    overlay::refit_with_reference(tx, resolved, id, Some(source))
                }
                Operation::Rebind { id, .. } => overlay::rebind_faces(tx, resolved, id, &sources),
                Operation::Create { water_transition } => {
                    overlay::create_faces(tx, resolved, &sources, options, water_transition)
                }
            }?;
            if let Some(terrain) = &terrain {
                terrain.verify().map_err(map_core::EditError::Invalid)?;
            }
            Ok(id)
        })?;
        self.overlay.clear_document_draft();
        self.scene_serial += 1;
        self.view_serial += 1;
        self.select(&[id], SelectMode::Replace)?;
        let mut result = self.get_overlay_state();
        result["operation"] = json!(operation.label());
        result["water_transition"] = json!(water_transition);
        result[if operation.entity().is_some() {
            "updated"
        } else {
            "created"
        }] = json!(crate::identity::id_string(id));
        Ok(result)
    }

    pub fn cancel_overlay(&mut self, actor: Actor, token: u64) -> Result<Value, String> {
        let draft = self
            .overlay
            .draft
            .as_ref()
            .filter(|draft| draft.token == token)
            .ok_or("Overlay draft was closed or replaced")?;
        if draft.owner != actor {
            return Err("Review the current overlay draft before cancelling it".into());
        }
        self.overlay.clear_document_draft();
        self.scene_serial += 1;
        self.view_serial += 1;
        if actor != Actor::User {
            self.log(actor, "Cancel overlay");
        }
        Ok(self.get_overlay_state())
    }

    pub(super) fn overlay_render_draft(&self) -> Option<render::scene::OverlayDraft> {
        let draft = self
            .checked_overlay(self.overlay.draft.as_ref()?.token)
            .ok()?;
        Some(render::scene::OverlayDraft {
            entity: draft.operation.entity(),
            water_transition: draft.operation.water_transition(self),
            definition: draft.definition.clone(),
        })
    }

    pub(super) fn append_overlay_guide(&self, mesh: &mut render::SceneMesh) {
        let Some(draft) = self
            .overlay
            .draft
            .as_ref()
            .filter(|draft| self.checked_overlay(draft.token).is_ok())
        else {
            return;
        };
        if !self.working_solid_visible(self.render_document(), draft.sources[0].solid) {
            return;
        }
        let corners = draft.definition.corners();
        for index in 0..corners.len() {
            for point in [corners[index], corners[(index + 1) % corners.len()]] {
                mesh.lines.push(render::scene::LineVertex {
                    position: DVec3::from_array(point).as_vec3().to_array(),
                    color: [80, 220, 255, 255],
                });
            }
        }
        self.append_overlay_corner_handles(mesh);
    }
}

impl State {
    /// The corners as they are stored change nothing.
    pub(super) fn close_draft(&self) -> Option<Value> {
        let draft = self.draft.as_ref()?;
        (draft.stored.as_ref() != Some(&draft.definition)).then(|| self.describe(draft))
    }

    /// A corner can be held before it was moved.
    pub(super) fn open_handles(&self) -> Option<Value> {
        let draft = self.draft.as_ref()?;
        draft.handles.is_some().then(|| self.describe(draft))
    }

    fn describe(&self, draft: &Draft) -> Value {
        json!([self.serial, draft.token, draft.owner.label()])
    }
}
