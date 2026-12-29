# skill-state

面向 AI 编程代理的原生 Rust [SKILL.state](https://arxiv.org/abs/2608.26263) 运行时实现。

[English](./README.md) | [Русский](./README.ru.md) | [中文](./README.zh.md)

---

## 概述

长程任务中将所有工具输出和推理过程不断追加到对话记录，会导致 $O(T^2)$ Token 增长与上下文退化。

`skill-state` 以显式、受 Schema 校验且限制字节上限的 JSON 状态 $\Sigma_t$ 替代无限增长的工作记忆：

```text
步骤 t:  A_t = (P [SKILL.md], Σ_t [有界状态], O_t [最新观测])
           -> 代理输出 ΔΣ_t (最小补丁) 与动作；丢弃 R_t
           -> 引擎校验并合并 Σ_{t+1} = Σ_t ⊕ ΔΣ_t
```

单一原生 Rust 二进制文件（约 700 KB，仅依赖 `serde` 与 `serde_json`，无外部运行时依赖，无网络请求）：

- **受保护的 RFC 7396 合并引擎**：未提及的键原地保留；显式 `null` 删除键；数组操作符 `$append`（去重）、`$remove`、`$set` 防止列表被误覆写。
- **Schema 与容量约束**：提交前按 `state.schema.json` 校验；强制 `max_state_bytes`（默认 16 KB）；保留 32 步环形历史缓冲，支持 `diff` 与 `rollback`。
- **通用 Stdio MCP 服务器**（`skill-state mcp`）：向所有兼容 MCP 的代理暴露 8 个工具。
- **多代理生命周期钩子**（`skill-state hook --agent <agy|claude|gemini|cursor|auto>`）：幂等状态注入与可选 `strict_goal_gate`。
- **$O(1)$ 有界执行器**：为 Antigravity（`run_workflow`）和任意 CLI 代理提供隔离的单步执行脚本。

---

## 安装

### 通过提示词安装

发送至 Antigravity (`agy`)、Claude Code、Cursor、Codex CLI、Gemini CLI、Windsurf 或 OpenCode：

```text
请运行 `npx skills add jeirqvnio/skill-state` 安装 SKILL.state 技能，运行 `cargo install --git https://github.com/jeirqvnio/skill-state` 安装 `skill-state` 二进制文件，执行 `skill-state install --agent all --scope global` 与 `skill-state doctor`，并通过 `init -> patch -> get -> reset` 冒烟测试验证。
```

### 手动安装（Cargo）

```bash
cargo install --git https://github.com/jeirqvnio/skill-state
skill-state install --agent all --scope global   # 或 --scope project
skill-state doctor
```

仅预览不修改文件：

```bash
skill-state install --agent all --dry-run
```

仅安装技能包：

```bash
npx skills add jeirqvnio/skill-state
```

---

## 支持的代理

| 代理 | MCP | 钩子 | 规则 / 技能 | 安装命令 |
| :--- | :--- | :--- | :--- | :--- |
| Antigravity (`agy`) | 原生插件 | `SessionStart`, `PreInvocation`, `Stop` | `SKILL.md`, `AGENTS.md` | `skill-state install --agent agy` |
| Claude Code | `.claude.json` / `.mcp.json` | `SessionStart`, `UserPromptSubmit`, `Stop` | `SKILL.md` | `skill-state install --agent claude` |
| Cursor | `mcp.json` | `cursor` 适配器 | `.cursor/rules/skill-state.mdc` | `skill-state install --agent cursor` |
| Codex CLI | `config.toml` | — | `.agents/skills/skill-state/` | `skill-state install --agent codex` |
| Gemini CLI | `settings.json` | `gemini` 适配器 | `SKILL.md` | `skill-state install --agent gemini` |
| Windsurf | `mcp_config.json` | — | `SKILL.md` | `skill-state install --agent windsurf` |
| OpenCode | `opencode.json` | — | `SKILL.md` | `skill-state install --agent opencode` |

`skill-state install` 采用非破坏性合并，若目标 JSON 配置文件已损坏则拒绝覆盖。详见 [docs/AGENTS.md](./docs/AGENTS.md)。

---

## MCP 工具

| 工具 | 说明 |
| :--- | :--- |
| `skill_state_init` | 根据 `state.schema.json` 或内联 Schema 初始化 $\Sigma_0$ |
| `skill_state_patch` | 应用最小补丁 $\Delta\Sigma_t$（支持 `null` 删除与 `$append`/`$remove`/`$set`） |
| `skill_state_get` | 读取当前 $\Sigma_t$ 或指定键子集 |
| `skill_state_list` | 列出所有持久化会话 |
| `skill_state_diff` | 计算与历史版本的结构化差异 |
| `skill_state_rollback` | 回滚至 32 步环形缓冲区中的任意版本 |
| `skill_state_reset` | 清除会话状态 |
| `skill_state_validate_skill` | 校验 `SKILL.md` + `state.schema.json` 目录 |

补丁示例：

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

## $O(1)$ 有界执行器

适用于每步完成后需物理丢弃中间推理 $R_t$ 的长程任务：

**CLI 代理**（`claude`、`codex`、`gemini`、`agy`、`opencode` 或 `--cmd`）：

```bash
python3 skills/skill-state/scripts/run_stateful_skill_cli.py \
  --skill-dir ./examples/repo-migration \
  --goal "Migrate API routes from v1 to v2" \
  --runner claude \
  --max-steps 25
```

**Antigravity (`agy`) `run_workflow`**：

传入 `ScriptPath`：`skills/skill-state/scripts/run_stateful_skill_agy.py`，以及 `Args`：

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

## 编写有状态技能

将 `SKILL.md`（不可变流程 $P$）与 `state.schema.json`（$\Sigma_t$ 静态 Schema）置于同一目录。示例：[examples/repo-migration](./examples/repo-migration)。

```bash
skill-state cli validate --skill-dir ./examples/repo-migration
```

## 存储与架构

- 本地存储路径优先级：`$SKILL_STATE_DIR` > `$PLUGIN_DATA/states` > `$XDG_STATE_HOME/skill-state/states` > `~/.skill-state/states`。
- 原子写入（`tmp` + `rename`）、会话键清洗、零遥测。
- 架构说明：[docs/ARCHITECTURE.md](./docs/ARCHITECTURE.md)。

## 许可证

采用 [MIT](./LICENSE-MIT) 或 [Apache-2.0](./LICENSE-APACHE) 双许可证。
