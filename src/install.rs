//! Universal non-destructive installer & diagnostics (`skill-state install` / `skill-state doctor`).
//!
//! Configures `skill-state` cleanly across all major AI coding agents:
//! - Antigravity (`agy`) — full native plugin (`plugin.json`, `mcp_config.json`, `hooks.json`, `rules/AGENTS.md`, `skills/skill-state/`)
//! - Claude Code (`claude`) — MCP server + lifecycle hooks (`settings.json` / `.mcp.json`) + skill
//! - Cursor (`cursor`) — MCP server (`mcp.json`) + always-on rule (`.cursor/rules/skill-state.mdc`)
//! - Codex CLI (`codex`) — `[mcp_servers.skill-state]` in `config.toml` + skill in `.agents/skills/skill-state/`
//! - Gemini CLI (`gemini`) — MCP server + hooks in `settings.json`
//! - Windsurf (`windsurf`) — MCP server in `mcp_config.json`
//! - OpenCode (`opencode`) — MCP server in `opencode.json`

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{json, Map, Value};

use crate::store::{data_dir, home_dir, write_atomic};

const EMBED_AGENTS_MD: &str = r#"---
description: SKILL.state protocol for bounded, schema-validated execution state across long-horizon skills.
---

# SKILL.state Protocol

When executing a stateful skill (any skill directory containing `state.schema.json`) or a long-horizon multi-step task:

1. **Initialize once (`skill_state_init`)**: Pass `session_key` (conversation/session ID), `skill_name`, and `skill_dir` so `state.schema.json` is enforced automatically.
2. **Project durable facts immediately (`skill_state_patch`)**: Treat Σ_t as authoritative working memory rather than relying on a growing chat transcript. Emit a **minimal state patch** ΔΣ_t after each meaningful observation:
   - **Omit unchanged keys** — preserved in-place.
   - **Delete obsolete keys with `null`** (RFC 7396 semantics) to stay within `max_state_bytes`.
   - **Update lists safely** with `{"$append": [...]}` (deduplicated), `{"$remove": [...]}`, or `{"$set": [...]}`.
3. **Use true O(1) bounded steps for long horizons**: For extended workflows (>8 rounds of tool calls or repo-wide migrations), execute through the `skill-state` bounded runner (`run_stateful_skill_agy.py` or `run_stateful_skill_cli.py`) so every step receives strictly `A_t = (P, Σ_t, O_t)` and physically discards prior reasoning traces `R_t`.
4. **Close the goal cleanly**: When `strict_goal_gate: true` is active, patch `goal_status` to `"done"` (or `"blocked"` with `blockers` populated) before ending the turn.
"#;

const EMBED_SKILL_MD: &str = include_str!("../skills/skill-state/SKILL.md");
const EMBED_SCHEMA: &str = include_str!("../skills/skill-state/state.schema.json");
const EMBED_AGY_RUNNER: &str =
    include_str!("../skills/skill-state/scripts/run_stateful_skill_agy.py");
const EMBED_CLI_RUNNER: &str =
    include_str!("../skills/skill-state/scripts/run_stateful_skill_cli.py");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Global,
    Project,
}

impl Scope {
    pub fn parse(s: Option<&str>) -> Result<Self, String> {
        match s.unwrap_or("global").to_ascii_lowercase().as_str() {
            "global" | "user" => Ok(Self::Global),
            "project" | "local" | "workspace" => Ok(Self::Project),
            other => Err(format!(
                "invalid --scope '{other}' (expected global|project)"
            )),
        }
    }
}

pub fn resolve_binary_path(override_bin: Option<&str>) -> String {
    if let Some(b) = override_bin {
        return b.to_string();
    }
    env::current_exe()
        .ok()
        .and_then(|p| p.canonicalize().ok().or(Some(p)))
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| "skill-state".into())
}

