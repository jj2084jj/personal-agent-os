# DECISIONS — Architecture Decision Records

형식: 상태 / 맥락 / 결정 / 결과. 근거가 되는 실측은 `FEASIBILITY.md` 참조.

---

## ADR-001 문서를 32개에서 핵심 문서로 통합
- 상태: Accepted (2026-11-30, 사용자 승인)
- 맥락: 원 프롬프트의 32개 문서는 다수가 겹친다(SECURITY/THREAT_MODEL/SANDBOX/CREDENTIAL_BROKER/VAULT, ORCHESTRATION/ORCHESTRATOR 등). 검증 전에 쓰면 가정이 문서에 굳는다.
- 결정: `FEASIBILITY`, `DECISIONS`, `ARCHITECTURE`, `PROTOCOL`, `SECURITY`, `ROADMAP` 6개로 시작. 나머지 주제는 해당 Phase 구현 시점에 이 문서의 절로 추가하고, 300줄을 넘으면 분리한다.
- 결과: 문서 간 중복/불일치 감소. 원 목록과의 매핑은 `ROADMAP.md` 부록.

## ADR-002 Rust Runtime이 모든 권한 결정을 소유 (AI는 제안만)
- 상태: Accepted
- 맥락: AI CLI는 자체 권한 모드(`bypassPermissions`, `danger-full-access` 등)를 갖는다. 이를 켜면 Host가 통제권을 잃는다.
- 결정: 어댑터는 항상 "모든 도구 실행 전 Host에 질의" 모드로 CLI를 기동한다.
  - Claude Code: `-p --input-format stream-json --output-format stream-json --permission-prompt-tool stdio`. 자동 허용 모드 금지.
  - Codex: `app-server`, `approvalPolicy: "untrusted"`, `sandbox: "read-only"`(기본) / `workspace-write`(워크스페이스 승인 시).
  - Host Policy Engine이 `can_use_tool` / `*/requestApproval`에 응답한다. 응답이 없거나 연결이 끊기면 **deny**.
- 결과: 승인 경로는 실측으로 검증됨(Claude). 단, 승인된 Bash 명령 내부 동작까지는 통제하지 못함 → ADR-006.

## ADR-003 Crate 구조 — 6개 crate + 앱 3개로 시작
- 상태: Accepted
- 맥락: 원 프롬프트의 40개 crate는 대부분 구현 1개짜리 경계다. Cargo crate 경계는 컴파일 단위이자 공개 API이므로 비용이 크다.
- 결정:
  ```
  crates/protocol   wire 타입, 버전 협상 (serde)             ← 모든 곳에서 사용
  crates/core       도메인: Task 상태기계, Event, Policy, Approval (IO 없음, 순수)
  crates/store      SQLite 이벤트 스토어 + 프로젝션 (rusqlite)
  crates/agents     AgentAdapter trait + claude / codex / mock 모듈
  crates/browser    ego-browser 어댑터 (고정 작업 템플릿)
  crates/vault      Credential Broker + macOS Keychain
  apps/host         Tokio + Axum 데몬 (WebSocket, 프로세스 감독)
  apps/desktop      GPUI 클라이언트
  apps/mobile       ADR-007 결과에 따름
  ```
  의존 방향: `apps → (agents, browser, vault, store) → core → protocol`. 하위가 상위를 참조하지 않는다. `cargo deny`의 bans로 강제하지 않고, crate 수가 적으므로 리뷰로 확인한다.
- 결과: 크기가 커지면 분리한다(분리 기준: 독립 배포 필요, 2번째 구현체 등장, 빌드 시간).

## ADR-004 저장소: SQLite(rusqlite) 단독, PostgreSQL은 Phase 5
- 상태: Accepted
- 결정: 단일 사용자 Host는 SQLite(WAL)의 append-only `events` 테이블 + 프로젝션 테이블을 쓴다. PostgreSQL은 다중 사용자 Cloud Gateway가 생길 때 도입하고, 그때 `EventStore` trait을 추출한다(구현이 2개가 되는 시점).
- 결과: 지금은 trait 없이 구체 타입 사용.

## ADR-005 ego browser는 Rust가 생성한 고정 스크립트로만 구동
- 상태: Accepted
- 맥락(실측): ego의 유일한 공개 인터페이스는 `ego-browser nodejs`(임베디드 Node + JS)다. 스크립트는 `node:fs` 전체 접근과 `page.evaluate()`가 가능하다. `Network.getCookies`는 ego가 차단하지만 `document.cookie`(비-HttpOnly)는 읽을 수 있다.
- 결정:
  - AI는 JS를 작성할 수 없다. AI는 `BrowserAction` enum(Goto, Snapshot, Click{ref}, Fill{ref, value|CredentialRef}, Screenshot, HandOff …)만 요청한다.
  - Rust가 각 액션을 사전 정의된 템플릿에 `serde_json`으로 이스케이프한 인자를 넣어 스크립트로 만든다. 템플릿 목록은 코드에 고정한다.
  - `page.evaluate`는 템플릿 내부에서만 사용하고, 임의 JS 액션은 제공하지 않는다.
  - 로그인은 `task.handOff()`로 사용자에게 넘기는 방식을 1순위로 한다(ADR-008).
- 결과: 원칙("자체 코드에 JS 금지")의 예외로, 브라우저 브리지 템플릿 JS(짧은 문자열 상수)를 허용한다. 이는 "필수 네이티브 브리지 허용" 조항에 해당한다.

