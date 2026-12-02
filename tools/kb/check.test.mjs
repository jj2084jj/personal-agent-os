// Black-box tests for tools/kb/check.mjs: each test builds a small repo in a temp folder and runs the CLI on it.
import assert from 'node:assert/strict';
import { describe, it } from 'node:test';

import { makeRepo, policy, row, run } from './kb.test-utils.mjs';

describe('project values come from project.config.json of the checked repo', () => {
  it('fails when the repo has no project.config.json', () => {
    const { code, out } = run(makeRepo({ config: null }));
    assert.equal(code, 1);
    assert.match(out, /missing project\.config\.json/);
  });

  it('accepts only the finding prefixes the config names', () => {
    const findings = '# findings\n\n### AK-01 sample\n- 처리: 교훈\n- 사실: a\n- 증거: b\n- 대조: c\n';
    const { code, out } = run(makeRepo({ findings }));
    assert.equal(code, 1);
    assert.match(out, /bad id "AK-01" \(expected RF-NN\)/);
    assert.equal(run(makeRepo({ findings, config: { name: 'x', findingPrefixes: ['AK'] } })).code, 0);
  });

  it('rejects a config without a name or with malformed prefixes', () => {
    for (const config of [{ findingPrefixes: ['RF'] }, { name: 'x', findingPrefixes: 'RF' }, { name: 'x', findingPrefixes: ['rf'] }, '{not json']) {
      const { code, out } = run(makeRepo({ config }));
      assert.equal(code, 1, JSON.stringify(config));
      assert.match(out, /project\.config\.json/);
    }
  });

  it('validates the optional design block when present', () => {
    const validDesign = {
      provider: 'getdesign.md',
      mcpServerName: 'getdesign',
      mcpUrl: 'https://getdesign.md/api/mcp',
      guidePath: 'DESIGN.md',
      style: null,
    };
    assert.equal(run(makeRepo({ config: { name: 'x', findingPrefixes: ['RF'], design: validDesign } })).code, 0);
    assert.equal(run(makeRepo({ config: { name: 'x', findingPrefixes: ['RF'], design: { ...validDesign, style: 'linear' } } })).code, 0);

    for (const badDesign of [
      'getdesign',
      { ...validDesign, mcpUrl: 'http://insecure.example/mcp' },
      { ...validDesign, mcpUrl: 'not-a-url' },
      { ...validDesign, guidePath: '../DESIGN.md' },
      { ...validDesign, guidePath: '/abs/DESIGN.md' },
      { ...validDesign, provider: '' },
      { ...validDesign, style: '   ' },
    ]) {
      const { code, out } = run(makeRepo({ config: { name: 'x', findingPrefixes: ['RF'], design: badDesign } }));
      assert.equal(code, 1, JSON.stringify(badDesign));
      assert.match(out, /project\.config\.json: design/);
    }
  });
});

// Two mistakes a merely related decision in the supersedes column can make: one with no mention of it, and one with a
// mention that is not a replacement.
const RELATED_ONLY = ['감독 방식을 정한다', '세부는 앞 결정의 틀을 따른다'];
const MENTION_ONLY = ['스키마 문서에 칸을 더한다', 'D-245 의 칸 이름을 그대로 쓴다'];

describe('supersedes needs an explicit replacement sentence', () => {
  it('rejects a row that points at a related decision without replacing it', () => {
    const root = makeRepo({ decisions: [row('D-049', '확정', 'old'), row('D-267', '확정', RELATED_ONLY[0], 'D-049', RELATED_ONLY[1])] });
    const { code, out } = run(root);
    assert.equal(code, 1);
    assert.match(out, /D-267 supersedes D-049 but its text never says "D-049 를 대체"/);
  });

  it('rejects a row whose text mentions the old decision without replacing it', () => {
    const root = makeRepo({ decisions: [row('D-245', '확정', 'old'), row('D-267', '확정', MENTION_ONLY[0], 'D-245', MENTION_ONLY[1])] });
    const { code, out } = run(root);
    assert.equal(code, 1);
    assert.match(out, /D-267 supersedes D-245/);
  });

  it('does not read a negated sentence as a replacement', () => {
    const root = makeRepo({ decisions: [row('D-245', '확정', 'old'), row('D-267', '확정', 'new. D-245 를 대체하지 않는다', 'D-245')] });
    const { code, out } = run(root);
    assert.equal(code, 1);
    assert.match(out, /D-267 supersedes D-245/);
  });

  it('accepts a row that says it replaces the old decision', () => {
    const root = makeRepo({ decisions: [row('D-100', '확정', 'old'), row('D-200', '확정', 'new. D-100 를 대체한다', 'D-100')] });
    assert.equal(run(root).code, 0);
  });

  it('holds the first rows to the same rule', () => {
    const root = makeRepo({ decisions: [row('D-001', '확정', 'old'), row('D-002', '확정', 'legacy row', 'D-001')] });
    const { code, out } = run(root);
    assert.equal(code, 1);
    assert.match(out, /D-002 supersedes D-001/);
  });
});

