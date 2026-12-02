// Checks docs/policy: entry format, grounds in decisions.tsv, decision coverage, and who cites which policy version.
import fs from 'node:fs';
import path from 'node:path';

import {
  DESCRIBE_TITLE_PATTERN,
  EXCLUSION_HEADING,
  POLICY_CITE_PATTERN,
  POLICY_DIR,
  POLICY_FIELDS,
  POLICY_ID_PATTERN,
  POLICY_INDEX,
  POLICY_NAME_PATTERN,
  POLICY_STATUSES,
  REQUIRED_POLICY_FIELDS,
  FIXED_RESERVED_PREFIXES,
  TEST_FILE_PATTERN,
  TEST_ROOTS,
  USER_DOC_DIRS,
} from './kb.constants.mjs';
import { listFiles, readIfExists, splitRefs } from './kb.utils.mjs';
import { checkNumbers } from './policy-numbers.mjs';

const FIELD_LINE = new RegExp(`^- (${POLICY_FIELDS.join('|')}):\\s*(.*)$`);
const HISTORY_LINE = /^\s+- 개정 (\d+) \(([^,]+), ([^)]*)\): (.+)$/;
const STATUS_VALUE = new RegExp(`^(${POLICY_STATUSES.join('|')}) · 개정 (\\d+)$`);

// A decision is replaced when a confirmed row names it in "supersedes". A proposed replacement keeps it in force until
// a confirmed row replaces that proposal; then the proposal's replacement takes effect too.
export function replacedByMap(decisions) {
  const replacedBy = new Map();
  for (const decision of decisions) {
    if (decision.status !== '확정') continue;
    for (const ref of splitRefs(decision.supersedes)) replacedBy.set(ref, decision.id);
  }
  for (const proposal of decisions) {
    if (proposal.status !== '제안' || !replacedBy.has(proposal.id)) continue;
    for (const ref of splitRefs(proposal.supersedes)) {
      if (!replacedBy.has(ref)) replacedBy.set(ref, replacedBy.get(proposal.id));
    }
  }
  return replacedBy;
}

function parsePolicyFile(text, file) {
  return text.split(/^### /m).slice(1).map((block) => {
    const [heading, ...lines] = block.split('\n');
    const policy = { id: heading.split(' ')[0], file, fields: {}, history: [] };
    let inHistory = false;
    for (const line of lines) {
      const field = FIELD_LINE.exec(line);
      if (field) {
        policy.fields[field[1]] = field[2].trim();
        inHistory = field[1] === '바뀐 기록';
        continue;
      }
      const entry = inHistory ? HISTORY_LINE.exec(line) : null;
      if (entry) policy.history.push({ version: Number(entry[1]), refs: entry[3] });
    }
    const status = STATUS_VALUE.exec(policy.fields['상태'] ?? '');
    policy.status = status?.[1];
    policy.version = status ? Number(status[2]) : undefined;
    return policy;
  });
}

function checkEntry(policy, report) {
  const { errors } = report;
  const expectedPrefix = path.basename(policy.file, '.md').toUpperCase();
  if (!POLICY_ID_PATTERN.test(policy.id)) {
    errors.push(`policy: bad policy id "${policy.id}" in ${policy.file} (expected AREA-NN)`);
  } else if (policy.id.split('-')[0] !== expectedPrefix) {
    errors.push(`policy: ${policy.id} lives in ${policy.file} but its prefix should be ${expectedPrefix}`);
  }
  for (const field of REQUIRED_POLICY_FIELDS) {
    const present = field === '바뀐 기록' ? field in policy.fields : Boolean(policy.fields[field]);
    if (!present) errors.push(`policy: ${policy.id} is missing "- ${field}:"`);
  }
  if (policy.fields['상태'] && !policy.status) {
    errors.push(`policy: ${policy.id} has bad 상태 "${policy.fields['상태']}" (expected ${POLICY_STATUSES.join('|')} · 개정 N)`);
  }
  const versions = policy.history.map((entry) => entry.version);
  if (versions.some((version, index) => version !== index + 1)) {
    errors.push(`policy: ${policy.id} history must count 개정 1, 2, 3 in order`);
  }
  const last = versions.at(-1) ?? 0;
  if (policy.version !== undefined && policy.version !== last) {
    errors.push(`policy: ${policy.id} says 개정 ${policy.version} but its history ends at 개정 ${last}`);
  }
}

