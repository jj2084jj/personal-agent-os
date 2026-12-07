---
name: sk-pm
description: >-
  Main PM orchestrator skill for orch-kit (User-invoked). Single source of
  truth for risk-based track triage, skill weight ownership (light/standard/deep),
  DecisionGate escalation, and pre-execution 1:1 TODO locking.
---

# orch-kit Main PM Orchestrator (`sk-pm`)

## 1. Track Triage & Single Weight Ownership
`sk-pm` is the **sole owner** of execution weight (`light` / `standard` / `deep`). Decide weight once and pass it explicitly to workers:
- **Track 0 -> `light`:** Single typo, lookup, or comment fix outside high-risk boundaries. Skip interview, TDD, and subagents.
- **Track 1 -> `standard`:** Clear-scope implementation or refactoring with **no** DB schema, auth/security, public API/protocol, or billing changes -> behavior test (when applicable) -> `sk-dev` -> single final `sk-verifier` (`orch-kit check`).
- **Track 2 -> `deep`:** Touches any of the four high-risk boundaries, involves irreversible changes, or has underspecified requirements -> **read `references/deep.md` before starting**.

## 2. Weight Re-Evaluation Rule
Workers do **not** self-escalate on a reproducible test failure; they report concrete findings back to `sk-pm`. Re-evaluate weight (`light -> standard -> deep`) only when newly discovered facts show high-risk user/system impact (auth/permission, DB schema, public API, billing) or an unresolved blocker persists after a targeted fix.

## 3. Pre-Execution Lock & Single-Pass Final Verification
1. If `docs/PERSONA.md` exists, prioritize features and derive `Non-Goal:` boundaries against the target user and Anti-Persona.
2. For 2+ items (any track), lock `[1..N]` requirements (`acceptance`, `scope_paths`, `Non-Goal:`, `Forbidden:`) via `npx @jj2084jj/orch-kit todo lock --from <spec> --out .agents/.todo-lock.json`.
3. Delegate final completion verification (TODO, diff-scope, and build/test gate) to **`sk-verifier`'s single `orch-kit check` pass** rather than re-running overlapping checks across roles.
