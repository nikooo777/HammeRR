use std::collections::BTreeSet;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use map_core::ObjectId;
use map_core::subobject::Component;
use map_core::surface::FaceId;

use serde_json::Value;

use super::arrangement::ARRANGEMENT;
use super::document_close::Drafts;
use super::{Actor, Session};

/// Every open map can paste from the system clipboard.
static SYSTEM_CLIPBOARD_CHANGES: AtomicU64 = AtomicU64::new(0);
static SYSTEM_CLIPBOARD_WRITERS: AtomicUsize = AtomicUsize::new(0);

/// What agents do to the lists that every open map shows, such as build recipes.
static SHARED_LISTS: Mutex<SharedLists> = Mutex::new(SharedLists {
    changes: 0,
    began_with: Vec::new(),
});

struct SharedLists {
    changes: u64,
    /// The revision at the start of every call that has not finished.
    began_with: Vec<u64>,
}

fn shared_lists() -> MutexGuard<'static, SharedLists> {
    SHARED_LISTS.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(super) struct ClipboardWrite;

impl ClipboardWrite {
    fn begin() -> Self {
        SYSTEM_CLIPBOARD_WRITERS.fetch_add(1, Ordering::SeqCst);
        SYSTEM_CLIPBOARD_CHANGES.fetch_add(1, Ordering::SeqCst);
        Self
    }
}

impl Drop for ClipboardWrite {
    fn drop(&mut self) {
        SYSTEM_CLIPBOARD_CHANGES.fetch_add(1, Ordering::SeqCst);
        SYSTEM_CLIPBOARD_WRITERS.fetch_sub(1, Ordering::SeqCst);
    }
}

