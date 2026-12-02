// Black-box tests for the guards that keep rules from bypassing the policy documents (D-276):
// decision numbers missing from the policies that cite them, rule values written only in code, rule lines written only in docs.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import { describe, it } from 'node:test';

import { makeRepo, policy, row, run } from './kb.test-utils.mjs';

const DECISION = row('D-001', '확정', '로그인 코드는 5분 안에 넣고 시도는 5회까지다');
const KNOWN = { decisions: [row('D-002', '확정', '정함')], policies: { make: `${policy('MAKE-02', { what: '스페이스는 30개까지' })}\n${policy('MAKE-13', { what: '버튼 글은 20자 이하' })}` } };

describe('decision numbers reach the policy text (D-276)', () => {
  it('warns when a policy citing a decision leaves out one of its numbers', () => {
    const root = makeRepo({ decisions: [DECISION], policies: { play: policy('PLAY-01', { grounds: 'D-001', what: '코드는 5분 안에 넣는다' }) } });
    const { code, out } = run(root);
    assert.equal(code, 0, out);
    assert.match(out, /warn {2}number: D-001 says "5회" but its policies \(PLAY-01\) do not/);
  });

  it('sees Korean numerals, more units, and reads 9개월 as months', () => {
    const decisions = [row('D-001', '확정', '세 번 틀리면 잠그고 3단계로 올리며 8곳에 보이고 9개월 뒤 지운다')];
    const root = makeRepo({ decisions, policies: { play: policy('PLAY-01', { grounds: 'D-001', what: '9개 보관' }) } });
    const { out } = run(root);
    for (const shown of ['세 번', '3단계', '8곳', '9개월']) assert.match(out, new RegExp(`says "${shown}"`));
  });

  it('does not read a numeral inside a word as a number', () => {
    const decisions = [row('D-001', '확정', '제한 개수를 정해 두자')];
    const root = makeRepo({ decisions, policies: { play: policy('PLAY-01', { grounds: 'D-001', what: '규칙' }) } });
    assert.doesNotMatch(run(root).out, /number:/);
  });

  it('warns when the number appears only in the example, not in the rule', () => {
    const root = makeRepo({ decisions: [DECISION], policies: { play: policy('PLAY-01', { grounds: 'D-001', what: '코드는 5분 안에 넣는다', example: '5회 틀리면 막힌다' }) } });
    assert.match(run(root).out, /number: D-001 says "5회" but its policies \(PLAY-01\) do not/);
  });

  it('fails on the same gap with --strict', () => {
    const root = makeRepo({ decisions: [DECISION], policies: { play: policy('PLAY-01', { grounds: 'D-001', what: '코드는 5분 안에 넣는다' }) } });
    assert.equal(run(root, '--strict').code, 1);
  });

  it('skips a number listed with its reason in the reviewed exceptions', () => {
    const files = { 'tools/kb/number-exceptions.tsv': 'D-001\t5회\t서버 작업 주기다\n' };
    const root = makeRepo({ decisions: [DECISION], files, policies: { play: policy('PLAY-01', { grounds: 'D-001', what: '코드는 5분 안에 넣는다' }) } });
    assert.doesNotMatch(run(root).out, /number:/);
  });

  it('accepts the same number written with 번 for 회 and with a comma', () => {
    const decisions = [row('D-001', '확정', '시도는 5회까지, 문서는 2,000자까지다')];
    const root = makeRepo({ decisions, policies: { play: policy('PLAY-01', { grounds: 'D-001', what: '시도는 5번까지, 문서는 2000자까지다' }) } });
    assert.doesNotMatch(run(root).out, /number:/);
  });
});

