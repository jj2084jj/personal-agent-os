# `sk-pm` Deep Mode Protocol (Track 2 & High-Risk / Ambiguous Work)

Load this reference **only** when running at `weight: deep` (Track 2 or escalated tasks).

## 1. Pre-Test Deep Interview & 3-Minute Pre-Mortem
Before locking TODOs or writing tests, run a focused design interview (e.g., `/grill-me`) and pre-mortem to resolve:
- **Non-goals & scope fence:** Explicitly list `Non-Goal:` items and `Forbidden:` paths that must not be modified.
- **Pre-mortem (top 3 failure modes):** Assume the change failed in production and list the 3 most likely causes (rollback, crash-midway, permission boundary, migration edge cases).
- **One-Way Door decisions (ADR Lite):** Record hard-to-reverse decisions in `docs/DECISIONS.md` (`Decision / Why / Rejected Alternatives / Reversal Cost`).

## 2. Lightweight System Spec (New Full-Stack / Multi-Layer Features)
Before splitting work across UI, API, and DB, lock a concise 5-part contract (in `docs/PRD.md` or task spec) so layers cannot drift:
1. **Problem & MVP Boundary:** Must-have vs. Won't-have (`Non-Goal`).
2. **Core User Flow:** 3–7 sequential screen/action steps aligned with `docs/PERSONA.md`.
3. **Domain Rules & State Transitions:** Valid states and exact transition triggers.
4. **Permission Matrix:** Allowed vs. denied actions per role.
5. **API / Data Contract:** Request, response, and error shapes.

## 3. Full Track 2 Pipeline (Vertical Slices)
1. Isolated worktree -> `orch-kit todo lock` -> pre-audit.
2. Slice new features **vertically** (one end-to-end user flow across UI -> API -> DB per slice) rather than horizontally.
3. Per slice: `sk-qa` (behavior-first Red tests + rollback rehearsal) -> `sk-dev` (parallel non-overlapping `scope_paths` or Isolated Fan-Out).
4. `sk-qa || sk-verifier (deep) || sk-security (deep)` + `orch-kit gate --isolated` + `gate --diff-scope`.
5. `sk-reflector (light)` -> `sk-pr (deep)`.

## 4. DecisionGate & Isolated Fan-Out
- On ambiguity or scope conflict, workers return `status: blocked` with explicit questions -> PM resolves up to 2 rounds; escalate policy, security, and billing decisions to the Owner.
- For high-uncertainty changes, run 2–3 isolated candidates and select one winner among candidates passing `sk-verifier`, `sk-security`, and `orch-kit gate`.