function checkGrounds(policy, decisionsById, replacedBy, report) {
  const { errors } = report;
  for (const ref of splitRefs(policy.fields['근거'])) {
    const decision = decisionsById.get(ref);
    if (!decision) errors.push(`policy: ${policy.id} grounds point to unknown decision ${ref}`);
    else if (replacedBy.has(ref)) errors.push(`policy: ${policy.id} grounds point to ${ref}, which ${replacedBy.get(ref)} replaced`);
    else if (policy.status === '확정' && decision.status !== '확정') {
      errors.push(`policy: ${policy.id} is 확정 but grounds ${ref} is ${decision.status}`);
    }
  }
  for (const entry of policy.history) {
    const refs = entry.refs.match(/D-\d{3}/g) ?? [];
    if (refs.length === 0) errors.push(`policy: ${policy.id} 개정 ${entry.version} names no decision`);
    for (const ref of refs) {
      if (!decisionsById.has(ref)) errors.push(`policy: ${policy.id} 개정 ${entry.version} points to unknown decision ${ref}`);
    }
  }
}

function readExclusions(indexText) {
  if (!indexText) return [];
  const start = indexText.indexOf(EXCLUSION_HEADING);
  if (start === -1) return [];
  const section = indexText.slice(start + EXCLUSION_HEADING.length).split(/^## /m)[0];
  return [...section.matchAll(/^\| (D-\d{3}) \|/gm)].map((match) => match[1]);
}

function citedDecisions(policies) {
  const citedBy = new Map();
  for (const policy of policies) {
    if (policy.status === '폐기') continue;
    for (const ref of splitRefs(policy.fields['근거'])) if (!citedBy.has(ref)) citedBy.set(ref, policy.id);
  }
  return citedBy;
}

function readPolicies(repoRoot) {
  const files = listFiles(repoRoot, POLICY_DIR, /\.md$/).filter((file) => path.basename(file) !== POLICY_INDEX);
  const policies = files.flatMap((file) => parsePolicyFile(fs.readFileSync(path.join(repoRoot, file), 'utf8'), path.basename(file)));
  return { files, policies };
}

// Decisions that a live policy cites or the exclusion table names, and the replaced-by map.
export function placedDecisions({ repoRoot, decisions }) {
  const { policies } = readPolicies(repoRoot);
  const exclusions = readExclusions(readIfExists(path.join(repoRoot, POLICY_DIR, POLICY_INDEX)));
  return { placed: new Set([...citedDecisions(policies).keys(), ...exclusions]), replacedBy: replacedByMap(decisions) };
}

function checkCoverage(policies, exclusions, decisions, decisionsById, replacedBy, strict, report) {
  const citedBy = citedDecisions(policies);
  for (const ref of exclusions) {
    if (!decisionsById.has(ref)) report.errors.push(`policy: excluded decision ${ref} does not exist`);
    else if (citedBy.has(ref)) report.errors.push(`policy: ${ref} is both excluded and cited by ${citedBy.get(ref)}`);
  }
  const placed = new Set([...citedBy.keys(), ...exclusions]);
  const active = decisions.filter((decision) => decision.status === '확정' && !replacedBy.has(decision.id));
  const missing = active.filter((decision) => !placed.has(decision.id)).map((decision) => decision.id);
  if (missing.length > 0) {
    if (strict) for (const id of missing) report.errors.push(`decision ${id} is in no policy and not excluded`);
    else report.warnings.push(`not yet in a policy: ${missing.join(', ')}`);
  }
  return { placed: active.length - missing.length, active: active.length };
}

function checkUserDocs(repoRoot, policiesById, report) {
  for (const dir of USER_DOC_DIRS) {
    for (const file of listFiles(repoRoot, dir, /\.md$/)) {
      const text = fs.readFileSync(path.join(repoRoot, file), 'utf8');
      for (const [, id, versionText] of text.matchAll(POLICY_CITE_PATTERN)) {
        const policy = policiesById.get(id);
        const version = Number(versionText);
        if (!policy) report.errors.push(`docs: ${file} cites unknown policy ${id}`);
        else if (version > policy.version) report.errors.push(`docs: ${file} cites ${id}@${version} but the policy is only at 개정 ${policy.version}`);
        else if (version < policy.version) report.warnings.push(`${file} cites ${id}@${version} but the policy is at 개정 ${policy.version}`);
        else if (policy.status === '폐기') report.warnings.push(`${file} cites retired policy ${id}`);
      }
    }
  }
}

function countTestedPolicies(repoRoot, policies) {
  const confirmed = new Set(policies.filter((policy) => policy.status === '확정').map((policy) => policy.id));
  const named = new Set();
  for (const root of TEST_ROOTS) {
    for (const file of listFiles(repoRoot, root, TEST_FILE_PATTERN)) {
      const text = fs.readFileSync(path.join(repoRoot, file), 'utf8');
      for (const [, , title] of text.matchAll(DESCRIBE_TITLE_PATTERN)) {
        for (const [, id] of title.matchAll(POLICY_NAME_PATTERN)) if (confirmed.has(id)) named.add(id);
      }
    }
  }
  return { named: named.size, confirmed: confirmed.size };
}

export function checkPolicies({ repoRoot, decisions, strict, findingPrefixes = [] }) {
  const report = { errors: [], warnings: [], lines: [] };
  const policyDir = path.join(repoRoot, POLICY_DIR);
  const { files, policies } = readPolicies(repoRoot);

  const decisionsById = new Map(decisions.map((decision) => [decision.id, decision]));
  const replacedBy = replacedByMap(decisions);
  const policiesById = new Map();
  const reserved = [...findingPrefixes, ...FIXED_RESERVED_PREFIXES];
  for (const file of files) {
    const area = path.basename(file, '.md').toUpperCase();
    if (reserved.includes(area)) report.errors.push(`policy: policy area ${area} collides with a reserved prefix`);
  }
  for (const policy of policies) {
    if (policiesById.has(policy.id)) report.errors.push(`policy: duplicate policy id ${policy.id}`);
    policiesById.set(policy.id, policy);
    checkEntry(policy, report);
    checkGrounds(policy, decisionsById, replacedBy, report);
  }

  const exclusions = readExclusions(readIfExists(path.join(policyDir, POLICY_INDEX)));
  const coverage = checkCoverage(policies, exclusions, decisions, decisionsById, replacedBy, strict, report);
  checkNumbers(repoRoot, policies, decisionsById, replacedBy, strict, report);
  report.policyTexts = new Map([...policiesById].map(([id, policy]) => [id, `${policy.fields['무엇'] ?? ''} ${policy.fields['예시'] ?? ''}`]));
  checkUserDocs(repoRoot, policiesById, report);
  const tested = countTestedPolicies(repoRoot, policies);

  const byStatus = (status) => policies.filter((policy) => policy.status === status).length;
  report.lines.push(
    `policies ${policies.length} (확정 ${byStatus('확정')}, 초안 ${byStatus('초안')}, 폐기 ${byStatus('폐기')}) · decisions placed ${coverage.placed}/${coverage.active} · excluded ${exclusions.length}`,
    `tests name ${tested.named}/${tested.confirmed} confirmed policies`,
  );
  return report;
}
