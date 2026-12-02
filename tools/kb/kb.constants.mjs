// Shared constants for the knowledge-base checks in tools/kb.

// Values that differ per project live in this file at the root of the checked repo, never in the tools:
// { "name": "<프로젝트 이름>", "findingPrefixes": ["<발견 접두어>", ...] }
export const PROJECT_CONFIG = 'project.config.json';
export const FINDING_PREFIX_PATTERN = /^[A-Z]{2,}$/;
export const DISPOSITIONS = ['가져간다', '바꾼다', '버린다', '교훈', '지표', '미정'];
export const REQUIRED_FINDING_FIELDS = ['처리', '사실', '증거', '대조'];
export const NEEDS_DECISION = ['바꾼다', '버린다'];

export const DECISION_STATUSES = ['확정', '제안', '대체됨'];
export const DECISION_COLUMNS = ['id', 'date', 'status', 'decision', 'why', 'findings', 'supersedes'];
// Editors often strip trailing tabs, so the optional trailing columns (findings, supersedes) may be absent.
export const REQUIRED_DECISION_COLUMNS = 5;
// A row that fills "supersedes" must also say "D-NNN 를 대체" in its text, so a merely related id cannot slip in.
export const SUPERSEDE_SENTENCE_FROM = 1;

export const POLICY_DIR = 'docs/policy';
export const POLICY_INDEX = 'README.md';
export const POLICY_ID_PATTERN = /^[A-Z]+-\d{2}$/;
export const POLICY_STATUSES = ['확정', '초안', '폐기'];
export const POLICY_FIELDS = ['상태', '무엇', '왜', '예시', '근거', '보이는 곳', '바뀐 기록'];
export const REQUIRED_POLICY_FIELDS = ['상태', '무엇', '왜', '근거', '바뀐 기록'];
export const EXCLUSION_HEADING = '## 정책 밖 결정';
// Policy areas must not reuse prefixes that already mean something else: these, plus the project's finding prefixes.
export const FIXED_RESERVED_PREFIXES = ['D', 'Q', 'I', 'P', 'W', 'M'];

