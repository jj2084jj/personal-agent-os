# Code Review

Review a diff for correctness bugs first, then clarity.

1. Get the actual diff (git diff / the PR) and read the surrounding code, not just changed lines.
2. Look for: wrong logic, missed edge cases, error handling that loses data, security issues, broken callers.
3. Each finding: file:line, the failing scenario, the fix. Skip pure style nits unless asked.
4. Say clearly when you found nothing significant.
