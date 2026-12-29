# skill-state

Нативный Rust-рантайм архитектуры [SKILL.state](https://arxiv.org/abs/2608.26263) для AI-агентов.

[English](./README.md) | [Русский](./README.ru.md) | [中文](./README.zh.md)

---

## Обзор

В длинных задачах стандартные агентные циклы дописывают каждый вывод инструмента и цепочку рассуждений в растущий транскрипт, что приводит к $O(T^2)$ росту токенов и деградации контекста.

`skill-state` заменяет растущую историю явным, валидируемым по схеме и ограниченным по размеру JSON-состоянием $\Sigma_t$:

```text
Шаг t:   A_t = (P [SKILL.md], Σ_t [ограниченное состояние], O_t [последнее наблюдение])
           -> агент выдаёт ΔΣ_t (минимальный патч) + действие; R_t отбрасывается
           -> движок валидирует и применяет Σ_{t+1} = Σ_t ⊕ ΔΣ_t
```

Один нативный бинарник на Rust (~700 КБ, только `serde` и `serde_json`, без сетевых вызовов и внешних зависимостей):

- **Защищённый RFC 7396 merge**: неуказанные ключи сохраняются на месте; явный `null` удаляет ключ; операторы массивов `$append` (с дедупликацией), `$remove` и `$set` предотвращают случайное затирание списков.
- **Схема и лимиты**: валидация каждого патча по `state.schema.json` до записи; жёсткий предел `max_state_bytes` (по умолчанию 16 КБ); кольцевой буфер на 32 ревизии (`diff`, `rollback`).
- **Универсальный Stdio MCP-сервер** (`skill-state mcp`): 8 инструментов для любого агента с поддержкой MCP.
- **Мультиагентные lifecycle-хуки** (`skill-state hook --agent <agy|claude|gemini|cursor|auto>`): идемпотентная инъекция состояния и опциональный `strict_goal_gate`.
- **$O(1)$ раннеры**: изолированное пошаговое выполнение для Antigravity (`run_workflow`) и любых CLI-агентов.

---

## Установка

### Через промпт

Вставьте в Antigravity (`agy`), Claude Code, Cursor, Codex CLI, Gemini CLI, Windsurf или OpenCode:

```text
Установи скилл SKILL.state командой `npx skills add jeirqvnio/skill-state` и собери бинарник `skill-state` через `cargo install --git https://github.com/jeirqvnio/skill-state`. Затем выполни `skill-state install --agent all --scope global`, проверь `skill-state doctor` и прогони быстрый тест `init -> patch -> get -> reset`.
```

### Вручную (Cargo)

```bash
cargo install --git https://github.com/jeirqvnio/skill-state
skill-state install --agent all --scope global   # или --scope project
skill-state doctor
```

Предпросмотр без изменения конфигов:

```bash
skill-state install --agent all --dry-run
```

Только пакет скилла:

```bash
npx skills add jeirqvnio/skill-state
```

---

## Поддерживаемые агенты

| Агент | MCP | Хуки | Правила / скилл | Команда установки |
| :--- | :--- | :--- | :--- | :--- |
| Antigravity (`agy`) | Нативный плагин | `SessionStart`, `PreInvocation`, `Stop` | `SKILL.md`, `AGENTS.md` | `skill-state install --agent agy` |
| Claude Code | `.claude.json` / `.mcp.json` | `SessionStart`, `UserPromptSubmit`, `Stop` | `SKILL.md` | `skill-state install --agent claude` |
| Cursor | `mcp.json` | адаптер `cursor` | `.cursor/rules/skill-state.mdc` | `skill-state install --agent cursor` |
| Codex CLI | `config.toml` | — | `.agents/skills/skill-state/` | `skill-state install --agent codex` |
| Gemini CLI | `settings.json` | адаптер `gemini` | `SKILL.md` | `skill-state install --agent gemini` |
| Windsurf | `mcp_config.json` | — | `SKILL.md` | `skill-state install --agent windsurf` |
| OpenCode | `opencode.json` | — | `SKILL.md` | `skill-state install --agent opencode` |

`skill-state install` мерджит конфиги неразрушающим способом и отказывается перезаписывать существующий файл при ошибке парсинга JSON. Подробности: [docs/AGENTS.md](./docs/AGENTS.md).

---

## MCP-инструменты

| Инструмент | Описание |
| :--- | :--- |
| `skill_state_init` | Инициализация $\Sigma_0$ по `state.schema.json` или inline-схеме |
| `skill_state_patch` | Применение минимальной дельты $\Delta\Sigma_t$ (`null`-удаление, `$append`/`$remove`/`$set`) |
| `skill_state_get` | Чтение текущего $\Sigma_t$ или среза по ключам |
| `skill_state_list` | Список сохранённых сессий |
| `skill_state_diff` | Структурный diff от предыдущей ревизии |
| `skill_state_rollback` | Откат к ревизии из 32-шагового кольцевого буфера |
| `skill_state_reset` | Удаление состояния сессии |
| `skill_state_validate_skill` | Валидация директории `SKILL.md` + `state.schema.json` |

Пример патча:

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

## $O(1)$ раннеры

Для длинных задач, где промежуточные рассуждения $R_t$ должны сбрасываться после каждого шага:

**CLI-агенты** (`claude`, `codex`, `gemini`, `agy`, `opencode` или `--cmd`):

```bash
python3 skills/skill-state/scripts/run_stateful_skill_cli.py \
  --skill-dir ./examples/repo-migration \
  --goal "Migrate API routes from v1 to v2" \
  --runner claude \
  --max-steps 25
```

**Antigravity (`agy`) `run_workflow`**:

Передайте `ScriptPath`: `skills/skill-state/scripts/run_stateful_skill_agy.py` и `Args`:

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

## Создание stateful-скилла

Разместите `SKILL.md` (процедура $P$) рядом с `state.schema.json` (схема $\Sigma_t$). Пример: [examples/repo-migration](./examples/repo-migration).

```bash
skill-state cli validate --skill-dir ./examples/repo-migration
```

## Хранение данных и архитектура

- Приоритет каталога хранения: `$SKILL_STATE_DIR` > `$PLUGIN_DATA/states` > `$XDG_STATE_HOME/skill-state/states` > `~/.skill-state/states`.
- Атомарная запись (`tmp` + `rename`), санитизация ключей сессий, отсутствие телеметрии.
- Архитектура: [docs/ARCHITECTURE.md](./docs/ARCHITECTURE.md).

## Лицензия

Двойная лицензия [MIT](./LICENSE-MIT) или [Apache-2.0](./LICENSE-APACHE).
