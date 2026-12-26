use std::cell::{Ref, RefCell};

use map_core::surface::{self, FaceId};
use slint::SharedString;
use source_formats::vmf::Side;

use crate::docked_tool::{HiddenTint, PREVIEW_REMOVED, SelectionStart, WAITS_TO_START};
use crate::session::{Actor, Session};

const FACES_CHANGED: &str = "The selection or the map changed. Check the values, then try again.";

#[derive(Clone, PartialEq)]
pub(crate) struct Context {
    pub(crate) faces: Vec<FaceId>,
    generation: u64,
    revision: u64,
}

impl Context {
    pub(crate) fn capture(session: &Session, faces: Vec<FaceId>) -> Self {
        Self {
            faces,
            generation: session.document_generation(),
            revision: session.document().revision(),
        }
    }
    pub(crate) fn check(&self, session: &Session, message: &str) -> Result<(), String> {
        if self.generation != session.document_generation()
            || self.revision != session.document().revision()
            || self.faces != session.selected_faces()
        {
            return Err(message.into());
        }
        Ok(())
    }
}

/// How the preview of the panel ended. What the user entered stays.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Lost {
    Closed,
    Replaced,
}

#[derive(Default)]
enum Preview {
    #[default]
    Unchanged,
    Shown(u64),
    Removed,
    Refused(String),
}

#[derive(Default)]
pub(crate) struct FaceDraft {
    source: RefCell<Option<Context>>,
    sides: RefCell<Vec<Side>>,
    preview: RefCell<Preview>,
    start: SelectionStart,
    tint: HiddenTint,
}

pub(crate) fn stored_sides(session: &Session, faces: &[FaceId]) -> Vec<Side> {
    faces
        .iter()
        .filter_map(|face| surface::side(session.document(), *face))
        .cloned()
        .collect()
}

impl FaceDraft {
    /// The faces as they are in the map.
    pub(crate) fn sides(&self) -> Ref<'_, Vec<Side>> {
        self.sides.borrow()
    }

    pub(crate) fn open(&self, session: &mut Session) {
        if session.face_mode() || self.start.may_begin(session) {
            session.select_faces_of_selection();
        }
        self.tint.hide(session);
    }

    /// Returns what the panel should say while it waits for agents.
    pub(crate) fn continue_start(&self, session: &mut Session) -> Option<&'static str> {
        if self.start.ends_waiting(session) {
            session.select_faces_of_selection();
        }
        if session.face_mode() {
            self.start.forget();
        }
        self.start.is_waiting().then_some(WAITS_TO_START)
    }

    pub(crate) fn has_same_faces(&self, session: &Session) -> bool {
        let now = Context::capture(session, session.selected_faces());
        let mut source = self.source.borrow_mut();
        let Some(before) = source.as_mut() else {
            return false;
        };
        if *before == now {
            return true;
        }
        let unrelated_edit = before.generation == now.generation
            && before.faces == now.faces
            && *self.sides.borrow() == stored_sides(session, &now.faces);
        if unrelated_edit {
            *before = now;
        }
        unrelated_edit
    }

    pub(crate) fn lost_preview(&self, session: &Session) -> Option<Lost> {
        let Preview::Shown(shown) = *self.preview.borrow() else {
            return None;
        };
        let now = session.face_preview_token();
        if now == Some(shown) {
            return None;
        }
        self.preview.replace(Preview::Removed);
        Some(now.map_or(Lost::Closed, |_| Lost::Replaced))
    }

    pub(crate) fn check(&self, session: &Session) -> Result<(), String> {
        if self.has_same_faces(session) {
            Ok(())
        } else {
            Err(FACES_CHANGED.into())
        }
    }

    pub(crate) fn follow(&self, session: &Session) -> Vec<FaceId> {
        let faces = session.selected_faces();
        self.preview.take();
        self.sides.replace(stored_sides(session, &faces));
        self.source
            .replace(Some(Context::capture(session, faces.clone())));
        faces
    }

    pub(crate) fn has_changes(&self) -> bool {
        matches!(
            *self.preview.borrow(),
            Preview::Shown(_) | Preview::Refused(_)
        )
    }

    pub(crate) fn refused_with(&self, message: &str) -> bool {
        matches!(&*self.preview.borrow(), Preview::Refused(error) if error == message)
    }

    pub(crate) fn record_preview(
        &self,
        session: &mut Session,
        result: Result<usize, String>,
    ) -> Result<(), String> {
        match result {
            Ok(_) => {
                let Some(token) = session.face_preview_token() else {
                    self.preview.replace(Preview::Removed);
                    return Err(PREVIEW_REMOVED.into());
                };
                self.preview.replace(Preview::Shown(token));
                Ok(())
            }
            Err(error) => {
                self.discard(session);
                self.preview.replace(Preview::Refused(error.clone()));
                Err(error)
            }
        }
    }

    fn discard(&self, session: &mut Session) {
        if let Preview::Shown(token) = self.preview.take() {
            cancel_preview(session, token);
        }
    }

    pub(crate) fn commit(&self, session: &mut Session) -> Result<Option<usize>, String> {
        let token = match &*self.preview.borrow() {
            Preview::Unchanged => return Ok(None),
            Preview::Removed => return Err(PREVIEW_REMOVED.into()),
            Preview::Refused(error) => return Err(error.clone()),
            Preview::Shown(token) => *token,
        };
        session.check_face_preview_token(Some(token))?;
        let changed = session.commit_face_preview(Actor::User)?;
        self.preview.take();
        Ok(Some(changed))
    }

    pub(crate) fn close(&self, session: &mut Session) {
        self.discard(session);
        self.source.take();
        self.start.forget();
        self.tint.restore(session);
    }
}

pub(crate) fn shared_number(sides: &[Side], value: fn(&Side) -> f64) -> SharedString {
    let mut values = sides.iter().map(value);
    values
        .next()
        .filter(|first| values.all(|value| value == *first))
        .map(|value| ((value * 1e4).round() / 1e4).to_string())
        .unwrap_or_default()
        .into()
}

pub(crate) fn shared_material(sides: &[Side]) -> String {
    let mut names = sides.iter().map(|side| side.material.to_ascii_lowercase());
    let Some(first) = names.next() else {
        return String::new();
    };
    if names.all(|name| name == first) {
        first
    } else {
        String::new()
    }
}

pub(crate) fn number(value: &str, name: &str) -> Result<Option<f64>, String> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(None);
    }
    value
        .parse::<f64>()
        .ok()
        .filter(|value| value.is_finite())
        .map(Some)
        .ok_or_else(|| format!("Enter the {name} as a number."))
}

pub(crate) fn lightmap_scale(value: &str) -> Result<Option<u32>, String> {
    Ok(number(value, "lightmap scale")?.map(|scale| {
        scale
            .round()
            .clamp(1.0, f64::from(surface::MAX_LIGHTMAP_SCALE)) as u32
    }))
}

pub(crate) fn cancel_preview(session: &mut Session, token: u64) {
    if session.face_preview_token() == Some(token) {
        session.cancel_face_preview();
    }
}
