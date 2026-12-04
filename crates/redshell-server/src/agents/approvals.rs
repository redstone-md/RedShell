//! Permission requests held open until someone answers.
//!
//! An agent's PermissionRequest hook waits on a [`Approvals::open`]
//! receiver. The first answer wins: a client (allow, deny, answer in the
//! terminal), the agent moving on after an answer in its own dialog, the
//! timeout, or the session ending. Answering something already settled
//! does nothing.

use std::collections::HashMap;

use parking_lot::Mutex;
use redshell_protocol::{Approval, ApprovalDecision, ApprovalOutcome};
use serde_json::Value;
use tokio::sync::oneshot;

use crate::bus::{Bus, BusEvent};

/// A client's answer, handed to the waiting hook.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Answer {
    pub decision: ApprovalDecision,
    pub message: Option<String>,
}

struct Pending {
    approval: Approval,
    reply: oneshot::Sender<Answer>,
}

pub struct Approvals {
    pending: Mutex<HashMap<String, Pending>>,
    bus: Bus,
}

impl Approvals {
    pub fn new(bus: Bus) -> Self {
        Self { pending: Mutex::new(HashMap::new()), bus }
    }

    /// Registers `approval` and tells the clients. The receiver gets the
    /// answer, or an error when it was settled without one.
    pub fn open(&self, approval: Approval) -> oneshot::Receiver<Answer> {
        let (reply, rx) = oneshot::channel();
        self.pending.lock().insert(approval.id.clone(), Pending { approval: approval.clone(), reply });
        self.bus.send(BusEvent::ApprovalRequested(approval));
        rx
    }

    /// A client answers; `None` when the approval is no longer pending.
    pub fn answer(&self, id: &str, answer: Answer, by: &str) -> Option<Approval> {
        let pending = self.pending.lock().remove(id)?;
        let outcome = match answer.decision {
            ApprovalDecision::Allow | ApprovalDecision::AllowAlways => ApprovalOutcome::Allowed,
            ApprovalDecision::Deny => ApprovalOutcome::Denied,
            ApprovalDecision::Terminal => ApprovalOutcome::Terminal,
        };
        let _ = pending.reply.send(answer);
        self.resolved(&pending.approval, outcome, Some(by));
        Some(pending.approval)
    }

    /// Settles one approval without an answer (it timed out).
    pub fn settle(&self, id: &str, outcome: ApprovalOutcome) {
        if let Some(pending) = self.pending.lock().remove(id) {
            self.resolved(&pending.approval, outcome, None);
        }
    }

    /// Settles every approval of `session` without an answer: the agent
    /// moved on (`by` = `terminal`) or the session ended.
    pub fn settle_session(&self, session: &str, outcome: ApprovalOutcome, by: Option<&str>) {
        self.settle_where(session, |_| true, outcome, by);
    }

    /// Settles the approvals of `session` for a call of `tool` with `input`,
    /// answered in the agent's own dialog: the agent ran or tried that call.
    /// Inputs match as JSON values, whatever the order of their keys.
    pub fn settle_call(&self, session: &str, tool: &str, input: &Value, by: &str) {
        let same_call = |a: &Approval| a.tool == tool && a.input == *input;
        self.settle_where(session, same_call, ApprovalOutcome::Terminal, Some(by));
    }

    fn settle_where(
        &self,
        session: &str,
        settles: impl Fn(&Approval) -> bool,
        outcome: ApprovalOutcome,
        by: Option<&str>,
    ) {
        let settled: Vec<Pending> = {
            let mut pending = self.pending.lock();
            let ids: Vec<String> = pending
                .values()
                .filter(|p| p.approval.session == session && settles(&p.approval))
                .map(|p| p.approval.id.clone())
                .collect();
            ids.iter().filter_map(|id| pending.remove(id)).collect()
        };
        for p in settled {
            self.resolved(&p.approval, outcome, by);
        }
    }

    fn resolved(&self, approval: &Approval, outcome: ApprovalOutcome, by: Option<&str>) {
        self.bus.send(BusEvent::ApprovalResolved {
            id: approval.id.clone(),
            session: approval.session.clone(),
            outcome,
            answered_by: by.map(str::to_owned),
        });
    }

    pub fn pending(&self) -> Vec<Approval> {
        let mut list: Vec<Approval> = self.pending.lock().values().map(|p| p.approval.clone()).collect();
        list.sort_by_key(|a| a.created_at);
        list
    }

    pub fn count(&self, session: &str) -> u32 {
        self.pending.lock().values().filter(|p| p.approval.session == session).count() as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approval(id: &str, session: &str) -> Approval {
        Approval {
            id: id.into(),
            session: session.into(),
            tool: "Bash".into(),
            input: serde_json::json!({"command": "ls"}),
            summary: "ls".into(),
            description: None,
            permission_suggestions: None,
            created_at: 0,
            expires_at: 1,
        }
    }

    #[tokio::test]
    async fn first_answer_wins() {
        let bus = Bus::default();
        let mut events = bus.subscribe();
        let approvals = Approvals::new(bus);
        let rx = approvals.open(approval("a", "s"));
        assert_eq!(approvals.count("s"), 1);
        let allow = Answer { decision: ApprovalDecision::Allow, message: None };
        assert!(approvals.answer("a", allow.clone(), "phone").is_some());
        assert!(approvals.answer("a", allow.clone(), "laptop").is_none(), "already answered");
        assert_eq!(rx.await.unwrap(), allow);
        assert!(matches!(events.recv().await.unwrap(), BusEvent::ApprovalRequested(_)));
        assert!(matches!(
            events.recv().await.unwrap(),
            BusEvent::ApprovalResolved { outcome: ApprovalOutcome::Allowed, answered_by: Some(by), .. } if by == "phone"
        ));
    }

    #[test]
    fn a_finished_call_settles_only_its_own_approval() {
        let approvals = Approvals::new(Bus::default());
        let call = |id: &str, input: Value| Approval { input, ..approval(id, "s") };
        let _a = approvals.open(call("a", serde_json::json!({"command": "ls", "description": "List"})));
        let _b = approvals.open(call("b", serde_json::json!({"command": "rm x"})));
        approvals.settle_call("s", "Bash", &serde_json::json!({"command": "pwd"}), "terminal");
        approvals.settle_call("other", "Bash", &serde_json::json!({"description": "List", "command": "ls"}), "t");
        assert_eq!(approvals.count("s"), 2, "another call, or another session");
        approvals.settle_call("s", "Bash", &serde_json::json!({"description": "List", "command": "ls"}), "terminal");
        assert_eq!(approvals.pending().iter().map(|a| a.id.as_str()).collect::<Vec<_>>(), ["b"]);
    }

    #[tokio::test]
    async fn settling_a_session_leaves_the_hook_without_a_decision() {
        let approvals = Approvals::new(Bus::default());
        let a = approvals.open(approval("a", "s"));
        let b = approvals.open(approval("b", "other"));
        approvals.settle_session("s", ApprovalOutcome::Terminal, Some("terminal"));
        assert!(a.await.is_err());
        assert_eq!(approvals.pending().len(), 1);
        approvals.settle("b", ApprovalOutcome::TimedOut);
        assert!(b.await.is_err());
        assert!(approvals.pending().is_empty());
    }
}
