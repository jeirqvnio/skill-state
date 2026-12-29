//! Schema validation, guarded state patch merging (RFC 7396 + array ops),
//! soft JSON repair, and structural diffing for `SKILL.state` (arXiv:2608.26263).
//!
//! Mitigates the three core state-patching failure modes documented in the paper:
//! - Premature key overwrite / deletion (~68%): omitted keys are preserved in-place;
//!   only explicit `null` deletes a key (RFC 7396 merge-patch semantics).
//! - Schema type / constraint violations (~20%): strict recursive schema validation before commit.
//! - Minor JSON syntax slips (~12%): markdown fence stripping and trailing-comma repair.

use serde_json::{Map, Value};

/// Parses JSON with tolerant cleanup for markdown code fences and trailing commas.
pub fn parse_json_lenient(raw: &str) -> Result<Value, String> {
    let trimmed = raw.trim();
    let stripped = if trimmed.starts_with("```") {
        let mut lines = trimmed.lines();
        let _first = lines.next();
        let body: Vec<&str> = lines.collect();
        let end = body
            .iter()
            .rposition(|l| l.trim() == "```")
            .unwrap_or(body.len());
        body[..end].join("\n")
    } else {
        trimmed.to_string()
    };

    if let Ok(v) = serde_json::from_str::<Value>(&stripped) {
        return Ok(v);
    }
    let repaired = strip_trailing_commas(&stripped);
    serde_json::from_str::<Value>(&repaired).map_err(|e| format!("invalid JSON: {e}"))
}

