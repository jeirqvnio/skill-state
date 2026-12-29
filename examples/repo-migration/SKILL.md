---
name: repo-migration
description: >-
  Example SKILL.state stateful skill for multi-file codebase migrations with
  strict O(1) execution state tracking, file queue management, and verification gates.
---

# Repository Migration (Stateful Skill Example)

Perform a multi-file migration cleanly without losing track of remaining files or failing tests across long horizons.

## Procedure

1. **Discover (`phase: "discover"`)**:
   - Inventory all target files matching the migration goal.
   - Emit `state_patch` populating `remaining_files` (`$set`), `facts.total_files`, and transitioning `phase` to `"migrate"`.
2. **Migrate (`phase: "migrate"`)**:
   - Pop 1–3 files from `remaining_files`.
   - Apply edits, run targeted checks, then emit a minimal `state_patch`:
     - `remaining_files`: `{"$remove": ["path/a", "path/b"]}`
     - `migrated_files`: `{"$append": ["path/a", "path/b"]}`
     - Record any discovered breaking patterns in `facts`.
   - Once `remaining_files` is empty, transition `phase` to `"verify"`.
3. **Verify (`phase: "verify"`)**:
   - Run the full build and test suite.
   - If all checks pass, patch `goal_status: "done"`, `tests_passed: true`, and `phase: "complete"`.
   - If failures remain, record them in `blockers` and patch `phase: "migrate"` with failing files re-queued.

## State Discipline

- Always use `skill_state_patch` (or `state_patch` in bounded mode) with **minimal deltas**.
- Never copy unchanged keys; delete obsolete temporary keys with `null`.
