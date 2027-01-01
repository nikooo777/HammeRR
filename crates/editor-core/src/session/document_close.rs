use super::arrangement::ARRANGEMENT;
use super::*;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

pub(super) const TYPED_VALUE: &str = "typed_value";
pub const REPEAT: &str = "repeat";
pub const SCATTER: &str = "scatter";
pub const PRIMITIVE: &str = "primitive";
pub const POLYGON: &str = "polygon";
pub const TERRAIN_HANDLES: &str = "terrain_handles";
pub const COMPONENT_PICKING: &str = "component_picking";
pub const COMPONENT_DRAG: &str = "component_drag";
pub const SURFACE_PLACEMENT: &str = "surface_placement";
pub const LINKED_PATH: &str = "linked_path";
pub const PASTE: &str = "paste";

pub(super) type Drafts = BTreeMap<&'static str, Value>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DocumentCloseReview {
    scope: String,
    generation: u64,
    revision: u64,
    saved: u64,
    path: Option<PathBuf>,
    dirty: bool,
    scene: u64,
    view: u64,
    interaction: u64,
    definitions: u64,
    closing: bool,
    drafts: Drafts,
    work: Value,
}

impl DocumentCloseReview {
    pub(super) fn into_replacement_drafts(self) -> Drafts {
        self.drafts
    }

    pub(super) fn first_draft_except(&self, kind: &str) -> Option<&'static str> {
        self.first_draft_outside(&[kind])
    }

    pub(super) fn first_draft_outside(&self, allowed: &[&str]) -> Option<&'static str> {
        self.drafts
            .keys()
            .copied()
            .find(|draft| *draft != TYPED_VALUE && !allowed.contains(draft))
    }

    pub fn requires_discard(&self) -> bool {
        self.dirty || !self.drafts.is_empty()
    }

    pub fn token(&self) -> String {
        let mut digest = Sha256::new();
        digest.update(b"document-close-v1");
        digest.update(self.scope.as_bytes());
        if let Some(path) = &self.path {
            let bytes = path.as_os_str().as_encoded_bytes();
            digest.update((bytes.len() as u64).to_le_bytes());
            digest.update(bytes);
        }
        let identity = json!([
            self.generation,
            self.revision,
            self.saved,
            self.path.is_some(),
            self.dirty,
            self.scene,
            self.view,
            self.interaction,
            self.definitions,
            self.closing,
            self.drafts,
            self.work,
        ]);
        digest.update(identity.to_string().as_bytes());
        format!("close-v1:{:x}", digest.finalize())
    }

    pub fn inspection(&self) -> Value {
        json!({
            "review_token": self.token(),
            "unsaved_changes": self.dirty,
            "drafts": self.drafts.keys().collect::<Vec<_>>(),
            "discard_required": self.requires_discard(),
            "work": self.work,
            "closing": self.closing,
            "policy": "Terminal Close discards only reviewed unsaved changes and drafts with consent, then stops owned game/audio and cancels/drains owned work. In-flight admitted requests can require waiting or cancellation and a fresh review. This inspection does not close the document.",
        })
    }
}

impl Session {
    /// The Inspector keeps what the user types until the field is left. The same
    /// text in another field is another draft.
    pub fn set_typed_value(&mut self, typed: Option<String>) {
        self.typed_value_serial += u64::from(typed.is_some());
        self.typed_value = typed;
    }

    pub(super) fn drafts(&self) -> Drafts {
        let mut drafts = BTreeMap::new();
        for (kind, state) in [
            #[cfg(feature = "mcp")]
            (super::assistant::DRAFT, self.assistant.close_draft()),
            (
                TYPED_VALUE,
                self.typed_value
                    .as_ref()
                    .map(|typed| json!([self.typed_value_serial, typed])),
            ),
            ("bulk_entities", self.bulk_entities.close_draft()),
            ("entity_gallery", self.geometry.entity_gallery.close_draft()),
            (
                "entity_placement",
                self.geometry.entity_placement.close_draft(),
            ),
            (ARRANGEMENT, self.geometry.arrangement.close_draft()),
            ("model_animation", self.model_animation.close_draft()),
            ("rope_placement", self.geometry.rope_placement.close_draft()),
            (
                self.geometry.primitives.draft_kind(),
                self.geometry.primitives.close_draft(),
            ),
            (
                self.geometry.repeat.draft_kind(),
                self.geometry.repeat.close_draft(),
            ),
            (LINKED_PATH, self.geometry.linked_path.close_draft()),
            (PASTE, self.geometry.clipboard.close_draft()),
            ("components", self.geometry.components.close_draft()),
            (COMPONENT_PICKING, self.geometry.components.close_picking()),
            (COMPONENT_DRAG, self.geometry.components.close_drag()),
            ("merge", self.geometry.merging.close_draft()),
            ("carve", self.geometry.carving.close_draft()),
            (
                "terrain_triangle_removal",
                self.geometry.terrain_removal.close_draft(),
            ),
            ("hollow", self.geometry.hollowing.close_draft()),
            ("paint", self.geometry.paint.close_draft()),
            ("groups", self.groups.close_draft()),
            ("layers", self.layers.close_draft()),
            ("compile_region", self.compile_region.close_draft()),
            ("overlay", self.overlay.close_draft()),
            ("cubemap_bindings", self.cubemap_bindings.close_draft()),
            ("model_choice", self.model_browser.close_draft()),
            ("instance_reference", self.instance_reference.close_draft()),
            ("instance_source", self.instance_contents.close_draft()),
            (
                "instance_collapse",
                self.geometry.instance_collapse.close_draft(),
            ),
            (
                "instance_extraction",
                self.instance_extraction.close_draft(),
            ),
            ("sound_choice", self.sounds.close_draft()),
            ("particle_choice", self.particles.close_draft()),
            (SURFACE_PLACEMENT, self.placement.close_draft()),
            ("measurement", self.measurements.close_draft()),
            ("map_fix", self.checks.close_draft()),
            ("context", self.context.close_draft()),
            ("detail_dictionary", self.detail_dictionary.close_draft()),
            ("volume", self.volume.close_draft()),
            ("model_attachment", self.model_attachments.close_draft()),
            ("terrain_stroke", self.terrain_strokes.close_draft()),
            (TERRAIN_HANDLES, self.terrain_handles.close_draft()),
            ("terrain_drag", self.terrain_handles.close_drag()),
            ("transform_pivot_pick", self.transform_pivot.close_draft()),
            ("clip_points", self.clip_points_report()),
            (
                "properties",
                self.property_draft
                    .as_ref()
                    .map(|draft| json!([self.management_serial, draft.token])),
            ),
            (
                "connections",
                self.connection_draft
                    .as_ref()
                    .map(|draft| json!([self.connection_serial, draft.token])),
            ),
            (
                "rename",
                self.rename_draft
                    .as_ref()
                    .map(|draft| json!([self.rename_serial, draft.begun])),
            ),
            (
                "transform",
                self.geometry
                    .transform_preview
                    .as_ref()
                    .map(|preview| json!(preview.review_serial)),
            ),
            (
                "clip",
                self.geometry
                    .clip_preview
                    .as_ref()
                    .map(|preview| json!(preview.review_serial)),
            ),
            (
                "faces",
                self.geometry
                    .face_preview
                    .as_ref()
                    .map(|preview| json!(preview.token)),
            ),
            (
                "transform_drag",
                self.transform_drag.as_ref().map(|drag| drag.close_draft()),
            ),
            (
                "clip_drag",
                self.clip_drag.as_ref().map(|drag| json!(drag.token)),
            ),
            (
                "area_selection",
                self.area_preview
                    .as_ref()
                    .map(manipulation::AreaPreview::close_draft),
            ),
            (
                "block",
                self.block_preview
                    .map(|(mins, maxs)| json!([mins.to_array(), maxs.to_array()])),
            ),
        ] {
            if let Some(state) = state {
                drafts.insert(kind, state);
            }
        }
        drafts
    }

