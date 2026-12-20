use serde_json::Value;

use super::{Actor, DocumentAccess, DocumentContinuation, Session, preview_clock::INTERVAL};
use crate::session::model_animation::{Action, Clock};

impl DocumentAccess {
    pub fn set_model_animation(&self, actor: Actor, action: Action) -> Result<Value, String> {
        self.with_session(|session| self.change_model_animation(session, actor, action))
    }

    pub(crate) fn change_model_animation(
        &self,
        session: &mut Session,
        actor: Actor,
        action: Action,
    ) -> Result<Value, String> {
        let play = matches!(action, Action::Play { .. });
        let report = session.set_model_animation(actor, action)?;
        if play && let Some(clock) = session.model_clock() {
            let continuation = self.downgrade();
            if let Err(error) = std::thread::Builder::new()
                .name("model-animation".into())
                .spawn(move || clock_loop(continuation, clock))
            {
                let message = format!("Cannot start model animation: {error}");
                session.fail_model_animation(message.clone());
                return Err(message);
            }
        }
        Ok(report)
    }
}

fn clock_loop(continuation: DocumentContinuation, clock: Clock) {
    let mut lease = Some(clock);
    while lease.is_some() {
        std::thread::sleep(INTERVAL);
        let Ok(access) = continuation.upgrade() else {
            break;
        };
        if access
            .with_session(|session| {
                if !session.advance_model_animation() {
                    lease.take();
                }
                Ok(())
            })
            .is_err()
        {
            break;
        }
    }
}
