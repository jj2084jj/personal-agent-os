# `sk-persona` Deep Mode Protocol

Load this reference **only** when running at `weight: deep` (new consumer/B2B product launches or major repositioning).

1. **Jobs-to-be-Done (JTBD) & Context Map:** Define the triggering situation, primary device/network environment (e.g., mobile on unstable LTE, desktop power user), time budget, and desired outcome for each persona.
2. **Anti-Persona & Feature-Creep Guardrails:** Explicitly list power-user or edge-market personas you will *not* optimize for, feeding directly into `Non-Goal:` entries in `orch-kit todo lock`.
3. **Activation & Abandonment Scenarios:** Document concrete drop-off triggers (e.g., >3s initial load, ambiguous empty states, technical jargon in error messages, lost draft on refresh) as directly testable acceptance criteria for `sk-qa`.
4. **Copy & Defaults Contract:** Specify default settings, tone of voice, and error-recovery phrasing so `sk-dev` avoids developer-centric jargon.