pub fn run_install(
    agent: &str,
    scope: Scope,
    dry_run: bool,
    bin_override: Option<&str>,
) -> Result<(), String> {
    let bin = resolve_binary_path(bin_override);
    let targets: Vec<&str> = match agent.to_ascii_lowercase().as_str() {
        "all" => detect_installed_agents(),
        "agy" | "antigravity" => vec!["agy"],
        "claude" | "claude-code" => vec!["claude"],
        "cursor" => vec!["cursor"],
        "codex" => vec!["codex"],
        "gemini" | "gemini-cli" => vec!["gemini"],
        "windsurf" => vec!["windsurf"],
        "opencode" => vec!["opencode"],
        other => {
            return Err(format!(
                "unknown --agent '{other}' (supported: all, agy, claude, cursor, codex, gemini, windsurf, opencode)"
            ))
        }
    };

    if targets.is_empty() {
        println!("No agent config directories detected automatically.");
        println!("Specify one explicitly, e.g.: skill-state install --agent agy");
        return Ok(());
    }

    let mut actions: Vec<String> = Vec::new();
    for target in targets {
        match target {
            "agy" => install_agy(&bin, scope, dry_run, &mut actions)?,
            "claude" => install_claude(&bin, scope, dry_run, &mut actions)?,
            "cursor" => install_cursor(&bin, scope, dry_run, &mut actions)?,
            "codex" => install_codex(&bin, scope, dry_run, &mut actions)?,
            "gemini" => install_gemini(&bin, scope, dry_run, &mut actions)?,
            "windsurf" => install_windsurf(&bin, dry_run, &mut actions)?,
            "opencode" => install_opencode(&bin, scope, dry_run, &mut actions)?,
            _ => {}
        }
    }

    let header = if dry_run {
        "Dry run — planned changes:"
    } else {
        "Installed SKILL.state successfully:"
    };
    println!("{header}");
    for a in actions {
        println!("  - {a}");
    }
    Ok(())
}

fn detect_installed_agents() -> Vec<&'static str> {
    let h = home_dir();
    let mut found = Vec::new();
    if h.join(".gemini/config").exists() || h.join(".gemini/antigravity-cli").exists() {
        found.push("agy");
    }
    if h.join(".claude").exists() {
        found.push("claude");
    }
    if h.join(".cursor").exists() {
        found.push("cursor");
    }
    if h.join(".codex").exists() {
        found.push("codex");
    }
    if h.join(".gemini/settings.json").exists() {
        found.push("gemini");
    }
    if h.join(".codeium/windsurf").exists() {
        found.push("windsurf");
    }
    if h.join(".config/opencode").exists() {
        found.push("opencode");
    }
    found
}

fn write_or_plan(
    path: &Path,
    bytes: &[u8],
    dry_run: bool,
    actions: &mut Vec<String>,
    label: &str,
) -> Result<(), String> {
    actions.push(format!("{label}: {}", path.display()));
    if !dry_run {
        write_atomic(path, bytes)?;
    }
    Ok(())
}

fn install_skill_bundle(
    skill_root: &Path,
    dry_run: bool,
    actions: &mut Vec<String>,
) -> Result<(), String> {
    write_or_plan(
        &skill_root.join("SKILL.md"),
        EMBED_SKILL_MD.as_bytes(),
        dry_run,
        actions,
        "skill",
    )?;
    write_or_plan(
        &skill_root.join("state.schema.json"),
        EMBED_SCHEMA.as_bytes(),
        dry_run,
        actions,
        "schema",
    )?;
    write_or_plan(
        &skill_root.join("scripts/run_stateful_skill_agy.py"),
        EMBED_AGY_RUNNER.as_bytes(),
        dry_run,
        actions,
        "agy O(1) runner",
    )?;
    write_or_plan(
        &skill_root.join("scripts/run_stateful_skill_cli.py"),
        EMBED_CLI_RUNNER.as_bytes(),
        dry_run,
        actions,
        "CLI O(1) runner",
    )?;
    Ok(())
}