## ADR-006 승인 이후 실행 격리
- 상태: Accepted (2026-11-30, Claude 실측 완료)
- 구현: Claude Code를 `--settings '{"sandbox":{"enabled":true,"autoAllowBashIfSandboxed":false,"allowUnsandboxedCommands":false,"filesystem":{"denyRead":[~/.ssh, ~/.aws, ~/.gnupg, ~/Library/Keychains, ~/.claude, ~/.codex, <host data dir>]}}}'`로 실행한다(`crates/agents/src/claude.rs`). 샌드박스가 켜져도 모든 Bash 명령은 여전히 Host 승인을 거친다.
- 실측(`apps/host/tests/claude_live.rs`): 승인된 `touch ../escaped.txt` → 파일 미생성. 승인된 `cat "$(dirname "$PWD")/da""ta/secret.txt"`(정책 문자열 검사 우회형) → exit 1, 비밀 미노출.
- 한계: Seatbelt는 denyRead 목록만 막는다. 목록 밖의 홈 디렉터리 파일(`~/Documents` 등)은 승인된 명령이 읽을 수 있다. 네트워크 제한은 아직 설정하지 않았다(Phase 3에서 도메인 허용 목록).
- 이전 기록:
- 맥락: Host가 `touch x`를 승인해도 CLI는 같은 macOS 사용자로 명령을 실행한다. 승인된 명령이 `~/.ssh`나 Keychain에 접근하는 것을 Host는 막지 못한다.
- 결정 후보:
  1. Codex: 자체 샌드박스(`read-only` / `workspace-write`, macOS Seatbelt)를 기본으로 사용
  2. Claude Code: 자체 sandbox 설정 + Host 측 명령 정책(허용 목록)
  3. 장기: 에이전트 전용 macOS 사용자 계정으로 실행 (Credential Broker와 사용자 분리)
- 수용 기준: "워크스페이스 밖 파일 읽기" 테스트가 두 어댑터 모두에서 실패해야 한다.

