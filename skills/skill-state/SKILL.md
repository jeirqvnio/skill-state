---
name: skill-state
description: >-
  Author, validate, and execute long-horizon stateful skills using the SKILL.state
  architecture (arXiv:2608.26263) across any AI coding agent (Antigravity / agy,
  Claude Code, Cursor, Codex CLI, Gemini CLI, Windsurf, OpenCode). Use when
  creating a skill with `state.schema.json`, managing structured execution state Σ_t
  via `skill_state_*` MCP tools, or running O(1) bounded execution loops.
---

# `SKILL.state` — Scalable Long-Horizon Agent Skills

`SKILL.state` replaces unbounded append-only chat transcripts ($O(T^2)$ token explosion and context poisoning) with an explicit, schema-validated mutable execution state $\Sigma_t$ managed by a native Rust engine (`skill-state`).

At each bounded step $t$, the agent receives strictly:
$$A_t = (P,\; \Sigma_t,\; O_t)$$
where $P$ is the immutable `SKILL.md`, $\Sigma_t$ is the bounded JSON execution state, and $O_t$ is the latest observation. The step emits a minimal **state patch** $\Delta\Sigma_t$, the engine deterministically merges $\Sigma_{t+1} = \Sigma_t \oplus \Delta\Sigma_t$, and transient reasoning traces $R_t$ are discarded.

---

## Setup / Bootstrap (When Asked to Install `SKILL.state`)

If the user asks you to set up `SKILL.state` from a starter prompt:

1. **Check or install the `skill-state` binary**:
   ```bash
   command -v skill-state || cargo install --git https://github.com/jeirqvnio/skill-state
   ```
   *(If `cargo` is missing, tell the user to install Rust from https://rustup.rs and re-run.)*
2. **Configure the active agent(s)** (ask global vs project scope if ambiguous; default to global):
   ```bash
   skill-state install --agent all --scope global
   ```
3. **Verify installation & run a smoke test** before reporting ready:
   ```bash
   skill-state doctor
   skill-state cli init --session smoke --skill smoke-test --initial-json '{"goal":"smoke","goal_status":"in_progress"}'
   skill-state cli patch --session smoke --patch-json '{"goal_status":"done","facts":{"verified":true}}'
   skill-state cli get --session smoke
   skill-state cli reset --session smoke
   ```
4. Remind the user to restart/start a new agent session so newly registered MCP tools and lifecycle hooks load.

---

## Mode A — Stateful Execution Inside Any MCP Agent

With the `skill-state` MCP server active:

1. **Initialize $\Sigma_0$**:
   Call `skill_state_init(skill_name="...", skill_dir="/path/to/skill", session_key="<session-id>", initial_state={...})`.
2. **Apply minimal patches $\Delta\Sigma_t$**:
   Call `skill_state_patch(patch={...}, note="...")` after each meaningful observation:
   - **Omit unchanged keys** — preserved in-place (prevents premature overwrites).
   - **Delete obsolete keys with `null`** (RFC 7396 semantics) to stay under `max_state_bytes`.
   - **Update lists safely** with `{"$append": [...]}` (deduplicated), `{"$remove": [...]}`, or `{"$set": [...]}`.
3. **Inspect, Diff & Roll Back**:
   - `skill_state_get(keys=[...])` — read $\Sigma_t$ or a projected subset.
   - `skill_state_list()` — list all persisted sessions.
   - `skill_state_diff(from_rev=...)` — inspect structural changes.
   - `skill_state_rollback(rev=...)` — restore any revision from the 32-step ring buffer.
   - `skill_state_reset(confirm=true)` — clear state when finished.
4. **Strict Goal Gate (optional)**:
   Set `"strict_goal_gate": true` in $\Sigma_t$. Lifecycle hooks (`agy`, Claude Code, Gemini CLI, Cursor) will keep the agent in the loop until `"goal_status"` is patched to `"done"`, `"blocked"`, or `"aborted"`.

---

## Mode B — True $O(1)$ Bounded Execution Loop

For long-horizon tasks where intermediate reasoning $R_t$ must be **physically discarded** after every step:

### Option 1 — Antigravity (`agy`) via `run_workflow`
Invoke `run_workflow` with `ScriptPath` pointing to `./scripts/run_stateful_skill_agy.py` and `Args`:
```json
{
  "skill_dir": "./examples/repo-migration",
  "goal": "Concrete task objective",
  "initial_state": { "goal_status": "in_progress", "phase": "discover" },
  "max_steps": 20,
  "max_tokens": 250000,
  "max_seconds": 600
}
```

### Option 2 — Universal CLI Runner (Claude Code, Codex, Gemini CLI, `agy`, or any CLI agent)
```bash
python3 ./scripts/run_stateful_skill_cli.py \
  --skill-dir ./examples/repo-migration \
  --goal "Migrate legacy API routes to v2" \
  --runner claude \
  --max-steps 20
```
Supported `--runner` presets: `claude`, `codex`, `gemini`, `agy`, `opencode`, or `--cmd "your-agent-cli --stdin"`.

---

## Authoring a New Stateful Skill

Create a directory with `SKILL.md` (immutable procedure $P$) and `state.schema.json` (static domain schema for $\Sigma_t$):

```text
my-stateful-skill/
├── SKILL.md
└── state.schema.json
```

Start from [state.schema.json](./state.schema.json) and validate with:
```bash
skill-state cli validate --skill-dir ./my-stateful-skill
```
