"""True O(1) Bounded SKILL.state Execution Loop for Antigravity (`run_workflow`).

Implements arXiv:2608.26263 directly on top of `agy` dynamic workflows and the
native Rust `skill-state` engine:
  At each step t = 1..max_steps:
    1. Construct bounded tuple A_t = (P, Σ_t, O_t) via `skill-state cli render-prompt`.
    2. Invoke a FRESH single-use `agent(...)` with strict JSON output schema.
       Prior reasoning traces R_{t-1} and older observations are physically absent.
    3. Validate & merge ΔΣ_t into Σ_{t+1} = Σ_t ⊕ ΔΣ_t via `skill-state cli patch`.
       On schema/bound rejection, feed only the validation error back as O_{t+1}.
    4. Terminate when `done == True` or `goal_status in ("done", "blocked", "aborted")`.
"""

import json
import os
import shutil
import subprocess
import uuid


def resolve_bin():
    for candidate in (
        os.environ.get("SKILL_STATE_BIN"),
        shutil.which("skill-state"),
        os.path.expanduser("~/.local/bin/skill-state"),
        os.path.expanduser("~/.cargo/bin/skill-state"),
        os.path.expanduser("~/.gemini/config/plugins/skill-state/bin/skill-state"),
    ):
        if candidate and os.path.isfile(candidate) and os.access(candidate, os.X_OK):
            return candidate
    raise RuntimeError(
        "Could not locate `skill-state` binary. Install it to PATH or set SKILL_STATE_BIN."
    )


BIN = resolve_bin()

STEP_OUTPUT_SCHEMA = {
    "type": "object",
    "required": ["state_patch", "observation_for_next_step", "done", "summary"],
    "properties": {
        "state_patch": {
            "type": "object",
            "description": "Minimal RFC 7396 state delta ΔΣ_t (omit unchanged keys; use null to delete; use $append/$remove/$set for arrays).",
        },
        "note": {
            "type": "string",
            "description": "Short 1-line label for this state transition.",
        },
        "observation_for_next_step": {
            "type": "string",
            "description": "Concise observation O_{t+1} distilled from actions executed in this step (keep under 1500 chars).",
        },
        "done": {
            "type": "boolean",
            "description": "True only when the skill goal is fully verified or irremediably blocked.",
        },
        "summary": {
            "type": "string",
            "description": "Concise step or final summary.",
        },
    },
}


def run_engine(*cli_args):
    proc = subprocess.run(
        [BIN, "cli", *cli_args],
        capture_output=True,
        text=True,
        check=False,
    )
    if proc.returncode != 0:
        raise RuntimeError(proc.stderr.strip() or proc.stdout.strip() or "skill-state cli failed")
    return proc.stdout


skill_dir = args["skill_dir"]
skill_md = os.path.join(skill_dir, "SKILL.md")
skill_name = os.path.basename(os.path.normpath(skill_dir))
goal = args.get("goal", "")
session_key = args.get("session_key") or f"wf-{CONVERSATION_ID[:12]}-{uuid.uuid4().hex[:6]}"
max_steps = int(args.get("max_steps", 20))
max_tokens = int(args.get("max_tokens", 300_000))
max_seconds = int(args.get("max_seconds", 600))
max_bytes = int(args.get("max_state_bytes", 16_384))
model_tier = args.get("model", "inherit")
initial_state = dict(args.get("initial_state") or {})
if goal and "goal" not in initial_state:
    initial_state["goal"] = goal
initial_state.setdefault("goal_status", "in_progress")

phase("Init SKILL.state")
validate_out = run_engine("validate", "--skill-dir", skill_dir)
log(f"Validated skill '{skill_name}': {validate_out.strip()}")

init_out = json.loads(
    run_engine(
        "init",
        "--session",
        session_key,
        "--skill",
        skill_name,
        "--skill-dir",
        skill_dir,
        "--initial-json",
        json.dumps(initial_state),
        "--max-bytes",
        str(max_bytes),
    )
)
log(
    f"Initialized Σ_0 (session={session_key}, rev={init_out['rev']}, "
    f"{init_out['state_bytes']}/{init_out['max_state_bytes']}B)"
)


async def bounded_loop(scope):
    observation = args.get("initial_observation") or f"Task goal: {goal}"
    last_summary = ""
    final_state = init_out["state"]

    for step in range(1, max_steps + 1):
        phase(f"Step {step}")
        prompt = run_engine(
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

        # Single-use agent -> physically discards R_t and all prior observations upon completion.
        res = await agent(
            prompt,
            schema=STEP_OUTPUT_SCHEMA,
            role=f"{skill_name} step {step}",
            model=model_tier,
        )

        patch = res.get("state_patch") or {}
        note = res.get("note") or f"step-{step}"
        try:
            patched = json.loads(
                run_engine(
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
            log(f"Step {step} patch rejected by schema/bounds: {err}")
            observation = (
                f"PREVIOUS PATCH REJECTED BY RUNTIME: {err}\n"
                f"Previous step summary: {res.get('summary', '')}\n"
                f"Fix the patch to satisfy state.schema.json and max_state_bytes."
            )
            continue

        final_state = patched["state"]
        last_summary = res.get("summary", "")
        spent = tokens_used(scope)["total_tokens"]
        log(
            f"Step {step} -> rev={patched['rev']} | "
            f"state={patched['state_bytes']}B (~{patched['approx_tokens']} tok) | "
            f"cumulative_tokens={spent} | {last_summary}"
        )

        status = final_state.get("goal_status") if isinstance(final_state, dict) else None
        if res.get("done") or status in ("done", "blocked", "aborted"):
            break

        observation = res.get("observation_for_next_step") or "(no observation)"

    return {
        "session_key": session_key,
        "skill_name": skill_name,
        "summary": last_summary,
        "final_state": final_state,
        "tokens": tokens_used(scope),
    }


try:
    result = await with_budget(
        bounded_loop,
        max_tokens=max_tokens,
        max_agents=max_steps,
        max_seconds=max_seconds,
    )
    print(json.dumps(result, indent=2, ensure_ascii=False))
except BudgetExceeded as exc:
    current = json.loads(run_engine("get", "--session", session_key))
    log(f"Budget exceeded cleanly; Σ_t preserved at rev={current.get('rev')}: {exc}")
    print(
        json.dumps(
            {
                "session_key": session_key,
                "status": "budget_exceeded",
                "reason": str(exc),
                "preserved_state": current,
            },
            indent=2,
            ensure_ascii=False,
        )
    )
