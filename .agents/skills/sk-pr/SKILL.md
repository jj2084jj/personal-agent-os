---
name: sk-pr
description: >-
  Standard Git PR description skill (Model-invoked) with light/standard/deep
  output depth. Reuses CLI-generated 1:1 reconciliation tables so the agent
  focuses on user-facing changes and residual risks.
---

# Standard Git PR Skill (`sk-pr`)

## Execution Depth (Assigned by `sk-pm`)
- **`light`:** Concise 3–5 line summary of user-visible changes plus the observed verification result. Do not regenerate a full table for small PRs.
- **`standard` (default):** Embed the CLI-generated table from `npx @jj2084jj/orch-kit todo pr-table --todo <report> --lock <lock> [--evidence <ev.json>]`, then write only (1) user-facing impact and (2) residual risks.
- **`deep`:** Read `references/deep.md` and emit the full 4-section PR report using the CLI-generated table.
