use std::collections::BTreeMap;

use serde_json::Value;

use super::Session;
use super::document_close::Drafts;
use super::outside_changes::{EditTarget, OutsideCall, draft_identity};

const HELD_BY_USER: &str = "The user holds this with the mouse at this moment. Cancel it to stop them, or try again when they let go.";

/// What the open panel shows, and whether an agent ended it.
#[derive(Default)]
pub(super) struct ShownPreviews {
    kinds: Vec<&'static str>,
    previews: BTreeMap<&'static str, Value>,
    is_removed: bool,
    origin: Option<Origin>,
}

/// What the previews belong to, and how often the scene had been built again.
struct Origin {
    target: EditTarget,
    scene_refreshes: u64,
}

impl ShownPreviews {
    fn forget(&mut self) {
        self.previews.clear();
        self.is_removed = false;
    }
}

impl Session {
    /// The kinds of previews that the open panel makes.
    pub fn watch_previews(&mut self, kinds: Vec<&'static str>) {
        self.shown_previews = ShownPreviews {
            kinds,
            ..ShownPreviews::default()
        };
    }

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
            self.shown_previews.previews = previews;
            self.shown_previews.is_removed = false;
            self.shown_previews.origin = Some(Origin {
                target: self.edit_target(),
                scene_refreshes: self.scene_refreshes,
            });
        }
        has_any
    }

    /// Nobody closed what the panel showed, and it still fits the map.
    pub fn have_previews_ended_with_scene(&self) -> bool {
        let ShownPreviews {
            previews, origin, ..
        } = &self.shown_previews;
        let Some(origin) = origin.as_ref().filter(|_| !previews.is_empty()) else {
            return false;
        };
        origin.scene_refreshes != self.scene_refreshes && origin.target == self.edit_target()
    }

    pub fn shown_previews(&self) -> &BTreeMap<&'static str, Value> {
        &self.shown_previews.previews
    }

    pub fn forget_shown_previews(&mut self) {
        self.shown_previews.forget();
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

    /// A preview of the user counts as shown before the panel is refreshed. One
    /// also ends when the map or the selection changes. That alone is no reason
    /// for the panel to stay without one.
    pub(super) fn note_removed_previews(
        &mut self,
        call: &OutsideCall,
        drafts: &Drafts,
        has_begun: bool,
        is_only_closed: bool,
    ) {
        let mut shown = std::mem::take(&mut self.shown_previews);
        for kind in &shown.kinds {
            let made_by_user = self.held_by_user.get(kind);
            if let Some(identity) = made_by_user.filter(|identity| !identity.is_null())
                && shown.previews.get(kind) != Some(identity)
            {
                shown.previews.insert(kind, identity.clone());
                shown.is_removed = false;
                shown.origin = Some(Origin {
                    target: call.target.clone(),
                    scene_refreshes: call.refreshes,
                });
            }
        }
        for (kind, preview) in &shown.previews {
            let before = call.drafts.get(kind);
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
        let drafts = self.visible_drafts();
        let now = drafts.get(kind).map(draft_identity);
        if now.is_some() && now == self.held_by_user.get(kind) {
            return Err(HELD_BY_USER.into());
        }
        Ok(())
    }
}
