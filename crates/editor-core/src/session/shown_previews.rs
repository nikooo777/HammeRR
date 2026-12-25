use std::collections::BTreeMap;

use serde_json::Value;

use super::Session;
use super::document_close::Drafts;
use super::outside_changes::{OutsideCall, draft_identity};

const HELD_BY_USER: &str = "The user holds this with the mouse at this moment. Cancel it to stop them, or try again when they let go.";

/// What the open panel shows, and whether an agent ended it.
#[derive(Default)]
pub(super) struct ShownPreviews {
    previews: BTreeMap<&'static str, Value>,
    is_removed: bool,
}

impl Session {
    /// The panel works with what the user began. It takes over what an agent
    /// prepared only if it can show that. Returns whether there is any.
    pub fn show_previews(&mut self, kinds: &[&'static str], takes_over: bool) -> bool {
        let drafts = self.visible_drafts();
        let previews = kinds
            .iter()
            .filter_map(|kind| {
                let state = drafts.get(kind)?;
                let identity = draft_identity(state);
                let is_shown = takes_over
                    || !self.is_by_agent(kind, state)
                    || self.shown_previews.previews.get(kind) == Some(identity);
                (is_shown && !identity.is_null()).then(|| (*kind, identity.clone()))
            })
            .collect::<BTreeMap<_, _>>();
        let has_any = !previews.is_empty();
        if has_any {
            self.shown_previews = ShownPreviews {
                previews,
                is_removed: false,
            };
        }
        has_any
    }

    pub fn shown_previews(&self) -> &BTreeMap<&'static str, Value> {
        &self.shown_previews.previews
    }

    pub fn forget_shown_previews(&mut self) {
        self.shown_previews = ShownPreviews::default();
    }

    /// Whether an agent applied, closed or displaced what the panel showed.
    pub fn take_removed_preview(&mut self) -> bool {
        let is_removed = self.shown_previews.is_removed;
        if is_removed {
            self.forget_shown_previews();
        }
        is_removed
    }

    /// The kinds of previews that a new one of the panel may replace.
    pub fn replaceable_previews(&self, kinds: &[&'static str]) -> Vec<&'static str> {
        let drafts = self.visible_drafts();
        let is_replaceable = |kind: &&&'static str| {
            drafts.get(**kind).is_none_or(|state| {
                !self.is_by_agent(kind, state)
                    || self.shown_previews.previews.get(**kind) == Some(draft_identity(state))
            })
        };
        kinds.iter().filter(is_replaceable).copied().collect()
    }

    /// A preview also ends when the map or the selection changes. That alone is
    /// no reason for the panel to stay without one.
    pub(super) fn note_removed_previews(
        &mut self,
        call: &OutsideCall,
        drafts: &Drafts,
        has_begun: bool,
        is_only_closed: bool,
    ) {
        let mut shown = std::mem::take(&mut self.shown_previews);
        for (kind, preview) in &mut shown.previews {
            let before = call.drafts.get(kind);
            if let Some(state) = before.filter(|state| !self.is_by_agent(kind, state)) {
                *preview = draft_identity(state).clone();
            }
            if drafts.get(kind).map(draft_identity) == Some(preview) {
                continue;
            }
            let has_ended_now = before.map(draft_identity) == Some(preview);
            let is_applied = self.applied_draft == Some(*kind);
            shown.is_removed |= has_begun || has_ended_now && (is_applied || is_only_closed);
        }
        self.shown_previews = shown;
    }

    /// Agents leave alone what the user holds with the mouse.
    pub(super) fn require_own_gesture(&self, kind: &str) -> Result<(), String> {
        if !self.in_outside_call {
            return Ok(());
        }
        match self.visible_drafts().get(kind) {
            Some(state) if !self.is_by_agent(kind, state) => Err(HELD_BY_USER.into()),
            _ => Ok(()),
        }
    }
}
