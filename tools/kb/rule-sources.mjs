// Finds rules written only in code or docs, with no policy behind them.
// Code: a numeric constant in packages/**/*.constants.ts needs an existing policy id (or "kb: 규칙 아님") in the comment
// lines right above it, and that policy must state the value. Docs: a rule-like line in the M1-M3 docs needs an existing
// policy id that states its numbers, unless the line is in the baseline.
import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';

import {
  BYTES_PER,
  CODE_COMMENT_LINES,
  CODE_RULE_FILE_PATTERN,
  CODE_RULE_ROOT,
  CODE_RULE_SKIPPED,
  DOC_BASELINE,
  DOC_RULE_DIRS,
  DOC_RULE_FILES,
  DOC_RULE_WORDS,
  MS_PER_MINUTE,
  NOT_A_RULE_MARK,
  POLICY_NAME_PATTERN,
  RULE_NUMBER_PATTERN,
} from './kb.constants.mjs';
import { listFiles, readIfExists, ruleNumbers } from './kb.utils.mjs';

function namedPolicies(text, policyTexts) {
  return [...new Set([...text.matchAll(POLICY_NAME_PATTERN)].map(([, id]) => id))].filter((id) => policyTexts.has(id));
}

// Every number a policy text writes, unit or not: "0~9999", "2,000자", "세 번" -> 0, 9999, 2000, 3.
function statedValues(text) {
  const plain = [...text.matchAll(/\d[\d,]*(?:\.\d+)?/g)].map(([digits]) => digits.replace(/,/g, ''));
  return new Set([...plain, ...ruleNumbers(text).map((number) => number.value)]);
}

// The numbers a constant's value means: 20_000 is 20000; 2 * 1024 * 1024 may be written 2MB; 900_000 ms may be 15분.
function valueReadings(value) {
  const code = value.replace(/\/\/.*$/gm, '').replace(/\bas const\b/g, '');
  if (/^[\s\d_*+()]+;?\s*$/.test(code) && /\d/.test(code)) {
    const total = Function(`return (${code.replace(/;/g, '').replace(/_/g, '')});`)();
    const units = Object.values(BYTES_PER).concat(MS_PER_MINUTE).map((per) => total / per).filter(Number.isInteger);
    return [[String(total), ...units.map(String)]];
  }
  return [...code.matchAll(/(?<![\w.])\d[\d_]*(?:\.\d+)?/g)].map(([digits]) => [digits.replace(/_/g, '')]);
}

function constants(text) {
  const lines = text.split('\n');
  const found = [];
  for (let index = 0; index < lines.length; index += 1) {
    const head = /^export\s+(?:const|let|var)\s+(\w+)\s*(?::[^=]+)?=/.exec(lines[index]);
    if (!head) continue;
    let end = index;
    while (end < lines.length - 1 && !lines[end].replace(/\/\/.*$/, '').trimEnd().endsWith(';')) end += 1;
    const value = lines.slice(index, end + 1).join('\n').split('=').slice(1).join('=');
    let start = index;
    while (start > 0 && index - start < CODE_COMMENT_LINES && lines[start - 1].trim().startsWith('//')) start -= 1;
    found.push({ name: head[1], line: index + 1, value, comment: lines.slice(start, index + 1).join('\n') });
  }
  return found;
}

function checkCode(repoRoot, policyTexts, push) {
  const files = listFiles(repoRoot, CODE_RULE_ROOT, CODE_RULE_FILE_PATTERN).filter((file) => !CODE_RULE_SKIPPED.test(file));
  for (const file of files) {
    for (const constant of constants(fs.readFileSync(path.join(repoRoot, file), 'utf8'))) {
      const readings = valueReadings(constant.value);
      if (readings.length === 0 || constant.comment.includes(NOT_A_RULE_MARK)) continue;
      const named = namedPolicies(constant.comment, policyTexts);
      if (named.length === 0) {
        push(`code rule: ${file}:${constant.line} ${constant.name} has no policy id (name one in the comment above, or "${NOT_A_RULE_MARK} (까닭)")`);
        continue;
      }
      const stated = statedValues(named.map((id) => policyTexts.get(id)).join(' '));
      for (const reading of readings.filter((options) => !options.some((option) => stated.has(option)))) {
        push(`code rule: ${file}:${constant.line} ${constant.name} = ${reading[0]} but ${named.join(', ')} does not say ${reading[0]}`);
      }
    }
  }
}

function docFiles(repoRoot) {
  const fromDirs = DOC_RULE_DIRS.flatMap((dir) => listFiles(repoRoot, dir, /\.md$/));
  return [...new Set([...DOC_RULE_FILES, ...fromDirs])].filter((file) => fs.existsSync(path.join(repoRoot, file)));
}

function fingerprint(line) {
  return crypto.createHash('sha1').update(line.trim().replace(/\s+/g, ' ')).digest('hex').slice(0, 16);
}

// Rule-like lines with no policy id, and lines whose named policies leave out one of their numbers.
function ruleLines(repoRoot, policyTexts, push) {
  const lines = [];
  for (const file of docFiles(repoRoot)) {
    fs.readFileSync(path.join(repoRoot, file), 'utf8').split('\n').forEach((text, index) => {
      const ruleLike = new RegExp(RULE_NUMBER_PATTERN.source).test(text) || DOC_RULE_WORDS.test(text);
      if (!ruleLike) return;
      const named = namedPolicies(text, policyTexts);
      if (named.length === 0) {
        lines.push({ file, line: index + 1, print: fingerprint(text) });
        return;
      }
      const stated = new Set(ruleNumbers(named.map((id) => policyTexts.get(id)).join(' ')).map((number) => number.key));
      for (const number of ruleNumbers(text).filter((found) => !stated.has(found.key))) {
        push(`doc rule: ${file}:${index + 1} says "${number.shown}" but ${named.join(', ')} does not`);
      }
    });
  }
  return lines;
}

function checkDocs(repoRoot, policyTexts, updateBaseline, push) {
  const lines = ruleLines(repoRoot, policyTexts, updateBaseline ? () => {} : push);
  const baselinePath = path.join(repoRoot, DOC_BASELINE);
  if (updateBaseline) {
    const prints = Object.fromEntries(docFiles(repoRoot).map((file) => [file, [...new Set(lines.filter((l) => l.file === file).map((l) => l.print))]]));
    fs.mkdirSync(path.dirname(baselinePath), { recursive: true });
    fs.writeFileSync(baselinePath, `${JSON.stringify(prints, null, 1)}\n`);
    return;
  }
  const baseline = JSON.parse(readIfExists(baselinePath) ?? '{}');
  for (const { file, line, print } of lines) {
    if (!(baseline[file] ?? []).includes(print)) push(`doc rule: ${file}:${line} has no policy id (write the rule in a policy and name it here)`);
  }
}

export function checkRuleSources({ repoRoot, policyTexts, strict, updateBaseline, report }) {
  const push = (message) => (strict ? report.errors : report.warnings).push(message);
  checkCode(repoRoot, policyTexts, push);
  checkDocs(repoRoot, policyTexts, updateBaseline, push);
}
