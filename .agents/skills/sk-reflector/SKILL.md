---
name: sk-reflector
description: >-
  Read-only post-task reflection skill (Model-invoked, 0 idle LLM calls, no
  auto-promotion) that runs once at task completion to extract recurring errors
  and improvement proposals as Candidate JSON only.
---

# Candidate-Only Reflection Skill (`sk-reflector`)

- **Read-Only & No Auto-Promotion:** Never overwrite code, docs, or skills directly; emit JSON-only candidate proposals targeting `.agents/local-overrides/`.
- **Zero Idle LLM Calls:** Never run on a background loop; execute once at milestone completion.
- **Promotion Gate:** Apply candidates only after holdout verification passes and the Owner grants explicit approval.
