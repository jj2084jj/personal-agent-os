# Debugging

Find the root cause of a bug before changing code.

1. Reproduce the bug with the smallest command or input.
2. Read the full error and trace the real code path; check every caller of the function you suspect.
3. Form one hypothesis at a time and test it with evidence (logs, prints, a failing test).
4. Fix the root cause, not the symptom, then rerun the reproduction.
5. Report cause, fix, and how you verified it.
