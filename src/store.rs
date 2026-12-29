//! Atomic persistent storage and bounded revision ring-buffer for `SKILL.state`.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::schema::{apply_merge_patch, compute_diff, default_schema, validate_against_schema};

pub const DEFAULT_MAX_STATE_BYTES: usize = 16_384;
const MAX_HISTORY_REVS: usize = 32;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StateRevision {
    pub rev: u64,
    pub ts_ms: u64,
    pub note: String,
    pub state: Value,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StateRecord {
    pub session_key: String,
    pub skill_name: String,
    pub skill_path: Option<String>,
    pub rev: u64,
    pub max_state_bytes: usize,
    pub updated_at_ms: u64,
    pub schema: Value,
    pub state: Value,
    #[serde(default)]
    pub history: Vec<StateRevision>,
}

impl StateRecord {
    pub fn state_bytes(&self) -> usize {
        serde_json::to_vec(&self.state)
            .map(|v| v.len())
            .unwrap_or(0)
    }

    pub fn approx_tokens(&self) -> usize {
        self.state_bytes().div_ceil(4)
    }

    pub fn summary_json(&self) -> Value {
        serde_json::json!({
            "session_key": self.session_key,
            "skill_name": self.skill_name,
            "skill_path": self.skill_path,
            "rev": self.rev,
            "state_bytes": self.state_bytes(),
            "max_state_bytes": self.max_state_bytes,
            "approx_tokens": self.approx_tokens(),
            "updated_at_ms": self.updated_at_ms,
            "state": self.state,
        })
    }
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Resolves the universal storage directory for `SKILL.state` files.
/// Priority: `SKILL_STATE_DIR` > `PLUGIN_DATA/states` > `XDG_STATE_HOME/skill-state` > `~/.skill-state/states`.
pub fn data_dir() -> PathBuf {
    if let Ok(p) = std::env::var("SKILL_STATE_DIR") {
        if !p.trim().is_empty() {
            return PathBuf::from(p);
        }
    }
    if let Ok(p) = std::env::var("PLUGIN_DATA") {
        if !p.trim().is_empty() {
            return PathBuf::from(p).join("states");
        }
    }
    if let Ok(p) = std::env::var("XDG_STATE_HOME") {
        if !p.trim().is_empty() {
            return PathBuf::from(p).join("skill-state").join("states");
        }
    }
    home_dir().join(".skill-state").join("states")
}

/// Sanitizes a session/conversation key into a safe filename stem.
pub fn sanitize_key(key: &str) -> String {
    let cleaned: String = key
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .take(96)
        .collect();
    if cleaned.is_empty() {
        "default".into()
    } else {
        cleaned
    }
}

pub fn state_file_path(session_key: &str) -> PathBuf {
    data_dir().join(format!("{}.json", sanitize_key(session_key)))
}

fn active_key_path() -> PathBuf {
    data_dir().join(".active_session")
}

pub fn resolve_session_key(explicit: Option<&str>) -> String {
    if let Some(k) = explicit.map(str::trim).filter(|s| !s.is_empty()) {
        return sanitize_key(k);
    }
    if let Ok(k) = std::env::var("SKILL_STATE_SESSION") {
        if !k.trim().is_empty() {
            return sanitize_key(&k);
        }
    }
    if let Ok(saved) = fs::read_to_string(active_key_path()) {
        let t = saved.trim();
        if !t.is_empty() {
            return sanitize_key(t);
        }
    }
    "default".into()
}

pub fn set_active_session_key(key: &str) {
    let _ = write_atomic(&active_key_path(), key.as_bytes());
}

pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create_dir_all failed: {e}"))?;
    }
    let tmp = path.with_extension(format!("tmp.{}.{}", std::process::id(), now_ms()));
    fs::write(&tmp, bytes).map_err(|e| format!("write tmp failed: {e}"))?;
    if let Err(first_err) = fs::rename(&tmp, path) {
        #[cfg(windows)]
        if path.exists() {
            let _ = fs::remove_file(path);
            if fs::rename(&tmp, path).is_ok() {
                return Ok(());
            }
        }
        let _ = fs::remove_file(&tmp);
        return Err(format!(
            "atomic rename failed for {}: {first_err}",
            path.display()
        ));
    }
    Ok(())
}

