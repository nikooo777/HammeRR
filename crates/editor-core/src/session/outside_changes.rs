use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

use map_core::ObjectId;
use map_core::subobject::Component;
use map_core::surface::FaceId;

use serde_json::Value;

use super::arrangement::ARRANGEMENT;
use super::document_close::Drafts;
use super::previews::is_form;
use super::{Actor, Session};
use crate::shared_lists;

/// Every open map can paste from the system clipboard.
static SYSTEM_CLIPBOARD_CHANGES: AtomicU64 = AtomicU64::new(0);
static SYSTEM_CLIPBOARD_WRITERS: AtomicUsize = AtomicUsize::new(0);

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
    components: BTreeSet<Component>,
}

pub(crate) struct OutsideCall {
    pub(super) target: EditTarget,
    fields: Vec<String>,
    definitions: u64,
    shown: (u64, u64),
    settings: compiler::Options,
    saves: u64,
    pub(super) refreshes: u64,
    clipboard: u64,
    camera: u64,
    unlogged: Unlogged,
    pub(super) drafts: Drafts,
    modes: BTreeMap<&'static str, String>,
    lists: shared_lists::AgentCall,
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
    /// Agent calls that began, changed or ended a mode, or a draft that a
    /// preview could end.
    pub takeovers: u64,
    /// The files of instances, as far as anything looked at them.
    pub instances: u64,
    /// Anything else that the views or panels show, such as a preview.
    pub shown: u64,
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
pub(super) fn draft_identity(state: &Value) -> &Value {
    state.get("token").or_else(|| state.get(1)).unwrap_or(state)
}

/// A click or key that has its effect now.
pub(super) struct HandledInput {
    thread: ThreadId,
    clipboard: u64,
}

impl Session {
    pub fn set_handling_input(&mut self, handling: bool) {
        self.handled_input = handling.then(|| HandledInput {
            thread: std::thread::current().id(),
            clipboard: self.outside_changes().clipboard,
        });
    }

