# IMPOSSIBLE.md — Capability Frontier & Re-run Log

> Tracks tasks that agents attempted and failed to complete reliably, along with the exact prompt, model/runtime context, and failed verification check.
> As models, skills, and verification checks improve, re-run open entries and move resolved items to `solved`.

## Schema

Each entry records:
- **ID**: `IMP-NNN`
- **Task**: Short description of the goal
- **Status**: `open` | `solved`
- **Root Cause**: `vague_goal` | `missing_check` | `model_limit` | `env_constraint`
- **Model / Runtime**: e.g., `claude-sonnet-4-6 (claude-cli)`, `codex-cli`, `agy-cli`
- **Prompt**: Exact or canonical prompt given to the agent
- **Failed Check**: The automated test, policy rule, or verification criterion that failed
- **Re-run History**: Date, model, and outcome of each retry

---

## Open Frontier Entries

*(No open entries yet. Record failed ambitious runs here or via `pao-host impossible` / AI Office UI once Phase 3 lands.)*

---

## Solved Entries

*(Entries promoted from `open` after passing verification on a newer model or improved check.)*
