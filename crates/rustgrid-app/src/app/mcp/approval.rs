use std::collections::VecDeque;
use tokio::sync::oneshot;

#[derive(Debug, Clone)]
pub(in crate::app) struct RunSnapshot {
    pub sql: String,
    pub connection_id: String,
    pub connection_index: usize,
    pub database: Option<String>,
    pub schema: Option<String>,
    pub timeout_ms: u64,
}

pub(in crate::app) struct PendingApproval {
    pub id: String,
    pub session_id: String,
    pub snapshot: RunSnapshot,
    pub answer: oneshot::Sender<Result<serde_json::Value, String>>,
}

#[derive(Default)]
pub(in crate::app) struct ApprovalQueue {
    queue: VecDeque<PendingApproval>,
}
impl ApprovalQueue {
    pub fn push(&mut self, approval: PendingApproval) {
        self.queue.push_back(approval);
    }
    pub fn current(&self) -> Option<&PendingApproval> {
        self.queue.front()
    }
    pub fn take(&mut self) -> Option<PendingApproval> {
        self.queue.pop_front()
    }
    pub fn reject_session(&mut self, session: &str) {
        let mut kept = VecDeque::new();
        while let Some(item) = self.queue.pop_front() {
            if item.session_id == session {
                let _ = item
                    .answer
                    .send(Err("Agent disconnected; approval rejected".into()));
            } else {
                kept.push_back(item);
            }
        }
        self.queue = kept;
    }
    pub fn reject_id(&mut self, id: &str) {
        let mut kept = VecDeque::new();
        while let Some(item) = self.queue.pop_front() {
            if item.id == id {
                let _ = item
                    .answer
                    .send(Err("Approval timed out; statement rejected".into()));
            } else {
                kept.push_back(item);
            }
        }
        self.queue = kept;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn queued_approvals_reject_on_disconnect_or_timeout() {
        let (tx, rx) = oneshot::channel();
        let mut q = ApprovalQueue::default();
        q.push(PendingApproval {
            id: "x".into(),
            session_id: "agent".into(),
            snapshot: RunSnapshot {
                sql: "DELETE".into(),
                connection_id: "c".into(),
                connection_index: 0,
                database: None,
                schema: None,
                timeout_ms: 30_000,
            },
            answer: tx,
        });
        q.reject_id("x");
        assert!(rx.blocking_recv().unwrap().is_err());
        assert!(q.current().is_none());
    }

    #[test]
    fn read_only_classifier_requires_the_whole_script_to_be_read_only() {
        let dialect = rustgrid_core::DriverDialect::default();
        assert!(rustgrid_core::read_only::sql_is_read_only(
            "SELECT 1", dialect
        ));
        assert!(!rustgrid_core::read_only::sql_is_read_only(
            "INSERT INTO t VALUES (1)",
            dialect
        ));
        assert!(!rustgrid_core::read_only::sql_is_read_only(
            "SELECT 1; DELETE FROM t",
            dialect
        ));
    }
}
