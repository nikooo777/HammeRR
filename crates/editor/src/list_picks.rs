use crate::identity::parse_id;
use map_core::ObjectId;

use crate::session::SelectMode;

pub fn parse_ids(ids: &[String]) -> Result<Vec<ObjectId>, String> {
    ids.iter().map(|id| parse_id(id)).collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gesture {
    Plain,
    Toggle,
    Range,
    AddRange,
}

impl Gesture {
    pub fn from_keys(control: bool, shift: bool) -> Self {
        match (control, shift) {
            (false, false) => Self::Plain,
            (true, false) => Self::Toggle,
            (false, true) => Self::Range,
            (true, true) => Self::AddRange,
        }
    }
}

#[derive(Default)]
pub struct ListPicks {
    anchor: Option<String>,
}

impl ListPicks {
    pub fn pick(
        &mut self,
        rows: &[String],
        clicked: &str,
        gesture: Gesture,
        plain: SelectMode,
    ) -> (Vec<String>, SelectMode) {
        let position = |id: &str| rows.iter().position(|row| row == id);
        let range = self
            .anchor
            .as_deref()
            .and_then(position)
            .zip(position(clicked))
            .map(|(anchor, clicked)| anchor.min(clicked)..=anchor.max(clicked));
        match (gesture, range) {
            (Gesture::Range, Some(range)) => (rows[range].to_vec(), SelectMode::Replace),
            (Gesture::AddRange, Some(range)) => (rows[range].to_vec(), SelectMode::Add),
            (Gesture::Plain | Gesture::Range, _) => {
                self.anchor = Some(clicked.to_owned());
                (vec![clicked.to_owned()], plain)
            }
            (Gesture::Toggle | Gesture::AddRange, _) => {
                self.anchor = Some(clicked.to_owned());
                (vec![clicked.to_owned()], SelectMode::Toggle)
            }
        }
    }
}
