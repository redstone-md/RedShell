//! Claude Code: the settings that add our HTTP hooks, and what each hook
//! means for the session.
//!
//! Hook input and output follow <https://code.claude.com/docs/en/hooks>.
//! A PermissionRequest is held until a client answers; Claude shows its own
//! dialog at the same time, and whichever answer comes first wins. When
//! the user answers in the terminal Claude leaves our request open, so a
//! later hook settles it as answered in the terminal: PostToolUse and
//! PostToolUseFailure the request for that very call (same tool, same
//! input), UserPromptSubmit and Stop every request of the session. Another
//! PermissionRequest settles nothing (Claude asks for parallel calls one
//! after another), and neither does Notification: Claude sends one for a
//! waiting prompt about six seconds in.

use std::time::Duration;

use redshell_protocol::{Approval, ApprovalDecision};
use serde::Deserialize;
use serde_json::{Value, json};

use super::Answer;

/// The tool name of a hook that names none.
const TOOL: &str = "tool";

/// Hook events we subscribe to.
const EVENTS: [&str; 6] =
    ["PermissionRequest", "PostToolUse", "PostToolUseFailure", "Notification", "Stop", "UserPromptSubmit"];

/// The `--settings` file: one HTTP hook per event, all to `url`. The
/// permission hook outlives our own timeout, so we answer first.
pub fn settings(url: &str, approval_timeout: Duration) -> String {
    let hooks: serde_json::Map<String, Value> = EVENTS
        .iter()
        .map(|event| {
            let timeout = if *event == "PermissionRequest" { approval_timeout.as_secs() + 30 } else { 10 };
            (event.to_string(), json!([{ "hooks": [{ "type": "http", "url": url, "timeout": timeout }] }]))
        })
        .collect();
    json!({ "hooks": hooks }).to_string()
}

/// The fields of a hook's input that we use.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct HookInput {
    pub hook_event_name: String,
    pub tool_name: Option<String>,
    pub tool_input: Option<Value>,
    pub permission_suggestions: Option<Value>,
    pub notification_type: Option<String>,
    pub title: Option<String>,
    pub message: Option<String>,
    pub last_assistant_message: Option<String>,
}

/// What a hook event does to the session.
#[derive(Debug, PartialEq)]
pub enum Effect {
    /// Hold the request open for an approval.
    Ask,
    /// A tool call ran or failed: settle its approval, back to work.
    ToolDone {
        tool: String,
        input: Value,
    },
    /// The user sent a prompt: settle every approval, back to work.
    PromptSubmitted,
    /// A turn ended with this message; every approval is settled.
    Finished(Option<String>),
    /// The agent waits for the user to type.
    NeedsInput(Option<String>),
    /// Just tell the clients.
    Notify {
        title: Option<String>,
        body: Option<String>,
    },
    Nothing,
}

impl HookInput {
    pub fn effect(&self) -> Effect {
        match self.hook_event_name.as_str() {
            "PermissionRequest" => Effect::Ask,
            "PostToolUse" | "PostToolUseFailure" => Effect::ToolDone {
                tool: self.tool_name.clone().unwrap_or_else(|| TOOL.into()),
                input: self.tool_input.clone().unwrap_or(Value::Null),
            },
            "UserPromptSubmit" => Effect::PromptSubmitted,
            "Stop" => Effect::Finished(self.last_assistant_message.clone()),
            "Notification" => match self.notification_type.as_deref() {
                // Already shown as an approval; and a minute after a finished
                // turn, which Stop reported.
                Some("permission_prompt" | "idle_prompt") => Effect::Nothing,
                Some("elicitation_dialog" | "elicitation_url_dialog" | "agent_needs_input") => {
                    Effect::NeedsInput(self.message.clone())
                }
                _ => Effect::Notify { title: self.title.clone(), body: self.message.clone() },
            },
            _ => Effect::Nothing,
        }
    }

    /// The approval this PermissionRequest asks for.
    pub fn approval(&self, id: String, session: String, now: i64, timeout: Duration) -> Approval {
        let input = self.tool_input.clone().unwrap_or(Value::Null);
        let tool = self.tool_name.clone().unwrap_or_else(|| TOOL.into());
        let text = |key: &str| input.get(key).and_then(Value::as_str).map(str::to_owned);
        let summary = ["command", "file_path", "url", "pattern", "path", "query", "prompt"]
            .iter()
            .find_map(|key| text(key))
            .unwrap_or_else(|| tool.clone());
        let suggestions = self.permission_suggestions.clone().filter(|s| s.as_array().is_some_and(|a| !a.is_empty()));
        Approval {
            id,
            session,
            summary: summary.chars().take(300).collect(),
            description: text("description"),
            permission_suggestions: suggestions,
            tool,
            input,
            created_at: now,
            expires_at: now + timeout.as_millis() as i64,
        }
    }
}