describe('rule values written only in code need a policy (D-276)', () => {
  const file = 'packages/game-model/src/limits/limits.constants.ts';

  it('warns on a numeric constant with no policy id nearby, and fails with --strict', () => {
    const root = makeRepo({ files: { [file]: '// 정함\nexport const NAME_MAX = 200;\n' } });
    assert.match(run(root).out, /warn {2}code rule: packages\/game-model\/src\/limits\/limits\.constants\.ts:2 NAME_MAX has no policy id/);
    assert.equal(run(root, '--strict').code, 1);
  });

  it('catches typed and let constants too', () => {
    const root = makeRepo({ files: { [file]: 'export const A_TYPED: number = 77;\nexport let E_LET = 4;\n' } });
    const { out } = run(root);
    assert.match(out, /:1 A_TYPED has no policy id/);
    assert.match(out, /:2 E_LET has no policy id/);
  });

  it('fails when the named policy does not state the value', () => {
    const root = makeRepo({ ...KNOWN, files: { [file]: 'export const WRONG = 99; // MAKE-02\n' } });
    assert.match(run(root).out, /code rule: .*:1 WRONG = 99 but MAKE-02 does not say 99/);
  });

  it('accepts a value the policy states, also in MB or with digit separators', () => {
    const policies = { make: `${policy('MAKE-02', { what: '문서는 2MB, 글은 20,000자, 칸은 0~9999 다' })}\n${policy('MAKE-13')}` };
    const text = 'export const BYTES = 2 * 1024 * 1024; // MAKE-02\nexport const TEXT = 20_000; // MAKE-02\nexport const RANGE = { min: 0, max: 9999 } as const; // MAKE-02\n';
    const root = makeRepo({ decisions: KNOWN.decisions, policies, files: { [file]: text } });
    assert.doesNotMatch(run(root).out, /code rule:/);
  });

  it('accepts a constant whose comment names its policy, or says it is not a rule', () => {
    const text = '// MAKE-02 개수 상한\nexport const MAX_SPACES = 30;\n// kb: 규칙 아님 (단위 변환)\nexport const MS_PER_MINUTE = 60_000;\n';
    const root = makeRepo({ ...KNOWN, files: { [file]: text } });
    assert.doesNotMatch(run(root).out, /code rule:/);
  });
});

describe('rule lines written only in docs need a policy (D-276)', () => {
  const docs = (text) => ({ 'docs/intent/service.md': `# 서비스\n\n${text}\n` });

  it('warns on a new rule line with no policy id, and fails with --strict', () => {
    const root = makeRepo({ files: docs('별명은 30자 이하다.') });
    assert.match(run(root).out, /warn {2}doc rule: docs\/intent\/service\.md:3 has no policy id/);
    assert.equal(run(root, '--strict').code, 1);
  });

  it('catches rule lines with Korean numerals or lock words', () => {
    const root = makeRepo({ files: docs('학생은 두 번 틀리면 미션이 잠긴다.\n\n비공개 게임은 링크가 있어도 열리지 않음.') });
    const { out } = run(root);
    assert.match(out, /doc rule: docs\/intent\/service\.md:3 /);
    assert.match(out, /doc rule: docs\/intent\/service\.md:5 /);
  });

  it('fails a rule line whose named policy does not state its number', () => {
    const root = makeRepo({ ...KNOWN, files: docs('100개까지 만들 수 있다. (MAKE-02)') });
    assert.match(run(root).out, /doc rule: docs\/intent\/service\.md:3 says "100개" but MAKE-02 does not/);
  });

  it('accepts lines in the recorded baseline and lines that name a policy', () => {
    const root = makeRepo({ files: docs('별명은 30자 이하다.') });
    assert.equal(run(root, '--update-doc-baseline').code, 0);
    assert.doesNotMatch(run(root, '--strict').out, /doc rule:/);
  });

  it('still catches a rule line added after the baseline', () => {
    const root = makeRepo({ files: docs('별명은 30자 이하다.') });
    run(root, '--update-doc-baseline');
    const extended = makeRepo({ ...KNOWN, files: docs('별명은 30자 이하다.\n제목은 100자 이하다.\n버튼 글은 20자 이하다(MAKE-13).') });
    const baseline = 'tools/kb/doc-rules.baseline.json';
    fs.mkdirSync(`${extended}/tools/kb`, { recursive: true });
    fs.copyFileSync(`${root}/${baseline}`, `${extended}/${baseline}`);
    const { out } = run(extended);
    assert.match(out, /doc rule: docs\/intent\/service\.md:4 has no policy id/);
    assert.doesNotMatch(out, /docs\/intent\/service\.md:3|docs\/intent\/service\.md:5/);
  });
});
