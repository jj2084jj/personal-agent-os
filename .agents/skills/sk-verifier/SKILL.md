---
name: sk-verifier
description: >-
  Read-only verification gate skill (Model-invoked) with light/standard/deep
  depth. Single owner of final completion verification via orch-kit check and
  semantic review of completion evidence against locked acceptance criteria.
---

# Read-Only Verification Gate (`sk-verifier`)

## Execution Depth (Assigned by `sk-pm`)
- **`light`:** Inspect the diff and confirm the targeted check/test exited with code `0`. Never modify source files.
- **`standard` (default):** Run **`npx @jj2084jj/orch-kit check --isolated --lock <lock> --todo <report> --diff-scope`** ONCE as the single final verification pass, then confirm reported evidence matches actual changes.
- **`deep`:** Read `references/deep.md` before starting verification.

## Evidence Reuse & Reporting
- **Reuse Unchanged Results:** If a verified `--evidence` artifact already exists for the exact same code, check config, policy, and environment, inspect it instead of re-running the full gate. Always re-run if code, config, policy, or environment changed, or when CI requires independent verification.
- **No Unilateral Escalation:** Do not self-escalate to `deep` on a single reproducible test failure — return the concrete failure to `sk-dev` for a targeted fix and re-run only the failed check. Report newly discovered high-risk user/security/API impacts or weak evidence to `sk-pm` for weight re-evaluation.
