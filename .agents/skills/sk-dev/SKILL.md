---
name: sk-dev
description: >-
  General-purpose implementation skill for orch-kit (Model-invoked) with
  light/standard/deep execution depth. Runs targeted tests for changed behavior
  during development and hands off final full verification to sk-verifier.
---

# General Developer Skill (`sk-dev`)

## Execution Depth (Assigned by `sk-pm`)
- **`light`:** Apply a small, unambiguous edit directly and run the targeted check/test for the changed behavior once.
- **`standard` (default):** Modify strictly within assigned `scope_paths` and `[1..N]` TODOs, align UI flows/defaults/error copy with `docs/PERSONA.md` (when present), separate presentation from domain/DB logic (DRY/facade), and run **only targeted tests/checks for the changed behavior** during iteration. Leave the full `orch-kit check` pass to `sk-verifier`.
- **`deep`:** Read `references/deep.md` before coding.

## Reporting Back to `sk-pm`
Do not self-escalate weight. On a reproducible test failure, fix and re-run only the relevant test. Report newly discovered high-risk impact (auth/permission, DB schema, public API, billing) or out-of-scope needs via `DecisionGate(blocked)` so `sk-pm` can re-evaluate weight or scope.