fn strip_trailing_commas(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::with_capacity(input.len());
    let mut in_str = false;
    let mut escaped = false;
    let mut i = 0;

    while i < chars.len() {
        let c = chars[i];
        if in_str {
            out.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        if c == '"' {
            in_str = true;
            out.push(c);
            i += 1;
            continue;
        }
        if c == ',' {
            let mut j = i + 1;
            while j < chars.len() && chars[j].is_whitespace() {
                j += 1;
            }
            if j < chars.len() && (chars[j] == '}' || chars[j] == ']') {
                i += 1;
                continue;
            }
        }
        out.push(c);
        i += 1;
    }
    out
}

/// Applies a guarded deep merge `Σ_{t+1} = Σ_t ⊕ ΔΣ_t`.
///
/// Semantics:
/// - `patch` must be a JSON object at the top level.
/// - Keys omitted from `patch` remain untouched.
/// - A key mapped to `null` deletes that key (RFC 7396).
/// - Nested objects merge recursively unless using explicit operators:
///   - `{"$append": [...]}` appends deduplicated elements to an array.
///   - `{"$remove": [...]}` removes matching elements from an array.
///   - `{"$set": <value>}` replaces a field wholesale without recursive merge.
pub fn apply_merge_patch(current: &Value, patch: &Value) -> Result<Value, String> {
    let Value::Object(patch_map) = patch else {
        return Err("state_patch must be a JSON object".into());
    };
    let mut next = match current {
        Value::Object(m) => m.clone(),
        _ => Map::new(),
    };
    merge_object_in_place(&mut next, patch_map)?;
    Ok(Value::Object(next))
}

fn merge_object_in_place(
    target: &mut Map<String, Value>,
    patch: &Map<String, Value>,
) -> Result<(), String> {
    for (k, v) in patch {
        if v.is_null() {
            target.remove(k);
            continue;
        }
        if let Value::Object(op_obj) = v {
            if let Some(set_val) = op_obj.get("$set") {
                if op_obj.len() == 1 {
                    if set_val.is_null() {
                        target.remove(k);
                    } else {
                        target.insert(k.clone(), set_val.clone());
                    }
                    continue;
                }
            }
            if op_obj.contains_key("$append") || op_obj.contains_key("$remove") {
                let mut arr = match target.get(k) {
                    Some(Value::Array(existing)) => existing.clone(),
                    None => Vec::new(),
                    Some(_) => {
                        return Err(format!(
                            "cannot apply $append/$remove to non-array field '{k}'"
                        ))
                    }
                };
                if let Some(rem) = op_obj.get("$remove") {
                    let Value::Array(rem_items) = rem else {
                        return Err(format!("$remove for '{k}' must be an array"));
                    };
                    arr.retain(|item| !rem_items.contains(item));
                }
                if let Some(add) = op_obj.get("$append") {
                    let Value::Array(add_items) = add else {
                        return Err(format!("$append for '{k}' must be an array"));
                    };
                    for item in add_items {
                        if !arr.contains(item) {
                            arr.push(item.clone());
                        }
                    }
                }
                target.insert(k.clone(), Value::Array(arr));
                continue;
            }
            let mut child = match target.remove(k) {
                Some(Value::Object(m)) => m,
                _ => Map::new(),
            };
            merge_object_in_place(&mut child, op_obj)?;
            target.insert(k.clone(), Value::Object(child));
            continue;
        }
        target.insert(k.clone(), v.clone());
    }
    Ok(())
}

/// Validates `instance` against a pragmatic JSON Schema subset (`type`, `properties`,
/// `required`, `additionalProperties`, `items`, `enum`, `maxItems`, `minItems`,
/// `maxLength`, `minLength`, `minimum`, `maximum`).
pub fn validate_against_schema(instance: &Value, schema: &Value) -> Result<(), Vec<String>> {
    let mut errors = Vec::new();
    validate_node(instance, schema, "$", &mut errors);
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

fn validate_node(val: &Value, schema: &Value, path: &str, errors: &mut Vec<String>) {
    let Value::Object(s) = schema else {
        return;
    };

    if let Some(Value::Array(allowed)) = s.get("enum") {
        if !allowed.contains(val) {
            errors.push(format!("{path}: value {val} not in enum {allowed:?}"));
            return;
        }
    }

    if let Some(ty_spec) = s.get("type") {
        let allowed_types: Vec<&str> = match ty_spec {
            Value::String(t) => vec![t.as_str()],
            Value::Array(arr) => arr.iter().filter_map(|x| x.as_str()).collect(),
            _ => Vec::new(),
        };
        if !allowed_types.is_empty() && !allowed_types.iter().any(|t| matches_type(val, t)) {
            errors.push(format!(
                "{path}: expected type {:?}, got {}",
                allowed_types,
                value_type_name(val)
            ));
            return;
        }
    }

    match val {
        Value::Object(obj) => {
            if let Some(Value::Array(req)) = s.get("required") {
                for r in req.iter().filter_map(|x| x.as_str()) {
                    if !obj.contains_key(r) {
                        errors.push(format!("{path}: missing required key '{r}'"));
                    }
                }
            }
            let props = s.get("properties").and_then(|p| p.as_object());
            let allow_extra = s
                .get("additionalProperties")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            let extra_schema = s.get("additionalProperties").filter(|v| v.is_object());

            for (k, v) in obj {
                let child_path = format!("{path}.{k}");
                if let Some(prop_schema) = props.and_then(|pm| pm.get(k)) {
                    validate_node(v, prop_schema, &child_path, errors);
                } else if let Some(es) = extra_schema {
                    validate_node(v, es, &child_path, errors);
                } else if !allow_extra {
                    errors.push(format!(
                        "{child_path}: undeclared key rejected by additionalProperties=false"
                    ));
                }
            }
        }
        Value::Array(arr) => {
            if let Some(min_items) = s.get("minItems").and_then(|v| v.as_u64()) {
                if (arr.len() as u64) < min_items {
                    errors.push(format!(
                        "{path}: array length {} below minItems {min_items}",
                        arr.len()
                    ));
                }
            }
            if let Some(max_items) = s.get("maxItems").and_then(|v| v.as_u64()) {
                if arr.len() as u64 > max_items {
                    errors.push(format!(
                        "{path}: array length {} exceeds maxItems {max_items}",
                        arr.len()
                    ));
                }
            }
            if let Some(item_schema) = s.get("items") {
                for (idx, item) in arr.iter().enumerate() {
                    validate_node(item, item_schema, &format!("{path}[{idx}]"), errors);
                }
            }
        }
        Value::String(st) => {
            let count = st.chars().count() as u64;
            if let Some(min_len) = s.get("minLength").and_then(|v| v.as_u64()) {
                if count < min_len {
                    errors.push(format!(
                        "{path}: string length {count} below minLength {min_len}"
                    ));
                }
            }
            if let Some(max_len) = s.get("maxLength").and_then(|v| v.as_u64()) {
                if count > max_len {
                    errors.push(format!(
                        "{path}: string length {count} exceeds maxLength {max_len}"
                    ));
                }
            }
        }
        Value::Number(num) => {
            if let Some(f) = num.as_f64() {
                if let Some(min) = s.get("minimum").and_then(|v| v.as_f64()) {
                    if f < min {
                        errors.push(format!("{path}: {f} < minimum {min}"));
                    }
                }
                if let Some(max) = s.get("maximum").and_then(|v| v.as_f64()) {
                    if f > max {
                        errors.push(format!("{path}: {f} > maximum {max}"));
                    }
                }
            }
        }
        _ => {}
    }
}

fn matches_type(val: &Value, expected: &str) -> bool {
    match expected {
        "object" => val.is_object(),
        "array" => val.is_array(),
        "string" => val.is_string(),
        "boolean" => val.is_boolean(),
        "null" => val.is_null(),
        "number" => val.is_number(),
        "integer" => val.is_i64() || val.is_u64(),
        _ => true,
    }
}

fn value_type_name(val: &Value) -> &'static str {
    match val {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(n) if n.is_i64() || n.is_u64() => "integer",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

/// Computes a concise structural diff between `before` and `after`.
pub fn compute_diff(before: &Value, after: &Value) -> Value {
    let mut added = Map::new();
    let mut changed = Map::new();
    let mut removed = Vec::new();

    if let (Value::Object(b), Value::Object(a)) = (before, after) {
        for (k, v_after) in a {
            match b.get(k) {
                None => {
                    added.insert(k.clone(), v_after.clone());
                }
                Some(v_before) if v_before != v_after => {
                    changed.insert(
                        k.clone(),
                        serde_json::json!({ "from": v_before, "to": v_after }),
                    );
                }
                _ => {}
            }
        }
        for k in b.keys() {
            if !a.contains_key(k) {
                removed.push(Value::String(k.clone()));
            }
        }
    }

    serde_json::json!({
        "added": added,
        "changed": changed,
        "removed": removed,
    })
}

/// Default domain-agnostic `SKILL.state` schema when a skill omits `state.schema.json`.
pub fn default_schema() -> Value {
    serde_json::json!({
        "type": "object",
        "properties": {
            "goal": { "type": "string", "maxLength": 1000 },
            "goal_status": {
                "type": "string",
                "enum": ["in_progress", "done", "blocked", "aborted"]
            },
            "strict_goal_gate": { "type": "boolean" },
            "phase": { "type": "string", "maxLength": 120 },
            "facts": { "type": "object" },
            "hypotheses": { "type": "array", "maxItems": 32 },
            "completed_steps": { "type": "array", "maxItems": 64 },
            "pending_actions": { "type": "array", "maxItems": 32 },
            "touched_files": { "type": "array", "maxItems": 64 },
            "blockers": { "type": "array", "maxItems": 16 }
        },
        "additionalProperties": true
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn merge_patch_preserves_omitted_keys_and_deletes_nulls() {
        let cur = json!({
            "phase": "audit",
            "facts": { "a": 1, "b": 2 },
            "touched_files": ["src/main.rs"],
            "obsolete": "drop me"
        });
        let patch = json!({
            "facts": { "b": 20, "c": 30 },
            "touched_files": { "$append": ["src/main.rs", "src/lib.rs"] },
            "obsolete": null
        });
        let next = apply_merge_patch(&cur, &patch).unwrap();
        assert_eq!(next["phase"], "audit");
        assert_eq!(next["facts"], json!({ "a": 1, "b": 20, "c": 30 }));
        assert_eq!(next["touched_files"], json!(["src/main.rs", "src/lib.rs"]));
        assert!(next.get("obsolete").is_none());
    }

    #[test]
    fn array_remove_and_set_operators_work() {
        let cur = json!({
            "pending_actions": ["a", "b", "c"],
            "facts": { "x": 1, "y": 2 }
        });
        let patch = json!({
            "pending_actions": { "$remove": ["b"], "$append": ["d"] },
            "facts": { "$set": { "fresh": true } }
        });
        let next = apply_merge_patch(&cur, &patch).unwrap();
        assert_eq!(next["pending_actions"], json!(["a", "c", "d"]));
        assert_eq!(next["facts"], json!({ "fresh": true }));
    }

    #[test]
    fn strict_schema_rejects_undeclared_keys_and_bad_enum() {
        let schema = json!({
            "type": "object",
            "required": ["goal_status"],
            "additionalProperties": false,
            "properties": {
                "goal_status": { "type": "string", "enum": ["in_progress", "done"] },
                "count": { "type": "integer", "minimum": 0 }
            }
        });
        assert!(
            validate_against_schema(&json!({"goal_status": "done", "count": 3}), &schema).is_ok()
        );
        let errs = validate_against_schema(&json!({"goal_status": "oops", "extra": true}), &schema)
            .unwrap_err();
        assert_eq!(errs.len(), 2);
    }

    #[test]
    fn lenient_parser_repairs_fences_and_trailing_commas() {
        let messy = "```json\n{\"a\": 1, \"b\": [2, 3,],}\n```";
        let v = parse_json_lenient(messy).unwrap();
        assert_eq!(v, json!({"a": 1, "b": [2, 3]}));
    }
}
