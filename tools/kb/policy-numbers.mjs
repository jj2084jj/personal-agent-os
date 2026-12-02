// Checks that every number a live decision states reaches the rule sentence (무엇) of a policy that cites it.
// A policy that cites D-187 ("5번 틀리면 15분") but never says "15분" has lost a condition on the way.
import path from 'node:path';

import { NUMBER_EXCEPTIONS } from './kb.constants.mjs';
import { readIfExists, ruleNumbers as numbers, splitRefs } from './kb.utils.mjs';

function exceptions(repoRoot) {
  const rows = (readIfExists(path.join(repoRoot, NUMBER_EXCEPTIONS)) ?? '').split('\n').filter((line) => line.trim() && !line.startsWith('#'));
  return new Set(rows.map((line) => line.split('\t')).map(([id, number]) => `${id} ${numbers(number)[0]?.key}`));
}

export function checkNumbers(repoRoot, policies, decisionsById, replacedBy, strict, report) {
  const reviewed = exceptions(repoRoot);
  const citing = new Map();
  for (const policy of policies) {
    if (policy.status === '폐기') continue;
    for (const ref of splitRefs(policy.fields['근거'])) citing.set(ref, [...(citing.get(ref) ?? []), policy]);
  }
  for (const [id, cited] of citing) {
    const decision = decisionsById.get(id);
    if (!decision || decision.status !== '확정' || replacedBy.has(id)) continue;
    // The rule sentence (무엇) must state the number; an example alone does not prove the rule set it.
    const present = new Set(cited.flatMap((policy) => numbers(policy.fields['무엇'] ?? '')).map((n) => n.key));
    const fresh = numbers(decision.decision).filter((n) => !present.has(n.key) && !reviewed.has(`${id} ${n.key}`));
    const missing = [...new Map(fresh.map((n) => [n.key, n])).values()];
    for (const number of missing) {
      const message = `number: ${id} says "${number.shown}" but its policies (${cited.map((policy) => policy.id).join(', ')}) do not`;
      (strict ? report.errors : report.warnings).push(message);
    }
  }
}
