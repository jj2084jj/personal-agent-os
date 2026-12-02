// Shared helpers for the kb black-box tests: build a small repo in a temp folder and run a kb CLI on it.
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import { fileURLToPath } from 'node:url';

const toolDir = path.dirname(fileURLToPath(import.meta.url));
const checkScript = path.join(toolDir, 'check.mjs');

export const HEADER = 'id\tdate\tstatus\tdecision\twhy\tfindings\tsupersedes';
// The test repos carry their own project values, so the tests never lean on the values of the repo they ship in.
export const TEST_CONFIG = { name: '시험 프로젝트', findingPrefixes: ['RF'] };
export const FINDINGS = '# findings\n\n### RF-01 sample\n- 처리: 교훈\n- 사실: a\n- 증거: b\n- 대조: c\n';

export function row(id, status, decision, supersedes = '', why = 'why') {
  return [id, '2026-11-26', status, decision, why, '', supersedes].join('\t');
}

export function policy(id, { status = '확정', version = 1, grounds = 'D-002', history, what = '규칙', example } = {}) {
  const entries = history ?? Array.from({ length: version }, (_, index) => `  - 개정 ${index + 1} (2026-11-26, ${grounds}): 정함`);
  return [
    `### ${id} 제목`,
    `- 상태: ${status} · 개정 ${version}`,
    `- 무엇: ${what}`,
    '- 왜: 까닭',
    ...(example ? [`- 예시: ${example}`] : []),
    `- 근거: ${grounds}`,
    '- 바뀐 기록:',
    ...entries,
    '',
  ].join('\n');
}

export function makeRepo({ decisions = [], policies = {}, excluded = [], files = {}, index = true, config = TEST_CONFIG, findings = FINDINGS }) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'kb-check-'));
  const write = (relative, text) => {
    const target = path.join(root, relative);
    fs.mkdirSync(path.dirname(target), { recursive: true });
    fs.writeFileSync(target, text);
  };
  if (config !== null) write('project.config.json', typeof config === 'string' ? config : `${JSON.stringify(config)}\n`);
  write('docs/baseline/findings.md', findings);
  write('docs/open-questions.md', '# questions\n');
  write('docs/decisions.tsv', [HEADER, ...decisions].join('\n') + '\n');
  if (Object.keys(policies).length > 0 || excluded.length > 0) {
    const table = excluded.map(([id, place]) => `| ${id} | ${place} |`).join('\n');
    write('docs/policy/README.md', `# 정책\n\n## 정책 밖 결정\n\n| 결정 | 사는 곳 |\n| --- | --- |\n${table}\n`);
  }
  for (const [area, text] of Object.entries(policies)) write(`docs/policy/${area}.md`, `# ${area}\n\n${text}`);
  for (const [relative, text] of Object.entries(files)) write(relative, text);
  // The planning-docs index (D-581): unless a test brings its own, list every file the repo has under docs/.
  if (index && !('docs/README.md' in files)) {
    const rows = listDocs(root).map((relative) => `| 문서 | \`${relative}\` |`).join('\n');
    write('docs/README.md', `# 기획 문서 목차\n\n| 문서 | 자리 |\n| --- | --- |\n${rows}\n`);
  }
  return root;
}

function listDocs(root) {
  const found = [];
  const walk = (dir) => {
    for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
      const full = path.join(dir, entry.name);
      if (entry.isDirectory()) walk(full);
      else found.push(path.relative(root, full).split(path.sep).join('/'));
    }
  };
  walk(path.join(root, 'docs'));
  return found.sort();
}

export function run(root, ...flags) {
  const result = spawnSync(process.execPath, [checkScript, root, ...flags], { encoding: 'utf8' });
  return { code: result.status, out: `${result.stdout}${result.stderr}` };
}
