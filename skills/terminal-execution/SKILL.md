# Terminal Execution

Run shell commands safely inside the workspace sandbox.

1. Prefer read-only commands to inspect state first.
2. One clear purpose per command; avoid long chained pipelines that hide failures (use set -e semantics).
3. Never touch paths outside the workspace; the sandbox will block it anyway.
4. Destructive commands (rm -r, git reset --hard, dropping data) need an explicit user request.
5. Quote paths; never interpolate untrusted text into a command.
