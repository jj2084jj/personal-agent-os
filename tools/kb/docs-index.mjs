// Checks the planning-docs index (docs/README.md): every file under docs/ is covered by a row, and every row exists.
// A row is a code span holding a path inside a table line; prose mentions do not count. A path ending in "/" covers its folder; "*" in a path matches any characters but "/".
import fs from 'node:fs';
import path from 'node:path';

import { DOCS_INDEX, DOCS_ROOT, INDEX_GROUP_ROWS, INDEX_PATH_PATTERN } from './kb.constants.mjs';
import { listFiles } from './kb.utils.mjs';

function wildcard(entry) {
  const source = entry.split('*').map((part) => part.replace(/[.+?^${}()|[\]\\]/g, '\\$&')).join('[^/]*');
  return new RegExp(`^${source}$`);
}

function covers(entry, file) {
  if (entry.includes('*')) return wildcard(entry).test(file);
  if (entry.endsWith('/')) return file.startsWith(entry);
  return entry === file;
}

function exists(repoRoot, entry, docFiles) {
  if (entry.includes('*')) return docFiles.some((file) => wildcard(entry).test(file));
  return fs.existsSync(path.join(repoRoot, entry));
}

export function checkDocsIndex({ repoRoot, report }) {
  const indexPath = path.join(repoRoot, DOCS_INDEX);
  if (!fs.existsSync(indexPath)) {
    report.errors.push(`docs index: ${DOCS_INDEX} is missing (list every planning doc there)`);
    return;
  }
  const text = fs.readFileSync(indexPath, 'utf8');
  const tableLines = text.split('\n').filter((line) => line.startsWith('|')).join('\n');
  const entries = [...new Set([...tableLines.matchAll(/`([^`]+)`/g)].map((match) => match[1]).filter((span) => INDEX_PATH_PATTERN.test(span)))];
  const docFiles = listFiles(repoRoot, DOCS_ROOT, /./).filter((file) => file !== DOCS_INDEX);
  const isGroup = (entry) => entry.endsWith('/') || entry.includes('*');
  const tooBroad = (entry) => entry.startsWith(`${DOCS_ROOT}/`) && isGroup(entry) && !INDEX_GROUP_ROWS.includes(entry);
  for (const entry of entries) {
    if (tooBroad(entry)) {
      report.errors.push(`docs index: ${DOCS_INDEX} row ${entry} covers a whole folder; list each file, or add it to INDEX_GROUP_ROWS with a reason`);
    } else if (!exists(repoRoot, entry, docFiles)) {
      report.errors.push(`docs index: ${DOCS_INDEX} lists ${entry} but it does not exist`);
    }
  }
  const rows = entries.filter((entry) => entry.startsWith(`${DOCS_ROOT}/`) && !tooBroad(entry));
  const missing = docFiles.filter((file) => !rows.some((entry) => covers(entry, file)));
  for (const file of missing) report.errors.push(`docs index: ${file} is not in ${DOCS_INDEX} (add a row for it)`);
  report.lines.push(`docs index ${entries.length} rows · ${docFiles.length - missing.length}/${docFiles.length} docs files listed`);
}
