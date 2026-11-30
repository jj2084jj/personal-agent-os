# Adversarial Review

Attack a plan, change, or claim to find how it fails before it ships.

1. Assume the work is wrong. List the ways it could fail: bad inputs, concurrency, partial failure, security, scale.
2. For each, find concrete evidence in the code or output, not hypotheticals.
3. Rank findings by impact x likelihood. Drop ones you cannot substantiate.
4. For each surviving finding give: where, the failing scenario, and the smallest fix.