/// A draft as an agent left it, and since when the user can see it.
pub(super) struct OutsideDraft {
    state: Value,
    shown_since: Option<Instant>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditTarget {
    generation: u64,
    revision: u64,
    objects: BTreeSet<ObjectId>,
    faces: BTreeSet<FaceId>,
}

pub(crate) struct OutsideCall {
    target: EditTarget,
    components: BTreeSet<Component>,
    fields: Vec<String>,
    definitions: u64,
    shown: (u64, u64),
    settings: compiler::Options,
    saves: u64,
    clipboard: u64,
    camera: u64,
    unlogged: Unlogged,
    drafts: Drafts,
    shared_lists: u64,
}

/// Lists and windows whose changes the activity log does not mention.
#[derive(PartialEq, Eq)]
struct Unlogged {
    comparison: (u64, Option<&'static str>),
    entity_graph: u64,
    detail_dictionary: Option<u64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OutsideChanges {
    pub calls: u64,
    pub map: u64,
    pub selection: u64,
    pub clipboard: u64,
    /// Another map writes to the system clipboard at this moment.
    pub clipboard_is_written: bool,
    /// What a tool or window holds until it is applied, such as a new name.
    pub drafts: u64,
    /// Anything else that the views or panels show, such as a preview.
    pub shown: u64,
    /// A call that did not finish yet changed a list that all maps show.
    pub shared_list_is_new: bool,
    /// How the next build is made.
    pub settings: u64,
}

impl OutsideChanges {
    pub fn take_values_of(&mut self, other: Self) {
        self.shown = other.shown;
        self.settings = other.settings;
    }
}

pub const CHANGED_JUST_NOW: &str = "Something changed just now. Check it, then try again.";
pub const REACTION_TIME: Duration = Duration::from_millis(300);

pub fn changed_while_typing(setting: &str, stored: &str) -> String {
    format!("{setting} was changed to {stored} meanwhile. Apply again to use what you typed.")
}

const CLIPBOARD_CHANGED: &str = "The clipboard just changed. Check it, then try again.";

/// What a draft is about. Its values can change without a new one.
fn draft_identity(state: &Value) -> &Value {
    state.get("token").or_else(|| state.get(1)).unwrap_or(state)
}

impl Session {
    pub fn set_handling_input(&mut self, handling: bool) {
        self.clipboard_at_input = handling.then(|| self.outside_changes().clipboard);
    }

    pub(crate) fn handles_input(&self) -> bool {
        self.clipboard_at_input.is_some()
    }

    /// Agents also act outside of counted calls, for example when a job ends.
    pub(super) fn count_action(&mut self, actor: Actor) {
        if actor != Actor::Agent {
            return;
        }
        if self.in_outside_call {
            self.acted_in_call = true;
        } else {
            self.outside_changes.calls += 1;
            self.outside_changes.shown += 1;
        }
    }

    fn unlogged_states(&self) -> Unlogged {
        Unlogged {
            comparison: self.external_comparison.shown_state(),
            entity_graph: self.entity_graph.serial(),
            detail_dictionary: self.detail_dictionary.draft_token(),
        }
    }

    pub fn set_drafts_shown(&mut self) {
        for draft in self.outside_drafts.values_mut() {
            draft.shown_since.get_or_insert_with(Instant::now);
        }
    }

    /// Kinds of drafts that agents began since the last call, often in place of
    /// one for something else.
    pub fn take_replaced_drafts(&mut self) -> BTreeSet<&'static str> {
        std::mem::take(&mut self.replaced_drafts)
    }

    /// Assistive technology activates a button without a click or key that
    /// could be checked before.
    pub(super) fn require_seen_draft(
        &self,
        actor: Actor,
        kind: &'static str,
    ) -> Result<(), String> {
        let is_new = |draft: &&OutsideDraft| {
            draft
                .shown_since
                .is_none_or(|moment| moment.elapsed() < REACTION_TIME)
        };
        let Some(new) = self.outside_drafts.get(kind).filter(is_new) else {
            return Ok(());
        };
        if actor == Actor::User && self.visible_drafts().get(kind) == Some(&new.state) {
            return Err(CHANGED_JUST_NOW.into());
        }
        Ok(())
    }

    /// Windows also show an arrangement that is still being prepared.
    fn visible_drafts(&self) -> Drafts {
        let mut drafts = self.drafts();
        if let Some(state) = self.geometry.arrangement.prepared_or_pending() {
            drafts.insert(ARRANGEMENT, state);
        }
        drafts
    }

    pub fn edit_target(&self) -> EditTarget {
        EditTarget {
            generation: self.document_generation,
            revision: self.document.revision(),
            objects: self.selection.clone(),
            faces: self.face_selection.clone(),
        }
    }

    pub fn outside_changes(&self) -> OutsideChanges {
        let clipboard_is_written = SYSTEM_CLIPBOARD_WRITERS.load(Ordering::SeqCst) > 0;
        let revision = self.shared_lists_revision();
        let lists = shared_lists();
        OutsideChanges {
            clipboard: self.outside_changes.clipboard
                + SYSTEM_CLIPBOARD_CHANGES.load(Ordering::SeqCst),
            clipboard_is_written,
            shown: self.outside_changes.shown + lists.changes,
            shared_list_is_new: lists.began_with.iter().any(|began| *began != revision),
            ..self.outside_changes
        }
    }

    fn shared_lists_revision(&self) -> u64 {
        let revisions = [
            self.build_recipes_revision(),
            self.color_palette_revision(),
            self.content_profiles_revision(),
            self.recovery_settings_revision(),
            self.saved_defaults_revision(),
            self.keyboard_shortcuts_serial(),
            self.material_favorites_serial(),
            self.prefab_registry_serial(),
            self.recent_maps_serial(),
        ];
        revisions.into_iter().fold(0, u64::wrapping_add)
    }

    pub(super) fn begin_clipboard_write(&self) -> Option<ClipboardWrite> {
        self.in_outside_call.then(ClipboardWrite::begin)
    }

    pub(super) fn read_steady_clipboard(
        &mut self,
        read: impl FnOnce(&mut Self) -> Result<String, String>,
    ) -> Result<String, String> {
        let before = self.outside_changes();
        let expected = self.clipboard_at_input.unwrap_or(before.clipboard);
        let text = read(self);
        let after = self.outside_changes();
        if before.clipboard_is_written || after.clipboard_is_written || expected != after.clipboard
        {
            return Err(CLIPBOARD_CHANGED.into());
        }
        text
    }

    pub(crate) fn begin_outside_call(&mut self) -> OutsideCall {
        self.in_outside_call = true;
        self.acted_in_call = false;
        let shared_lists_revision = self.shared_lists_revision();
        shared_lists().began_with.push(shared_lists_revision);
        OutsideCall {
            shared_lists: shared_lists_revision,
            target: self.edit_target(),
            components: self.geometry.components.selection.clone(),
            fields: self.selected_entity_fields(),
            definitions: self.definitions_serial,
            shown: (self.scene_serial, self.view_serial),
            settings: self.build_options(),
            saves: self.history_save_serial,
            clipboard: self.geometry.clipboard.content,
            camera: self.camera_serial,
            unlogged: self.unlogged_states(),
            drafts: self.visible_drafts(),
        }
    }

    fn selected_entity_fields(&self) -> Vec<String> {
        let selected = self.selection.iter().next();
        let (Some(ObjectId::Entity(id)), 1) = (selected, self.selection.len()) else {
            return Vec::new();
        };
        self.document.entity(*id).map_or_else(Vec::new, |entity| {
            entity
                .classname()
                .into_iter()
                .chain(
                    entity
                        .properties
                        .iter()
                        .flat_map(|(key, value)| [key, value]),
                )
                .chain(
                    entity
                        .connections
                        .iter()
                        .flatten()
                        .flat_map(|connection| [&*connection.output, &*connection.value]),
                )
                .map(str::to_owned)
                .collect()
        })
    }

    pub(crate) fn finish_outside_call(&mut self, call: &OutsideCall) {
        self.in_outside_call = false;
        let (before, after) = (&call.target, self.edit_target());
        let same_map = before.generation == after.generation;
        let edited = !same_map || before.revision != after.revision;
        let selected = !same_map
            || before.objects != after.objects
            || before.faces != after.faces
            || call.components != self.geometry.components.selection
            || call.definitions != self.definitions_serial
            || edited && call.fields != self.selected_entity_fields();
        let copied = call.clipboard != self.geometry.clipboard.content;
        let only_saved = call.saves != self.history_save_serial;
        let shown = !edited
            && !selected
            && !only_saved
            && call.shown != (self.scene_serial, self.view_serial);
        let configured = call.settings != self.build_options();
        let drafts = self.visible_drafts();
        let drafted = call.drafts != drafts;
        let replaced = drafts.iter().filter(|(kind, state)| {
            call.drafts.get(*kind).map(draft_identity) != Some(draft_identity(state))
        });
        self.replaced_drafts.extend(replaced.map(|(kind, _)| *kind));
        self.outside_drafts
            .retain(|kind, _| drafts.contains_key(kind));
        for (kind, state) in &drafts {
            if call.drafts.get(kind) != Some(state) {
                let draft = OutsideDraft {
                    state: state.clone(),
                    shown_since: None,
                };
                self.outside_drafts.insert(kind, draft);
            }
        }
        let changed_shared_list = {
            let revision = self.shared_lists_revision();
            let mut lists = shared_lists();
            let mut began = lists.began_with.iter();
            if let Some(call) = began.position(|began| *began == call.shared_lists) {
                lists.began_with.swap_remove(call);
            }
            let is_changed = revision != call.shared_lists;
            lists.changes += u64::from(is_changed);
            is_changed
        };
        let acted = self.acted_in_call || call.unlogged != self.unlogged_states();
        let only_looked = call.camera != self.camera_serial;
        let is_counted = edited || selected || copied || shown || configured || drafted;
        let is_counted = is_counted || changed_shared_list || only_saved || only_looked;
        let changes = &mut self.outside_changes;
        changes.calls += 1;
        changes.map += u64::from(edited);
        changes.selection += u64::from(selected);
        changes.clipboard += u64::from(copied);
        changes.drafts += u64::from(drafted);
        changes.shown += u64::from(shown || acted && !is_counted);
        changes.settings += u64::from(configured);
    }
}
