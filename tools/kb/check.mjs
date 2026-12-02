// Checks the knowledge base: findings format, decision and question references, baseline coverage, and policy documents.
// Usage: node tools/kb/check.mjs [repoRoot] [--strict] [--update-doc-baseline]
//   exit 1 on errors; uncovered findings and decisions not yet in a policy are warnings, or errors with --strict.
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

import {
  DECISION_COLUMNS,
  DECISION_STATUSES,
  DISPOSITIONS,
  NEEDS_DECISION,
  REQUIRED_DECISION_COLUMNS,
  REQUIRED_FINDING_FIELDS,
  SUPERSEDE_SENTENCE_FROM,
} from './kb.constants.mjs';
import { decisionNumber, readProjectConfig, splitRefs, toDecision } from './kb.utils.mjs';
import { checkPolicies } from './policy.mjs';
import { checkDocsIndex } from './docs-index.mjs';
import { checkRuleSources } from './rule-sources.mjs';

const args = process.argv.slice(2);
const strict = args.includes('--strict');
const updateDocBaseline = args.includes('--update-doc-baseline');
const rootArg = args.find((arg) => !arg.startsWith('--'));
const repoRoot = path.resolve(rootArg ?? path.join(path.dirname(fileURLToPath(import.meta.url)), '..', '..'));
const findingsPath = path.join(repoRoot, 'docs/baseline/findings.md');
const decisionsPath = path.join(repoRoot, 'docs/decisions.tsv');
const questionsPath = path.join(repoRoot, 'docs/open-questions.md');

const errors = [];
const warnings = [];

const project = readProjectConfig(repoRoot);
errors.push(...project.errors);
const findingPrefixes = project.config?.findingPrefixes ?? [];

