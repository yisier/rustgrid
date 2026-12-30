//! Statements waiting for the user's approval, shown one at a time.

use std::{collections::VecDeque, sync::Arc};

/// What a run executes. It is fixed when the agent asks, so what the user approves is what runs.
#[derive(Clone)]
pub(in crate::app) struct RunSnapshot {
    pub sql: String,
    pub connection_id: String,
    /// The open connection the request was made for: a reconnect may point elsewhere.
    pub connection: Arc<dyn rustgrid_core::Connection>,
    pub database: Option<String>,
    pub schema: Option<String>,
}

pub(in crate::app) struct PendingApproval {
    /// Tells one dialog from the next.
    pub serial: u64,
    pub run_id: String,
    pub owner: String,
    pub snapshot: RunSnapshot,
}

/// How many statements one agent may have waiting, so it cannot bury the user in dialogs.
const MAX_PENDING_PER_AGENT: usize = 5;

#[derive(Default)]
pub(in crate::app) struct ApprovalQueue {
    queue: VecDeque<PendingApproval>,
    last_serial: u64,
}

impl ApprovalQueue {
    pub fn has_room(&self, owner: &str) -> bool {
        self.queue.iter().filter(|item| item.owner == owner).count() < MAX_PENDING_PER_AGENT
    }

    pub fn push(&mut self, run_id: String, owner: String, snapshot: RunSnapshot) {
        self.last_serial += 1;
        self.queue.push_back(PendingApproval {
            serial: self.last_serial,
            run_id,
            owner,
            snapshot,
        });
    }

    pub fn current(&self) -> Option<&PendingApproval> {
        self.queue.front()
    }

    /// Take one approval by id: the queue can move while its dialog is open, and an answer must
    /// never apply to a statement other than the one shown.
    pub fn take(&mut self, run_id: &str) -> Option<PendingApproval> {
        let index = self.queue.iter().position(|item| item.run_id == run_id)?;
        self.queue.remove(index)
    }

    pub fn remove_owner(&mut self, owner: &str) {
        self.queue.retain(|item| item.owner != owner);
    }
}