/// Non-destructively merges into an existing JSON config file.
/// Refuses to overwrite an existing file if it cannot be read or contains malformed JSON.
fn merge_json_file(
    path: &Path,
    dry_run: bool,
    actions: &mut Vec<String>,
    label: &str,
    mutate: impl FnOnce(&mut Map<String, Value>),
) -> Result<(), String> {
    let mut root: Map<String, Value> = match fs::read_to_string(path) {
        Ok(raw) if raw.trim().is_empty() => Map::new(),
        Ok(raw) => match serde_json::from_str::<Value>(&raw) {
            Ok(Value::Object(map)) => map,
            Ok(_) => {
                return Err(format!(
                    "refusing to overwrite {}: top-level JSON value is not an object",
                    path.display()
                ))
            }
            Err(e) => {
                return Err(format!(
                    "refusing to overwrite existing malformed JSON at {}: {e}",
                    path.display()
                ))
            }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Map::new(),
        Err(e) => return Err(format!("failed reading {}: {e}", path.display())),
    };
    mutate(&mut root);
    let bytes = serde_json::to_vec_pretty(&Value::Object(root)).map_err(|e| e.to_string())?;
    write_or_plan(path, &bytes, dry_run, actions, label)
}

fn upsert_mcp_server(root: &mut Map<String, Value>, key: &str, bin: &str) {
    let servers = root
        .entry(key.to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    if let Value::Object(map) = servers {
        map.insert(
            "skill-state".into(),
            json!({
                "command": bin,
                "args": ["mcp"]
            }),
        );
    }
}

fn install_agy(
    bin: &str,
    scope: Scope,
    dry_run: bool,
    actions: &mut Vec<String>,
) -> Result<(), String> {
    let plugin_root = match scope {
        Scope::Global => home_dir().join(".gemini/config/plugins/skill-state"),
        Scope::Project => PathBuf::from(".agents/plugins/skill-state"),
    };

    let manifest = serde_json::to_vec_pretty(&json!({
        "name": "skill-state",
        "version": env!("CARGO_PKG_VERSION"),
        "description": "Universal native Rust SKILL.state runtime (arXiv:2608.26263): MCP server, lifecycle hooks, and O(1) bounded runner."
    }))
    .map_err(|e| format!("serialize manifest failed: {e}"))?;
    write_or_plan(
        &plugin_root.join("plugin.json"),
        &manifest,
        dry_run,
        actions,
        "[agy] plugin",
    )?;

    let mcp = serde_json::to_vec_pretty(&json!({
        "mcpServers": {
            "skill-state": {
                "command": bin,
                "args": ["mcp"]
            }
        }
    }))
    .map_err(|e| format!("serialize mcp_config failed: {e}"))?;
    write_or_plan(
        &plugin_root.join("mcp_config.json"),
        &mcp,
        dry_run,
        actions,
        "[agy] MCP",
    )?;

    let hooks = serde_json::to_vec_pretty(&json!({
        "skill-state-lifecycle": {
            "SessionStart": [{
                "type": "command",
                "command": format!("\"{bin}\" hook --agent agy session-start"),
                "timeout": 5
            }],
            "PreInvocation": [{
                "type": "command",
                "command": format!("\"{bin}\" hook --agent agy pre-invocation"),
                "timeout": 5
            }],
            "Stop": [{
                "type": "command",
                "command": format!("\"{bin}\" hook --agent agy stop"),
                "timeout": 5
            }]
        }
    }))
    .map_err(|e| format!("serialize hooks.json failed: {e}"))?;
    write_or_plan(
        &plugin_root.join("hooks.json"),
        &hooks,
        dry_run,
        actions,
        "[agy] hooks",
    )?;

    write_or_plan(
        &plugin_root.join("rules/AGENTS.md"),
        EMBED_AGENTS_MD.as_bytes(),
        dry_run,
        actions,
        "[agy] rule",
    )?;
    install_skill_bundle(&plugin_root.join("skills/skill-state"), dry_run, actions)?;
    Ok(())
}

fn install_claude(
    bin: &str,
    scope: Scope,
    dry_run: bool,
    actions: &mut Vec<String>,
) -> Result<(), String> {
    let (mcp_path, settings_path, skill_dir) = match scope {
        Scope::Global => (
            home_dir().join(".claude.json"),
            home_dir().join(".claude/settings.json"),
            home_dir().join(".claude/skills/skill-state"),
        ),
        Scope::Project => (
            PathBuf::from(".mcp.json"),
            PathBuf::from(".claude/settings.json"),
            PathBuf::from(".claude/skills/skill-state"),
        ),
    };

    merge_json_file(&mcp_path, dry_run, actions, "[claude] MCP", |root| {
        upsert_mcp_server(root, "mcpServers", bin);
    })?;

    merge_json_file(&settings_path, dry_run, actions, "[claude] hooks", |root| {
        let hooks = root
            .entry("hooks")
            .or_insert_with(|| Value::Object(Map::new()));
        if let Value::Object(hmap) = hooks {
            for (ev_name, subcmd) in [
                ("SessionStart", "session-start"),
                ("UserPromptSubmit", "before-prompt"),
                ("Stop", "stop"),
            ] {
                let cmd = format!("\"{bin}\" hook --agent claude {subcmd}");
                let entry = json!({
                    "hooks": [{
                        "type": "command",
                        "command": cmd,
                        "timeout": 5
                    }]
                });
                let list = hmap
                    .entry(ev_name)
                    .or_insert_with(|| Value::Array(Vec::new()));
                if let Value::Array(arr) = list {
                    let exists = arr
                        .iter()
                        .any(|item| item.to_string().contains("skill-state"));
                    if !exists {
                        arr.push(entry);
                    }
                }
            }
        }
    })?;

    install_skill_bundle(&skill_dir, dry_run, actions)?;
    Ok(())
}

fn install_cursor(
    bin: &str,
    scope: Scope,
    dry_run: bool,
    actions: &mut Vec<String>,
) -> Result<(), String> {
    let (mcp_path, rule_path) = match scope {
        Scope::Global => (
            home_dir().join(".cursor/mcp.json"),
            home_dir().join(".cursor/rules/skill-state.mdc"),
        ),
        Scope::Project => (
            PathBuf::from(".cursor/mcp.json"),
            PathBuf::from(".cursor/rules/skill-state.mdc"),
        ),
    };

    merge_json_file(&mcp_path, dry_run, actions, "[cursor] MCP", |root| {
        upsert_mcp_server(root, "mcpServers", bin);
    })?;

    let mdc = format!(
        "---\ndescription: SKILL.state bounded execution state protocol\nalwaysApply: true\n---\n\n{EMBED_AGENTS_MD}"
    );
    write_or_plan(
        &rule_path,
        mdc.as_bytes(),
        dry_run,
        actions,
        "[cursor] rule",
    )?;
    Ok(())
}

fn install_codex(
    bin: &str,
    scope: Scope,
    dry_run: bool,
    actions: &mut Vec<String>,
) -> Result<(), String> {
    let (toml_path, skill_dir) = match scope {
        Scope::Global => (
            home_dir().join(".codex/config.toml"),
            home_dir().join(".agents/skills/skill-state"),
        ),
        Scope::Project => (
            PathBuf::from(".codex/config.toml"),
            PathBuf::from(".agents/skills/skill-state"),
        ),
    };

    let existing = match fs::read_to_string(&toml_path) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("failed reading {}: {e}", toml_path.display())),
    };
    if !existing.contains("[mcp_servers.skill-state]") {
        let mut updated = existing;
        if !updated.is_empty() && !updated.ends_with('\n') {
            updated.push('\n');
        }
        updated.push_str(&format!(
            "\n[mcp_servers.skill-state]\ncommand = \"{}\"\nargs = [\"mcp\"]\n",
            bin.replace('\\', "\\\\")
        ));
        write_or_plan(
            &toml_path,
            updated.as_bytes(),
            dry_run,
            actions,
            "[codex] MCP config.toml",
        )?;
    } else {
        actions.push(format!(
            "[codex] already configured: {}",
            toml_path.display()
        ));
    }

    install_skill_bundle(&skill_dir, dry_run, actions)?;
    Ok(())
}

