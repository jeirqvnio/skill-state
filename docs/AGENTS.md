# Multi-Agent Integration Guide

`skill-state` works with every MCP-capable AI coding agent and provides native lifecycle hook adapters for agents that support hooks.

---

## Automatic Setup

```bash
# Auto-detect all installed agents and configure them non-destructively:
skill-state install --agent all --scope global

# Inspect planned changes first:
skill-state install --agent all --dry-run

# Verify installation status:
skill-state doctor
```

---

## Per-Agent Details

### Antigravity (`agy`)
```bash
skill-state install --agent agy --scope global   # ~/.gemini/config/plugins/skill-state/
skill-state install --agent agy --scope project  # .agents/plugins/skill-state/
```
Installs a complete native Antigravity plugin:
- `plugin.json` — plugin manifest
- `mcp_config.json` — Stdio MCP server (`skill-state mcp`)
- `hooks.json` — `SessionStart`, idempotent `PreInvocation`, and `Stop` (`strict_goal_gate`)
- `rules/AGENTS.md` — concise always-on protocol
- `skills/skill-state/` — skill spec + `run_stateful_skill_agy.py` (`run_workflow` $O(1)$ runner)

### Claude Code
```bash
skill-state install --agent claude --scope global   # ~/.claude.json + ~/.claude/settings.json + ~/.claude/skills/
skill-state install --agent claude --scope project  # .mcp.json + .claude/settings.json + .claude/skills/
```
Merges `mcpServers["skill-state"]` and hooks (`SessionStart`, `UserPromptSubmit`, `Stop`) without overwriting existing entries.

### Cursor
```bash
skill-state install --agent cursor --scope global   # ~/.cursor/mcp.json + ~/.cursor/rules/skill-state.mdc
skill-state install --agent cursor --scope project  # .cursor/mcp.json + .cursor/rules/skill-state.mdc
```

### Codex CLI
```bash
skill-state install --agent codex --scope global    # ~/.codex/config.toml + ~/.agents/skills/skill-state/
skill-state install --agent codex --scope project   # .codex/config.toml + .agents/skills/skill-state/
```

### Gemini CLI
```bash
skill-state install --agent gemini --scope global   # ~/.gemini/settings.json
skill-state install --agent gemini --scope project  # .gemini/settings.json
```

### Windsurf
```bash
skill-state install --agent windsurf                # ~/.codeium/windsurf/mcp_config.json
```

### OpenCode
```bash
skill-state install --agent opencode --scope global # ~/.config/opencode/opencode.json
skill-state install --agent opencode --scope project # ./opencode.json
```

---

## Manual MCP Configuration (Any Other MCP Client)

Add a standard Stdio server entry pointing to the `skill-state` binary:

```json
{
  "mcpServers": {
    "skill-state": {
      "command": "skill-state",
      "args": ["mcp"]
    }
  }
}
```