    pub(super) fn retire_document_drafts(&mut self) {
        self.set_marked_points(Vec::new());
        self.typed_value = None;
        self.retire_terrain_stroke();
        self.retire_terrain_move_handles();
        self.reset_document_transform_pivot();
        self.retire_placement();
        self.overlay.clear_document_draft();
        self.cubemap_bindings.reset_document();
        self.checks.reset_document();
        self.model_attachments.clear_document_draft();
        self.instance_reference.clear_document_draft();
        self.shutdown_instance_extraction();
        self.reset_instance_contents();
        self.groups.draft = None;
        self.layers.clear_document_draft();
        self.compile_region.clear_document_draft();
        self.context.draft = None;
        self.context.focused = None;
        self.context.serial += 1;
        self.measurements.reset_document();
        self.property_draft = None;
        self.bulk_entities.clear();
        self.model_browser.clear_document_draft();
        self.particles.clear_document_draft();
        self.sounds.clear_document_draft();
        self.management_serial += 1;
        self.cancel_connection_edit();
        self.cancel_entity_rename();
        self.detail_dictionary.clear();
    }

    pub fn document_close_review(&self) -> DocumentCloseReview {
        DocumentCloseReview {
            scope: self.buffer_review_scope.clone(),
            generation: self.document_generation,
            revision: self.document.revision(),
            saved: self.history_save_serial,
            path: self.path.clone(),
            dirty: self.document.is_dirty(),
            scene: self.scene_serial,
            view: self.view_serial,
            interaction: self.interaction_epoch,
            definitions: self.definitions_serial,
            closing: self.closing,
            drafts: self.drafts(),
            work: json!({
                "compile": self.compilation.close_work(),
                "launch": {"sequence": self.launch_serial, "pending": self.pending_launch.as_ref().map(|origin| json!({"active": origin.active(), "cancelled": origin.cancelled()}))},
                "game": self.game_run.as_ref().map(game::Run::close_identity),
                "audio": self.sounds.close_playback(),
                "contents": self.instance_contents.close_work(),
                "sky3d": self.sky3d_preview.close_work(),
                "extraction": self.instance_extraction.close_work(),
                "arrangement": self.geometry.arrangement.close_work(),
                "collapse": self.geometry.instance_collapse.close_work(),
                "definitions": self.definitions_load.close_work(),
                "content_profiles": self.content_profile_close_work(),
                "content_refresh": self.content_refresh_close_work(),
                "recent_maps": self.recent_map_close_work(),
                "recovery": self.recovery.close_work(),
                "native_cleanup_error": self.native_cleanup_error,
                "native": self.native_activity.as_ref().map(|client| client.close_work()),
            }),
        }
    }

    pub(crate) fn ensure_document_close_review(
        &self,
        review: &DocumentCloseReview,
        discard_changes: bool,
    ) -> Result<(), String> {
        if review != &self.document_close_review() {
            return Err("Map, draft or activity changed since Close was reviewed; review the current document and try again".into());
        }
        if review.requires_discard() && !discard_changes {
            return Err("The document has unsaved changes or pending drafts; save/apply/cancel them, or explicitly discard the reviewed changes".into());
        }
        Ok(())
    }

    pub(crate) fn commit_terminal_closing(&mut self) {
        self.closing = true;
        #[cfg(feature = "mcp")]
        {
            self.assistant = assistant::State::default();
        }
    }
}
