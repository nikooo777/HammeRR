use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use super::lock;
use crate::session::outside_changes::OutsideCall;
use crate::session::{Actor, Session};

const USER_INPUT_RETRY: Duration = Duration::from_millis(1);
const USER_INPUT_RETRIES: u32 = 2_000;

/// A session lock for work that the user does not wait for. It lets the
/// current click or key finish first and counts what it changes.
pub struct BackgroundSession<'a> {
    guard: MutexGuard<'a, Session>,
    counts: bool,
    call: Option<OutsideCall>,
}

fn lock_after_input(session: &Mutex<Session>) -> MutexGuard<'_, Session> {
    let mut guard = lock(session);
    for _ in 0..USER_INPUT_RETRIES {
        if !guard.must_wait_for_input() {
            break;
        }
        drop(guard);
        std::thread::sleep(USER_INPUT_RETRY);
        guard = lock(session);
    }
    guard
}

impl<'a> BackgroundSession<'a> {
    pub fn lock(session: &'a Mutex<Session>) -> Self {
        Self {
            guard: lock_after_input(session),
            counts: true,
            call: None,
        }
    }

    /// For a command. The user's own one belongs to the input that is handled now.
    pub(super) fn for_command_of(session: &'a Mutex<Session>, actor: Actor) -> Self {
        if actor == Actor::Agent {
            return Self::lock(session);
        }
        Self {
            guard: lock(session),
            counts: false,
            call: None,
        }
    }

    /// For the end of a job. The user expects what the own ones show.
    pub(super) fn for_job_of(session: &'a Mutex<Session>, actor: Actor) -> Self {
        Self {
            guard: lock_after_input(session),
            counts: actor == Actor::Agent,
            call: None,
        }
    }

    #[cfg(feature = "mcp")]
    pub(crate) fn uncounted(&mut self) -> &mut Session {
        &mut self.guard
    }
}

impl std::ops::Deref for BackgroundSession<'_> {
    type Target = Session;

    fn deref(&self) -> &Session {
        &self.guard
    }
}

impl std::ops::DerefMut for BackgroundSession<'_> {
    fn deref_mut(&mut self) -> &mut Session {
        if self.counts && self.call.is_none() {
            self.call = Some(self.guard.begin_outside_call());
        }
        &mut self.guard
    }
}

impl Drop for BackgroundSession<'_> {
    fn drop(&mut self) {
        if let Some(call) = &self.call {
            self.guard.finish_outside_call(call);
        }
    }
}
