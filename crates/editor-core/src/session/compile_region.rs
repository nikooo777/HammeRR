use super::{Actor, Session};
use map_core::compile_region::{self, Definition, Edit};
use serde_json::{Value, json};

#[derive(Default)]
pub(super) struct State {
    serial: u64,
    draft: Option<Draft>,
}

struct Draft {
    token: u64,
    generation: u64,
    revision: u64,
    edit: Edit,
    display: Option<Definition>,
}

pub(super) fn configuration(vmf: &source_formats::vmf::Vmf) -> Value {
    match compile_region::inspect(vmf) {
        Ok(value) => definition_json(value),
        Err(error) => json!({"error":error.to_string()}),
    }
}

pub(super) fn build_configuration(vmf: &source_formats::vmf::Vmf) -> Value {
    match compile_region::active(vmf) {
        Ok(Some(bounds)) => definition_json(Some(Definition {
            enabled: true,
            bounds,
        })),
        Ok(None) => json!({"enabled":false}),
        Err(error) => json!({"error":error.to_string()}),
    }
}

fn definition_json(value: Option<Definition>) -> Value {
    value.map_or(Value::Null, |value| json!({"enabled":value.enabled,"mins":value.bounds.mins.to_array(),"maxs":value.bounds.maxs.to_array()}))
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
        Ok([mins, maxs])
    }

    pub fn compile_region_build_scope(&self) -> Value {
        build_configuration(self.document.vmf())
    }

    pub fn compile_region_label(&self) -> &'static str {
        match compile_region::active(self.document.vmf()) {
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
                        let mut row = definition_json(Some(entry.region));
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
        json!({
            "build_scope_label":self.compile_region_label(),"build_scope":self.compile_region_build_scope(),"snapshot":self.compile_region_stamp(), "committed":configuration(self.document.vmf()),
            "draft":self.compile_region.draft.as_ref().map(|draft| json!({
                "token":draft.token,
                "clear":draft.edit.definition.is_none(),
                "slot":draft.edit.slot,
                "new_name":draft.edit.new_name,
                "region":definition_json(draft.edit.definition),
                "enabled_after_apply":draft.display.is_some_and(|region| region.enabled),
                "valid":draft.generation==self.document_generation && draft.revision==self.document.revision()
            })),
            "suggested_bounds":suggested,
            "saved":saved, "saved_error":saved_error, "repair_legacy":repair_legacy,
            "limits":{"saved_regions":compile_region::MAX_SAVED,"new_name_bytes":compile_region::MAX_NAME_BYTES,"minimum_extent":compile_region::MIN_EXTENT,"coordinate":compile_region::MAX_COORDINATE,"shell_thickness":compile_region::SHELL_THICKNESS},
            "help":"A black boundary seals the region and can hide leaks. Cut terrain on grid lines or use a flat surface. Keep liquid tops above the floor and below the ceiling. Include complete overlay projections, portals and occluders. Keep stationary water volumes clear of the boundary.",
            "policy":"Apply selects one saved box. Disable it to build the full map. Clear with a slot removes just that box. Clear without a slot removes all region metadata. Intersecting ordinary world/detail brushes and included brush models stay whole. Point entities use origins and brush entities use resolved pivots. Originless globals, sun and water LOD controls remain. Nonspatial sun/water controls preserve origins without seeding exterior region leaks. Contained terrain stays whole. Up to four world or func_detail displacements can cross the sides. Use rectangular XY bases, vertical offsets and native-exact coordinates. Grid preserves power-3 midpoint and power-4 midpoint/quarter samples. Other grid lines use Cells. Multiple grid cuts can keep a band or rectangle. Grid keeps aligned 4×4 or 8×8 tiles. Cells divides smaller tiles into power-2 patches. Each operation permits up to 128 patches. Isolated planar windows and off-grid cuts need exact Flat fields. Connected bases must meet along full edges or at corners at the same height. Use one shared cut plane or exact grid lines on each base. If one grid window needs Cells, the set uses Cells and requires equal powers. One whole neighbor can share the complete retained far edge with a single cut. Grid needs power 3 or 4, with a flat power 4 beside a short quarter. Cells retiles a matching power 2 or 3 neighbor. Connected bases need horizontal integer corners. A cut may discard a complete seam if the final native pieces clear every omitted base. Isolated bases may slope along the boundary. Cuts preserve the VMF and scatter by retained area per source side. Cuts use assembled coordinates and retain the original root or instance face. Bound terrain sides cannot be cut. The region can trim the sides and bottom of structural world water and opaque slime. Keep the horizontal top strictly between the floor and ceiling. Use exact cut coordinates and retain complete overlay projections and bound sides. Areaportals, windows, occluders and visclusters use complete visible world-space geometry; contained helpers remain, disjoint helpers are omitted and crossing bounds reject. Imported overlays retain their full definitions regardless of marker origin and require every target to emit a surface. Retained visclusters use shared certified membership and ambiguity checks against the sealed regional tree, preserving per-leaf area and water metadata. Keep stationary func_water_analog cuboids clear of the boundary. Detail/model liquid materials and runtime-model terrain are unsupported. Unsupported instance content rejects before publication. Region builds mask full-map leaks; disable the region for a full-map check. Unapplied drafts never affect builds."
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
            display,
        });
        self.scene_serial += 1;
        self.view_serial += 1;
        self.log(actor, "Preview compile region");
        Ok(self.compile_region_state())
    }

    pub fn apply_compile_region(&mut self, actor: Actor, token: u64) -> Result<Value, String> {
        let draft = self
            .compile_region
            .draft
            .as_ref()
            .filter(|draft| draft.token == token)
            .ok_or("Compile-region draft was closed or replaced")?;
        if draft.generation != self.document_generation
            || draft.revision != self.document.revision()
        {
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

    fn displayed_compile_region(&self) -> Option<Definition> {
        if let Some(draft) = &self.compile_region.draft
            && draft.generation == self.document_generation
            && draft.revision == self.document.revision()
        {
            return draft.display;
        }
        compile_region::inspect(self.document.vmf()).ok().flatten()
    }

    pub fn frame_compile_region(&mut self, actor: Actor, aspect: f32) -> Result<(), String> {
        if !aspect.is_finite() || aspect <= 0.0 {
            return Err("Viewport aspect must be finite and positive".into());
        }
        let bounds = self
            .displayed_compile_region()
            .ok_or("No compile-region bounds to frame")?
            .bounds;
        self.try_set_camera(self.camera.frame_bounds(
            bounds.mins.as_vec3(),
            bounds.maxs.as_vec3(),
            aspect,
        ))?;
        self.log(actor, "Frame compile region");
        Ok(())
    }

    pub(super) fn append_compile_region_guide(&self, mesh: &mut render::SceneMesh) {
        let Some(region) = self.displayed_compile_region() else {
            return;
        };
        if region.enabled
            || self.compile_region.draft.as_ref().is_some_and(|draft| {
                draft.generation == self.document_generation
                    && draft.revision == self.document.revision()
            })
        {
            mesh.add_bounds_lines(region.bounds.mins, region.bounds.maxs, [255, 170, 70, 255]);
        }
    }
}

impl State {
    pub(super) fn close_draft(&self) -> Option<serde_json::Value> {
        self.draft
            .as_ref()
            .map(|draft| serde_json::json!([self.serial, draft.token]))
    }
}
