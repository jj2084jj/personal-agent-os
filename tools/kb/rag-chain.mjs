// Checks that every owner message saved in the RAG conversation store reached the policy documents:
// owner message (rag ledger) -> decision row (docs/decisions.tsv) -> policy grounds or the exclusion table.
// Usage: node tools/kb/rag-chain.mjs [--repo <root>] [--ledger <ledger.json>] [--strict]
//   --strict: a not-a-decision mark that reads like a decision and was not reviewed is a problem, not a warning.
//   ledger path: --ledger, else $RAG_LEDGER, else <repo>/rag/ledger/ledger.json
//   a repo with no saved conversation (rag/raw) and no ledger has not started yet and passes; saves without a ledger fail.
//   exit 1 when a message is still pending, links an unknown decision, or links a live decision that no policy places.
// Fix a pending message by reading it (python3 rag/pipeline.py deep <uuid>), then either record the
// decision and policy and run `python3 rag/ledger.py mark <uuid> linked D-NNN`, or mark it not-a-decision.
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

import { DECISION_LIKE, LEDGER_STATUSES, RAG_LEDGER_DEFAULT, RAG_LEDGER_ENV, RAG_RAW_DEFAULT, RULE_NUMBER_PATTERN } from './kb.constants.mjs';
import { decisionRows } from './kb.utils.mjs';
import { placedDecisions } from './policy.mjs';


// A decision-like ending or a number with a unit ("5개까지") needs a second look before it may stay not-a-decision.
function readsLikeDecision(text) {
  return DECISION_LIKE.test(text) || new RegExp(RULE_NUMBER_PATTERN.source).test(text);
}
function option(name) {
  const index = process.argv.indexOf(name);
  return index === -1 ? undefined : process.argv[index + 1];
}

const repoRoot = path.resolve(option('--repo') ?? path.join(path.dirname(fileURLToPath(import.meta.url)), '..', '..'));
const ledgerGiven = option('--ledger') ?? process.env[RAG_LEDGER_ENV];
const ledgerPath = ledgerGiven ?? path.join(repoRoot, RAG_LEDGER_DEFAULT);
const rawDir = path.join(repoRoot, RAG_RAW_DEFAULT);
const hasSaves = fs.existsSync(rawDir) && fs.readdirSync(rawDir).some((name) => fs.existsSync(path.join(rawDir, name, 'manifest.json')));
if (!fs.existsSync(ledgerPath) && !ledgerGiven && !hasSaves) {
  console.log(`owner turns 0 · no conversation saved yet (${RAG_RAW_DEFAULT} has no saves)`);
  console.log('ok');
  process.exit(0);
}
if (!fs.existsSync(ledgerPath)) {
  console.error(`error no RAG ledger at ${ledgerPath} (set --ledger or ${RAG_LEDGER_ENV})`);
  process.exit(1);
}

const decisions = decisionRows(fs.readFileSync(path.join(repoRoot, 'docs/decisions.tsv'), 'utf8'));
const byId = new Map(decisions.map((decision) => [decision.id, decision]));
const { placed, replacedBy } = placedDecisions({ repoRoot, decisions });
const ledger = Object.entries(JSON.parse(fs.readFileSync(ledgerPath, 'utf8')))
  .sort(([, left], [, right]) => String(left.at).localeCompare(String(right.at)));

const strict = process.argv.includes('--strict');
const counts = Object.fromEntries(LEDGER_STATUSES.map((status) => [status, 0]));
const problems = [];
const checks = [];
for (const [uuid, entry] of ledger) {
  counts[entry.status] = (counts[entry.status] ?? 0) + 1;
  const said = `${entry.at} ${String(entry.text ?? '').slice(0, 60).replace(/\s+/g, ' ')}`;
  if (entry.status === 'pending') problems.push(`pending ${uuid} (${said})`);
  if (entry.status === 'not-a-decision' && !entry.reviewed && readsLikeDecision(entry.text ?? '')) {
    checks.push(`check ${uuid}: marked not-a-decision but reads like a decision; read it, then mark it linked or mark it again with --reviewed (${said})`);
  }
  for (const id of entry.status === 'linked' ? entry.decisions ?? [] : []) {
    const decision = byId.get(id);
    if (!decision) problems.push(`${uuid} links ${id}, which decisions.tsv does not have (${said})`);
    else if (decision.status === '확정' && !replacedBy.has(id) && !placed.has(id)) {
      problems.push(`${uuid} links ${id}, which is in no policy and not excluded (${said})`);
    }
  }
}

console.log(`owner turns ${ledger.length} · ${LEDGER_STATUSES.map((status) => `${status} ${counts[status]}`).join(' · ')}`);
if (strict) problems.push(...checks);
else for (const check of checks) console.log(`warn  ${check}`);
for (const problem of problems) console.log(problem);
console.log(problems.length === 0 ? 'ok' : `failed: ${problems.length} problem(s)`);
process.exit(problems.length === 0 ? 0 : 1);
