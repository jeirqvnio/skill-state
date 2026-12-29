#!/usr/bin/env python3
"""Universal O(1) Bounded SKILL.state Runner for ANY headless CLI agent.

Works with Claude Code (`claude -p`), Codex CLI (`codex exec`), Gemini CLI (`gemini -p`),
Antigravity CLI (`agy -p`), OpenCode (`opencode run`), or any custom CLI via `--cmd`.

Every step spawns a fresh stateless CLI process receiving strictly A_t = (P, Σ_t, O_t),
extracts the JSON step output, validates & merges ΔΣ_t through the native Rust `skill-state`
engine, and physically discards all reasoning traces R_t between steps.
"""

import argparse
import json
import os
import re
import shlex
import shutil
import subprocess
import sys
import uuid

RUNNER_PRESETS = {
    "claude": ["claude", "-p"],
    "codex": ["codex", "exec", "-"],
    "gemini": ["gemini", "-p"],
    "agy": ["agy", "-p"],
    "opencode": ["opencode", "run"],
}

JSON_CONTRACT_FOOTER = """
IMPORTANT: End your response with a single fenced JSON block matching this exact structure:
```json
{
  "state_patch": {},
  "note": "short transition label",
  "observation_for_next_step": "concise factual output from actions taken in this step",
  "done": false,
  "summary": "1-sentence summary of progress"
}
```
"""


def resolve_bin(explicit: str | None) -> str:
    for candidate in (
        explicit,
        os.environ.get("SKILL_STATE_BIN"),
        shutil.which("skill-state"),
        os.path.expanduser("~/.local/bin/skill-state"),
        os.path.expanduser("~/.cargo/bin/skill-state"),
    ):
        if candidate and os.path.isfile(candidate) and os.access(candidate, os.X_OK):
            return candidate
    raise SystemExit("Error: could not find `skill-state` binary in PATH or ~/.local/bin.")


def run_engine(binary: str, *args: str) -> str:
    proc = subprocess.run([binary, "cli", *args], capture_output=True, text=True, check=False)
    if proc.returncode != 0:
        raise RuntimeError(proc.stderr.strip() or proc.stdout.strip() or "skill-state cli failed")
    return proc.stdout


def extract_json_object(text: str) -> dict:
    # Prefer the last fenced ```json ... ``` block; fall back to raw JSON parsing.
    blocks = re.findall(r"```(?:json)?\s*(\{.*?\})\s*```", text, flags=re.DOTALL)
    for candidate in reversed(blocks):
        try:
            obj = json.loads(candidate)
            if isinstance(obj, dict):
                return obj
        except json.JSONDecodeError:
            continue
    start = text.rfind("{")
    end = text.rfind("}")
    if start != -1 and end > start:
        return json.loads(text[start : end + 1])
    raise ValueError("Agent output did not contain a valid JSON object.")


def invoke_agent_step(cmd_template: list[str], prompt: str, cwd: str | None) -> str:
    if not cmd_template:
        raise RuntimeError("Empty agent command template.")
    # Pass prompt via stdin for codex `-`, or as final argument for `-p` style CLIs.
    try:
        if cmd_template[-1] == "-":
            proc = subprocess.run(
                cmd_template,
                input=prompt,
                text=True,
                capture_output=True,
                cwd=cwd,
                check=False,
            )
        else:
            proc = subprocess.run(
                [*cmd_template, prompt],
                text=True,
                capture_output=True,
                cwd=cwd,
                check=False,
            )
    except FileNotFoundError as err:
        raise RuntimeError(
            f"Agent CLI '{cmd_template[0]}' not found in PATH. Install it or pass --cmd."
        ) from err
    if proc.returncode != 0:
        raise RuntimeError(
            f"Agent command exited with {proc.returncode}: {(proc.stderr or proc.stdout).strip()[:600]}"
        )
    return proc.stdout


