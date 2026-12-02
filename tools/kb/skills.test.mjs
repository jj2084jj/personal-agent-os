// Black-box tests for tools/kb/skills.mjs: each test builds a repo with .claude/skills in a temp folder and runs the CLI.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { describe, it } from 'node:test';
import { fileURLToPath } from 'node:url';

const script = path.join(path.dirname(fileURLToPath(import.meta.url)), 'skills.mjs');

function skill({ name = 'sample-step', description = '어떤 단계에서 쓴다.', body = '# 본문\n' } = {}) {
  return `---\nname: ${name}\ndescription: ${description}\n---\n\n${body}`;
}

function makeRepo(skills, { config = { name: '시험 프로젝트', findingPrefixes: [] }, extra = {} } = {}) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'kb-skills-'));
  const write = (relative, text) => {
    fs.mkdirSync(path.dirname(path.join(root, relative)), { recursive: true });
    fs.writeFileSync(path.join(root, relative), text);
  };
  if (config) write('project.config.json', JSON.stringify(config));
  for (const [folder, text] of Object.entries(skills)) write(`.claude/skills/${folder}/SKILL.md`, text);
  for (const [relative, text] of Object.entries(extra)) write(relative, text);
  return root;
}

function run(root, ...options) {
  const result = spawnSync(process.execPath, [script, root, ...options], { encoding: 'utf8' });
  return { code: result.status, out: result.stdout + result.stderr };
}

describe('skill structure', () => {
  it('accepts a well-formed skill and counts it', () => {
    const { code, out } = run(makeRepo({ 'sample-step': skill() }));
    assert.equal(code, 0, out);
    assert.match(out, /skills 1/);
  });

  it('accepts a repo with no skills', () => {
    const { code, out } = run(makeRepo({}));
    assert.equal(code, 0, out);
    assert.match(out, /skills 0/);
  });

  it('rejects a missing front matter, name, or description', () => {
    const { code, out } = run(makeRepo({
      'no-front': '# 본문만 있다\n',
      'no-desc': '---\nname: no-desc\n---\n\n# 본문\n',
      'no-name': '---\ndescription: 쓴다\n---\n\n# 본문\n',
    }));
    assert.equal(code, 1);
    assert.match(out, /no-front: SKILL\.md has no front matter/);
    assert.match(out, /no-desc: description is missing/);
    assert.match(out, /no-name: name is missing/);
  });

  it('rejects a name that differs from its folder or breaks the naming rule', () => {
    const { code, out } = run(makeRepo({
      'right-folder': skill({ name: 'other-name' }),
      'Upper-Case': skill({ name: 'Upper-Case' }),
      'claude-helper': skill({ name: 'claude-helper' }),
    }));
    assert.equal(code, 1);
    assert.match(out, /right-folder: name "other-name" differs from its folder/);
    assert.match(out, /Upper-Case: name "Upper-Case" must be lower-case words joined by hyphens/);
    assert.match(out, /claude-helper: name "claude-helper" must not contain "claude"/);
  });

  it('rejects a description over the length limit', () => {
    const { code, out } = run(makeRepo({ 'long-desc': skill({ name: 'long-desc', description: '가'.repeat(1025) }) }));
    assert.equal(code, 1);
    assert.match(out, /long-desc: description is 1025 characters/);
  });

  it('rejects a multi-line description, whose length this check could not measure', () => {
    const { code, out } = run(makeRepo({ folded: `---\nname: folded\ndescription: >\n  ${'가'.repeat(1100)}\n---\n\n# 본문\n` }));
    assert.equal(code, 1);
    assert.match(out, /folded: description must be written on one line/);
  });

  it('rejects a local link to a missing file, and accepts existing files, web links, and anchors', () => {
    const body = '[있음](references/guide.md) [웹](https://example.com) [앞](#순서)\n[없음](references/missing.md)\n';
    const root = makeRepo({ linked: skill({ name: 'linked', body }) }, { extra: { '.claude/skills/linked/references/guide.md': '# 안내\n' } });
    const { code, out } = run(root);
    assert.equal(code, 1);
    assert.match(out, /linked: link references\/missing\.md points to nothing/);
    assert.doesNotMatch(out, /guide\.md points to nothing|example\.com|#순서/);
  });

  it('checks every folder given with --dir, such as a distributed skills/ folder beside .claude/skills', () => {
    const root = makeRepo({ local: skill({ name: 'local' }) }, {
      extra: { 'skills/shipped/SKILL.md': skill({ name: 'shipped' }), 'skills/Broken/SKILL.md': skill({ name: 'Broken' }) },
    });
    const { code, out } = run(root, '--dir', 'skills', '--dir', '.claude/skills');
    assert.equal(code, 1);
    assert.match(out, /skills 3/);
    assert.match(out, /Broken: name "Broken" must be lower-case/);
    assert.doesNotMatch(out, /shipped:|local:/);
  });

  it('rejects a skill that names this project (shared skills carry no project name)', () => {
    const root = makeRepo({ leaky: skill({ name: 'leaky', body: '결제 서비스 의 정책을 쓴다.\n' }) }, { config: { name: '결제 서비스', findingPrefixes: [] } });
    const { code, out } = run(root);
    assert.equal(code, 1);
    assert.match(out, /leaky: names this project \("결제 서비스"\)/);
  });
});
