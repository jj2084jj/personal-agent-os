// Black-box tests for the planning-docs index check in tools/kb/check.mjs (docs/README.md, D-581).
import assert from 'node:assert/strict';
import { describe, it } from 'node:test';

import { makeRepo, run } from './kb.test-utils.mjs';

const INDEX_HEAD = '# 기획 문서 목차\n\n| 문서 | 자리 |\n| --- | --- |\n';
const BASE_ROWS = ['docs/baseline/findings.md', 'docs/open-questions.md', 'docs/decisions.tsv'];

function index(...paths) {
  return INDEX_HEAD + [...BASE_ROWS, ...paths].map((entry) => `| 문서 | \`${entry}\` |`).join('\n') + '\n';
}

describe('planning-docs index (D-581)', () => {
  it('rejects the real past mistake: docs/glossary.md was added without an index row', () => {
    const root = makeRepo({ files: { 'docs/glossary.md': '# 용어집\n', 'docs/README.md': index() } });
    const { code, out } = run(root);
    assert.equal(code, 1);
    assert.match(out, /docs\/glossary\.md is not in docs\/README\.md/);
  });

  it('passes once the new doc has a row', () => {
    const root = makeRepo({ files: { 'docs/glossary.md': '# 용어집\n', 'docs/README.md': index('docs/glossary.md') } });
    const { code, out } = run(root);
    assert.equal(code, 0, out);
  });

  it('does not count a path mentioned in prose as a row', () => {
    const readme = `${INDEX_HEAD.replace('\n\n', '\n\n문서는 \`docs/glossary.md\` 에도 있다.\n\n')}${BASE_ROWS.map((entry) => `| 문서 | \`${entry}\` |`).join('\n')}\n`;
    const root = makeRepo({ files: { 'docs/glossary.md': '# 용어집\n', 'docs/README.md': readme } });
    const { code, out } = run(root);
    assert.equal(code, 1);
    assert.match(out, /docs\/glossary\.md is not in docs\/README\.md/);
  });

  it('rejects a row whose path no longer exists', () => {
    const root = makeRepo({ files: { 'docs/README.md': index('docs/gone.md') } });
    const { code, out } = run(root);
    assert.equal(code, 1);
    assert.match(out, /docs\/README\.md lists docs\/gone\.md but it does not exist/);
  });

  it('lets the allowed folder rows cover the files under them', () => {
    const root = makeRepo({
      files: {
        'docs/baseline/evidence/rf-01.md': 'a\n',
        'docs/baseline/evidence/rf-02.md': 'b\n',
        'docs/policy/type.md': '# type\n',
        'docs/README.md': index('docs/baseline/evidence/', 'docs/policy/'),
      },
    });
    const { code, out } = run(root);
    assert.equal(code, 0, out);
  });

  it('rejects an allowed folder row that does not exist', () => {
    const root = makeRepo({ files: { 'docs/README.md': index('docs/baseline/evidence/') } });
    const { code, out } = run(root);
    assert.equal(code, 1);
    assert.match(out, /lists docs\/baseline\/evidence\/ but it does not exist/);
  });

  for (const broad of ['docs/', 'docs/*', 'docs/intent/', 'docs/*/*.md']) {
    it(`does not let the row ${broad} hide new files`, () => {
      const root = makeRepo({ files: { 'docs/intent/new.md': '# 새 문서\n', 'docs/README.md': index(broad) } });
      const { code, out } = run(root);
      assert.equal(code, 1);
      assert.match(out, /covers a whole folder; list each file/);
      assert.match(out, /docs\/intent\/new\.md is not in docs\/README\.md/);
    });
  }

  it('rejects a repo with no index', () => {
    const root = makeRepo({ index: false });
    const { code, out } = run(root);
    assert.equal(code, 1);
    assert.match(out, /docs\/README\.md is missing/);
  });
});
