# `sk-qa` Deep Mode Protocol

Load this reference **only** when running at `weight: deep` (Track 2 or escalated tasks).

1. **Boundary & Adversarial Matrix:** Explicitly cover empty/malformed inputs, non-ASCII/Unicode/whitespace/special-character paths, nonexistent flags/refs, file renames, parent/ancestor/non-empty target directories, concurrency races, offline fallbacks, and permission-denied paths (`EACCES`/`EPERM`).
2. **Interrupted-Execution Rollback Rehearsal:** For stateful, migration, or multi-step file/DB changes, include at least one crash-midway or rollback recovery test proving safe retry.
3. **Contract Isolation:** Assert observable public interfaces, exit codes, and side effects rather than fragile private implementation details.
4. **Honest Unverified List:** List any checks that could not run in the current environment separately as unverified instead of marking them passing.