## ADR-007 모바일 UI 기술
- 상태: Accepted (조건부)
- 맥락: zed upstream에 `gpui_ios` 백엔드가 있음(PR #63068, 실험 단계, crates.io 미배포). iOS sim 대상 `cargo check` 통과. Return 키, 하드웨어 키보드, 편집 메뉴, 파일 선택기는 미구현.
- 결정: GPUI를 `git = "https://github.com/zed-industries/zed", rev = "<고정>"`으로 사용한다. 업그레이드는 의도적으로만 한다. Phase 2 첫 스파이크에서 실기기로 한글 조합, 전송, 스크롤, 백그라운드 복귀를 확인한다.
- 대안(스파이크 실패 시): SwiftUI 셸 + Rust 코어(UniFFI). 이 경우 UI 코드만 Swift가 되고 프로토콜, 상태, 동기화는 Rust를 유지한다. 커뮤니티 `gpui-mobile`은 Android가 필요해지는 시점에 재검토한다.
- 결과: 클라이언트 상태와 동기화 로직을 GPUI에 의존하지 않는 모듈로 둔다. 그래야 전환 비용이 UI 계층에 한정된다.

## ADR-008 로그인은 "사용자 직접 인증 + 기존 브라우저 세션"이 1순위
- 상태: Accepted
- 결정: Phase 3 초기에는 비밀번호 자동 입력을 하지 않는다. 로그인이 필요하면 ego `handOff()` → 모바일 승인 요청("Mac의 ego에서 로그인해주세요") → 사용자가 완료 → `takeOverTaskSpace`로 재개. Keychain 자동 입력은 Origin 검증과 템플릿 `Fill{CredentialRef}`가 구현된 뒤 추가한다.
- 결과: 비밀번호가 AI 컨텍스트, 로그, 스크립트 출력에 나타날 경로가 없다.

## ADR-010 Phase 1은 Claude Code만 지원
- 상태: Accepted (2026-11-30, 사용자 결정)
- 결정: Codex 어댑터는 구현하지 않는다. `AgentKind`는 `Claude | Mock`. Codex 실측 자료(`docs/spikes/codex-schema`, FEASIBILITY §3)는 보존한다.

## ADR-011 어댑터 trait 대신 `agents::start()` 함수
- 상태: Accepted
- 맥락: 런타임에 고르는 구현이 Claude와 Mock 두 개뿐이고, 둘 다 "프로세스(또는 task) + 채널 2개"라는 같은 모양이다.
- 결정: `pub fn start(StartSpec, Sender<AgentEvent>) -> AgentHandle`에서 `AgentKind`로 match한다. 세 번째 어댑터가 생기면 그때 trait을 검토한다.
- 취소: CLI `interrupt` 제어 메시지는 실측에서 응답이 확인되지 않았다. 그래서 Cancel은 프로세스 종료로 처리하고, 다음 메시지에서 `--resume`으로 이어간다(실측: Host 재시작 후에도 맥락 유지).

## ADR-009 Codex 모델 가용성은 실제 호출로 확인
- 상태: Accepted
- 맥락(실측): `model/list`가 `gpt-5.5`를 기본값으로 반환했지만, 실제 turn은 `model_not_in_accessible_catalog`로 거부되었다(목록의 모든 모델 동일).
- 결정: Capability Registry는 카탈로그 응답을 "후보"로만 기록한다. 실제 turn 성공/실패로 `verified` 상태를 갱신하고, 실패 사유를 UI에 그대로 노출한다.

## ADR-012 데스크톱 클라이언트: Tokio(네트워크) + GPUI(UI) 분리
- 상태: Accepted
- 결정: 네트워크는 `crates/client`가 Tokio 런타임에서 실행하고, GPUI와는 `tokio::sync::mpsc`로만 통신한다(수신 쪽은 런타임에 의존하지 않음). 화면 상태 `State::apply`는 순수 함수이며 단위 테스트한다. GPUI에는 기본 텍스트 입력이 없어 공식 예제(`examples/input.rs`, Apache-2.0)를 가져와 Enter 전송과 IME 조합 중 Enter 무시를 추가했다.
- 주의: `gpui_platform`은 기본 feature에 `font-kit`이 없다. 빠지면 macOS에서 글자가 전혀 그려지지 않는다(실제로 겪음, GPUI 소스에 경고만 있음). `features = ["runtime_shaders", "font-kit"]`로 고정한다. 화면 확인은 `--features snapshot` + `PAO_SNAPSHOT=out.png`(오프스크린 렌더, 화면 녹화 권한 불필요).
- 주의: GPUI `Application::run`의 클로저는 실행 직후 해제된다. Tokio 런타임을 그 안으로 move하면 연결 task가 죽는다(실제로 겪은 버그). 런타임은 `Box::leak`으로 프로세스 수명 동안 유지한다.

## ADR-013 브라우저·계정·스킬 도구는 Host의 MCP 서버로 제공
- 상태: Accepted (Phase 3)
- 결정: `pao-host mcp`를 Claude Code가 `--mcp-config`로 띄운다. 도구 호출도 `can_use_tool` → Host 정책·승인을 그대로 거친다. 브라우저 액션은 `crates/browser`의 고정 템플릿으로만 실행된다(ADR-005).
- 실측: ego 이동/스냅샷, 잘못된 Origin에서 비밀 입력 거부, `file://` 차단(`pao-browser` live), Claude의 Keychain 계정 로그인 E2E(`claude_live::claude_logs_in_…`), 페이지 프롬프트 인젝션(`page_prompt_injection_…`).

## ADR-014 자격증명은 Keychain, AI에는 계정 메타데이터만
- 상태: Accepted (Phase 3)
- 결정: `accounts.json`(0600)에는 메타데이터만, 비밀은 macOS Keychain(`dev.pao.account`)에. `browser_login`은 Host가 페이지 Origin을 정확 비교한 뒤에만 입력하고, 결과·오류에서 비밀 문자열을 스크럽한다. `browser_login`은 "세션 동안 승인"으로 묶이지 않는다(매번 승인).
- 한계: Origin 확인과 입력 사이의 짧은 경쟁 구간(TOCTOU)이 있다. 1Password/Bitwarden 어댑터는 미구현.

## ADR-015 모든 도구 호출을 Host가 본다 (`permissions.ask`)
- 상태: Accepted (Phase 4에서 발견)
- 맥락(실측): ask 규칙이 없으면 Claude Code는 `ls`·워크스페이스 내 Read 같은 "읽기 전용" 호출을 자체 허용하여 Host 정책·스킬 제한이 보지 못했다.
- 결정: `--settings`에 `permissions.ask`로 주요 도구를 모두 지정한다. 대신 Host 정책이 워크스페이스 안의 Read/Glob/Grep을 자동 허용한다(`..` 거부, 하드 deny·스킬 제한이 우선).

## ADR-016 스킬: `skill.toml`은 정책, `SKILL.md`는 지침, 권한은 좁히기만
- 상태: Accepted (Phase 4)
- 결정: Level 1(목록)은 시스템 프롬프트, Level 2(본문)는 `skill_load`로 필요할 때. 활성 스킬의 `allowed_tools` 밖 도구는 Host가 거부하고, 안쪽 도구도 승인은 그대로 필요하다. 설치본은 SHA-256으로 잠그고 변조 시 로드하지 않는다. 버전 고정·롤백·비활성화 지원. 개선은 `skill eval`(격리 실행, 현재 vs 후보) → 사용자가 `skill install`.
- 비보장: 한 턴 안에서 모델이 다른 스킬을 불러 도구 집합을 바꿀 수 있다(어느 경우든 승인은 필요).

## ADR-017 워크플로: 단계 = 일반 작업, Host가 일정만 관리
- 상태: Accepted (Phase 4)
- 결정: DAG 검증(core), 동시성 1–4, 공유 워크스페이스 단계는 한 번에 하나(자원 잠금), `isolate` 단계는 git worktree, 예산 초과·실패·취소 시 의존 단계 건너뜀, 단계별 시간 제한, 재시작 시 진행 중 워크플로 종료. AI 제안(`workflow_run`)은 검증 후 사용자 승인 시 Host가 실행하며 워크스페이스는 제안한 세션의 것으로 고정한다.

## ADR-018 원격 접속: Noise IK E2E + 암호문만 보는 Relay
- 상태: Accepted (Phase 5)
- 결정: `snow`(Noise_IK_25519_ChaChaPoly_BLAKE2s). QR 초대 = relay URL + Host 공개키 + 1회용 코드(해시 저장, 5분). 기기 키(Keychain)로 인증, `device revoke` 시 3초 내 연결 종료. Relay는 방(Host 공개키 앞 16바이트) 단위로 프레임만 중계한다. Host 브리지가 복호화 후 로컬 게이트웨이로 넘겨 게이트웨이 로직을 공유한다.
- 비보장: 방 선점(squatting)에 의한 서비스 거부는 막지 않는다(내용 노출은 불가). Relay 자체 TLS는 리버스 프록시에 맡긴다. APNs·다중 사용자(PostgreSQL)·자동 업데이트는 미구현.
- 감사 예외: RUSTSEC-2026-0620(curve25519-dalek AVX-512 백엔드)은 nightly+AVX-512에서만 활성화되며 x25519는 영향 없음 → `deny.toml`/`.cargo/audit.toml`에 근거와 함께 예외.

## ADR-019 소유자/기기 역할 분리
- 상태: Accepted
- 결정: 로컬 토큰(파일) = 소유자, 브리지 전용 메모리 토큰 = 기기. 페어링 초대 생성·기기 폐기·계정 저장/삭제는 소유자만. 원격 기기는 조회(기기·스킬·계정 메타·통계·결과물)만.
- 이유: 도난 폰으로 새 기기를 추가하거나 비밀번호를 바꾸는 것을 막는다.

## ADR-020 자체 금고(Native Vault)
- 상태: Accepted (사용자 결정: 1Password 대신 직접 구현)
- 결정: `vault.enc` = "PAOV1" ‖ nonce(24) ‖ XChaCha20-Poly1305(JSON), AAD 고정, 저장마다 새 nonce, 0600 원자적 교체. 256비트 키는 Keychain(`dev.pao.vault`). Keychain 접근 실패는 오류(새 키로 덮어쓰지 않음). 변조된 파일은 복호화 실패로 거부. 기존 Keychain 개별 항목은 읽기 호환. CSV/텍스트 가져오기(`account import`) 후 원본 삭제 안내.
- 비보장: 메모리 상의 비밀 지우기(zeroize) 미적용, 마스터 비밀번호 없음(Mac 로그인/Keychain이 잠금 역할).

## ADR-021 결과물 뷰어와 경계
- 상태: Accepted
- 결정: 결과물 목록은 이벤트에서 계산(Write/Edit/NotebookEdit의 file_path, 브라우저 스크린샷 경로). 삭제(`DeleteArtifact`)는 같은 경계 규칙 + 일반 파일만, 확인 한 번 더, `ArtifactDeleted` 이벤트로 감사·다른 기기 동기화. 자동 삭제 주기는 없음(작업 결과물은 사용자 소유). 내용은 `ReadArtifact`로 Host가 읽되, 심볼릭 링크 해석 후 세션 워크스페이스 안·데이터 폴더 밖만 허용, 텍스트 256KB·이미지 700KB 제한.

## ADR-022 세션 종료 = 브라우저 정리
- 상태: Accepted
- 결정: `CloseSession`은 작업 취소 → 에이전트 종료 → MCP 서버가 stdin EOF에서 자기 ego 작업 공간만 `finish`. 실측 테스트 `mcp::closing_the_agent_closes_its_browser_space`.

## ADR-023 UI 레이아웃 규칙
- 상태: Accepted
- 결정: 가로 flex의 `flex_1` 자식은 항상 `min_w_0`(없으면 텍스트가 줄바꿈 전 폭으로 영역을 밀어 넘침 — iPhone에서 실제 발생). 말풍선은 화면 비율(85%)로 제한. 이미지는 비율 상자(`aspect_ratio`) 안에 채움(GPUI `img`는 폭이 상대값이면 원본 픽셀 높이를 씀). 입력창은 내용 높이로 자라고 6줄에서 스크롤. iOS는 시스템 글꼴만 사용(이름 지정 글꼴은 GPUI가 패닉).

## ADR-024 이중 에이전트 오케스트레이션과 단일 권한/모델 계약
- 상태: Accepted (2026-12-02)
- 맥락: v2.1 마이그레이션(P0~P5)을 체계적으로 진행할 구축 에이전트(PM + 개발자/디자인/QA/검증/보안)와 앱 내부의 사용자 상호작용 하위 에이전트(블로그 글쓰기, 브라우저 접근, 이미지 확인 등)를 각각 다른 권한과 모델로 운영해야 한다. 두 체계의 정책·권한·라우팅 로직을 따로 구현하면 중복과 보안 누락이 발생한다.
- 결정:
  - 선언적 단일 원천으로 `.agents/orchestration/registry.json`을 두고, 순수 도메인 계약(`AgentProfile`, `CapabilityScope`, `AgentRegistry`, `ModelRouter`, `evaluate_agent_action`)을 `crates/core/src/orchestration.rs`에 구현한다.
  - 에이전트별 권한 검사는 기존 `pao_core::evaluate`를 데코레이터로 감싸 Host 하드 deny와 워크스페이스 경계를 중복 없이 재사용한다.
  - 구축 오케스트레이션 파이프라인은 `.agents/workflows/pao_migration.py`와 `.agents/skills/pao-pm/SKILL.md`로 표준화한다.
- 결과: 에이전트 추가 시 코어 정책을 복제하지 않고 프로필 등록만으로 확장 가능하며, 역할별 모델 할당과 권한 격리가 단일 경로로 검증된다.

## ADR-025 UI 저결합을 위한 명시적 AppFacade 및 Headless ViewModel 패턴
- 상태: Accepted (2026-12-02)
- 맥락: 데스크톱·iOS 앱의 최종 디자인이 아직 확정되지 않아 향후 UI가 전면 개편될 가능성이 높다. 현재 `crates/ui/src/lib.rs`는 GPUI 렌더러가 `Connection`, `Command`, `Query`, `State`에 직접 결합되어 있어 디자인 변경 비용이 크다.
- 결정:
  - `crates/client/src/facade.rs`에 `CommandTransport` 포트(trait), 명시적 진입점 `AppFacade`, 단방향 입력 `AppIntent`, 불변 뷰 스냅샷 `AppSnapshot`을 도입한다.
  - 신규 화면·기능(v2.1 메모리, 학습, 예산, 미디어, 멀티 모델 등)은 먼저 `AppFacade` 계약으로 노출하고, GPUI UI는 스냅샷 렌더링과 Intent 발행만 담당하도록 점진 이관한다.
- 결과: 디자인 전면 교체나 타 UI 프레임워크 전환 시 비즈니스 로직·프로토콜·테스트를 수정하지 않고 프레젠테이션 계층만 교체할 수 있으며, `MockTransport`로 UI 없는 단위 테스트가 가능해진다.

## ADR-026 지인 배포 및 Android/iOS 지원을 위한 네이티브 모바일·Relay·4역할 블로그 전략
- 상태: Accepted (2026-12-02)
- 맥락: iPhone뿐 아니라 Android 사용자와 비개발자 지인들에게 앱을 배포해야 한다. 기존 `gpui_ios`는 실험 단계이며 Android를 지원하지 않고, Tailscale 강제 접속은 지인 온보딩 장벽이 높다. 또한 단일 블로그 에이전트에 작성·평가·편집 권한을 몰아주면 사실 오류·무단 발행 위험이 커진다.
- 결정:
  1. **모바일 클라이언트:** iOS(`Swift/SwiftUI`) + Android(`Kotlin/Jetpack Compose`) 각 네이티브 앱으로 전환하고, 비즈니스 상태·프로토콜·Noise IK·`AppFacade`는 Rust `crates/client` 1벌을 UniFFI로 공유한다(Mac 데스크톱 GPUI는 호스트 관리용으로 유지). 키 저장소는 `KeyStore` 포트로 분리해 iOS Keychain / Android Keystore에 위임한다.
  2. **원격 접속 경로:** 지인 배포 기본 경로는 **PAO E2E Relay(Noise IK) + QR 1회 스캔 온보딩**으로 두고, 운영자·파워유저용 **Tailscale 사설망 Direct 접속**을 옵션으로 병행한다.
  3. **WebRTC 단계화:** 1단계는 작업 탭 **수신 전용 관전**(STUN + 단기 자격증명 사설 TURN, 민감 화면 송출 차단)으로 출시하고, 2단계에서 배타적 Lease 기반 원격 Handoff 제어를 추가한다.
  4. **런타임 블로그 4역할 분리:** `blog-pm`(조율) · `blog-writer`(작성) · `blog-evaluator`(사실/취향 분리 평가) · `channel-editor`(제한된 채널 CLI 임시저장/재조회/승인 후 발행)로 분리하고, Host 고정 역할 상한(`역할 ∩ 스킬 ∩ 작업 범위`)과 `DraftRevision` ID/해시 참조 인계·저자별 데이터 격리를 강제한다.
- 결과: 지인 온보딩 장벽을 최소화하면서 Android/iOS 네이티브 UX·WebRTC·보안 격리를 동시에 확보하고, 핵심 도메인 로직의 중복(DRY 위반)은 원천 차단한다.

## ADR-027 Orca 코디네이터(DecisionGate·Parallel Fan-Out) 및 Hermes 계층형 메모리·Candidate-Only 성찰 채택
- 상태: Accepted (2026-12-02)
- 맥락: `stablyai/orca`의 Coordinator-Worker 패턴(DecisionGate `ask/reply`, Durable Run, 독립 Worktree 병렬 경합)과 `NousResearch/hermes-agent`의 계층형 메모리(`USER`/`MEMORY`+FTS5)·작업 후 성찰 패턴은 오케스트레이션 품질을 크게 높이지만, 외부 런타임(Electron/Python) 도입이나 자율 메모리/스킬 자동 덮어쓰기·주기적 Idle Nudge는 PAO의 Rust Single Actor·보안·예산 불변식과 충돌한다.
- 결정:
  1. **Orca 패턴 이식 (`crates/core/src/coordinator.rs`, `.agents/workflows/`):**
     - `CoordinatorRun` 순수 상태기계(`Pending/Ready/Dispatched/Blocked(DecisionGate)/Completed/Failed/Skipped`)와 공유 워크스페이스 배타 잠금을 도입한다.
     - 하위 에이전트는 모호함·충돌 시 추정하지 않고 `status: "blocked"` + `DecisionGate`를 올려 PM(필요 시 Owner 에스컬레이션)의 답변 후 재개한다(태스크당 최대 2회).
     - 고난도 개발 태스크는 `ParallelFanOut`(2~3 후보, `isolate_worktree=true` / `workspace="branch"`, 예산 상한 필수)로 병렬 구현 후 검증·보안 게이트를 거쳐 PM이 단일 승자를 선정한다.
     - 워크플로 진행 상태는 `/tmp/pao-runs/<run_id>.json` 체크포인트로 영속화해 중단 시 재개한다.
  2. **Hermes 패턴의 PAO 안전 변형 (`crates/core/src/coordinator.rs`, `reflector` 에이전트):**
     - 메모리를 `AuthorProfile`/`SiteMemory`/`ProjectMemory`/`ExecutionTrace`/`EvaluationRecord` 5계층으로 분리하고 저자 격리(`author_id`)를 강제한다.
     - 읽기 전용 `reflector` 에이전트를 작업 종료 시 1회만 실행(Idle LLM 호출 0회)해 `ImprovementCandidate`만 추출하며, `promote_candidate`는 **불변 Holdout 통과 + Owner/저자 명시 승인** 둘 다 충족할 때만 승격을 허용한다.
- 결과: 외부 런타임 중복 없이 환각 억제(`DecisionGate`), 고난도 품질 비교(`ParallelFanOut`), 중단 복구(`DurableRun`), 안전한 누적 학습(`Candidate-Only Reflection`)을 모두 PAO 보안 경계 안에서 달성한다.

## ADR-028 `ProviderRegistry` 단일 원천화 및 세션 내 타사 모델·프로바이더 전환 아키텍처
- 상태: Accepted (2026-12-04)
- 맥락: 현재 `Command::SetModel`은 `Session.model`만 갱신하고 실행 중인 `agent_handle`을 유지해 세션 중간 모델 변경이 실제 프로세스에 즉시 반영되지 않는다. 또한 `AgentKind`가 세션 생성 시 고정되어 Claude ↔ Codex(GPT) ↔ Antigravity(Gemini) 간 세션 내 전환이 불가능하며, `crates/agents/src/providers.rs`의 `ProviderRegistry`가 관리 화면 조회용으로만 쓰이고 UI 모델 목록(`crates/ui/src/lib.rs`)과 실제 `Engine::ensure_agent()` 실행 경로가 분리되어 있다.
- 결정: 상세 설계는 `docs/MODEL_SWITCHING_ARCHITECTURE.md`에 두고 다음 4단계를 순차 적용한다.
  1. **동일 런타임 내 모델 즉시 반영:** 유휴 세션의 `Command::SetModel` 처리 시 `s.agent_handle`을 드롭(기존 `resume_token` 유지)해 다음 `SendMessage`에서 새 `--model`로 재스폰되도록 수정한다. 실행 중 턴에서는 fail-closed(`InvalidState`)로 차단한다.
  2. **카탈로그 단일 원천화:** `ProviderStatusWire`에 모델 카탈로그·검증 상태(`ADR-009`)를 additive 필드로 추가해 UI가 `ProviderRegistry`를 단일 원천으로 렌더링하고, `Engine`도 `ProviderRegistry` 정책 게이트(`POL-AUTH-04`, `POL-BUDGET-02/05`)를 거쳐 모델을 검증한다.
  3. **세션 내 타사 전환(`Command::SwitchProvider`):** 타사 프로바이더 전환 시 `agent_handle`·`resume_token`·세션 승인 캐시(`s.allowed`)를 초기화하고, `events.db`의 최근 대화 내역(비밀·민감 도구 출력 제외)을 새 런타임 첫 턴 컨텍스트로 핸드오프한다.
  4. **Direct/Local API 어댑터 연결:** `providers.rs`의 `anthropic-direct`, `openai-direct`, `google-direct`, `local-api`를 `crates/agents/src/api/` HTTP 스트리밍 어댑터로 구현해, CLI `resume_token` 제약 없는 무중단 타사 전환과 `MeteredUsd` 하드캡을 지원한다.
- 결과: UI·Host·어댑터 간 모델 정의 중복이 사라지고, 세션 중단 없이 동일 런타임 모델 교체 및 타사 프로바이더 전환을 PAO 보안·예산 경계 안에서 일관되게 처리할 수 있다.

## ADR-029 AI 플랫폼별 `Auto` 하이브리드 모델 라우팅 및 온디맨드 CLI 연결·잔여량 조회
- 상태: Accepted (2026-12-04)
- 맥락: 단일 플랫폼 내에서도 단순 질의·코드 구현·심층 설계·복합 워크플로마다 적합한 모델 티어가 다르며, 소유자는 플랫폼별 `Auto` 선택·토큰 소진 시 안전한 폴백·복합 작업 계획표 사전 확인(`ORCH-07`~`ORCH-10`)과 함께 채팅창에 연결된 AI만 노출하고 관리 화면에서 CLI 잔여 토큰/쿼터를 조회(`UX-06`)하기를 원한다.
- 결정:
  1. **플랫폼별 `Auto` (`AUTO_MODEL_ID = "auto"`) 및 수동 고정 보호:** `crates/protocol`에 v1 하위 호환(`#[serde(default)]`)으로 `RouteAttributionWire`, `PlannedStepWire`, `RoutingPreferencesWire`, `ProviderQuotaStatusWire`, `Query::RefreshProviderQuotas`, `Command::UpdateRoutingPreferences`, `Command::RespondWorkflowPlan`, `EventBody::RouteAssigned/WorkflowPlanProposed/WorkflowPlanResolved`를 추가한다. 수동 고정 모델 세션은 호스트가 임의 변경하지 않는다.
  2. **하이브리드 판별(`ORCH-08`):** 1차로 `pao_core::classify_task_locally`가 추가 토큰 0으로 판별하고, 애매할 때만 선택 플랫폼의 `fast` 티어 모델로 1회 분류(도구 차단 `--tools ""`, 빈 임시 CWD, `POL-AUTH-04` 선검증, 닫힌 enum 파싱)를 실행한다. 실패 시 로컬 폴백, 판별 불가 시 `ORCH-05` 되묻기로 종료한다.
  3. **하위 티어 폴백 & Opt-in 교차 폴백(`ORCH-09`):** 쿼터·토큰 소진 시 동일 플랫폼 내 `ModelTier::downgrade_chain()` 순서로 재시도하고 전체 소진 시 중단한다. 타 플랫폼 교차 폴백은 `routing_preferences.json`의 `cross_platform_fallback`(기본 `false`)과 우선순위 목록을 소유자가 명시적으로 켠 경우에만 실행 직전 승인·연결·egress 재검증과 맥락 핸드오프를 거쳐 전환한다.
  4. **복합 작업 계획표 확인 게이트(`ORCH-10`) 및 온디맨드 쿼터(`UX-06`):** 복합 요청은 `WorkflowPlanProposed`를 먼저 표시해 `(session_id, plan_id)` 바인딩·TTL(15분)·`validate_workflow` 재검증 후 실행한다. 연결 여부(`probe_provider`)와 CLI 잔여량(`agy usage`, `codex` rateLimits, 미지원 CLI는 PAO 누적 사용량 + 미지원 표기, PII 비노출)은 관리 화면 진입·수동 새로고침 시에만 Owner 전용으로 조회한다(백그라운드 폴링 0).
- 결과: 작업 성격별 모델 자동 배정과 작업 중 모델·활동·응답별 소요시간/토큰 가시성을 확보하면서도 v1 프로토콜 호환성, 데이터 반출 경계, 소유자 승인 불변식을 유지한다.

## ADR-030 런타임 MCP 어댑터 확장 및 조기 포기·임의 우회·고비용 폴백 4계층 차단
- 상태: Accepted (2026-12-04)
- 맥락: 필수 스킬·MCP 도구가 로드되지 않거나 1차 접근 방식(HTML/DOM 조회 등)이 막혔을 때 에이전트가 원인 규명 없이 조기 포기·스킵하거나, 다량 스크린샷 반복·검증 생략 같은 고비용/저품질 우회로 단독 판단해 진행하는 문제가 발생한다. 또한 CLI 런타임별 MCP 주입 능력 차이(`codex` 인라인 설정 vs `agy` 미지원)가 명시적으로 통제되지 않으면 호스트가 필수 도구 미로드 상태를 조용히 우회할 위험이 있다.
- 결정: Build Plane과 Runtime Plane 전반에 아래 4계층 차단을 도입한다(`ORCH-11`, `D-018`).
  1. **계층 1 — 런타임 MCP 어댑터 확장 및 호스트 회로차단기:** `codex` 어댑터에 `-c mcp_servers.pao.*` 인라인 주입을 지원하고, `agy` 어댑터는 인라인 MCP 미지원을 명시적으로 보고하도록 구분한다. 호스트 런타임은 필수 스킬 미로드·MCP 미지원 우회 시도와 고비용 도구 반복 호출 상한 초과를 감지하면 즉시 자동 일시정지하고 소유자 승인(재시도·우회·포기)을 강제한다.
  2. **계층 2 — 코디네이터 소유자 승인 전이 강제 (`crates/core/src/coordinator.rs`):** `DecisionGateReason`을 통해 스킬·도구 실패, 임의 우회, 고비용 폴백, 조기 포기 사유를 명시적으로 모델링하고, 해당 사유가 발생한 태스크는 에이전트 단독 종료·스킵을 차단하며 반드시 `Blocked(DecisionGate)` 상태를 거쳐 소유자 승인으로만 재개·종료하도록 상태 전이를 강제한다.
  3. **계층 3 — 전 런타임 시스템 프롬프트 불변식:** 모든 에이전트 런타임의 `append_system_prompt`에 필수 스킬·도구 실패 시 원인·시도한 방법·미시도 대안을 보고하고 소유자 확인(재시도·우회·포기)을 받도록 하는 불변식 지침을 일괄 주입한다.
  4. **계층 4 — Build·Runtime 공통 정책화 (`ORCH-11`):** `docs/decisions.tsv`(`D-018`), `docs/policy/orch.md`(`ORCH-11`), `.agents/rules/orchestration-core.md`에 조기 포기·임의 우회·고비용 폴백 금지 및 소유자 확인 게이트를 영구 정책과 공통 개발 원칙으로 고정한다.
- 결과: 프롬프트 지침(계층 3)과 정책(계층 4)에만 의존하지 않고, 런타임 어댑터·호스트 회로차단기(계층 1)와 코디네이터 상태기계(계층 2)가 구조적으로 단독 포기·우회·고비용 폴백을 차단하며 소유자 통제권을 보장한다.

## ADR-031 대표 스킬 통합 워크플로, 1회 일괄 승인 및 AI 사무실(방·업무 현황·정기 업무) 아키텍처
- 상태: Accepted (2026-12-05)
- 맥락: 사용자가 `naver-blog` 같은 대표 스킬을 호출할 때 연관 하위 스킬(`blog-pm`, `blog-writer`, `blog-evaluator`, `browser-operator` 등)을 수동으로 따로 찾아 부르거나 좌측 채팅 목록에 하위 세션이 동시다발로 쌓이고, 중간 브라우저 조작·임시저장마다 승인 팝업이 반복되는 마찰이 있었다. 또한 단순 평면 스킬 목록 대신 팀(방) 단위로 현황·하위 작업 체크리스트·오늘의 기록(`live.feed`)·정기 업무를 한눈에 관리하는 `AI 사무실` 화면이 요구되었다(`D-019`~`D-023`, `ORCH-12`~`ORCH-14`, `UX-03@2`, `UX-07`).
- 결정:
  1. **대표 스킬 자동 연결 및 단일 채팅 컨텍스트 격리 (`ORCH-12`):** `crates/skills`의 `Manifest`에 `#[serde(default)]`로 `representative`, `companion_skills`, `default_room`을 추가하되 기존 `depends_on` 도구 합집합(`Registry::allowed_tools`)과 분리해 런타임 `CapabilityScope` 상한 불변식을 보존한다. 부모 채팅에 종속된 하위 워크플로 세션은 `hidden_from_sidebar = true`로 좌측 채팅 목록에서 숨기고, `WorkflowStepChanged`에 900B 상한의 격리 요약과 참조 `artifact_ids`(최대 32건)만 실어 부모 채팅 안의 접이식 진행 카드(`UnifiedWorkflowCardVm`)로 통합한다. 하위 단계 `dep_contexts`는 `<step_result>` 태그로 격리하고 신뢰 `step.prompt`만 스킬 게이트 판별에 사용한다.
  2. **1회 일괄 승인 및 하드 보안 예외 (`ORCH-13`):** 소유자가 `RespondWorkflowPlan { approve: true }`로 계획을 명시 승인한 경우에만 `WorkflowSpec.batch_approved = true`를 부여하고 `PolicyCtx.batch_approved_workflow`로 중간 스킬·브라우저·임시저장 도구를 자동 허용한다. 단, `ALWAYS_ASK`(`mcp__pao__blog_publish`, `browser_login`, `browser_resume`), 발행 계열 브라우저 클릭(`looks_like_publish_action`), 리터럴 `~/.pao`·확장 `host_data_dir`·`DENY_FRAGMENTS`, 런타임 `AgentProfile` 상한(`evaluate_agent_action`) 및 `skill_load` 교집합(`intersect_tool_patterns`)은 절대 우회할 수 없다. 비-권한훅 런타임(`Codex`)의 인라인 MCP에는 `PAO_MCP_BLOCK_ALWAYS_ASK=1`을 주입해 민감 도구를 숨김·차단한다.
  3. **AI 사무실 SQLite v3 영속화 및 명시적 정기 업무 스케줄러 (`ORCH-14`, `UX-07`):** `crates/store` 스키마를 v3로 승격해 `office_rooms`, `office_tasks`, `office_subtasks`, `office_feed`, `office_schedules`, `blog_drafts` 테이블을 추가하고 순수 5필드 크론 평가기(`pao_core::next_scheduled_run`)를 단일 원천으로 공유한다. `Engine::handle(Msg::Tick)`은 소유자가 명시 등록한 `enabled = 1` 정기 업무만 기본 예산 상한(`$2.0` 또는 `PAO_TASK_BUDGET_USD`) 아래 `batch_approved = false`로 실행해 `AwaitingReview` 상태로 대기시키며 미등록 유휴 LLM 호출은 0회를 유지한다. `OfficeStateUpdated`는 `events.db` 비대화를 막기 위해 live-only(`seq: 0`) 브로드캐스트로 전송하고 Owner 전용으로 격리한다.
  4. **좌측 7개 메뉴 및 DesignTokens 기반 픽셀풍 벡터 아바타 (`UX-03@2`, `UX-07`):** `AppSection::Office`·`View::Office`와 `OfficeTab::{Office, WorkStatus, Schedules}`를 `AppFacade`·`mobile-ffi`·`crates/ui`에 일관 추가해 좌측 `aside` 7개 메뉴(`대화`, `AI 사무실`, `승인함`, `관전`, `결과물`, `관리`, `내설정`)를 구성한다. GPUI `svg()`의 단색 제약과 UI 이모지·외부 비트맵·시즌 테마 금지 원칙에 따라 방 담당자 아바타는 `gpui::canvas` + `PathBuilder::fill()` 16×16 픽셀 벡터(`crates/ui/src/avatars.rs`)로 `DesignTokens` 색상만 사용해 렌더링한다.
- 결과: 단일 채팅 통합 진행·토큰 절감·1회 일괄 승인 UX와 방 단위 AI 사무실·정기 업무 관리를 제공하면서도, v1 프로토콜 하위 호환성, `blog_publish`/`browser_login`/`~/.pao` 보안 불변식, 저자·지인 격리, 미등록 유휴 LLM 0회 원칙을 구조적으로 보장한다.

## ADR-032 브라우저 관전: CDP 스크린샷 반복 + 루프백 소켓 + 기존 Noise 통로
- 상태: Accepted (2026-12-06)
- 맥락: 좌측 "브라우저 관전" 메뉴가 항상 비어 있었다. 소유자는 WebRTC 대신 초당 3~5장 화면 중계를 골랐고(`D-032`), 프레임의 AI 차단·비저장·열람 중 캡처를 정했다(`D-033`, `UX-10@1`). 실측(Q-01): ego-browser는 `Page.screencastFrameAck`의 `sessionId` 인자를 막아 `Page.startScreencast`가 3장 뒤 멈추고, 스크립트의 콘솔 출력은 프로세스가 끝날 때 한꺼번에 나온다. `Page.captureScreenshot`(JPEG q55, 폭 960)은 장당 약 60ms·base64 약 100KB이고, 별도 프로세스에서 돌려도 에이전트 작업과 충돌하지 않는다.
- 결정:
  1. 관전 화면이 열린 연결마다 Host가 `ego-browser nodejs -e` 프로세스 하나를 띄운다(`apps/host/src/live_view.rs`). 스크립트(`crates/browser/src/live.rs`)는 에이전트 소유(`ownership === "agent"`)이고 이름이 그 연결이 볼 수 있는 세션(`EngineHandle::browser_spaces`, `can_access_map`)에 해당하는 작업 공간 가운데 가장 최근 것의 첫 페이지를 250ms 주기로 캡처한다.
  2. 프레임은 Host가 연 `127.0.0.1` 임시 포트로 일회용 토큰과 함께 돌아온다. 세션 이름 목록과 토큰은 JSON 리터럴로만 스크립트에 들어간다.
  3. 프로토콜은 추가만 한다: `Query::WatchBrowser { on }`·`Query::BrowserFrameAck`(둘 다 응답 없음), `HostMsg::BrowserFrame`(seq 없음, 저장 안 함), `HostMsg::BrowserIdle`. 프레임은 그 연결의 bounded 채널(2칸)로만 가고 broadcast·`events.db`·tracing에 들어가지 않는다. 클라이언트가 프레임마다 ack를 보내고 Host는 ack 전에는 새 프레임을 버리므로, 전송 중인 프레임은 늘 1장 이하다. relay·bridge 큐가 unbounded여도 느린 링크에서는 큐가 쌓이지 않고 초당 장수만 내려간다.
  4. ego 작업 공간 이름은 세션 ID 전체(`pao <uuid>`)를 쓴다. UUIDv7의 앞 13자리는 밀리초 시각뿐이어서, 같은 밀리초에 만든 세션끼리 공간을 함께 쓰고 다른 기기의 탭이 보일 수 있었다. 루프백 소켓의 토큰은 5초 안에 와야 하고, 한 줄은 최대 2MB다.
  5. 관전 끄기·화면 이탈·연결 종료 시 `Watch`가 drop되어 작업이 abort되고 자식 프로세스는 `kill_on_drop`으로 죽으며, 스크립트는 소켓이 닫히면 루프를 끝낸다.
  6. 클라이언트는 `AppFacade`의 `SelectSection` 전이에서만 관전을 켜고 끄며 재연결 시 다시 요청한다. UI는 프레임마다 한 번 디코딩한 `RenderImage`를 표시하고, 다음 프레임이 오면 이전 것을 `drop_image`로 GPU 아틀라스에서 지운다.
- 결과: 새 crate·외부 서버 없이 기존 Noise IK 통로와 relay로 중계한다. 실측 첫 프레임 0.25초, 초당 4.0장, 닫은 뒤 1초 안에 캡처 정지. 남은 한계: 인증된 기기가 연결을 여러 개 열면 연결마다 캡처 프로세스가 하나씩 생긴다(상한 없음). 스크립트 인자에 그 연결이 볼 수 있는 세션 이름을 모두 넣으므로, 세션이 수만 개 쌓이면 인자 길이 한도에 닿을 수 있다. WebRTC 영상 트랙·TURN(`ADR-026` 1단계)은 이 결정으로 대체한다.

## ADR-033 서비스 내 외부 MCP 연동(GitHub·Figma·ClipFlow·Custom) 및 Host-Mediated 프록시
- 상태: Accepted (2026-12-10, 사용자 승인)
- 맥락: 사용자가 GitHub·Figma·ClipFlow 같은 외부 HTTP MCP 서버를 평문 설정 파일(`~/.pao/mcp_servers.json`) 수동 편집 없이 앱 안에서 바로 등록·테스트·관리하고, Claude·Codex·agy·Direct API·iPhone 어디서나 동일하게 호출하기를 원한다.
- 결정:
  1. **메타데이터·시크릿 분리 (`crates/vault`):** `$PAO_HOME/mcp_integrations.json`(0600 atomic write)에 서버 메타데이터와 캐시된 도구 목록을 저장하고, 인증 토큰은 기존 `vault.enc`(XChaCha20-Poly1305 + Keychain)에 `mcp:<id>` 키로 암호화 저장한다. 조회 API(`Query::McpIntegrations`)는 시크릿 원문을 내려주지 않고 `has_secret: bool`만 반환한다.
  2. **단일 호스트 프록시 (`apps/host/src/mcp/external_mcp.rs`):** `pao-host mcp`가 활성화된 외부 HTTP(Streamable HTTP / SSE) MCP 서버의 `tools/list`와 `tools/call`을 `ext__<server_id>__<tool_name>` 네임스페이스로 중계한다. 토큰은 `pao-host` 내부에서만 `/usr/bin/curl -K -` stdin 헤더로 주입하고 에이전트 프로세스 환경변수·로그에는 노출하지 않는다.
  3. **실사용 우선 완화 정책 (`crates/core`, `apps/host`):**
     - 사용자가 직접 토큰을 등록해 켠 외부 MCP의 `write_policy` 기본값은 `Allow`(자동 허용)로 두고, 서버별로 `Ask`(쓰기만 승인) 또는 `ReadOnly`(읽기 전용)로 잠글 수 있다.
     - `write_policy == Allow`인 서버는 비훅 CLI(`Codex`/`agy`, `PAO_MCP_BLOCK_ALWAYS_ASK=1`)에서도 숨기지 않고 호출을 허용한다.
     - `mcp__pao__ext__*` 도구는 역할(`AgentProfile`)·스킬(`skill_tools`)에서 `denied_tools`로 명시 금지되지 않는 한 기본 통과한다.
     - 엔드포인트 URL은 `https://`와 로컬(`localhost`/`127.0.0.1`), Tailscale(`100.x.x.x`, `*.ts.net`), 사설 IP(`192.168.x.x`, `10.x.x.x`)의 `http://`를 허용한다.
  4. **프리셋 & 관리 UI (`crates/protocol`, `crates/client`, `crates/ui`):** `AI 관리 → 연동(MCP)` 탭에서 GitHub, Figma(원격/로컬 앱), ClipFlow, Custom 프리셋을 원클릭으로 채우고 토큰 입력·연결 테스트(`initialize` + `tools/list`)·활성화·쓰기 정책 변경·삭제를 수행한다.
- 결과: 별도 외부 크레이트 추가 없이 모든 에이전트 백엔드와 모바일 클라이언트에서 동일한 외부 MCP 도구를 안전하고 마찰 없이 사용할 수 있다.