fn install_gemini(
    bin: &str,
    scope: Scope,
    dry_run: bool,
    actions: &mut Vec<String>,
) -> Result<(), String> {
    let settings_path = match scope {
        Scope::Global => home_dir().join(".gemini/settings.json"),
        Scope::Project => PathBuf::from(".gemini/settings.json"),
    };

    merge_json_file(
        &settings_path,
        dry_run,
        actions,
        "[gemini-cli] MCP",
        |root| {
            upsert_mcp_server(root, "mcpServers", bin);
        },
    )?;
    Ok(())
}

fn install_windsurf(bin: &str, dry_run: bool, actions: &mut Vec<String>) -> Result<(), String> {
    let path = home_dir().join(".codeium/windsurf/mcp_config.json");
    merge_json_file(&path, dry_run, actions, "[windsurf] MCP", |root| {
        upsert_mcp_server(root, "mcpServers", bin);
    })
}

fn install_opencode(
    bin: &str,
    scope: Scope,
    dry_run: bool,
    actions: &mut Vec<String>,
) -> Result<(), String> {
    let path = match scope {
        Scope::Global => home_dir().join(".config/opencode/opencode.json"),
        Scope::Project => PathBuf::from("opencode.json"),
    };
    merge_json_file(&path, dry_run, actions, "[opencode] MCP", |root| {
        let mcp = root
            .entry("mcp")
            .or_insert_with(|| Value::Object(Map::new()));
        if let Value::Object(map) = mcp {
            map.insert(
                "skill-state".into(),
                json!({
                    "type": "local",
                    "command": [bin, "mcp"],
                    "enabled": true
                }),
            );
        }
    })
}

