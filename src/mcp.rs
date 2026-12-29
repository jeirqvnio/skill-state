//! Universal Stdio MCP JSON-RPC 2.0 server exposing `SKILL.state` to any MCP-compatible agent
//! (Antigravity / agy, Claude Code, Cursor, Codex CLI, Gemini CLI, Windsurf, OpenCode, Cline).
//!
//! Protocol: newline-delimited JSON-RPC 2.0 over stdin/stdout (MCP 2024-11-05 / 2025-03-26).

use std::io::{self, BufRead, Write};

use serde_json::{json, Value};

use crate::schema::parse_json_lenient;
use crate::store::{
    init_state, list_sessions, load_state_checked, patch_state, reset_state, resolve_session_key,
    rollback_state, validate_skill_dir,
};

pub fn run_stdio_server() -> Result<(), String> {
    let stdin = io::stdin();
    let stdout = io::stdout();
    let mut out = io::BufWriter::new(stdout.lock());

    for line_res in stdin.lock().lines() {
        let line = match line_res {
            Ok(l) => l,
            Err(_) => break,
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let req: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(e) => {
                let err_resp = json!({
                    "jsonrpc": "2.0",
                    "id": Value::Null,
                    "error": { "code": -32700, "message": format!("Parse error: {e}") }
                });
                write_frame(&mut out, &err_resp)?;
                continue;
            }
        };

        let id = req.get("id").cloned();
        let method = req.get("method").and_then(|m| m.as_str()).unwrap_or("");
        let params = req.get("params").cloned().unwrap_or_else(|| json!({}));

        if id.is_none() || method.starts_with("notifications/") {
            continue;
        }

        let resp = match method {
            "initialize" => {
                let proto = params
                    .get("protocolVersion")
                    .and_then(|v| v.as_str())
                    .unwrap_or("2025-03-26");
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "protocolVersion": proto,
                        "capabilities": {
                            "tools": { "listChanged": false }
                        },
                        "serverInfo": {
                            "name": "skill-state",
                            "version": env!("CARGO_PKG_VERSION")
                        }
                    }
                })
            }
            "ping" => json!({ "jsonrpc": "2.0", "id": id, "result": {} }),
            "tools/list" => json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": { "tools": tool_definitions() }
            }),
            "tools/call" => {
                let tool_name = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
                let args = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                let result = dispatch_tool(tool_name, &args);
                json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": result
                })
            }
            _ => json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": { "code": -32601, "message": format!("Method not found: {method}") }
            }),
        };

        write_frame(&mut out, &resp)?;
    }

    Ok(())
}

fn write_frame<W: Write>(out: &mut W, value: &Value) -> Result<(), String> {
    serde_json::to_writer(&mut *out, value).map_err(|e| e.to_string())?;
    out.write_all(b"\n").map_err(|e| e.to_string())?;
    out.flush().map_err(|e| e.to_string())
}

fn ok_text(val: Value) -> Value {
    let text = serde_json::to_string_pretty(&val).unwrap_or_else(|_| val.to_string());
    json!({
        "content": [{ "type": "text", "text": text }],
        "isError": false
    })
}

fn err_text(msg: impl Into<String>) -> Value {
    json!({
        "content": [{ "type": "text", "text": msg.into() }],
        "isError": true
    })
}

