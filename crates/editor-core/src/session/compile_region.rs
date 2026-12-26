use std::{cell::RefCell, sync::Arc};

use map_core::compile_region::{self, Configuration, Edit};
use serde_json::{Value, json};

use super::{Actor, Session};

#[derive(Default)]
pub(super) struct State {
    serial: u64,
    draft: Option<Draft>,
    cache: RefCell<Option<Cached>>,
}

type Resolved = Result<Option<Arc<Configuration>>, String>;

struct Cached {
    generation: u64,
    revision: u64,
    active: Resolved,
}

struct Draft {
    token: u64,
    generation: u64,
    revision: u64,
    edit: Edit,
    display: Option<Arc<Configuration>>,
}

impl Draft {
    fn valid(&self, session: &Session) -> bool {
        self.generation == session.document_generation
            && self.revision == session.document.revision()
    }

    fn json(&self, session: &Session) -> Value {
        let display = self.display.as_deref();
        let region = display.filter(|_| !self.edit.is_clear());
        json!({
            "token":self.token,
            "clear":self.edit.is_clear(),
            "slot":self.edit.slot,
            "new_name":self.edit.new_name,
            "active_slots":self.edit.selection.as_ref().map(|selection| &selection.active_slots),
            "region":region.map(configuration_json),
            "can_frame":display.is_some(),
            "enabled_after_apply":display.is_some_and(|region| region.enabled),
            "scope_after_apply":build_scope_json(display),
            "valid":self.valid(session)
        })
    }
}

fn configuration_json(value: &Configuration) -> Value {
    let mut region = compiler::region_bounds(&value.boxes);
    region["enabled"] = json!(value.enabled);
    region
}

fn build_scope_json(value: Option<&Configuration>) -> Value {
    match value {
        Some(region) if region.enabled => configuration_json(region),
        _ => json!({"enabled":false}),
    }
}

impl Session {
    fn compile_region_suggested_bounds(&self) -> Result<[glam::DVec3; 2], String> {
        let [mut mins, mut maxs] = self.volume_selection_bounds();
        let selected = if self.face_mode {
            self.face_selection
                .iter()
                .map(|face| map_core::ObjectId::Solid(face.solid))
                .collect()
        } else {
            self.selection.clone()
        };
        let vmf = self.document.vmf();
        let solids = vmf.world.solids.iter().map(|solid| (None, solid)).chain(
            vmf.entities
                .iter()
                .filter(|entity| !entity.hidden)
                .flat_map(|entity| {
                    entity
                        .solids
                        .iter()
                        .map(move |solid| (Some(entity.id), solid))
                }),
        );
        for (owner, solid) in solids {
            if solid.hidden
                || !solid.sides.iter().any(|side| side.displacement.is_some())
                || (!selected.is_empty()
                    && !selected.contains(&map_core::ObjectId::Solid(solid.id))
                    && !owner.is_some_and(|id| selected.contains(&map_core::ObjectId::Entity(id))))
            {
                continue;
            }
            let geometry = map_core::BrushGeometry::from_solid(solid).map_err(|error| {
                format!(
                    "Cannot suggest compile bounds for terrain solid:{}: {error}",
                    solid.id
                )
            })?;
            mins = mins.min(geometry.mins);
            maxs = maxs.max(geometry.maxs);
        }
        let mut mins = mins.floor();
        let mut maxs = maxs.ceil();
        let width = compile_region::MIN_EXTENT;
        let limit = compile_region::MAX_COORDINATE;
        for axis in 0..3 {
            if maxs[axis] - mins[axis] < width {
                let start = ((mins[axis] + maxs[axis] - width) * 0.5)
                    .floor()
                    .clamp(-limit, limit - width);
                mins[axis] = mins[axis].min(start);
                maxs[axis] = maxs[axis].max(start + width);
            }
        }
        compile_region::Bounds { mins, maxs }
            .validate()
            .map_err(|error| error.to_string())?;
        Ok([mins, maxs])
    }

    fn active_compile_region(&self) -> Resolved {
        let generation = self.document_generation;
        let revision = self.document.revision();
        if let Some(cache) = self.compile_region.cache.borrow().as_ref()
            && cache.generation == generation
            && cache.revision == revision
        {
            return cache.active.clone();
        }
        let active = compile_region::active(self.document.vmf())
            .map(|scope| scope.map(|scope| Arc::new(Configuration::from(scope))))
            .map_err(|error| error.to_string());
        *self.compile_region.cache.borrow_mut() = Some(Cached {
            generation,
            revision,
            active: active.clone(),
        });
        active
    }

    fn committed_compile_region(&self) -> Resolved {
        if let Some(active) = self.active_compile_region()? {
            return Ok(Some(active));
        }
        compile_region::inspect(self.document.vmf())
            .map(|region| region.map(Arc::new))
            .map_err(|error| error.to_string())
    }

    pub fn compile_region_build_scope(&self) -> Value {
        match self.active_compile_region() {
            Ok(region) => build_scope_json(region.as_deref()),
            Err(error) => json!({"error":error}),
        }
    }

