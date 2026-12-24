use super::*;

#[derive(Default)]
pub(super) struct State {
    pub(super) arrangement: arrangement::State,
    pub(super) instance_collapse: instance_collapse::State,
    pub(super) entity_gallery: entity_gallery::State,
    pub(super) entity_placement: entity_placement::State,
    pub(super) rope_placement: rope_placement::State,
    pub(super) primitives: primitives::State,
    pub(super) repeat: repeat::State,
    pub(super) linked_path: linked_path::State,
    pub(super) clipboard: clipboard::State,
    pub(super) components: components::State,
    pub(super) merging: merging::State,
    pub(super) carving: carving::State,
    pub(super) terrain_removal: terrain_removal::State,
    pub(super) hollowing: hollowing::State,
    pub(super) paint: paint::State,
    pub(super) transform_preview: Option<TransformPreview>,
    pub(super) clip_preview: Option<ClipPreview>,
    pub(super) face_preview: Option<FacePreview>,
}

impl State {
    pub(super) fn document<'a>(&'a self, committed: &'a Document) -> &'a Document {
        self.arrangement
            .document()
            .or_else(|| self.instance_collapse.document())
            .or_else(|| self.rope_placement.document())
            .or_else(|| self.entity_placement.document())
            .or_else(|| self.entity_gallery.document())
            .or_else(|| {
                self.primitives
                    .preview
                    .as_ref()
                    .map(|preview| &preview.document)
            })
            .or_else(|| {
                self.repeat
                    .preview
                    .as_ref()
                    .map(|preview| &preview.document)
            })
            .or_else(|| {
                self.linked_path
                    .preview
                    .as_ref()
                    .map(|preview| &preview.document)
            })
            .or_else(|| {
                self.clipboard
                    .preview
                    .as_ref()
                    .map(|preview| &preview.document)
            })
            .or_else(|| {
                self.transform_preview
                    .as_ref()
                    .map(|preview| &preview.document)
            })
            .or_else(|| {
                self.components
                    .preview
                    .as_ref()
                    .map(|preview| &preview.document)
            })
            .or_else(|| {
                self.merging
                    .preview
                    .as_ref()
                    .map(|preview| &preview.document)
            })
            .or_else(|| {
                self.carving
                    .preview
                    .as_ref()
                    .filter(|preview| preview.render_error.is_none())
                    .map(|preview| &preview.document)
            })
            .or_else(|| {
                self.terrain_removal
                    .preview
                    .as_ref()
                    .filter(|preview| preview.render_error.is_none())
                    .map(|preview| &preview.document)
            })
            .or_else(|| {
                self.hollowing
                    .preview
                    .as_ref()
                    .map(|preview| &preview.document)
            })
            .or_else(|| self.clip_preview.as_ref().map(|preview| &preview.document))
            .or_else(|| {
                self.face_preview
                    .as_ref()
                    .filter(|preview| preview.render_error.is_none())
                    .map(|preview| &preview.document)
            })
            .or_else(|| {
                self.paint
                    .stroke
                    .as_ref()
                    .and_then(|stroke| stroke.texture.as_ref())
                    .map(|texture| &texture.document)
            })
            .unwrap_or(committed)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    InstanceCollapse,
    EntityPlacement,
    RopePlacement,
    EntityGallery,
    Paste,
    Repeat,
    LinkedPath,
    Clip,
    Hollow,
    Carve,
    TerrainRemoval,
    Merge,
    Components,
    Primitive,
    Transform,
    Face,
    Paint,
}

/// The moment when a preview was refused that the user still wants.
#[derive(Clone, Copy)]
pub(super) struct Refusal {
    instances: u64,
    modes: [bool; 4],
}

impl Session {
    pub fn draft_of(&self, kind: &str) -> Option<serde_json::Value> {
        self.visible_drafts().remove(kind)
    }

    /// A new preview ends some drafts and makes others unusable.
    fn has_other_draft(&self, kind: &str) -> bool {
        self.visible_drafts().keys().any(|other| *other != kind)
    }

    /// What a new preview turns off.
    pub(super) fn modes(&self) -> [bool; 4] {
        [
            !self.geometry.components.selection.is_empty(),
            self.clip_tool,
            self.geometry.paint.enabled,
            self.spatial.draw_block,
        ]
    }