fn dispatch_tool(name: &str, args: &Value) -> Value {
    let session = resolve_session_key(args.get("session_key").and_then(|v| v.as_str()));
    match name {
        "skill_state_init" => {
            let skill_name = args
                .get("skill_name")
                .and_then(|v| v.as_str())
                .unwrap_or("custom-skill");
            let skill_dir = args.get("skill_dir").and_then(|v| v.as_str());
            let schema_override = args.get("schema").cloned();
            let initial_state = match args.get("initial_state") {
                Some(Value::String(s)) => match parse_json_lenient(s) {
                    Ok(v) => Some(v),
                    Err(e) => return err_text(format!("initial_state parse error: {e}")),
                },
                other => other.cloned(),
            };
            let max_bytes = args
                .get("max_state_bytes")
                .and_then(|v| v.as_u64())
                .map(|n| n as usize);

            match init_state(
                &session,
                skill_name,
                skill_dir,
                schema_override,
                initial_state,
                max_bytes,
            ) {
                Ok(rec) => ok_text(rec.summary_json()),
                Err(e) => err_text(e),
            }
        }
        "skill_state_patch" => {
            let patch_val = match args.get("patch") {
                Some(Value::String(s)) => match parse_json_lenient(s) {
                    Ok(v) => v,
                    Err(e) => return err_text(format!("patch parse error: {e}")),
                },
                Some(v) => v.clone(),
                None => return err_text("missing required argument `patch`"),
            };
            let note = args.get("note").and_then(|v| v.as_str());
            match patch_state(&session, &patch_val, note) {
                Ok((rec, diff)) => ok_text(json!({
                    "session_key": rec.session_key,
                    "rev": rec.rev,
                    "state_bytes": rec.state_bytes(),
                    "max_state_bytes": rec.max_state_bytes,
                    "approx_tokens": rec.approx_tokens(),
                    "diff": diff,
                    "state": rec.state
                })),
                Err(e) => err_text(e),
            }
        }
        "skill_state_get" => {
            let rec = match load_state_checked(&session) {
                Ok(Some(r)) => r,
                Ok(None) => {
                    return ok_text(json!({
                        "active": false,
                        "session_key": session,
                        "message": "No active SKILL.state for this session."
                    }));
                }
                Err(e) => return err_text(e),
            };
            if let Some(Value::Array(keys)) = args.get("keys") {
                let mut slice = serde_json::Map::new();
                if let Value::Object(obj) = &rec.state {
                    for k in keys.iter().filter_map(|x| x.as_str()) {
                        if let Some(v) = obj.get(k) {
                            slice.insert(k.to_string(), v.clone());
                        }
                    }
                }
                return ok_text(json!({
                    "active": true,
                    "session_key": rec.session_key,
                    "skill_name": rec.skill_name,
                    "rev": rec.rev,
                    "state_bytes": rec.state_bytes(),
                    "approx_tokens": rec.approx_tokens(),
                    "state": slice
                }));
            }
            let mut summary = rec.summary_json();
            if let Value::Object(ref mut m) = summary {
                m.insert("active".into(), Value::Bool(true));
            }
            ok_text(summary)
        }
        "skill_state_list" => ok_text(json!({
            "sessions": list_sessions()
        })),
        "skill_state_diff" => {
            let rec = match load_state_checked(&session) {
                Ok(Some(r)) => r,
                Ok(None) => {
                    return err_text(format!("no active SKILL.state for session '{session}'"));
                }
                Err(e) => return err_text(e),
            };
            let from_rev = args
                .get("from_rev")
                .and_then(|v| v.as_u64())
                .unwrap_or_else(|| rec.rev.saturating_sub(1).max(1));
            let Some(prev) = rec.history.iter().find(|h| h.rev == from_rev) else {
                return err_text(format!("revision {from_rev} not found in history"));
            };
            let diff = crate::schema::compute_diff(&prev.state, &rec.state);
            ok_text(json!({
                "session_key": rec.session_key,
                "from_rev": from_rev,
                "to_rev": rec.rev,
                "diff": diff
            }))
        }
        "skill_state_rollback" => {
            let Some(target_rev) = args.get("rev").and_then(|v| v.as_u64()) else {
                return err_text("missing required integer argument `rev`");
            };
            match rollback_state(&session, target_rev) {
                Ok(rec) => ok_text(rec.summary_json()),
                Err(e) => err_text(e),
            }
        }
        "skill_state_reset" => {
            let confirm = args
                .get("confirm")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            if !confirm {
                return err_text("pass confirm: true to reset active SKILL.state");
            }
            match reset_state(&session) {
                Ok(existed) => ok_text(json!({
                    "session_key": session,
                    "reset": true,
                    "existed": existed
                })),
                Err(e) => err_text(e),
            }
        }
        "skill_state_validate_skill" => {
            let Some(dir) = args.get("skill_dir").and_then(|v| v.as_str()) else {
                return err_text("missing required argument `skill_dir`");
            };
            ok_text(validate_skill_dir(dir))
        }
        _ => err_text(format!("unknown tool: {name}")),
    }
}

fn tool_definitions() -> Value {
    json!([
        {
            "name": "skill_state_init",
            "description": "Initialize an explicit, schema-validated SKILL.state execution state (Σ_0) for a long-horizon task. Reads state.schema.json from skill_dir if present, or uses inline schema / default schema.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_key": { "type": "string", "description": "Conversation ID or task slug (defaults to active session)." },
                    "skill_name": { "type": "string", "description": "Name of the active skill or workflow." },
                    "skill_dir": { "type": "string", "description": "Optional directory containing SKILL.md and state.schema.json." },
                    "schema": { "type": "object", "description": "Optional inline JSON Schema overriding state.schema.json." },
                    "initial_state": { "type": "object", "description": "Initial structured state Σ_0." },
                    "max_state_bytes": { "type": "integer", "description": "Hard upper bound on serialized state size in bytes (default 16384)." }
                },
                "required": ["skill_name"]
            }
        },
        {
            "name": "skill_state_patch",
            "description": "Apply a minimal, guarded merge patch ΔΣ_t to Σ_t -> Σ_{t+1}. Omitted keys are preserved; set a key to null to delete it; use {\"$append\": [...]} or {\"$remove\": [...]} for deduplicated list updates; use {\"$set\": value} to replace wholesale.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_key": { "type": "string", "description": "Conversation ID or task slug (defaults to active session)." },
                    "patch": { "type": "object", "description": "Minimal state delta ΔΣ_t to merge into Σ_t." },
                    "note": { "type": "string", "description": "Short 1-line note recording why this transition happened." }
                },
                "required": ["patch"]
            }
        },
        {
            "name": "skill_state_get",
            "description": "Read the current bounded SKILL.state execution state Σ_t (optionally filtered to specific top-level keys).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_key": { "type": "string" },
                    "keys": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Optional subset of top-level keys to project."
                    }
                }
            }
        },
        {
            "name": "skill_state_list",
            "description": "List all active persisted SKILL.state sessions with their revision, byte size, and goal_status.",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        },
        {
            "name": "skill_state_diff",
            "description": "Compute structural diff between an earlier revision and current Σ_t.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_key": { "type": "string" },
                    "from_rev": { "type": "integer", "description": "Revision number to diff from (defaults to rev - 1)." }
                }
            }
        },
        {
            "name": "skill_state_rollback",
            "description": "Roll back Σ_t to a previous revision from the bounded revision ring buffer.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_key": { "type": "string" },
                    "rev": { "type": "integer", "description": "Target revision number to restore." }
                },
                "required": ["rev"]
            }
        },
        {
            "name": "skill_state_reset",
            "description": "Delete the persisted SKILL.state for a session.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "session_key": { "type": "string" },
                    "confirm": { "type": "boolean" }
                },
                "required": ["confirm"]
            }
        },
        {
            "name": "skill_state_validate_skill",
            "description": "Validate that a skill directory conforms to the SKILL.state contract (SKILL.md + valid state.schema.json).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "skill_dir": { "type": "string", "description": "Path to the skill directory." }
                },
                "required": ["skill_dir"]
            }
        }
    ])
}
