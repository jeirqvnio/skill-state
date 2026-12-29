//! Multi-agent lifecycle hook adapters (`agy`, `claude`, `gemini`, `cursor`, `auto`).
//!
//! Normalizes each agent's hook stdin/stdout wire contract around the same Rust State Engine:
//! - **Antigravity (`agy`)**: camelCase protojson (`SessionStart`, `PreInvocation`, `Stop`).
//! - **Claude Code (`claude`)**: snake_case JSON (`SessionStart`, `UserPromptSubmit`, `Stop`).
//! - **Gemini CLI (`gemini`)**: snake_case JSON (`SessionStart`, `BeforeAgent`, `AfterAgent`).
//! - **Cursor (`cursor`)**: snake_case JSON (`sessionStart`, `beforeSubmitPrompt`, `stop`).

use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::store::{data_dir, load_state, sanitize_key, write_atomic, StateRecord};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HookAgent {
    Agy,
    Claude,
    Gemini,
    Cursor,
}

impl HookAgent {
    pub fn parse(raw: Option<&str>, payload: &Value) -> Self {
        match raw.map(|s| s.to_ascii_lowercase()).as_deref() {
            Some("agy" | "antigravity") => return Self::Agy,
            Some("claude" | "claude-code") => return Self::Claude,
            Some("gemini" | "gemini-cli") => return Self::Gemini,
            Some("cursor") => return Self::Cursor,
            _ => {}
        }
        // Auto-detect from stdin payload keys
        if payload.get("conversationId").is_some() || payload.get("hookEventName").is_some() {
            Self::Agy
        } else if payload.get("conversation_id").is_some() {
            Self::Cursor
        } else if payload.get("hook_event_name").and_then(|v| v.as_str()) == Some("BeforeAgent")
            || payload.get("hook_event_name").and_then(|v| v.as_str()) == Some("AfterAgent")
        {
            Self::Gemini
        } else {
            Self::Claude
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
struct HookCursor {
    last_rev: u64,
    last_turn_steps: u64,
}

fn read_stdin_json() -> Value {
    let mut buf = String::new();
    let _ = io::stdin().read_to_string(&mut buf);
    serde_json::from_str(&buf).unwrap_or_else(|_| json!({}))
}

fn emit(v: Value) {
    println!(
        "{}",
        serde_json::to_string(&v).unwrap_or_else(|_| "{}".into())
    );
}

fn extract_session_id(payload: &Value) -> String {
    for key in [
        "conversationId",
        "session_id",
        "conversation_id",
        "sessionId",
    ] {
        if let Some(s) = payload.get(key).and_then(|v| v.as_str()) {
            let t = s.trim();
            if !t.is_empty() {
                return t.to_string();
            }
        }
    }
    String::new()
}

fn cursor_path(payload: &Value, session_id: &str) -> PathBuf {
    if let Some(art) = payload
        .get("artifactDirectoryPath")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
    {
        return PathBuf::from(art).join("scratch").join(format!(
            ".skill_state_hook_{}.json",
            sanitize_key(session_id)
        ));
    }
    data_dir()
        .join(".cursors")
        .join(format!("{}.json", sanitize_key(session_id)))
}

fn load_cursor(path: &Path) -> HookCursor {
    fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_cursor(path: &Path, cur: &HookCursor) {
    if let Ok(bytes) = serde_json::to_vec(cur) {
        let _ = write_atomic(path, &bytes);
    }
}

fn format_state_injection(rec: &StateRecord) -> String {
    let compact = serde_json::to_string(&rec.state).unwrap_or_else(|_| "{}".into());
    format!(
        "[SKILL.state active | skill={} | rev={} | {}/{}B (~{} tok)]\n\
         Authoritative execution state Σ_t:\n\
         ```json\n{}\n```\n\
         Project durable findings via `skill_state_patch` (omit unchanged keys; use `null` to delete stale keys).",
        rec.skill_name,
        rec.rev,
        rec.state_bytes(),
        rec.max_state_bytes,
        rec.approx_tokens(),
        compact
    )
}

fn format_inject_response(agent: HookAgent, event: &str, text: String) -> Value {
    match agent {
        HookAgent::Agy => json!({
            "injectSteps": [{
                "systemMessage": { "systemMessage": text }
            }]
        }),
        HookAgent::Claude => {
            let hook_name = match event {
                "session-start" => "SessionStart",
                _ => "UserPromptSubmit",
            };
            json!({
                "hookSpecificOutput": {
                    "hookEventName": hook_name,
                    "additionalContext": text
                }
            })
        }
        HookAgent::Gemini => {
            let hook_name = match event {
                "session-start" => "SessionStart",
                _ => "BeforeAgent",
            };
            json!({
                "hookSpecificOutput": {
                    "hookEventName": hook_name,
                    "additionalContext": text
                }
            })
        }
        HookAgent::Cursor => json!({
            "additional_context": text
        }),
    }
}

fn format_stop_continue(agent: HookAgent, reason: String) -> Value {
    match agent {
        HookAgent::Agy => json!({
            "decision": "continue",
            "reason": reason
        }),
        HookAgent::Claude => json!({
            "decision": "block",
            "reason": reason
        }),
        HookAgent::Gemini => json!({
            "decision": "deny",
            "reason": reason
        }),
        HookAgent::Cursor => json!({
            "followup_message": reason
        }),
    }
}

pub fn handle_hook_payload(agent_flag: Option<&str>, event: &str, payload: &Value) -> Value {
    let agent = HookAgent::parse(agent_flag, payload);
    let session_id = extract_session_id(payload);
    if session_id.is_empty() {
        return json!({});
    }

    match event {
        "session-start" => {
            let Some(rec) = load_state(&session_id) else {
                return json!({});
            };
            let cp = cursor_path(payload, &session_id);
            save_cursor(
                &cp,
                &HookCursor {
                    last_rev: rec.rev,
                    last_turn_steps: 0,
                },
            );
            format_inject_response(agent, event, format_state_injection(&rec))
        }
        "pre-invocation" | "before-prompt" | "before-agent" => {
            let Some(rec) = load_state(&session_id) else {
                return json!({});
            };
            let inv_num = payload
                .get("invocationNum")
                .and_then(|v| v.as_u64())
                .unwrap_or(0);
            let initial_steps = payload
                .get("initialNumSteps")
                .and_then(|v| v.as_u64())
                .unwrap_or(0);

            let cp = cursor_path(payload, &session_id);
            let prev = load_cursor(&cp);

            // Idempotent cadence:
            // - For agy (fires before every LLM call inside a turn): inject on new turn OR changed rev.
            // - For per-prompt agents (Claude/Gemini/Cursor): inject once per changed rev or new prompt.
            let should_inject = match agent {
                HookAgent::Agy => {
                    let new_turn = inv_num == 0 && initial_steps != prev.last_turn_steps;
                    let state_changed = rec.rev != prev.last_rev;
                    new_turn || state_changed
                }
                HookAgent::Claude | HookAgent::Gemini | HookAgent::Cursor => {
                    rec.rev != prev.last_rev || prev.last_rev == 0
                }
            };

            if !should_inject {
                return json!({});
            }

            save_cursor(
                &cp,
                &HookCursor {
                    last_rev: rec.rev,
                    last_turn_steps: initial_steps,
                },
            );
            format_inject_response(agent, event, format_state_injection(&rec))
        }
        "stop" | "after-agent" => {
            let already_continuing = payload
                .get("continuationActive")
                .or_else(|| payload.get("stop_hook_active"))
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            if already_continuing {
                return json!({});
            }
            if agent == HookAgent::Agy {
                let reason = payload
                    .get("terminationReason")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                if reason != "NO_TOOL_CALL" {
                    return json!({});
                }
            }
            let Some(rec) = load_state(&session_id) else {
                return json!({});
            };
            let strict = rec
                .state
                .get("strict_goal_gate")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let status = rec
                .state
                .get("goal_status")
                .and_then(|v| v.as_str())
                .unwrap_or("done");

            if strict && !matches!(status, "done" | "blocked" | "aborted") {
                let msg = format!(
                    "SKILL.state strict_goal_gate is active and goal_status is still '{status}' (rev={}). Finish remaining pending_actions and patch goal_status to 'done' (or 'blocked' if user input is needed).",
                    rec.rev
                );
                format_stop_continue(agent, msg)
            } else {
                json!({})
            }
        }
        _ => json!({}),
    }
}

pub fn run_hook(agent_flag: Option<&str>, event: &str) {
    let payload = read_stdin_json();
    emit(handle_hook_payload(agent_flag, event, &payload));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{init_state, reset_state};

    #[test]
    fn hooks_adapt_output_format_across_agents() {
        let _guard = crate::store::TEST_ENV_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let dir =
            std::env::temp_dir().join(format!("skill_state_hook_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        std::env::set_var("SKILL_STATE_DIR", &dir);

        let _ = init_state(
            "sess-multi",
            "audit",
            None,
            None,
            Some(json!({"goal_status": "in_progress", "strict_goal_gate": true})),
            None,
        )
        .unwrap();

        // Antigravity (agy) Stop gate
        let agy_stop = handle_hook_payload(
            Some("agy"),
            "stop",
            &json!({"conversationId": "sess-multi", "terminationReason": "NO_TOOL_CALL", "continuationActive": false}),
        );
        assert_eq!(agy_stop["decision"], "continue");

        // Claude Code Stop gate
        let claude_stop = handle_hook_payload(
            Some("claude"),
            "stop",
            &json!({"session_id": "sess-multi", "stop_hook_active": false}),
        );
        assert_eq!(claude_stop["decision"], "block");

        // Claude Code Pre-prompt injection
        let claude_pre = handle_hook_payload(
            Some("claude"),
            "before-prompt",
            &json!({"session_id": "sess-multi"}),
        );
        assert!(claude_pre["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .unwrap()
            .contains("SKILL.state active"));

        // Cursor Stop gate
        let cursor_stop = handle_hook_payload(
            Some("cursor"),
            "stop",
            &json!({"conversation_id": "sess-multi"}),
        );
        assert!(cursor_stop["followup_message"]
            .as_str()
            .unwrap()
            .contains("strict_goal_gate"));

        let _ = reset_state("sess-multi");
        let _ = fs::remove_dir_all(&dir);
    }
}
