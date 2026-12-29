//! `skill-state` — Universal native Rust runtime for the `SKILL.state` architecture
//! (arXiv:2608.26263) across AI coding agents.
//!
//! Subcommands:
//! - `skill-state mcp`
//! - `skill-state hook [--agent auto|agy|claude|gemini|cursor] <session-start|pre-invocation|before-prompt|stop>`
//! - `skill-state cli <init|patch|get|list|diff|rollback|reset|validate|render-prompt>`
//! - `skill-state install --agent <all|agy|claude|cursor|codex|gemini|windsurf|opencode> [--scope global|project] [--dry-run]`
//! - `skill-state doctor`
//! - `skill-state --version`

mod hooks;
mod install;
mod mcp;
mod schema;
mod store;

use std::env;
use std::process;

use serde_json::{json, Value};

use crate::schema::parse_json_lenient;
use crate::store::{
    init_state, list_sessions, load_state_checked, patch_state, render_bounded_prompt, reset_state,
    resolve_session_key, rollback_state, validate_skill_dir,
};

fn print_json(value: &Value) -> Result<(), String> {
    let text = serde_json::to_string_pretty(value).map_err(|e| format!("serialize error: {e}"))?;
    println!("{text}");
    Ok(())
}

fn parse_u64_flag(args: &[String], name: &str) -> Result<Option<u64>, String> {
    match flag_val(args, name) {
        Some(raw) => raw
            .parse::<u64>()
            .map(Some)
            .map_err(|_| format!("invalid integer for {name}: '{raw}'")),
        None => Ok(None),
    }
}

fn parse_usize_flag(args: &[String], name: &str) -> Result<Option<usize>, String> {
    match flag_val(args, name) {
        Some(raw) => raw
            .parse::<usize>()
            .map(Some)
            .map_err(|_| format!("invalid positive integer for {name}: '{raw}'")),
        None => Ok(None),
    }
}

fn print_usage() {
    eprintln!(
        "skill-state {} — Universal SKILL.state runtime (arXiv:2608.26263)\n\n\
         USAGE:\n\
           skill-state mcp\n\
           skill-state hook [--agent auto|agy|claude|gemini|cursor] <event>\n\
           skill-state cli <init|patch|get|list|diff|rollback|reset|validate|render-prompt> [flags]\n\
           skill-state install --agent <all|agy|claude|cursor|codex|gemini|windsurf|opencode> [--scope global|project] [--dry-run]\n\
           skill-state doctor\n\
           skill-state --version",
        env!("CARGO_PKG_VERSION")
    );
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let Some(cmd) = args.first().map(String::as_str) else {
        print_usage();
        process::exit(2);
    };

    match cmd {
        "-v" | "--version" | "version" => {
            println!("skill-state {}", env!("CARGO_PKG_VERSION"));
        }
        "-h" | "--help" | "help" => {
            print_usage();
        }
        "mcp" => {
            if let Err(e) = mcp::run_stdio_server() {
                eprintln!("skill-state mcp error: {e}");
                process::exit(1);
            }
        }
        "hook" => {
            let rest = &args[1..];
            let agent = flag_val(rest, "--agent");
            let event = positional_after_flags(rest).unwrap_or("");
            hooks::run_hook(agent, event);
        }
        "install" => {
            let rest = &args[1..];
            let agent = flag_val(rest, "--agent").unwrap_or("all");
            let scope = match install::Scope::parse(flag_val(rest, "--scope")) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("{e}");
                    process::exit(2);
                }
            };
            let dry_run = has_flag(rest, "--dry-run");
            let bin_override = flag_val(rest, "--bin");
            if let Err(e) = install::run_install(agent, scope, dry_run, bin_override) {
                eprintln!("install error: {e}");
                process::exit(1);
            }
        }
        "doctor" => {
            install::run_doctor();
        }
        "cli" => {
            if let Err(e) = run_cli(&args[1..]) {
                eprintln!("{e}");
                process::exit(1);
            }
        }
        _ => {
            eprintln!("Unknown subcommand: {cmd}");
            print_usage();
            process::exit(2);
        }
    }
}

fn has_flag(args: &[String], name: &str) -> bool {
    args.iter().any(|a| a == name)
}

fn flag_val<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    let mut i = 0;
    while i < args.len() {
        if args[i] == name {
            return args.get(i + 1).map(String::as_str);
        }
        i += 1;
    }
    None
}

