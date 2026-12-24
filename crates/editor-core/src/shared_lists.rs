//! Lists that every open map shows, such as build recipes.

use std::cell::Cell;
use std::sync::atomic::{AtomicU64, Ordering};

static CHANGES_BY_AGENTS: AtomicU64 = AtomicU64::new(0);

thread_local! {
    /// Calls by agents that this thread carries out now.
    static CALLS: Cell<u32> = const { Cell::new(0) };
    static CHANGES_IN_CALLS: Cell<u64> = const { Cell::new(0) };
}

pub(crate) struct AgentCall {
    changes_before: u64,
}

impl AgentCall {
    pub(crate) fn begin() -> Self {
        CALLS.set(CALLS.get() + 1);
        Self {
            changes_before: CHANGES_IN_CALLS.get(),
        }
    }

    pub(crate) fn changed_a_list(&self) -> bool {
        CHANGES_IN_CALLS.get() != self.changes_before
    }
}

impl Drop for AgentCall {
    fn drop(&mut self) {
        CALLS.set(CALLS.get() - 1);
    }
}

pub(crate) fn changes_by_agents() -> u64 {
    CHANGES_BY_AGENTS.load(Ordering::SeqCst)
}

/// Every new state of such a list gets its revision here.
pub(crate) fn advance(revision: &mut u64) {
    *revision += 1;
    count_change();
}

/// For a list that only counts some of its changes.
pub(crate) fn count_change() {
    if CALLS.get() > 0 {
        CHANGES_IN_CALLS.set(CHANGES_IN_CALLS.get() + 1);
        CHANGES_BY_AGENTS.fetch_add(1, Ordering::SeqCst);
    }
}