/// Prints a concise health/installation report without leaking secrets or sensitive values.
pub fn run_doctor() {
    let h = home_dir();
    let checks: &[(&str, PathBuf)] = &[
        (
            "Antigravity (agy)",
            h.join(".gemini/config/plugins/skill-state/plugin.json"),
        ),
        ("Claude Code", h.join(".claude/settings.json")),
        ("Cursor", h.join(".cursor/mcp.json")),
        ("Codex CLI", h.join(".codex/config.toml")),
        ("Gemini CLI", h.join(".gemini/settings.json")),
        ("Windsurf", h.join(".codeium/windsurf/mcp_config.json")),
        ("OpenCode", h.join(".config/opencode/opencode.json")),
    ];

    let mut agents_report = Map::new();
    for (name, path) in checks {
        let configured = fs::read_to_string(path)
            .map(|s| s.contains("skill-state"))
            .unwrap_or(false);
        agents_report.insert(
            (*name).into(),
            json!({
                "configured": configured,
                "config_exists": path.exists()
            }),
        );
    }

    let report = json!({
        "version": env!("CARGO_PKG_VERSION"),
        "data_dir_exists": data_dir().exists(),
        "active_sessions": crate::store::list_sessions().len(),
        "agents": agents_report
    });
    if let Ok(text) = serde_json::to_string_pretty(&report) {
        println!("{text}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_json_file_refuses_to_overwrite_malformed_json() {
        let dir =
            std::env::temp_dir().join(format!("skill_state_install_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let cfg = dir.join("settings.json");
        write_atomic(&cfg, b"{ broken json").unwrap();

        let mut actions = Vec::new();
        let err = merge_json_file(&cfg, false, &mut actions, "test", |m| {
            m.insert("k".into(), json!(1));
        })
        .unwrap_err();
        assert!(err.contains("refusing to overwrite"));
        assert_eq!(fs::read_to_string(&cfg).unwrap(), "{ broken json");
        let _ = fs::remove_dir_all(&dir);
    }
}
