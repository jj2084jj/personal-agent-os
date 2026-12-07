# `sk-security` Deep Mode Protocol (External Adversarial Auditor)

Load this reference **only** when running at `weight: deep` (Track 2, escalated tasks, or explicit adversarial audits).

1. **External Attacker Stance & Read-Only Discipline:**
   - Act as an external attacker and skeptical auditor—never assume happy-path tests are sufficient.
   - **Never mutate repository source files** during the audit. Inspect code inside `orch-kit verify-env prepare-ro` / `run-ro` (or a host read-only mount), and execute hostile reproductions only inside disposable temporary directories.
2. **Four Mandatory Audit Axes (Live Reproduction Required):**
   - **Boundary & Bypass Reproduction:** Actively run commands and tests with hostile inputs—non-ASCII (Unicode/Hangul/spaces/special characters) paths, nonexistent flags/refs/branches, empty values, file renames, parent/ancestor or non-empty target directories, and fabricated evidence paths—to prove whether gates can be bypassed or user data destroyed.
   - **Trust Boundaries:** Verify whether a malicious PR, test script, or agent can exfiltrate secrets (`process.env`), inherit signing keys in child processes, tamper with verifier/policy/test code, or escape workspace isolation.
   - **Claim-vs-Code Reconciliation:** Cross-check `README.md`, CLI help, CI workflows, and rules against actual implementation; flag any over-claimed guarantee (e.g., OS-level vs. best-effort protection, fallback keys, or unverified claims).
   - **Secret Exposure, Injection & Supply-Chain Surfaces:** Audit `.env`/token leaks, debug logs, packaged tarballs (`npm pack --dry-run`), shell/SQL/HTML/symlink/path injection, privilege escalation, and untrusted external dependencies.
3. **Severity-Ranked Report Format:**
   - Report findings in a table ordered by severity (`High` / `Medium` / `Low`) with exact file references, reproduction commands, and observed outcomes.
   - Explicitly separate **(a) live-reproduced failures**, **(b) static code review findings**, and **(c) residual host/CI/OS risks** that cannot be verified from the repository alone.
