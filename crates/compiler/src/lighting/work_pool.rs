use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

const RESERVATION: u64 = 65_536;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Limit {
    StoredLight,
    LiveMemory,
    Work,
}

struct State {
    reserved: u64,
    holders: usize,
}

pub(super) struct WorkPool {
    limit: u64,
    exact: AtomicBool,
    state: Mutex<State>,
    returned: Condvar,
    exhausted: Mutex<BTreeMap<Limit, String>>,
}

pub(super) struct WorkReservation {
    pool: Arc<WorkPool>,
    unspent: Option<u64>,
}

impl WorkPool {
    pub(super) fn new(limit: u64, spent: u64) -> Self {
        Self {
            limit,
            exact: AtomicBool::new(false),
            state: Mutex::new(State {
                reserved: spent,
                holders: 0,
            }),
            returned: Condvar::new(),
            exhausted: Mutex::default(),
        }
    }

    fn reached_limits(&self) -> MutexGuard<'_, BTreeMap<Limit, String>> {
        self.exhausted
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn exhausted(&self) -> Option<String> {
        self.reached_limits().values().next().cloned()
    }

    pub(super) fn reservation(self: &Arc<Self>) -> WorkReservation {
        WorkReservation {
            pool: self.clone(),
            unspent: None,
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn free(&self, state: &State) -> u64 {
        self.limit.saturating_sub(state.reserved)
    }
}

impl WorkReservation {
    pub(super) fn report_exhausted(&self, limit: Limit, message: &str) {
        self.pool
            .reached_limits()
            .entry(limit)
            .or_insert_with(|| message.to_owned());
    }

    /// Near the limit, workers return what they hold and take only what they need,
    /// so the full limit stays usable and is never exceeded.
    pub(super) fn spend(&mut self, amount: u64) -> bool {
        if self.pool.exact.load(Ordering::Relaxed) {
            self.give_back();
        } else if let Some(rest) = self.unspent.and_then(|held| held.checked_sub(amount)) {
            self.unspent = Some(rest);
            return true;
        } else {
            self.give_back();
        }
        let mut state = self.pool.lock();
        if !self.pool.exact.load(Ordering::Relaxed) {
            let wanted = amount.saturating_add(RESERVATION);
            if self.pool.free(&state) >= wanted {
                state.reserved += wanted;
                state.holders += 1;
                self.unspent = Some(RESERVATION);
                return true;
            }
            self.pool.exact.store(true, Ordering::Relaxed);
        }
        while state.holders > 0 && self.pool.free(&state) < amount {
            state = self
                .pool
                .returned
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
        if self.pool.free(&state) < amount {
            return false;
        }
        state.reserved += amount;
        true
    }

    fn give_back(&mut self) {
        let Some(unspent) = self.unspent.take() else {
            return;
        };
        let mut state = self.pool.lock();
        state.reserved -= unspent;
        state.holders -= 1;
        self.pool.returned.notify_all();
    }
}

impl Drop for WorkReservation {
    fn drop(&mut self) {
        self.give_back();
    }
}
