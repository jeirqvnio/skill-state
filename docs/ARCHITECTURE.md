# `SKILL.state` Architecture

This document summarizes the runtime design implemented by `skill-state`, based on **[SKILL.state: Scalable Long-Horizon Agent Skills (arXiv:2608.26263)](https://arxiv.org/abs/2608.26263)**.

---

## 1. Execution Model

At step $t$, an isolated step receives the bounded tuple:

$$A_t = (P,\; \Sigma_t,\; O_t)$$

- **$P$ (Immutable Skill Spec)**: Static instructions in `SKILL.md`.
- **$\Sigma_t$ (Execution State)**: Schema-validated, byte-bounded JSON document stored atomically on disk.
- **$O_t$ (Latest Observation)**: Concise result of the previous action (or validation error if the previous patch was rejected).

The model produces:
1. Transient reasoning $R_t$ — **discarded immediately** after step completion.
2. Minimal state patch $\Delta\Sigma_t$ — merged deterministically by the Rust runtime:
   $$\Sigma_{t+1} = \Sigma_t \oplus \Delta\Sigma_t$$
3. Next action / observation $O_{t+1}$ or termination (`done: true`).

---

## 2. Guarded Merge Semantics (`src/schema.rs`)

Empirical studies of stateful LLM runtimes show three dominant patch errors:
1. **Premature overwrite / accidental key deletion (~68%)** — model re-emits partial objects and drops existing keys.
2. **Schema & type violations (~20%)** — wrong primitive type, invalid enum, or unbounded list growth.
3. **Minor JSON syntax slips (~12%)** — markdown code fences or trailing commas.

`skill-state` guards against all three:
- **In-place recursive object merge**: omitted keys are NEVER dropped.
- **RFC 7396 `null` deletion**: setting `"obsolete_key": null` explicitly deletes that key.
- **Explicit array operators**:
  - `{"$append": [...]}` — deduplicated append.
  - `{"$remove": [...]}` — remove matching items.
  - `{"$set": <val>}` — replace a field wholesale.
- **Pre-commit validation & byte ceiling**: patches violating `state.schema.json` or `max_state_bytes` are rejected cleanly without mutating $\Sigma_t$.
- **Bounded revision ring buffer**: last 32 revisions are retained for `diff` and `rollback`.

---

## 3. Two Execution Modes

| Mode | How It Runs | Context Growth | Best For |
| :--- | :--- | :--- | :--- |
| **In-Session (MCP + Hooks)** | `skill-state mcp` + agent lifecycle hooks (`SessionStart`, `PreInvocation`/`UserPromptSubmit`, `Stop`) | Bounded $\Sigma_t$ injected idempotently; survives compaction | Interactive sessions, medium workflows, strict goal gating |
| **True $O(1)$ Bounded Loop** | `run_stateful_skill_agy.py` (`run_workflow`) or `run_stateful_skill_cli.py` | Strictly $O(1)$ per step; $R_t$ physically discarded | Long-horizon migrations, repo-wide audits, >10-step autonomous runs |

---

## 4. Storage Layout

State files are written atomically (`<file>.tmp.<pid>.<ts>` $\rightarrow$ `rename`) under:
1. `$SKILL_STATE_DIR` (if set)
2. `$PLUGIN_DATA/states` (when launched by a plugin host)
3. `$XDG_STATE_HOME/skill-state/states`
4. `~/.skill-state/states` (default)
