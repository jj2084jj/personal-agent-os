# `sk-dev` Deep Mode Protocol

Load this reference **only** when `sk-pm` assigns `weight: deep` (Track 2 or Fan-Out).

1. **Vertical Slice Delivery:** Implement one end-to-end user-flow slice across UI -> API -> DB at a time against the locked system contract (state transitions, permissions, API shapes) and run targeted slice tests before handoff.
2. **Strict Scope Fence:** Respect `Non-Goal:` items and `Forbidden:` paths in `.agents/.todo-lock.json`.
3. **State & Migration Safety:** Ensure atomic writes, idempotent retries, and clean rollback behavior for stateful or multi-step updates.
4. **Handoff Hygiene:** Confirm every deferred or blocked item's status right before handoff so `sk-verifier` runs the single final `orch-kit check --isolated` pass cleanly. When running as a Fan-Out candidate, summarize trade-offs concisely in your assigned worktree.