    /// Never for what the input itself does.
    pub(crate) fn must_wait_for_input(&self) -> bool {
        let input = self.handled_input.as_ref();
        input.is_some_and(|input| input.thread != std::thread::current().id())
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
    pub(super) fn visible_drafts(&self) -> Drafts {
        let mut drafts = self.drafts();
        if let Some(state) = self.geometry.arrangement.prepared_or_pending() {
            drafts.insert(ARRANGEMENT, state);
        }
        if let Some(state) = self.overlay.open_handles() {
            drafts.insert("overlay", state);
        }
        drafts
    }

    pub(super) fn is_by_agent(&self, kind: &str, state: &Value) -> bool {
        let draft = self.outside_drafts.get(kind);
        draft.is_some_and(|draft| draft_identity(&draft.state) == draft_identity(state))
    }

    pub fn edit_target(&self) -> EditTarget {
        EditTarget {
            generation: self.document_generation,
            revision: self.document.revision(),
            objects: self.selection.clone(),
            faces: self.face_selection.clone(),
            components: self.geometry.components.selection.clone(),
        }
    }

    pub fn outside_changes(&self) -> OutsideChanges {
        let clipboard_is_written = SYSTEM_CLIPBOARD_WRITERS.load(Ordering::SeqCst) > 0;
        OutsideChanges {
            clipboard: self.outside_changes.clipboard
                + SYSTEM_CLIPBOARD_CHANGES.load(Ordering::SeqCst),
            clipboard_is_written,
            instances: self.shown_instances.serial(),
            shown: self.outside_changes.shown + shared_lists::changes_by_agents(),
            ..self.outside_changes
        }
    }

    pub(super) fn begin_clipboard_write(&self) -> Option<ClipboardWrite> {
        self.in_outside_call.then(ClipboardWrite::begin)
    }

    pub(super) fn read_steady_clipboard(
        &mut self,
        read: impl FnOnce(&mut Self) -> Result<String, String>,
    ) -> Result<String, String> {
        let before = self.outside_changes();
        let expected = self
            .handled_input
            .as_ref()
            .map_or(before.clipboard, |input| input.clipboard);
        let text = read(self);
        let after = self.outside_changes();
        if before.clipboard_is_written || after.clipboard_is_written || expected != after.clipboard
        {
            return Err(CLIPBOARD_CHANGED.into());
        }
        text
    }

    pub(crate) fn begin_outside_call(&mut self) -> OutsideCall {
        #[cfg(feature = "mcp")]
        self.begin_ai_step_lock();
        self.in_outside_call = true;
        self.acted_in_call = false;
        self.applied_draft = None;
        let drafts = self.visible_drafts();
        self.held_by_user = drafts
            .iter()
            .filter(|(kind, state)| !self.is_by_agent(kind, state))
            .map(|(kind, state)| (*kind, draft_identity(state).clone()))
            .collect();
        OutsideCall {
            lists: shared_lists::AgentCall::begin(),
            target: self.edit_target(),
            fields: self.selected_entity_fields(),
            definitions: self.definitions_serial,
            shown: (self.scene_serial(), self.view_serial()),
            settings: self.build_options(),
            saves: self.history_save_serial,
            refreshes: self.scene_refreshes,
            clipboard: self.geometry.clipboard.content,
            camera: self.camera_serial,
            unlogged: self.unlogged_states(),
            drafts,
            modes: self.modes(),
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
            || before.components != after.components
            || call.definitions != self.definitions_serial
            || edited && call.fields != self.selected_entity_fields();
        let copied = call.clipboard != self.geometry.clipboard.content;
        let only_saved = call.saves != self.history_save_serial;
        let shown = !edited
            && !selected
            && !only_saved
            && call.shown != (self.scene_serial(), self.view_serial());
        let configured = call.settings != self.build_options();
        let drafts = self.visible_drafts();
        let drafted = call.drafts != drafts;
        let is_new = |(kind, state): &(&&'static str, &Value)| {
            call.drafts.get(*kind).map(draft_identity) != Some(draft_identity(state))
        };
        let begun = drafts.iter().filter(is_new).map(|(kind, _)| *kind);
        let begun = begun.collect::<Vec<_>>();
        self.replaced_drafts.extend(&begun);
        let modes = self.modes();
        let is_new_mode =
            |(mode, settings): &(&&'static str, &String)| call.modes.get(*mode) != Some(settings);
        let new_modes = modes.iter().filter(is_new_mode);
        let new_modes = new_modes
            .map(|(mode, settings)| (*mode, settings.clone()))
            .collect::<Vec<_>>();
        let has_begun = !new_modes.is_empty()
            || begun
                .iter()
                .any(|kind| !is_form(kind) && !draft_identity(&drafts[kind]).is_null());
        let is_only_closed = !edited && !selected && call.refreshes == self.scene_refreshes;
        let is_touched = |kind: &&'static str| {
            !is_form(kind)
                && match drafts.get(kind) {
                    Some(state) => call.drafts.get(kind) != Some(state),
                    None => is_only_closed || self.applied_draft == Some(*kind),
                }
        };
        let mut touched = call.drafts.keys().chain(drafts.keys());
        let took_over = call.modes != modes || touched.any(is_touched);
        self.outside_modes
            .retain(|mode, settings| modes.get(mode) == Some(settings));
        self.outside_modes.extend(new_modes);
        self.note_removed_previews(call, &drafts, has_begun, is_only_closed);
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
        let acted = self.acted_in_call || call.unlogged != self.unlogged_states();
        let only_looked = call.camera != self.camera_serial;
        let is_counted = edited || selected || copied || shown || configured || drafted;
        let is_counted = is_counted || call.lists.changed_a_list() || only_saved || only_looked;
        let changes = &mut self.outside_changes;
        changes.calls += 1;
        changes.map += u64::from(edited);
        changes.selection += u64::from(selected);
        changes.clipboard += u64::from(copied);
        changes.drafts += u64::from(drafted);
        changes.takeovers += u64::from(took_over);
        changes.shown += u64::from(shown || acted && !is_counted);
        changes.settings += u64::from(configured);
        #[cfg(feature = "mcp")]
        self.finish_ai_step_lock();
    }
}