    pub fn compile_region_label(&self) -> &'static str {
        match self.active_compile_region() {
            Ok(Some(_)) => "Region build…",
            Ok(None) => "Compile region…",
            Err(_) => "Region error…",
        }
    }

    pub fn compile_region_stamp(&self) -> String {
        format!(
            "{}:{}:{}",
            self.document_generation,
            self.document.revision(),
            self.compile_region.serial
        )
    }

    pub fn compile_region_state(&self) -> Value {
        let suggested = match self.compile_region_suggested_bounds() {
            Ok([mins, maxs]) => json!({"mins":mins.to_array(),"maxs":maxs.to_array()}),
            Err(error) => json!({"error":error}),
        };
        let repair_legacy = compile_region::repairable_legacy(self.document.vmf());
        let (saved, saved_error) = match compile_region::saved(self.document.vmf()) {
            Ok(entries) => {
                let rows = entries
                    .iter()
                    .enumerate()
                    .map(|(index, entry)| {
                        let mut row = compiler::region_bounds(&[entry.region.bounds]);
                        row["enabled"] = json!(entry.region.enabled);
                        row["slot"] = json!(index + 1);
                        row["name"] = json!(entry.name);
                        row["selected"] = json!(entry.selected);
                        row
                    })
                    .collect::<Vec<_>>();
                (Value::Array(rows), None)
            }
            Err(error) => (Value::Null, Some(error.to_string())),
        };
        let committed = match self.committed_compile_region() {
            Ok(region) => region.as_deref().map_or(Value::Null, configuration_json),
            Err(error) => json!({"error":error}),
        };
        json!({
            "document_generation":self.document_generation,
            "build_scope_label":self.compile_region_label(),"build_scope":self.compile_region_build_scope(),"snapshot":self.compile_region_stamp(), "committed":committed,
            "draft":self.compile_region.draft.as_ref().map(|draft| draft.json(self)),
            "suggested_bounds":suggested,
            "saved":saved, "saved_error":saved_error, "repair_legacy":repair_legacy,
            "limits":{"saved_regions":compile_region::MAX_SAVED,"active_regions":compile_region::MAX_ACTIVE,"new_name_bytes":compile_region::MAX_NAME_BYTES,"minimum_extent":compile_region::MIN_EXTENT,"coordinate":compile_region::MAX_COORDINATE,"shell_thickness":compile_region::SHELL_THICKNESS,"terrain_sources":map_core::clip::MAX_TERRAIN_SOURCES,"terrain_rectangles_per_brush":compile_region::MAX_ACTIVE,"terrain_patches_per_cut_set":map_core::clip::MAX_TERRAIN_PATCHES,"generated_terrain_patches":compile_region::MAX_GENERATED_TERRAIN_PATCHES},
            "help":"A black boundary can hide leaks. Put a point entity in open space in each separate area. Overlap boxes for an L-shaped cut. Align cuts across joined terrain. Keep ceilings clear of liquid surfaces. Include complete overlays, portals and occluders.",
            "policy":"Use active_slots to select up to eight saved boxes together. The build seals their union. Each box needs open space after flood. Include a point entity in each separate area. Use up to eight retained rectangles per terrain brush. They can share edges and corners. Keep the full depth. Overlapping boxes can cut a structural pool into steps or an L shape. The pieces share the original cubemap binding. Keep complete liquid projections on exposed faces. They can cross seams between retained parts of the same pool. Align cuts across joined patches. Each saved entry reports selected even when enabled is false and builds use the full map. Adding or editing bounds selects just that box. Clear with a slot removes that box and keeps the rest of the selection. Removing the last selected box turns off regional builds. Clear without a slot removes all region metadata. Intersecting ordinary brushes stay whole. Point entities use origins and brush entities use resolved pivots. Originless globals, sun and water LOD controls remain. Nonspatial sun/water controls preserve origins without seeding exterior region leaks. Contained terrain stays whole. Up to 16 world or func_detail displacements can cross the boundary. Use exact native cut coordinates. Cut rectangular floors, ceilings or walls along either axis of the base. Keep the full thickness, including all normal offsets. For a rectangle on a ramp, keep the full height and use vertical offsets. One plane can cut a skewed quad if offsets stay parallel to the cut. Grid preserves power-3 midpoint and power-4 midpoint/quarter samples. Other grid lines use Cells. Multiple grid cuts can keep a band or rectangle. Grid keeps aligned 4×4 or 8×8 tiles. Cells divides smaller tiles into power-2 patches. Each connected cut set can split up to 16 brushes into up to 128 patches. The build can generate up to 512 terrain patches. Flat keeps exact planar sheets. Fragments keeps sculpted triangles and paint between grid lines. Use the same projection axis for connected cuts. Match base corners exactly. Full edges, half edges and different powers must pass native seam checks. If one grid window needs Cells, the set uses Cells. Whole neighbors can share edges and corners. For a common cut plane, the build can divide opposite neighbors to preserve the seams. Grid can divide a flat power 4 beside a short quarter. Cells can divide matching power 2 or 3 neighbors. Fragments can divide matching power 2 neighbors. A cut may discard a complete seam if the final native pieces clear every omitted base. Cuts preserve the VMF and scatter by retained area per source side. Cuts use assembled coordinates and retain the original root or instance face. All parts of one terrain side share its cubemap. Keep each complete overlay or water transition on the retained terrain. It can cross patch edges. The region can trim structural world water and opaque slime. Keep the source surface horizontal and clear of the ceiling. Below the surface, the ceiling clips collision. Fog and buoyancy use the original height. Use exact cut coordinates and retain complete overlay projections and bound sides. Areaportals, windows, occluders and visclusters use complete visible world-space geometry; contained helpers remain, disjoint helpers are omitted and crossing bounds reject. Imported overlays retain their full definitions regardless of marker origin and require every target to emit a surface. Retained visclusters use shared certified membership and ambiguity checks against the sealed regional tree, preserving per-leaf area and water metadata. A stationary func_water_analog or func_water can be cut on the sides and bottom. Include its pivot and keep one cuboid at the original water level. Include the pivot and entire travel path of moving water. Keep each detail or brush-model liquid whole. Runtime-model terrain is unsupported. Unsupported instance content rejects before publication. Region builds mask full-map leaks; disable the region for a full-map check. Unapplied drafts never affect builds."
        })
    }

    pub fn preview_compile_region(
        &mut self,
        actor: Actor,
        edit: Edit,
        snapshot: &str,
    ) -> Result<Value, String> {
        if self.closing {
            return Err("The editor is closing".into());
        }
        if snapshot != self.compile_region_stamp() {
            return Err("Map or compile-region draft changed; inspect the region again".into());
        }
        let (edit, display) = compile_region::validate_edit(self.document.vmf(), edit)
            .map_err(|error| error.to_string())?;
        self.compile_region.serial += 1;
        self.compile_region.draft = Some(Draft {
            token: self.compile_region.serial,
            generation: self.document_generation,
            revision: self.document.revision(),
            edit,
            display: display.map(Arc::new),
        });
        self.scene_serial += 1;
        self.view_serial += 1;
        self.log(actor, "Preview compile region");
        Ok(self.compile_region_state())
    }

    pub fn apply_compile_region(&mut self, actor: Actor, token: u64) -> Result<Value, String> {
        self.require_seen_draft(actor, "compile_region")?;
        let draft = self
            .compile_region
            .draft
            .as_ref()
            .filter(|draft| draft.token == token)
            .ok_or("Compile-region draft was closed or replaced")?;
        if !draft.valid(self) {
            return Err("Map changed; preview the compile region again".into());
        }
        let edit = draft.edit.clone();
        self.edit(actor, "Set compile region", |tx| {
            compile_region::apply(tx, &edit)
        })?;
        self.compile_region.draft = None;
        self.compile_region.serial += 1;
        self.scene_serial += 1;
        self.view_serial += 1;
        Ok(self.compile_region_state())
    }

    pub fn cancel_compile_region(&mut self, token: u64) -> Result<Value, String> {
        self.compile_region
            .draft
            .as_ref()
            .filter(|draft| draft.token == token)
            .ok_or("Compile-region draft was closed or replaced")?;
        self.compile_region.draft = None;
        self.compile_region.serial += 1;
        self.scene_serial += 1;
        self.view_serial += 1;
        Ok(self.compile_region_state())
    }

    fn displayed_compile_region(&self, include_disabled: bool) -> Resolved {
        if let Some(draft) = &self.compile_region.draft
            && draft.valid(self)
        {
            return Ok(draft.display.clone());
        }
        if include_disabled {
            self.committed_compile_region()
        } else {
            self.active_compile_region()
        }
    }

    pub fn frame_compile_region(&mut self, actor: Actor, aspect: f32) -> Result<(), String> {
        if !aspect.is_finite() || aspect <= 0.0 {
            return Err("Viewport aspect must be finite and positive".into());
        }
        let bounds = self
            .displayed_compile_region(true)?
            .and_then(|region| region.envelope())
            .ok_or("No compile-region bounds to frame")?;
        self.try_set_camera(self.camera.frame_bounds(
            bounds.mins.as_vec3(),
            bounds.maxs.as_vec3(),
            aspect,
        ))?;
        self.log(actor, "Frame compile region");
        Ok(())
    }

    pub(super) fn append_compile_region_guide(&self, mesh: &mut render::SceneMesh) {
        let Ok(Some(region)) = self.displayed_compile_region(false) else {
            return;
        };
        for bounds in &region.boxes {
            mesh.add_bounds_lines(bounds.mins, bounds.maxs, [255, 170, 70, 255]);
        }
    }
}

impl State {
    pub(super) fn clear_document_draft(&mut self) {
        self.draft = None;
        self.cache.get_mut().take();
    }

    pub(super) fn close_draft(&self) -> Option<serde_json::Value> {
        self.draft
            .as_ref()
            .map(|draft| serde_json::json!([self.serial, draft.token]))
    }
}