function parseFindings(text) {
  const blocks = text.split(/^### /m).slice(1);
  return blocks.map((block) => {
    const [heading, ...rest] = block.split('\n');
    const id = heading.split(' ')[0];
    const fields = {};
    for (const line of rest) {
      const match = line.match(/^- (처리|사실|증거|대조): (.+)$/);
      if (match) fields[match[1]] = match[2].trim();
    }
    return { id, heading: heading.trim(), fields };
  });
}

function checkFindings(findings) {
  const seen = new Set();
  for (const finding of findings) {
    const [prefix, number] = finding.id.split('-');
    if (!findingPrefixes.includes(prefix) || !/^\d{2}$/.test(number ?? '')) {
      errors.push(`findings: bad id "${finding.id}" (expected ${findingPrefixes.join('|')}-NN)`);
    }
    if (seen.has(finding.id)) errors.push(`findings: duplicate id ${finding.id}`);
    seen.add(finding.id);
    for (const field of REQUIRED_FINDING_FIELDS) {
      if (!finding.fields[field]) errors.push(`findings: ${finding.id} is missing "- ${field}:"`);
    }
    const disposition = finding.fields['처리'];
    if (disposition && !DISPOSITIONS.includes(disposition)) {
      errors.push(`findings: ${finding.id} has unknown 처리 "${disposition}" (allowed: ${DISPOSITIONS.join(', ')})`);
    }
  }
  return seen;
}

function parseDecisions(text) {
  const lines = text.split('\n').filter((line) => line.trim() !== '');
  const header = lines[0]?.split('\t') ?? [];
  if (header.join('\t') !== DECISION_COLUMNS.join('\t')) {
    errors.push(`decisions: header must be "${DECISION_COLUMNS.join('\\t')}"`);
  }
  return lines.slice(1).map((line, index) => {
    const cells = line.split('\t');
    if (cells.length < REQUIRED_DECISION_COLUMNS || cells.length > DECISION_COLUMNS.length) {
      errors.push(`decisions: row ${index + 2} has ${cells.length} columns, expected ${REQUIRED_DECISION_COLUMNS}-${DECISION_COLUMNS.length}`);
    }
    return toDecision(line);
  });
}

// "supersedes" means the old decision stops applying. A row must say so in words, so a merely related id cannot slip in.
function checkSupersedeSentence(decision) {
  if (decisionNumber(decision.id) < SUPERSEDE_SENTENCE_FROM) return;
  const text = `${decision.decision} ${decision.why}`;
  for (const ref of splitRefs(decision.supersedes)) {
    if (!new RegExp(`${ref}\\s*(를|을)\\s*대체(?!하지\\s*않)`).test(text)) {
      errors.push(`decisions: ${decision.id} supersedes ${ref} but its text never says "${ref} 를 대체"`);
    }
  }
}

function checkDecisions(decisions, findingIds) {
  const decisionIds = new Set();
  for (const decision of decisions) {
    if (!/^D-\d{3}$/.test(decision.id)) errors.push(`decisions: bad id "${decision.id}" (expected D-NNN)`);
    if (decisionIds.has(decision.id)) errors.push(`decisions: duplicate id ${decision.id}`);
    decisionIds.add(decision.id);
    if (!DECISION_STATUSES.includes(decision.status)) {
      errors.push(`decisions: ${decision.id} has unknown status "${decision.status}"`);
    }
    for (const ref of splitRefs(decision.findings)) {
      if (!findingIds.has(ref)) errors.push(`decisions: ${decision.id} points to unknown finding ${ref}`);
    }
  }
  for (const decision of decisions) {
    for (const ref of splitRefs(decision.supersedes)) {
      if (!decisionIds.has(ref)) errors.push(`decisions: ${decision.id} supersedes unknown decision ${ref}`);
    }
    checkSupersedeSentence(decision);
  }
  return decisionIds;
}

function checkQuestions(text, findingIds, decisionIds) {
  const seen = new Set();
  for (const line of text.split('\n')) {
    const match = line.match(/^\| (Q-\d{2}) \|/);
    if (!match) continue;
    if (seen.has(match[1])) errors.push(`questions: duplicate id ${match[1]}`);
    seen.add(match[1]);
    const cells = line.split('|').map((cell) => cell.trim());
    const related = cells[cells.length - 2] ?? '';
    for (const ref of splitRefs(related)) {
      if (!findingIds.has(ref) && !decisionIds.has(ref)) errors.push(`questions: ${match[1]} points to unknown id ${ref}`);
    }
  }
  return seen;
}

function readRequired(filePath) {
  if (!fs.existsSync(filePath)) {
    errors.push(`missing file ${path.relative(repoRoot, filePath)}`);
    return '';
  }
  return fs.readFileSync(filePath, 'utf8');
}

const findings = parseFindings(readRequired(findingsPath));
const findingIds = checkFindings(findings);
const decisions = parseDecisions(readRequired(decisionsPath));
const decisionIds = checkDecisions(decisions, findingIds);
const questionIds = checkQuestions(readRequired(questionsPath), findingIds, decisionIds);

const activeDecisions = decisions.filter((decision) => decision.status !== '대체됨');
const coveredIds = new Set(activeDecisions.flatMap((decision) => splitRefs(decision.findings)));
const uncovered = findings.filter((finding) => NEEDS_DECISION.includes(finding.fields['처리']) && !coveredIds.has(finding.id));
for (const finding of uncovered) warnings.push(`not yet answered by a decision: ${finding.id} (${finding.fields['처리']}) ${finding.heading.slice(finding.id.length + 1)}`);

// The architecture document must answer every non-metric finding in its baseline comparison table.
const architecturePath = path.join(repoRoot, 'docs/architecture.md');
if (fs.existsSync(architecturePath)) {
  const architecture = fs.readFileSync(architecturePath, 'utf8');
  for (const finding of findings) {
    if (finding.fields['처리'] !== '지표' && !architecture.includes(finding.id)) {
      warnings.push(`not answered in docs/architecture.md: ${finding.id} (${finding.fields['처리']})`);
    }
  }
}

const policyReport = checkPolicies({ repoRoot, decisions, strict, findingPrefixes });
errors.push(...policyReport.errors);
warnings.push(...policyReport.warnings);
checkRuleSources({ repoRoot, policyTexts: policyReport.policyTexts, strict, updateBaseline: updateDocBaseline, report: { errors, warnings } });
const indexReport = { errors, lines: [] };
checkDocsIndex({ repoRoot, report: indexReport });

const counts = Object.fromEntries(DISPOSITIONS.map((disposition) => [disposition, findings.filter((finding) => finding.fields['처리'] === disposition).length]));
console.log(`findings ${findings.length} · ${DISPOSITIONS.map((disposition) => `${disposition} ${counts[disposition]}`).join(' · ')}`);
console.log(`decisions ${decisions.length} (확정 ${decisions.filter((decision) => decision.status === '확정').length}, 제안 ${decisions.filter((decision) => decision.status === '제안').length}) · questions ${questionIds.size}`);
for (const line of policyReport.lines) console.log(line);
for (const line of indexReport.lines) console.log(line);
for (const warning of warnings) console.log(`warn  ${warning}`);
for (const error of errors) console.error(`error ${error}`);
console.log(errors.length === 0 ? 'ok' : `failed: ${errors.length} error(s)`);
process.exit(errors.length === 0 ? 0 : 1);
