# `sk-pr` Deep Mode Protocol

Load this reference **only** when `sk-pm` assigns `weight: deep` (Track 2 or high-risk PRs).

Generate the `[1..N]` table and observed check block mechanically via `npx @jj2084jj/orch-kit todo pr-table --todo <report> --lock <lock> --evidence <ev.json>` instead of rewriting it by hand, then complete the four sections:
1. **Changes & Verification:** User-facing summary + embedded CLI-generated 1:1 reconciliation table & observed gate block.
2. **Screenshots (AS-IS -> TO-BE / TODO):** Before/after visual comparison when `project.config.json#orchestration.screenshotTool` is configured (mark `N/A` with reason when `null` or non-UI work).
3. **Issues & Risks (Merge-Danger):** `Two-Way Door` vs `One-Way Door` classification, blast radius, DecisionGate log, policy changes, and residual risks.
4. **Trade-offs & Considerations:** Design trade-offs, Fan-Out alternative comparisons, ADR Lite links, and `sk-reflector` candidates.