/// Loads a session state, distinguishing missing files (`Ok(None)`) from I/O or corrupt JSON errors.
pub fn load_state_checked(session_key: &str) -> Result<Option<StateRecord>, String> {
    let path = state_file_path(session_key);
    match fs::read_to_string(&path) {
        Ok(raw) => serde_json::from_str::<StateRecord>(&raw)
            .map(Some)
            .map_err(|e| format!("corrupt state file {}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("failed reading state file {}: {e}", path.display())),
    }
}

pub fn load_state(session_key: &str) -> Option<StateRecord> {
    load_state_checked(session_key).ok().flatten()
}

pub fn save_state(record: &StateRecord) -> Result<(), String> {
    let bytes = serde_json::to_vec_pretty(record).map_err(|e| format!("serialize failed: {e}"))?;
    write_atomic(&state_file_path(&record.session_key), &bytes)
}

pub fn init_state(
    session_key: &str,
    skill_name: &str,
    skill_dir: Option<&str>,
    schema_override: Option<Value>,
    initial_state: Option<Value>,
    max_state_bytes: Option<usize>,
) -> Result<StateRecord, String> {
    let mut skill_path = skill_dir.map(|s| s.to_string());
    let schema = if let Some(s) = schema_override {
        s
    } else if let Some(dir) = skill_dir {
        let candidate = Path::new(dir).join("state.schema.json");
        if candidate.exists() {
            let raw = fs::read_to_string(&candidate)
                .map_err(|e| format!("failed reading {}: {e}", candidate.display()))?;
            skill_path = Some(dir.to_string());
            serde_json::from_str(&raw)
                .map_err(|e| format!("invalid JSON in {}: {e}", candidate.display()))?
        } else {
            default_schema()
        }
    } else {
        default_schema()
    };

    let init_val = initial_state.unwrap_or_else(|| {
        serde_json::json!({
            "goal_status": "in_progress"
        })
    });

    if let Err(errs) = validate_against_schema(&init_val, &schema) {
        return Err(format!(
            "initial_state failed schema validation: {}",
            errs.join("; ")
        ));
    }

    let max_bytes = max_state_bytes.unwrap_or(DEFAULT_MAX_STATE_BYTES).max(512);
    let actual_bytes = serde_json::to_vec(&init_val).map(|v| v.len()).unwrap_or(0);
    if actual_bytes > max_bytes {
        return Err(format!(
            "initial_state ({actual_bytes} bytes) exceeds max_state_bytes ({max_bytes})"
        ));
    }

    let ts = now_ms();
    let rec = StateRecord {
        session_key: sanitize_key(session_key),
        skill_name: skill_name.to_string(),
        skill_path,
        rev: 1,
        max_state_bytes: max_bytes,
        updated_at_ms: ts,
        schema,
        state: init_val.clone(),
        history: vec![StateRevision {
            rev: 1,
            ts_ms: ts,
            note: "init".into(),
            state: init_val,
        }],
    };
    save_state(&rec)?;
    set_active_session_key(&rec.session_key);
    Ok(rec)
}

pub fn patch_state(
    session_key: &str,
    patch: &Value,
    note: Option<&str>,
) -> Result<(StateRecord, Value), String> {
    let mut rec = load_state_checked(session_key)?.ok_or_else(|| {
        format!("no active SKILL.state for session '{session_key}'; call skill_state_init first")
    })?;

    let merged = apply_merge_patch(&rec.state, patch)?;
    if let Err(errs) = validate_against_schema(&merged, &rec.schema) {
        return Err(format!(
            "patched state failed schema validation: {}",
            errs.join("; ")
        ));
    }

    let new_bytes = serde_json::to_vec(&merged).map(|v| v.len()).unwrap_or(0);
    if new_bytes > rec.max_state_bytes {
        return Err(format!(
            "patched state ({new_bytes} bytes) exceeds bounded limit ({} bytes); delete stale keys with null",
            rec.max_state_bytes
        ));
    }

    let diff = compute_diff(&rec.state, &merged);
    rec.rev += 1;
    rec.updated_at_ms = now_ms();
    rec.state = merged.clone();
    rec.history.push(StateRevision {
        rev: rec.rev,
        ts_ms: rec.updated_at_ms,
        note: note.unwrap_or("patch").to_string(),
        state: merged,
    });
    if rec.history.len() > MAX_HISTORY_REVS {
        let excess = rec.history.len() - MAX_HISTORY_REVS;
        rec.history.drain(0..excess);
    }

    save_state(&rec)?;
    set_active_session_key(&rec.session_key);
    Ok((rec, diff))
}

pub fn rollback_state(session_key: &str, target_rev: u64) -> Result<StateRecord, String> {
    let mut rec = load_state_checked(session_key)?
        .ok_or_else(|| format!("no active SKILL.state for session '{session_key}'"))?;
    let snap = rec
        .history
        .iter()
        .find(|h| h.rev == target_rev)
        .cloned()
        .ok_or_else(|| format!("revision {target_rev} not found in ring buffer"))?;
    rec.rev += 1;
    rec.updated_at_ms = now_ms();
    rec.state = snap.state.clone();
    rec.history.push(StateRevision {
        rev: rec.rev,
        ts_ms: rec.updated_at_ms,
        note: format!("rollback->{target_rev}"),
        state: snap.state,
    });
    if rec.history.len() > MAX_HISTORY_REVS {
        let excess = rec.history.len() - MAX_HISTORY_REVS;
        rec.history.drain(0..excess);
    }
    save_state(&rec)?;
    Ok(rec)
}

pub fn reset_state(session_key: &str) -> Result<bool, String> {
    let path = state_file_path(session_key);
    if path.exists() {
        fs::remove_file(&path).map_err(|e| format!("failed removing state: {e}"))?;
        Ok(true)
    } else {
        Ok(false)
    }
}

/// Lists all persisted session keys in `data_dir()`.
pub fn list_sessions() -> Vec<Value> {
    let Ok(entries) = fs::read_dir(data_dir()) else {
        return Vec::new();
    };
    let mut items = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        if let Ok(raw) = fs::read_to_string(&path) {
            if let Ok(rec) = serde_json::from_str::<StateRecord>(&raw) {
                items.push(serde_json::json!({
                    "session_key": rec.session_key,
                    "skill_name": rec.skill_name,
                    "rev": rec.rev,
                    "state_bytes": rec.state_bytes(),
                    "approx_tokens": rec.approx_tokens(),
                    "goal_status": rec.state.get("goal_status").cloned().unwrap_or(Value::Null),
                    "updated_at_ms": rec.updated_at_ms,
                }));
            }
        }
    }
    items
}

/// Validates a stateful skill directory (`SKILL.md` + `state.schema.json`).
pub fn validate_skill_dir(dir: &str) -> Value {
    let root = Path::new(dir);
    let skill_md = root.join("SKILL.md");
    let schema_file = root.join("state.schema.json");
    let mut issues: Vec<String> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();

    if !skill_md.exists() {
        issues.push(format!("missing {}", skill_md.display()));
    } else if let Ok(raw) = fs::read_to_string(&skill_md) {
        if !raw.starts_with("---") {
            issues.push("SKILL.md missing YAML frontmatter (---)".into());
        }
        if !raw.contains("state_patch") && !raw.contains("skill_state_patch") {
            warnings.push(
                "SKILL.md does not reference `skill_state_patch` or `state_patch` protocol".into(),
            );
        }
    }

    let mut schema_keys: Vec<String> = Vec::new();
    if !schema_file.exists() {
        issues.push(format!("missing {}", schema_file.display()));
    } else {
        match fs::read_to_string(&schema_file)
            .map_err(|e| e.to_string())
            .and_then(|s| serde_json::from_str::<Value>(&s).map_err(|e| e.to_string()))
        {
            Ok(schema) => {
                if schema.get("type").and_then(|t| t.as_str()) != Some("object") {
                    issues.push("state.schema.json top-level `type` must be \"object\"".into());
                }
                if let Some(props) = schema.get("properties").and_then(|p| p.as_object()) {
                    schema_keys = props.keys().cloned().collect();
                    if !props.contains_key("goal_status") {
                        warnings.push(
                            "recommended property `goal_status` missing from state.schema.json"
                                .into(),
                        );
                    }
                } else {
                    issues.push("state.schema.json missing `properties` object".into());
                }
            }
            Err(e) => issues.push(format!("invalid state.schema.json: {e}")),
        }
    }

    serde_json::json!({
        "valid": issues.is_empty(),
        "skill_dir": dir,
        "schema_properties": schema_keys,
        "issues": issues,
        "warnings": warnings,
    })
}

/// Renders the exact bounded prompt tuple A_t = (P, Σ_t, O_t) for O(1) execution steps.
pub fn render_bounded_prompt(
    skill_md_path: &str,
    session_key: &str,
    observation: &str,
    step_num: u64,
) -> Result<String, String> {
    let spec = fs::read_to_string(skill_md_path)
        .map_err(|e| format!("failed reading skill spec {skill_md_path}: {e}"))?;
    let rec = load_state_checked(session_key)?
        .ok_or_else(|| format!("no active SKILL.state for session '{session_key}'"))?;
    let state_json = serde_json::to_string_pretty(&rec.state).unwrap_or_else(|_| "{}".into());

    Ok(format!(
        "# SKILL.state Bounded Execution Step {step_num} (rev={rev})\n\
         You are executing one isolated O(1) step of a long-horizon skill.\n\
         Prior reasoning traces have been discarded by design; treat Σ_t below as the complete, authoritative world model.\n\n\
         ## 1. Immutable Skill Specification (P)\n\
         {spec}\n\n\
         ## 2. Current Structured Execution State (Σ_t, {bytes}/{max_bytes} bytes)\n\
         ```json\n{state_json}\n```\n\n\
         ## 3. Latest Observation (O_t)\n\
         {observation}\n\n\
         ## Step Output Contract\n\
         1. Perform the next concrete action(s) required by P given Σ_t and O_t.\n\
         2. Project every durable fact/result into a MINIMAL `state_patch` (omit unchanged keys; set obsolete keys to `null`; use `{{\"$append\": [...]}}` / `{{\"$remove\": [...]}}` for lists).\n\
         3. Return ONLY the structured JSON matching the step output schema.\n",
        rev = rec.rev,
        bytes = rec.state_bytes(),
        max_bytes = rec.max_state_bytes,
    ))
}

#[cfg(test)]
pub(crate) static TEST_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn full_lifecycle_init_patch_bound_and_rollback() {
        let _guard = TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir =
            std::env::temp_dir().join(format!("skill_state_store_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        std::env::set_var("SKILL_STATE_DIR", &dir);

        let rec = init_state(
            "conv-1",
            "demo-skill",
            None,
            None,
            Some(json!({"goal": "ship", "goal_status": "in_progress", "facts": {"k": 1}})),
            Some(1024),
        )
        .unwrap();
        assert_eq!(rec.rev, 1);

        let (rec2, diff) = patch_state(
            "conv-1",
            &json!({"facts": {"k2": 2}, "completed_steps": {"$append": ["step-1"]}}),
            Some("completed step 1"),
        )
        .unwrap();
        assert_eq!(rec2.rev, 2);
        assert_eq!(rec2.state["facts"], json!({"k": 1, "k2": 2}));
        assert!(diff["changed"].get("facts").is_some());

        // Enforce bounded state size limit
        let huge = "x".repeat(2000);
        assert!(patch_state("conv-1", &json!({"facts": {"blob": huge}}), None).is_err());

        // Rollback to rev 1
        let rb = rollback_state("conv-1", 1).unwrap();
        assert_eq!(rb.rev, 3);
        assert_eq!(rb.state["facts"], json!({"k": 1}));

        assert!(reset_state("conv-1").unwrap());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sanitize_key_blocks_path_traversal_and_detects_corrupt_state() {
        let _guard = TEST_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("skill_state_sec_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        std::env::set_var("SKILL_STATE_DIR", &dir);

        let key = sanitize_key("../../etc/passwd");
        assert!(!key.contains('/') && !key.contains(".."));
        assert!(state_file_path("../../etc/passwd").starts_with(&dir));

        let corrupt_path = state_file_path("broken");
        write_atomic(&corrupt_path, b"{ not valid json").unwrap();
        assert!(load_state_checked("broken").is_err());

        let _ = fs::remove_dir_all(&dir);
    }
}