fn positional_after_flags(args: &[String]) -> Option<&str> {
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--agent" {
            i += 2;
            continue;
        }
        if !args[i].starts_with("--") {
            return Some(args[i].as_str());
        }
        i += 1;
    }
    None
}

fn run_cli(args: &[String]) -> Result<(), String> {
    let Some(sub) = args.first().map(String::as_str) else {
        return Err(
            "Usage: skill-state cli <init|patch|get|list|diff|rollback|reset|validate|render-prompt>"
                .into(),
        );
    };
    let rest = &args[1..];
    let session = resolve_session_key(flag_val(rest, "--session"));

    match sub {
        "init" => {
            let skill = flag_val(rest, "--skill").unwrap_or("stateful-skill");
            let skill_dir = flag_val(rest, "--skill-dir");
            let schema_override = match flag_val(rest, "--schema-json") {
                Some(s) => Some(parse_json_lenient(s)?),
                None => None,
            };
            let initial_state = match flag_val(rest, "--initial-json") {
                Some(s) => Some(parse_json_lenient(s)?),
                None => None,
            };
            let max_bytes = parse_usize_flag(rest, "--max-bytes")?;
            let rec = init_state(
                &session,
                skill,
                skill_dir,
                schema_override,
                initial_state,
                max_bytes,
            )?;
            print_json(&rec.summary_json())
        }
        "patch" => {
            let patch_raw =
                flag_val(rest, "--patch-json").ok_or_else(|| "missing --patch-json".to_string())?;
            let patch_val = parse_json_lenient(patch_raw)?;
            let note = flag_val(rest, "--note");
            let (rec, diff) = patch_state(&session, &patch_val, note)?;
            print_json(&json!({
                "session_key": rec.session_key,
                "rev": rec.rev,
                "state_bytes": rec.state_bytes(),
                "approx_tokens": rec.approx_tokens(),
                "diff": diff,
                "state": rec.state,
            }))
        }
        "get" => {
            let Some(rec) = load_state_checked(&session)? else {
                return print_json(&json!({"active": false, "session_key": session}));
            };
            let mut out = rec.summary_json();
            if let Value::Object(ref mut m) = out {
                m.insert("active".into(), Value::Bool(true));
            }
            print_json(&out)
        }
        "list" => print_json(&json!({"sessions": list_sessions()})),
        "diff" => {
            let rec = load_state_checked(&session)?
                .ok_or_else(|| format!("no active SKILL.state for session '{session}'"))?;
            let from_rev = parse_u64_flag(rest, "--from-rev")?
                .unwrap_or_else(|| rec.rev.saturating_sub(1).max(1));
            let prev = rec
                .history
                .iter()
                .find(|h| h.rev == from_rev)
                .ok_or_else(|| format!("revision {from_rev} not found"))?;
            let diff = crate::schema::compute_diff(&prev.state, &rec.state);
            print_json(&json!({
                "session_key": rec.session_key,
                "from_rev": from_rev,
                "to_rev": rec.rev,
                "diff": diff,
            }))
        }
        "rollback" => {
            let rev = parse_u64_flag(rest, "--rev")?
                .ok_or_else(|| "missing integer --rev".to_string())?;
            let rec = rollback_state(&session, rev)?;
            print_json(&rec.summary_json())
        }
        "reset" => {
            let existed = reset_state(&session)?;
            print_json(&json!({"session_key": session, "reset": true, "existed": existed}))
        }
        "validate" => {
            let dir =
                flag_val(rest, "--skill-dir").ok_or_else(|| "missing --skill-dir".to_string())?;
            let report = validate_skill_dir(dir);
            print_json(&report)?;
            if report.get("valid").and_then(|v| v.as_bool()) == Some(true) {
                Ok(())
            } else {
                Err("skill validation failed".into())
            }
        }
        "render-prompt" => {
            let skill_md =
                flag_val(rest, "--skill-md").ok_or_else(|| "missing --skill-md".to_string())?;
            let obs = flag_val(rest, "--observation").unwrap_or("(initial step)");
            let step = parse_u64_flag(rest, "--step")?.unwrap_or(1);
            let prompt = render_bounded_prompt(skill_md, &session, obs, step)?;
            print!("{prompt}");
            Ok(())
        }
        _ => Err(format!("unknown cli subcommand: {sub}")),
    }
}
