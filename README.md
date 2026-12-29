# skill-state

Native Rust runtime implementing the [SKILL.state](https://arxiv.org/abs/2608.26263) architecture for AI coding agents.

[English](./README.md) | [Русский](./README.ru.md) | [中文](./README.zh.md)

---

## Overview

Long-horizon agent loops that append every tool output and reasoning trace to an unbounded chat transcript suffer from $O(T^2)$ token growth and context degradation.

`skill-state` replaces append-only working memory with an explicit, schema-validated, byte-bounded JSON state $\Sigma_t$:

```text
Step t:  A_t = (P [SKILL.md], Σ_t [bounded state], O_t [latest observation])
           -> agent produces ΔΣ_t (minimal patch) + action; R_t is discarded
           -> engine validates & merges Σ_{t+1} = Σ_t ⊕ ΔΣ_t
```

Implemented as a single Rust binary (~700 KB, `serde` + `serde_json` only, no runtime dependencies, no network access):

- **Guarded RFC 7396 merge engine**: omitted keys are preserved in-place; explicit `null` deletes a key; array operators `$append` (deduplicated), `$remove`, and `$set` prevent accidental list truncation.
- **Schema & size enforcement**: validates every patch against `state.schema.json` before committing; enforces `max_state_bytes` (default 16 KB); retains a 32-revision ring buffer for `diff` and `rollback`.
- **Universal Stdio MCP server** (`skill-state mcp`): exposes 8 tools to any MCP-compatible client.
- **Multi-agent lifecycle hooks** (`skill-state hook --agent <agy|claude|gemini|cursor|auto>`): idempotent state injection and optional `strict_goal_gate`.
- **$O(1)$ bounded runners**: isolated single-step execution scripts for Antigravity (`run_workflow`) and any headless CLI agent.

---

## Installation

### Via Agent Prompt

Paste into Antigravity (`agy`), Claude Code, Cursor, Codex CLI, Gemini CLI, Windsurf, or OpenCode:

```text
Install the SKILL.state skill with `npx skills add jeirqvnio/skill-state` and install the `skill-state` binary with `cargo install --git https://github.com/jeirqvnio/skill-state`. Then run `skill-state install --agent all --scope global`, check `skill-state doctor`, and verify with a quick `init -> patch -> get -> reset` smoke test.
```

### Manual (Cargo)

```bash
cargo install --git https://github.com/jeirqvnio/skill-state
skill-state install --agent all --scope global   # or --scope project
skill-state doctor
```

Inspect planned changes without modifying any config file:

```bash
skill-state install --agent all --dry-run
```

Skill package only:

```bash
npx skills add jeirqvnio/skill-state
```

---

## Supported Agents

| Agent | MCP | Hooks | Rules / Skill | Install Command |
| :--- | :--- | :--- | :--- | :--- |
| Antigravity (`agy`) | Native plugin | `SessionStart`, `PreInvocation`, `Stop` | `SKILL.md`, `AGENTS.md` | `skill-state install --agent agy` |
| Claude Code | `.claude.json` / `.mcp.json` | `SessionStart`, `UserPromptSubmit`, `Stop` | `SKILL.md` | `skill-state install --agent claude` |
| Cursor | `mcp.json` | `cursor` adapter | `.cursor/rules/skill-state.mdc` | `skill-state install --agent cursor` |
| Codex CLI | `config.toml` | — | `.agents/skills/skill-state/` | `skill-state install --agent codex` |
| Gemini CLI | `settings.json` | `gemini` adapter | `SKILL.md` | `skill-state install --agent gemini` |
| Windsurf | `mcp_config.json` | — | `SKILL.md` | `skill-state install --agent windsurf` |
| OpenCode | `opencode.json` | — | `SKILL.md` | `skill-state install --agent opencode` |

`skill-state install` merges non-destructively and refuses to overwrite existing malformed config files. See [docs/AGENTS.md](./docs/AGENTS.md) for manual configuration.

---

## MCP Tools

| Tool | Description |
| :--- | :--- |
| `skill_state_init` | Initialize $\Sigma_0$ from `state.schema.json` or an inline schema |
| `skill_state_patch` | Apply minimal delta $\Delta\Sigma_t$ with RFC 7396 `null` deletes and `$append`/`$remove`/`$set` |
| `skill_state_get` | Read current $\Sigma_t$ or a projected subset of keys |
| `skill_state_list` | List all persisted sessions |
| `skill_state_diff` | Compute structural diff from a prior revision |
| `skill_state_rollback` | Restore a revision from the 32-step ring buffer |
| `skill_state_reset` | Remove persisted state for a session |
| `skill_state_validate_skill` | Validate a `SKILL.md` + `state.schema.json` directory |

Example patch:

```json
{
  "phase": "migrate",
  "facts": { "routes_total": 14 },
  "remaining_files": { "$remove": ["src/api/v1.ts"] },
  "migrated_files": { "$append": ["src/api/v1.ts"] },
  "temp_note": null
}
```

---

## $O(1)$ Bounded Runners

For long-horizon workflows where intermediate reasoning traces $R_t$ must be discarded after every step:

**Headless CLI agents** (`claude`, `codex`, `gemini`, `agy`, `opencode`, or `--cmd`):

```bash
python3 skills/skill-state/scripts/run_stateful_skill_cli.py \
  --skill-dir ./examples/repo-migration \
  --goal "Migrate API routes from v1 to v2" \
  --runner claude \
  --max-steps 25
```

**Antigravity (`agy`) `run_workflow`**:

Invoke `run_workflow` with `ScriptPath` set to `skills/skill-state/scripts/run_stateful_skill_agy.py` and `Args`:

```json
{
  "skill_dir": "./examples/repo-migration",
  "goal": "Migrate API routes from v1 to v2",
  "initial_state": { "phase": "discover", "goal_status": "in_progress" },
  "max_steps": 25,
  "max_tokens": 250000
}
```

---

## Authoring a Stateful Skill

Place `SKILL.md` (immutable procedure $P$) alongside `state.schema.json` (static schema for $\Sigma_t$). Reference example: [examples/repo-migration](./examples/repo-migration).

```bash
skill-state cli validate --skill-dir ./examples/repo-migration
```

## Storage & Architecture

- Local state path priority: `$SKILL_STATE_DIR` > `$PLUGIN_DATA/states` > `$XDG_STATE_HOME/skill-state/states` > `~/.skill-state/states`.
- Atomic writes (`tmp` + `rename`), sanitized session keys, zero telemetry.
- Design notes: [docs/ARCHITECTURE.md](./docs/ARCHITECTURE.md).

## Reference

Implements the runtime architecture described in *SKILL.state: Scalable Long-Horizon Agent Skills* ([arXiv:2608.26263](https://arxiv.org/abs/2608.26263)).

## License

Dual-licensed under [MIT](./LICENSE-MIT) or [Apache-2.0](./LICENSE-APACHE).
