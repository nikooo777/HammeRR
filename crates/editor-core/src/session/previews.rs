use super::document_close::{Drafts, SURFACE_PLACEMENT, TERRAIN_HANDLES, TYPED_VALUE};
use super::*;

/// What is being written while one of these is open stays usable beside any preview.
const FORMS: [&str; 9] = [
    TYPED_VALUE,
    "compile_region",
    "connections",
    "context",
    "detail_dictionary",
    "groups",
    "layers",
    "properties",
    "rename",
];

pub(super) fn is_form(kind: &str) -> bool {
    FORMS.contains(&kind)
}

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
    /// A save counts the version of the map up without an edit.
    fn bump_map_version(&mut self) {
        let repeat = self.repeat.preview.as_mut().map(|it| &mut it.document);
        let paste = self.clipboard.preview.as_mut().map(|it| &mut it.document);
        let path = self.linked_path.preview.as_mut();
        let paths = path.into_iter().flat_map(|it| it.documents());
        repeat
            .into_iter()
            .chain(paste)
            .chain(paths)
            .for_each(Document::bump_map_version);
    }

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
    Block,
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

/// Previews stay when a save leaves this as it is.
#[derive(PartialEq)]
pub(super) struct PreviewSource {
    path: Option<PathBuf>,
    revision: u64,
    content: u64,
    has_version: bool,
}

impl Session {
    /// What tells a draft of this `kind` from the ones before and after it.
    pub fn draft_of(&self, kind: &str) -> Option<serde_json::Value> {
        let drafts = self.visible_drafts();
        drafts
            .get(kind)
            .map(|state| outside_changes::draft_identity(state).clone())
    }

    pub fn is_draft_of_agent(&self, kind: &str) -> bool {
        let state = self.draft_of(kind);
        state.is_some_and(|state| self.is_by_agent(kind, &state))
    }

    /// What is on that a new preview turns off, and how it is set.
    pub(super) fn modes(&self) -> BTreeMap<&'static str, String> {
        let paint = &self.geometry.paint;
        let clip = (
            self.clip_handles,
            self.clip_terrain_mode(),
            self.clip_blend_mode(),
            self.clip_partition_neighbors(),
        );
        let components = &self.geometry.components.selection;
        [
            (
                "components",
                !components.is_empty(),
                format!("{components:?}"),
            ),
            ("clip", self.clip_tool, format!("{clip:?}")),
            (
                "paint",
                paint.enabled,
                format!("{:?}", (paint.radius, paint.operation)),
            ),
            (
                "block",
                self.spatial.draw_block,
                format!("{:?}", self.spatial),
            ),
        ]
        .into_iter()
        .filter_map(|(mode, is_on, settings)| is_on.then_some((mode, settings)))
        .collect()
    }

    /// The other drafts that a new preview ends or makes unusable.
    fn drafts_at_risk(&self, own: &[&str]) -> Drafts {
        let mut drafts = self.visible_drafts();
        drafts.retain(|kind, _| !is_form(kind) && !own.contains(kind));
        if own.contains(&SURFACE_PLACEMENT) && self.is_transform_of_placement() {
            drafts.remove("transform");
        }
        for kind in self.unusable_drafts() {
            drafts.remove(kind);
        }
        drafts
    }

    /// Nobody can go on with these, because what they belong to is gone.
    fn unusable_drafts(&self) -> Vec<&'static str> {
        [
            (SURFACE_PLACEMENT, self.is_placement_unusable()),
            ("overlay", self.is_overlay_unusable()),
            ("rope_placement", self.is_rope_placement_unusable()),
            ("terrain_stroke", self.is_terrain_stroke_unusable()),
            (TERRAIN_HANDLES, self.are_terrain_handles_unusable()),
            ("terrain_drag", self.are_terrain_handles_unusable()),
            (COMPONENT_DRAG, self.is_component_drag_unusable()),
            ("clip_drag", self.is_clip_drag_unusable()),
            ("paint", self.is_paint_stroke_unusable()),
        ]
        .into_iter()
        .filter_map(|(kind, is_unusable)| is_unusable.then_some(kind))
        .collect()
    }

    /// Whether a preview may appear that nobody asked for at this moment. It
    /// also ends all modes.
    pub fn may_renew(&self, own: &[&str]) -> bool {
        self.modes().keys().all(|mode| own.contains(mode)) && self.drafts_at_risk(own).is_empty()
    }

    /// Whether a new preview would end something that an agent began.
    pub fn is_agent_at_risk(&self, own: &[&str]) -> bool {
        let is_mode_of_agent = |(mode, settings): (&&'static str, &String)| {
            !own.contains(mode) && self.outside_modes.get(mode) == Some(settings)
        };
        self.modes().iter().any(is_mode_of_agent) || self.has_agent_work_at_risk(own)
    }

    /// A mode in which nothing was begun does not hold back what the user chooses.
    pub fn has_agent_work_at_risk(&self, own: &[&str]) -> bool {
        self.drafts_at_risk(own)
            .iter()
            .any(|(kind, state)| self.is_by_agent(kind, state))
    }

    /// The tools of the panels end the cut and the new brush in the views.
    pub fn is_agent_shaping(&self) -> bool {
        ["clip", "clip_points", "clip_drag", "block"]
            .into_iter()
            .any(|kind| self.is_draft_of_agent(kind))
    }

    /// Whether an instance changed since a preview was refused. An older one may
    /// still be shown.
    pub(super) fn can_try_again(&self, own: &[&str], instances: Option<u64>) -> bool {
        instances.is_some_and(|instances| {
            self.look_at_instances();
            self.outside_changes().instances != instances && self.may_renew(own)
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

    pub(super) fn preview_source(&self) -> PreviewSource {
        let world = &self.document.vmf().world;
        PreviewSource {
            path: self.path.clone(),
            revision: self.document.revision(),
            content: self.content_epoch,
            has_version: world.properties.get("mapversion").is_some(),
        }
    }

    /// Only the previews that depend on the saved file end.
    pub(super) fn follow_save(&mut self) {
        self.preflight_sky3d_preview();
        self.geometry.bump_map_version();
        let scene = self.scene_serial;
        self.clear_instance_collapse();
        let geometry = &self.geometry;
        let clip = geometry.clip_preview.as_ref();
        let carve = geometry.carving.preview.as_ref();
        let removal = geometry.terrain_removal.preview.as_ref();
        let faces = geometry.face_preview.as_ref();
        let [clip, carve, removal, faces] = [
            clip.map(|it| &it.terrain_context),
            carve.map(|it| &it.terrain_context),
            removal.map(|it| &it.terrain_context),
            faces.map(|it| &it.terrain_context),
        ]
        .map(|context| context.is_some_and(Option::is_some));
        let clip_before = self.clip_drag.as_ref().map(|drag| &drag.before);
        if clip || clip_before.is_some_and(|before| before.terrain_context.is_some()) {
            self.cancel_clip_preview();
        }
        if carve {
            self.clear_carve_preview();
        }
        if removal {
            self.clear_terrain_removal_preview();
        }
        if faces {
            self.clear_face_preview();
        }
        self.scene_refreshes += u64::from(self.scene_serial != scene);
    }

    pub(super) fn clear_geometry_previews_except(&mut self, retained: &[Kind]) {
        if !retained.contains(&Kind::Block) {
            self.cancel_block_preview();
        }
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