// User-facing documents cite a policy as AREA-NN@VERSION.
export const USER_DOC_DIRS = ['docs/help', 'docs/faq', 'docs/cs'];
export const POLICY_CITE_PATTERN = /\b([A-Z]+-\d{2})@(\d+)\b/g;
// Tests name the policy they prove, for example describe('PLAY-07 ...').
export const TEST_ROOTS = ['packages', 'tools'];
export const TEST_FILE_PATTERN = /\.test\.(ts|mts|mjs|js)$/;
export const POLICY_NAME_PATTERN = /\b([A-Z]+-\d{2})\b/g;
// Only the first argument of describe(...) counts as naming the policy a test proves.
export const DESCRIBE_TITLE_PATTERN = /\bdescribe(?:\.\w+)?\(\s*(['"`])((?:(?!\1).)*)\1/g;
export const SKIPPED_DIRS = new Set(['node_modules', 'dist', 'generated', 'target', '.git']);
// The kb checker's own tests name made-up policies, so they never count as proof.
export const SKIPPED_PATHS = new Set(['tools/kb']);

// RAG conversation store (rag/, gitignored): its ledger maps each owner message to decision ids.
export const RAG_LEDGER_ENV = 'RAG_LEDGER';
export const RAG_LEDGER_DEFAULT = 'rag/ledger/ledger.json'; // relative to the repo root
// Saved conversations. A repo with none and no ledger has not started yet; saves without a ledger mean a broken RAG.
export const RAG_RAW_DEFAULT = 'rag/raw';
export const LEDGER_STATUSES = ['linked', 'not-a-decision', 'pending'];

// Guards that keep rules from bypassing the policy documents.
// A number with a unit in a decision must appear in the 무엇 or 예시 of a policy citing it. 번 and 회 count as one unit.
// Korean numerals count only before a counter (not 자, 분 or 일, which read as words: 두자, 한 분). Longer units come first
// so that 9개월 is months and 3번째 is an order, not 9개 and 3번.
const COUNTERS = '번째|번|회|개|명|곳|단계|가지|칸|줄|장|배|자리|판|건';
const UNITS = `개월|시간|${COUNTERS}|자|분|일|년|초|MB|KB|%|원|주|점`;
export const KOREAN_NUMERALS = { 한: 1, 두: 2, 세: 3, 네: 4, 다섯: 5, 여섯: 6, 일곱: 7, 여덟: 8, 아홉: 9, 열: 10 };
export const RULE_NUMBER_PATTERN = new RegExp(
  `(?:(\\d[\\d,]*(?:\\.\\d+)?)\\s*(${UNITS})|(?<![가-힣])(${Object.keys(KOREAN_NUMERALS).join('|')})\\s*(${COUNTERS}))`,
  'g',
);
export const UNIT_ALIASES = { 번: '회' };
// Reviewed numbers a decision states that need not reach a policy (an old value it quotes, a server interval). One row:
// decision id <tab> number as written <tab> 까닭.
export const NUMBER_EXCEPTIONS = 'tools/kb/number-exceptions.tsv';
// Product values in code live in *.constants.ts under packages/; each needs an existing policy id, or this mark, in the
// comment lines right above it.
export const CODE_RULE_ROOT = 'packages';
export const CODE_RULE_FILE_PATTERN = /\.constants\.ts$/;
export const CODE_RULE_SKIPPED = /(^|\/)test-support\//;
export const NOT_A_RULE_MARK = 'kb: 규칙 아님';
export const CODE_COMMENT_LINES = 3;
// A constant's value may be written in a policy in these units: 2 * 1024 * 1024 as 2MB, 900_000 ms as 15분.
export const BYTES_PER = { MB: 1024 * 1024, KB: 1024 };
export const MS_PER_MINUTE = 60_000;
// Docs that must not hold rules of their own: a rule-like line there names a policy, or is in the recorded baseline.
export const DOC_RULE_FILES = [];
export const DOC_RULE_DIRS = ['docs/intent'];
export const DOC_RULE_WORDS = /막는다|거절|금지|할 수 없|해야 한다|못 한다|않는다|않음|지운다|보관|한도|이하|이상|까지|잠긴다|잠근다|잠금|열리지|열 수 없|보이지 않|만 (?:쓸|할|볼|열) 수/;
export const DOC_BASELINE = 'tools/kb/doc-rules.baseline.json';
// An owner message marked not-a-decision that reads like a decision ("빼자", "가로 하자") needs a second look; a reviewed
// mark ("reviewed": true in the ledger row) clears it.
// JS \\b sees only ASCII word characters, so an ending is bounded by "no Hangul follows" instead. A number with a unit always
// needs the second look.
export const DECISION_LIKE = /허용|금지|확정|없애|말고|빼(?:자|줘|고)|넣(?:자|어)|해야\s*(?:해|한다|하지)|하지\s*마|(?:하자|가자|두자|정하자|바꾸자|안\s*(?:돼|된다)|그걸로|그렇게\s*(?:하자|해)|[가나다]로|(?:로|으로)\s*(?:하자|해|가자|진행))(?![가-힣])/;

// Planning-docs index: every file under docs/ has a row in docs/README.md, and every row points to something real.
export const DOCS_INDEX = 'docs/README.md';
export const DOCS_ROOT = 'docs';
// A code span in the index counts as a path row when it starts with one of these folders and has no spaces.
export const INDEX_PATH_PATTERN = /^(?:docs|db|tools|packages|apps|crates|scripts)\/\S*$/;
// Folder rows (ending in "/") and wildcard rows ("*") hide new files under them, so only these collections may use one.
// Each is a set of files of one kind that its own table or tool already lists; everything else needs a row per file.
export const INDEX_GROUP_ROWS = [
  'docs/baseline/evidence/', // 참고 분석의 원본 발췌와 검토 기록(발견 목록 findings.md 가 가리킨다)
  'docs/policy/', // 영역별 정책(영역 표는 docs/policy/README.md 가 맡는다)
  'docs/screenshots/', // 데스크톱·모바일 UI 스크린샷 및 로고 자산
  'docs/spikes/', // 외부 프로토콜 스키마·스파이크 산출물
];

// Agent skills under .claude/skills: front matter rules the hosts document, and local links that must resolve.
export const SKILLS_DIR = '.claude/skills';
export const SKILL_FILE = 'SKILL.md';
export const SKILL_NAME_PATTERN = /^[a-z0-9]+(?:-[a-z0-9]+)*$/;
export const SKILL_NAME_MAX = 64;
export const SKILL_NAME_FORBIDDEN = ['anthropic', 'claude'];
export const SKILL_DESCRIPTION_MAX = 1024;
// A project name shorter than this is too generic to search for inside shared skills.
export const PROJECT_NAME_MIN_CHECK = 3;
