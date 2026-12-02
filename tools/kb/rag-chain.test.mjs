// Black-box tests for tools/kb/rag-chain.mjs: a temp repo and a temp RAG ledger, then the CLI.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { describe, it } from 'node:test';
import { fileURLToPath } from 'node:url';

const script = path.join(path.dirname(fileURLToPath(import.meta.url)), 'rag-chain.mjs');
const HEADER = 'id\tdate\tstatus\tdecision\twhy\tfindings\tsupersedes';

function row(id, status, supersedes = '') {
  return [id, '2026-11-27', status, `결정 ${id}`, 'why', '', supersedes].join('\t');
}

function makeRepo({ decisions, cited = [], excluded = [] }) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'kb-rag-chain-'));
  const write = (relative, text) => {
    fs.mkdirSync(path.dirname(path.join(root, relative)), { recursive: true });
    fs.writeFileSync(path.join(root, relative), text);
  };
  write('docs/decisions.tsv', [HEADER, ...decisions].join('\n') + '\n');
  const table = excluded.map((id) => `| ${id} | 작업 방식 |`).join('\n');
  write('docs/policy/README.md', `# 정책\n\n## 정책 밖 결정\n\n| 결정 | 사는 곳 |\n| --- | --- |\n${table}\n`);
  const policy = ['### PLAY-01 제목', '- 상태: 확정 · 개정 1', '- 무엇: 규칙', '- 왜: 까닭', `- 근거: ${cited.join(', ')}`,
    '- 바뀐 기록:', `  - 개정 1 (2026-11-27, ${cited.join(', ')}): 정함`, ''].join('\n');
  if (cited.length > 0) write('docs/policy/play.md', `# PLAY\n\n${policy}`);
  return root;
}

function makeLedger(entries) {
  const file = path.join(fs.mkdtempSync(path.join(os.tmpdir(), 'kb-rag-ledger-')), 'ledger.json');
  const ledger = Object.fromEntries(entries.map(([uuid, status, decisions = [], extra = {}], index) => [uuid,
    { at: `2026-11-27 10:0${index}:00`, status, decisions, source: 'hand', text: `소유자 말 ${uuid}`, ...extra }]));
  fs.writeFileSync(file, JSON.stringify(ledger));
  return file;
}

function run(repo, ledger, ...flags) {
  const result = spawnSync(process.execPath, [script, '--repo', repo, '--ledger', ledger, ...flags], { encoding: 'utf8' });
  return { code: result.status, out: result.stdout + result.stderr };
}

describe('RAG 대화에서 결정과 정책까지 이어졌는지 본다(D-272)', () => {
  it('passes when every owner turn is a placed decision or marked not a decision', () => {
    const repo = makeRepo({ decisions: [row('D-001', '확정'), row('D-002', '확정')], cited: ['D-001'], excluded: ['D-002'] });
    const result = run(repo, makeLedger([['aaa', 'linked', ['D-001']], ['bbb', 'linked', ['D-002']], ['ccc', 'not-a-decision']]));
    assert.equal(result.code, 0, result.out);
    assert.match(result.out, /owner turns 3 · linked 2 · not-a-decision 1 · pending 0/);
  });

  it('fails on an owner turn nobody has classified yet', () => {
    const repo = makeRepo({ decisions: [row('D-001', '확정')], cited: ['D-001'] });
    const result = run(repo, makeLedger([['aaa', 'pending']]));
    assert.equal(result.code, 1);
    assert.match(result.out, /pending aaa/);
  });

  it('fails when a linked decision is missing from decisions.tsv', () => {
    const repo = makeRepo({ decisions: [row('D-001', '확정')], cited: ['D-001'] });
    const result = run(repo, makeLedger([['aaa', 'linked', ['D-009']]]));
    assert.equal(result.code, 1);
    assert.match(result.out, /aaa links D-009, which decisions\.tsv does not have/);
  });

  it('fails when a linked live decision is in no policy and not excluded', () => {
    const repo = makeRepo({ decisions: [row('D-001', '확정'), row('D-002', '확정')], cited: ['D-001'] });
    const result = run(repo, makeLedger([['aaa', 'linked', ['D-002']]]));
    assert.equal(result.code, 1);
    assert.match(result.out, /aaa links D-002, which is in no policy and not excluded/);
  });

  it('accepts a linked decision that a later confirmed decision replaced', () => {
    const decisions = [row('D-001', '확정'), row('D-002', '확정', 'D-001')];
    const repo = makeRepo({ decisions, cited: ['D-002'] });
    const result = run(repo, makeLedger([['aaa', 'linked', ['D-001']]]));
    assert.equal(result.code, 0, result.out);
  });

  it('warns when a message marked not a decision reads like one, and fails with --strict', () => {
    const repo = makeRepo({ decisions: [row('D-001', '확정')], cited: ['D-001'] });
    const ledger = makeLedger([['aaa', 'not-a-decision', [], { text: '그건 빼자' }]]);
    assert.match(run(repo, ledger).out, /check aaa: marked not-a-decision but reads like a decision/);
    assert.equal(run(repo, ledger).code, 0);
    assert.equal(run(repo, ledger, '--strict').code, 1);
  });

  it('catches the common Korean decision endings and numbers with units', () => {
    const repo = makeRepo({ decisions: [row('D-001', '확정')], cited: ['D-001'] });
    const texts = ['질문으로 진행하자', '교사는 5개까지만 허용해', '그건 안 돼', '학생 이름은 공개하지 마', '응 그걸로'];
    const ledger = makeLedger(texts.map((text, index) => [`m${index}`, 'not-a-decision', [], { text }]));
    const { out } = run(repo, ledger);
    for (const index of texts.keys()) assert.match(out, new RegExp(`check m${index}:`));
  });

  it('leaves plain progress talk alone', () => {
    const repo = makeRepo({ decisions: [row('D-001', '확정')], cited: ['D-001'] });
    const ledger = makeLedger([['aaa', 'not-a-decision', [], { text: '한글로 설명해줘' }], ['bbb', 'not-a-decision', [], { text: '왜 저장되지 않았는지 궁금해' }]]);
    assert.doesNotMatch(run(repo, ledger).out, /check /);
  });

  it('accepts such a message once someone reviewed the mark', () => {
    const repo = makeRepo({ decisions: [row('D-001', '확정')], cited: ['D-001'] });
    const ledger = makeLedger([['aaa', 'not-a-decision', [], { text: '그건 빼자', reviewed: true }]]);
    assert.equal(run(repo, ledger, '--strict').code, 0);
  });
});

describe('a repo that has not saved any conversation yet', () => {
  function runDefault(repo) {
    const env = { ...process.env };
    delete env.RAG_LEDGER;
    const result = spawnSync(process.execPath, [script, '--repo', repo], { encoding: 'utf8', env });
    return { code: result.status, out: result.stdout + result.stderr };
  }

  it('passes with a note when neither saves nor a ledger exist', () => {
    const repo = makeRepo({ decisions: [] });
    const result = runDefault(repo);
    assert.equal(result.code, 0, result.out);
    assert.match(result.out, /no conversation saved yet/);
  });

  it('fails when saves exist but the ledger is missing', () => {
    const repo = makeRepo({ decisions: [] });
    fs.mkdirSync(path.join(repo, 'rag/raw/1'), { recursive: true });
    fs.writeFileSync(path.join(repo, 'rag/raw/1/manifest.json'), '{}');
    const result = runDefault(repo);
    assert.equal(result.code, 1);
    assert.match(result.out, /no RAG ledger/);
  });
});
