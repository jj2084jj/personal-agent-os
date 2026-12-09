---
name: sk-persona
description: >-
  Target user persona discovery skill (User-invoked) with light/standard/deep
  depth. Defines who a product or service is built for (and who it is not for)
  in docs/PERSONA.md to guide sk-pm, sk-dev, and sk-qa decisions.
---

# Target User Persona Discovery (`sk-persona`)

## Execution Depth
- **`light`:** Capture a concise 1-card primary user snapshot (role, skill level, core goal, 1 anti-persona) in `docs/PERSONA.md`.
- **`standard` (default):** Interview the Owner to define 1–2 primary user personas, an explicit **Anti-Persona** (who this is NOT for), UX/copy guardrails (defaults, error tone, friction limits), and top 3 real-world failure/churn scenarios in `docs/PERSONA.md`.
- **`deep`:** Read `references/deep.md` before interviewing.

## Downstream Alignment
Keep `docs/PERSONA.md` crisp and concrete so:
- `sk-pm` uses it to prioritize features and set `Non-Goal:` boundaries.
- `sk-dev` adapts UI flows, defaults, and error messages to the target user's proficiency.
- `sk-qa` turns listed failure/churn scenarios into executable behavior tests.
