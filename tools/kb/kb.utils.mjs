// Small file and text helpers shared by the knowledge-base checks.
import fs from 'node:fs';
import path from 'node:path';

import {
  DECISION_COLUMNS,
  FINDING_PREFIX_PATTERN,
  KOREAN_NUMERALS,
  PROJECT_CONFIG,
  RULE_NUMBER_PATTERN,
  SKIPPED_DIRS,
  SKIPPED_PATHS,
  UNIT_ALIASES,
} from './kb.constants.mjs';

export function splitRefs(cell) {
  return (cell ?? '').split(',').map((ref) => ref.trim()).filter(Boolean);
}

// One decisions.tsv line as an object keyed by column name (missing cells become '').
export function toDecision(line) {
  const cells = line.split('\t');
  return Object.fromEntries(DECISION_COLUMNS.map((column, position) => [column, (cells[position] ?? '').trim()]));
}

export function decisionRows(text) {
  return text.split('\n').filter((line) => line.trim() !== '').slice(1).map(toDecision);
}

export function decisionNumber(id) {
  const match = /^D-(\d{3})$/.exec(id);
  return match ? Number(match[1]) : Number.NaN;
}

export function readIfExists(filePath) {
  return fs.existsSync(filePath) ? fs.readFileSync(filePath, 'utf8') : null;
}

// Lists files under root/relativeDir whose name matches pattern, as repo-relative paths with forward slashes.
export function listFiles(root, relativeDir, pattern) {
  const start = path.join(root, relativeDir);
  if (!fs.existsSync(start)) return [];
  const found = [];
  const walk = (dir) => {
    for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
      const full = path.join(dir, entry.name);
      const relative = path.relative(root, full).split(path.sep).join('/');
      if (entry.isDirectory()) {
        if (!SKIPPED_DIRS.has(entry.name) && !SKIPPED_PATHS.has(relative)) walk(full);
      } else if (pattern.test(entry.name)) {
        found.push(relative);
      }
    }
  };
  walk(start);
  return found.sort();
}

// Numbers with a unit in a text, as { key, shown }: "2,000자" and "2000자" share a key, 번 counts as 회, 세 번 as 3회.
export function ruleNumbers(text) {
  return [...(text ?? '').matchAll(RULE_NUMBER_PATTERN)].map(([shown, digits, unit, numeral, counter]) => {
    const value = digits ? digits.replace(/,/g, '') : String(KOREAN_NUMERALS[numeral]);
    const name = unit ?? counter;
    return { key: `${value}${UNIT_ALIASES[name] ?? name}`, shown, value };
  });
}

// The project values of the checked repo. Returns { config, errors }; config is null when it cannot be used.
export function readProjectConfig(repoRoot) {
  const text = readIfExists(path.join(repoRoot, PROJECT_CONFIG));
  if (text === null) return { config: null, errors: [`missing ${PROJECT_CONFIG} (copy it from the boilerplate and set this project's values)`] };
  let config;
  try {
    config = JSON.parse(text);
  } catch (error) {
    return { config: null, errors: [`${PROJECT_CONFIG}: not valid JSON (${error.message})`] };
  }
  const errors = [];
  if (typeof config?.name !== 'string' || config.name.trim() === '') errors.push(`${PROJECT_CONFIG}: name must be a non-empty string`);
  const prefixes = config?.findingPrefixes;
  if (!Array.isArray(prefixes) || !prefixes.every((prefix) => typeof prefix === 'string' && FINDING_PREFIX_PATTERN.test(prefix))) {
    errors.push(`${PROJECT_CONFIG}: findingPrefixes must be a list of upper-case prefixes such as ["AB"]`);
  }
  if (config?.design !== undefined) {
    const d = config.design;
    if (!d || typeof d !== 'object' || Array.isArray(d)) {
      errors.push(`${PROJECT_CONFIG}: design must be an object when present`);
    } else {
      if (typeof d.provider !== 'string' || d.provider.trim() === '') errors.push(`${PROJECT_CONFIG}: design.provider must be a non-empty string`);
      if (typeof d.mcpServerName !== 'string' || d.mcpServerName.trim() === '') errors.push(`${PROJECT_CONFIG}: design.mcpServerName must be a non-empty string`);
      let validHttpsUrl = false;
      if (typeof d.mcpUrl === 'string') {
        try {
          validHttpsUrl = new URL(d.mcpUrl).protocol === 'https:';
        } catch {
          validHttpsUrl = false;
        }
      }
      if (!validHttpsUrl) errors.push(`${PROJECT_CONFIG}: design.mcpUrl must be a valid https:// URL`);
      if (typeof d.guidePath !== 'string' || d.guidePath.trim() === '' || d.guidePath.startsWith('/') || d.guidePath.split('/').includes('..')) {
        errors.push(`${PROJECT_CONFIG}: design.guidePath must be a repo-relative path such as "DESIGN.md"`);
      }
      if (d.style !== undefined && d.style !== null && (typeof d.style !== 'string' || d.style.trim() === '')) {
        errors.push(`${PROJECT_CONFIG}: design.style must be null or a non-empty string`);
      }
    }
  }
  return errors.length > 0 ? { config: null, errors } : { config, errors };
}
