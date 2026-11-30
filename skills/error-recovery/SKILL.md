# Error Recovery

Recover from a failed step without making things worse.

1. Stop. Read the full error; identify which step failed and what state it left behind.
2. Classify: transient (retry once), input error (fix input), or unknown side effect.
3. If an external side effect may have happened (sent, posted, paid, deployed), do NOT retry. Check whether it happened first and tell the user.
4. Never loop on the same failing action more than twice; re-plan or ask the user.
5. Leave the workspace in a clean, explained state.