    /// Whether nothing began since the preview of this `kind` that a new one
    /// would take away.
    pub fn may_renew(&self, kind: &str) -> bool {
        !self.modes().contains(&true) && !self.has_other_draft(kind)
    }

    pub(super) fn refusal(&self) -> Refusal {
        Refusal {
            instances: self.outside_changes().instances,
            modes: self.modes(),
        }
    }

    /// Whether an instance changed since then, and another preview of this
    /// `kind` would take nothing else away.
    pub(super) fn can_try_again(&self, kind: &str, refusal: Option<&Refusal>) -> bool {
        refusal.is_some_and(|refusal| {
            self.look_at_instances();
            let began_mode = self
                .modes()
                .iter()
                .zip(refusal.modes)
                .any(|(now, before)| *now && !before);
            self.outside_changes().instances != refusal.instances
                && !began_mode
                && !self.has_other_draft(kind)
        })
    }

    pub(crate) fn edit_handle(kind: &str, token: Option<u64>) -> serde_json::Value {
        token.map_or(
            serde_json::Value::Null,
            |token| serde_json::json!({"kind": kind, "token": token.to_string()}),
        )
    }

    pub fn face_preview_handle(&self) -> serde_json::Value {
        Self::edit_handle(
            "face_preview",
            self.face_preview_token()
                .filter(|_| self.face_terrain_context_error().is_none()),
        )
    }

    pub(super) fn feedback_handles(&self) -> Vec<serde_json::Value> {
        [
            self.hollow_handle(),
            self.carve_handle(),
            self.terrain_removal_handle(),
            self.repeat_array_handle(),
            self.face_preview_handle(),
            self.terrain_stroke_handle(),
            self.bulk_entities_handle(),
        ]
        .into_iter()
        .filter(|handle| !handle.is_null())
        .collect()
    }

    pub fn select_grouped_report(
        &mut self,
        ids: &[ObjectId],
        mode: SelectMode,
    ) -> Result<serde_json::Value, String> {
        self.require_root_objects(ids)?;
        let before = self.feedback_handles();
        self.select_grouped(ids, mode)?;
        let after = self.feedback_handles();
        let cleared = before
            .iter()
            .filter(|handle| !after.contains(handle))
            .map(|handle| handle["kind"].clone())
            .collect::<Vec<_>>();
        Ok(serde_json::json!({
            "selection": self.selection.iter().copied().map(crate::identity::id_string).collect::<Vec<_>>(),
            "cleared_preview_kinds": cleared,
        }))
    }

    pub(super) fn clear_geometry_previews_except(&mut self, retained: &[Kind]) {
        self.clear_model_animation();
        self.clear_arrangement();
        if !retained.contains(&Kind::InstanceCollapse) {
            self.clear_instance_collapse();
        }
        if !retained.contains(&Kind::EntityGallery) {
            self.clear_entity_gallery();
        }
        if !retained.contains(&Kind::EntityPlacement) {
            self.clear_entity_placement();
        }
        if !retained.contains(&Kind::RopePlacement) {
            self.clear_rope_placement();
        }
        if !retained.contains(&Kind::Paste) {
            self.clear_paste_preview();
        }
        if !retained.contains(&Kind::Repeat) {
            self.clear_repeat_preview();
        }
        if !retained.contains(&Kind::LinkedPath) {
            self.clear_linked_path_preview();
        }
        if !retained.contains(&Kind::Clip) {
            self.cancel_clip_preview();
        }
        if !retained.contains(&Kind::Hollow) {
            self.clear_hollow_preview();
        }
        if !retained.contains(&Kind::Carve) {
            self.clear_carve_preview();
        }
        if !retained.contains(&Kind::TerrainRemoval) {
            self.clear_terrain_removal_preview();
        }
        if !retained.contains(&Kind::Merge) {
            self.clear_merge_preview();
        }
        if !retained.contains(&Kind::Components) {
            self.clear_component_edit();
        }
        if !retained.contains(&Kind::Primitive) {
            self.clear_primitive_preview();
        }
        if !retained.contains(&Kind::Transform) {
            self.cancel_transform_preview();
        }
        if !retained.contains(&Kind::Face) {
            self.clear_face_preview();
        }
        if !retained.contains(&Kind::Paint) {
            self.clear_paint_stroke();
        }
    }
}
