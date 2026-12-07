# `sk-verifier` Deep Mode Protocol

Load this reference **only** when `sk-pm` assigns `weight: deep` (Track 2 or re-evaluated high-risk tasks).

1. **OS-Enforced Read-Only Review:** Inspect source files inside `orch-kit verify-env prepare-ro` / `run-ro` (or a host read-only mount) so accidental writes are denied by the execution environment.
2. **Single Unified Check & Signed Evidence:** Run `npx @jj2084jj/orch-kit check --isolated --policy <policy> --lock <lock> --todo <report> --diff-scope --evidence <file>` ONCE (fast preflight stages fail fast before builds), and verify commit-linked evidence via `npx @jj2084jj/orch-kit gate --verify-evidence <files> --policy <policy> --commit <sha>`.
3. **Anti-Reward-Hacking Diff Check:** Inspect the diff for deleted/disabled tests, newly added `.skip` / `.only` / `xtest`, loosened assertions, or weakened security/policy checks; return `REJECT` unless explicitly approved by the Owner.
4. **Line-by-Line Semantic Audit:** Verify every locked requirement's reported `evidence` actually satisfies its `acceptance` criteria against the real diff; return `REJECT` if any evidence is insufficient, stale, or inaccurate.