describe('policy entries', () => {
  it('accepts a well-formed policy and reports coverage', () => {
    const root = makeRepo({ decisions: [row('D-002', '확정', 'rule')], policies: { play: policy('PLAY-01') } });
    const { code, out } = run(root);
    assert.equal(code, 0, out);
    assert.match(out, /policies 1 \(확정 1, 초안 0, 폐기 0\) · decisions placed 1\/1/);
  });

  it('rejects a bad id, a prefix that does not match the file, and duplicates', () => {
    const root = makeRepo({
      decisions: [row('D-002', '확정', 'rule')],
      policies: {
        play: [policy('PLAY-1'), policy('ENTRY-01'), policy('PLAY-02'), policy('PLAY-02')].join('\n'),
        rf: policy('RF-01'),
      },
    });
    const { code, out } = run(root);
    assert.equal(code, 1);
    assert.match(out, /bad policy id "PLAY-1"/);
    assert.match(out, /ENTRY-01 lives in play\.md/);
    assert.match(out, /duplicate policy id PLAY-02/);
    assert.match(out, /policy area RF collides with a reserved prefix/);
  });

  it('rejects a missing field and a version that does not match the history', () => {
    const missing = policy('PLAY-01').replace('- 왜: 까닭\n', '');
    const skewed = policy('PLAY-02', { version: 2, history: ['  - 개정 1 (2026-11-26, D-002): 정함'] });
    const root = makeRepo({ decisions: [row('D-002', '확정', 'rule')], policies: { play: `${missing}\n${skewed}` } });
    const { code, out } = run(root);
    assert.equal(code, 1);
    assert.match(out, /PLAY-01 is missing "- 왜:"/);
    assert.match(out, /PLAY-02 says 개정 2 but its history ends at 개정 1/);
  });

  it('rejects a history entry that names no decision', () => {
    const bare = policy('PLAY-01', { history: ['  - 개정 1 (2026-11-26, ): 정함'] });
    const { code, out } = run(makeRepo({ decisions: [row('D-002', '확정', 'rule')], policies: { play: bare } }));
    assert.equal(code, 1);
    assert.match(out, /PLAY-01 개정 1 names no decision/);
  });

  it('rejects grounds that are unknown, superseded, or only proposed for a confirmed policy', () => {
    const root = makeRepo({
      decisions: [row('D-002', '확정', 'old'), row('D-003', '확정', 'new. D-002 를 대체', 'D-002'), row('D-004', '제안', 'idea')],
      policies: { play: [policy('PLAY-01', { grounds: 'D-099' }), policy('PLAY-02', { grounds: 'D-002' }), policy('PLAY-03', { grounds: 'D-004' })].join('\n') },
    });
    const { code, out } = run(root);
    assert.equal(code, 1);
    assert.match(out, /PLAY-01 grounds point to unknown decision D-099/);
    assert.match(out, /PLAY-02 grounds point to D-002, which D-003 replaced/);
    assert.match(out, /PLAY-03 is 확정 but grounds D-004 is 제안/);
  });

  it('treats a decision as replaced when the proposal that replaced it was later confirmed', () => {
    const root = makeRepo({
      decisions: [row('D-157', '확정', 'old'), row('D-160', '제안', 'idea', 'D-157'), row('D-185', '확정', 'final', 'D-160')],
      policies: { data: policy('DATA-01', { grounds: 'D-157' }) },
    });
    const { code, out } = run(root);
    assert.equal(code, 1);
    assert.match(out, /DATA-01 grounds point to D-157, which D-185 replaced/);
  });

  it('lets a draft policy rest on a proposed decision', () => {
    const root = makeRepo({ decisions: [row('D-004', '제안', 'idea')], policies: { play: policy('PLAY-01', { status: '초안', grounds: 'D-004' }) } });
    assert.equal(run(root).code, 0);
  });
});

describe('decision coverage', () => {
  const decisions = [row('D-002', '확정', 'a'), row('D-005', '확정', 'b'), row('D-006', '확정', 'c'), row('D-007', '제안', 'd')];

  it('counts active confirmed decisions that no policy or exclusion places, and fails only with --strict', () => {
    const root = makeRepo({ decisions, policies: { play: policy('PLAY-01') }, excluded: [['D-005', 'architecture.md']] });
    const loose = run(root);
    assert.equal(loose.code, 0, loose.out);
    assert.match(loose.out, /decisions placed 2\/3/);
    assert.match(loose.out, /not yet in a policy: D-006/);
    const strict = run(root, '--strict');
    assert.equal(strict.code, 1);
    assert.match(strict.out, /error decision D-006 is in no policy/);
  });

  it('rejects an exclusion that is unknown or also cited by a policy', () => {
    const root = makeRepo({ decisions, policies: { play: policy('PLAY-01') }, excluded: [['D-002', 'architecture.md'], ['D-404', 'nowhere']] });
    const { code, out } = run(root);
    assert.equal(code, 1);
    assert.match(out, /D-002 is both excluded and cited by PLAY-01/);
    assert.match(out, /excluded decision D-404 does not exist/);
  });
});

describe('user docs and tests that cite policies', () => {
  it('warns about a stale version and rejects an unknown policy', () => {
    const root = makeRepo({
      decisions: [row('D-002', '확정', 'a')],
      policies: { play: policy('PLAY-01', { version: 2 }) },
      files: { 'docs/help/start.md': '# 시작\n\nPLAY-01@1 을 따른다. PLAY-09@1 도.\n' },
    });
    const { code, out } = run(root);
    assert.equal(code, 1);
    assert.match(out, /docs\/help\/start\.md cites PLAY-01@1 but the policy is at 개정 2/);
    assert.match(out, /docs\/help\/start\.md cites unknown policy PLAY-09/);
  });

  it('counts confirmed policies that a describe title names, ignoring other mentions', () => {
    const root = makeRepo({
      decisions: [row('D-002', '확정', 'a')],
      policies: { play: `${policy('PLAY-01')}\n${policy('PLAY-02')}` },
      files: { 'packages/game-model/src/progress/sample.test.ts': "// PLAY-01 is only mentioned here\ndescribe('열림 규칙(PLAY-02)', () => {});\n" },
    });
    const { code, out } = run(root);
    assert.equal(code, 0, out);
    assert.match(out, /tests name 1\/2 confirmed policies/);
  });
});
