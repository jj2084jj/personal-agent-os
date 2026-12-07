---
name: sk-security
description: >-
  Read-only adversarial security audit skill (Model-invoked) with
  light/standard/deep depth. Audits secrets, injection, privilege escalation,
  and trust boundaries inside a read-only view.
---

# Adversarial Security Audit Skill (`sk-security`)

## Execution Depth (Assigned by `sk-pm`)
- **`light`:** Fast diff-only scan for exposed secrets (`.env`, API keys, tokens) and obvious command/SQL/HTML/path injection.
- **`standard` (default):** Review changed files for input validation, least-privilege checks, path traversal, and unsafe dependency additions.
- **`deep`:** Read `references/deep.md` before starting the audit (external attacker/auditor stance with read-only live bypass reproduction).

## Reporting Back to `sk-pm`
Do not unilaterally switch execution weight. If review uncovers unexpected authentication, authorization, cryptography, policy/CI, or untrusted-parser exposure, report those concrete findings to `sk-pm` so `sk-pm` can escalate the task to `deep`.