def main() -> int:
    ap = argparse.ArgumentParser(description="Universal O(1) SKILL.state bounded runner")
    ap.add_argument("--skill-dir", required=True, help="Directory containing SKILL.md and state.schema.json")
    ap.add_argument("--goal", required=True, help="Concrete task goal")
    ap.add_argument("--runner", choices=sorted(RUNNER_PRESETS.keys()), default="claude", help="Agent CLI preset")
    ap.add_argument("--cmd", default=None, help="Custom agent command overriding --runner (e.g. 'my-cli -p')")
    ap.add_argument("--session", default=None, help="Explicit session key (auto-generated if omitted)")
    ap.add_argument("--initial-json", default="{}", help="Optional initial Σ_0 JSON object")
    ap.add_argument("--max-steps", type=int, default=20, help="Maximum bounded steps")
    ap.add_argument("--max-bytes", type=int, default=16384, help="Hard byte bound on Σ_t")
    ap.add_argument("--cwd", default=None, help="Working directory for the agent CLI")
    ap.add_argument("--bin", default=None, help="Path to skill-state binary")
    args = ap.parse_args()

    binary = resolve_bin(args.bin)
    skill_dir = os.path.abspath(args.skill_dir)
    skill_md = os.path.join(skill_dir, "SKILL.md")
    skill_name = os.path.basename(os.path.normpath(skill_dir))
    session_key = args.session or f"cli-{uuid.uuid4().hex[:10]}"
    cmd_template = shlex.split(args.cmd) if args.cmd else RUNNER_PRESETS[args.runner]

    run_engine(binary, "validate", "--skill-dir", skill_dir)

    try:
        init_state = json.loads(args.initial_json)
    except json.JSONDecodeError as err:
        raise SystemExit(f"Error: invalid --initial-json: {err}")
    if not isinstance(init_state, dict):
        raise SystemExit("Error: --initial-json must be a JSON object.")
    init_state.setdefault("goal", args.goal)
    init_state.setdefault("goal_status", "in_progress")

    init_out = json.loads(
        run_engine(
            binary,
            "init",
            "--session",
            session_key,
            "--skill",
            skill_name,
            "--skill-dir",
            skill_dir,
            "--initial-json",
            json.dumps(init_state),
            "--max-bytes",
            str(args.max_bytes),
        )
    )
    print(
        f"[skill-state] init session={session_key} rev={init_out['rev']} "
        f"({init_out['state_bytes']}/{init_out['max_state_bytes']}B)",
        file=sys.stderr,
    )

    observation = f"Task goal: {args.goal}"
    final_state = init_out["state"]
    last_summary = ""

    try:
        for step in range(1, args.max_steps + 1):
            prompt = (
                run_engine(
                    binary,
                    "render-prompt",
                    "--session",
                    session_key,
                    "--skill-md",
                    skill_md,
                    "--observation",
                    observation[:4000],
                    "--step",
                    str(step),
                )
                + "\n"
                + JSON_CONTRACT_FOOTER
            )

            raw_out = invoke_agent_step(cmd_template, prompt, args.cwd)
            try:
                res = extract_json_object(raw_out)
            except Exception as err:
                observation = (
                    f"PREVIOUS OUTPUT FAILED JSON EXTRACTION: {err}. Emit a valid ```json``` block."
                )
                continue

            patch = res.get("state_patch") or {}
            note = res.get("note") or f"step-{step}"
            try:
                patched = json.loads(
                    run_engine(
                        binary,
                        "patch",
                        "--session",
                        session_key,
                        "--patch-json",
                        json.dumps(patch),
                        "--note",
                        note,
                    )
                )
            except RuntimeError as err:
                print(f"[skill-state] step {step} patch rejected: {err}", file=sys.stderr)
                observation = f"PREVIOUS PATCH REJECTED BY RUNTIME: {err}. Repair state_patch."
                continue

            final_state = patched["state"]
            last_summary = res.get("summary", "")
            print(
                f"[skill-state] step {step} -> rev={patched['rev']} "
                f"state={patched['state_bytes']}B (~{patched['approx_tokens']} tok) | {last_summary}",
                file=sys.stderr,
            )

            status = final_state.get("goal_status") if isinstance(final_state, dict) else None
            if res.get("done") or status in ("done", "blocked", "aborted"):
                break
            observation = res.get("observation_for_next_step") or "(no observation)"
    except KeyboardInterrupt:
        print(
            f"\n[skill-state] interrupted; state preserved in session '{session_key}'",
            file=sys.stderr,
        )
        return 130

    print(
        json.dumps(
            {
                "session_key": session_key,
                "skill_name": skill_name,
                "summary": last_summary,
                "final_state": final_state,
            },
            indent=2,
            ensure_ascii=False,
        )
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