/// The hook's reply for an answer; `None` is no decision (an empty body),
/// which lets Claude ask in its own dialog.
pub fn decision(answer: Option<&Answer>, approval: &Approval) -> Option<Value> {
    let decision = match answer?.decision {
        ApprovalDecision::Allow => json!({ "behavior": "allow" }),
        ApprovalDecision::AllowAlways => match &approval.permission_suggestions {
            Some(rules) => json!({ "behavior": "allow", "updatedPermissions": rules }),
            None => json!({ "behavior": "allow" }),
        },
        ApprovalDecision::Deny => {
            let message = answer?.message.clone().unwrap_or_else(|| "The user denied this in RedShell.".into());
            json!({ "behavior": "deny", "message": message })
        }
        ApprovalDecision::Terminal => return None,
    };
    Some(json!({ "hookSpecificOutput": { "hookEventName": "PermissionRequest", "decision": decision } }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(json: Value) -> HookInput {
        serde_json::from_value(json).unwrap()
    }

    #[test]
    fn settings_hook_every_event_with_a_long_permission_timeout() {
        let s: Value =
            serde_json::from_str(&settings("http://127.0.0.1:9/claude/s/t", Duration::from_secs(600))).unwrap();
        for event in EVENTS {
            assert_eq!(s["hooks"][event][0]["hooks"][0]["url"], "http://127.0.0.1:9/claude/s/t");
            assert_eq!(s["hooks"][event][0]["hooks"][0]["type"], "http");
        }
        assert_eq!(s["hooks"]["PermissionRequest"][0]["hooks"][0]["timeout"], 630);
    }

    #[test]
    fn events_map_to_effects() {
        let effect = |json: Value| input(json).effect();
        assert_eq!(effect(json!({"hook_event_name": "PermissionRequest"})), Effect::Ask);
        assert_eq!(
            effect(
                json!({"hook_event_name": "PostToolUseFailure", "tool_name": "Bash", "tool_input": {"command": "x"}})
            ),
            Effect::ToolDone { tool: "Bash".into(), input: json!({"command": "x"}) }
        );
        assert_eq!(effect(json!({"hook_event_name": "UserPromptSubmit"})), Effect::PromptSubmitted);
        assert_eq!(
            effect(json!({"hook_event_name": "Stop", "last_assistant_message": "Done."})),
            Effect::Finished(Some("Done.".into()))
        );
        assert_eq!(
            effect(json!({"hook_event_name": "Notification", "notification_type": "permission_prompt"})),
            Effect::Nothing
        );
        assert_eq!(
            effect(json!({"hook_event_name": "Notification", "notification_type": "idle_prompt"})),
            Effect::Nothing
        );
        assert_eq!(
            effect(
                json!({"hook_event_name": "Notification", "notification_type": "elicitation_dialog", "message": "Pick"})
            ),
            Effect::NeedsInput(Some("Pick".into()))
        );
    }

    #[test]
    fn approvals_and_decisions() {
        let request = input(json!({
            "hook_event_name": "PermissionRequest",
            "tool_name": "Bash",
            "tool_input": {"command": "rm -rf node_modules", "description": "Remove node_modules"},
            "permission_suggestions": [{"type": "addRules", "rules": [{"toolName": "Bash"}], "behavior": "allow"}]
        }));
        let approval = request.approval("a".into(), "s".into(), 1000, Duration::from_secs(600));
        assert_eq!((approval.summary.as_str(), approval.expires_at), ("rm -rf node_modules", 601_000));
        assert_eq!(approval.description.as_deref(), Some("Remove node_modules"));
        let answer = |decision| Answer { decision, message: None };
        let allow = decision(Some(&answer(ApprovalDecision::Allow)), &approval).unwrap();
        assert_eq!(allow["hookSpecificOutput"]["decision"], json!({"behavior": "allow"}));
        let always = decision(Some(&answer(ApprovalDecision::AllowAlways)), &approval).unwrap();
        assert_eq!(always["hookSpecificOutput"]["decision"]["updatedPermissions"][0]["type"], "addRules");
        let deny = decision(Some(&answer(ApprovalDecision::Deny)), &approval).unwrap();
        assert_eq!(deny["hookSpecificOutput"]["decision"]["behavior"], "deny");
        assert_eq!(decision(Some(&answer(ApprovalDecision::Terminal)), &approval), None);
        assert_eq!(decision(None, &approval), None);
    }
}
