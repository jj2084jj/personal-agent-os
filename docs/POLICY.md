# Personal Agent OS (PAO) 통합 정책서 (`docs/POLICY.md`)

> **문서 성격:** 본 문서는 Personal Agent OS(PAO) v2.1 범용 런타임과 개인화 블로그 자동화 플랫폼을 위한 **규범적(normative) 통합 정책서**다.
> 모든 규범 조항은 **`MUST` / `MUST NOT` / `SHOULD`** 문체와 고유 정책 ID(`POL-*`)를 사용하며, 각 조항마다 **Fail-Closed 기본 동작**, **예외 승인 주체**, **구현 상태 태그(`[현행 구현]` / `[부분 구현]` / `[미구현·목표]`)**, **실제 코드 근거**를 명시한다.
> 미구현 기능이나 미측정 목표치를 현행 구현 또는 검증 완료로 표기하지 않는다.

---

## 0. 규범 표기 및 기준 원천

### 0.1 규범 용어 (RFC 2119 준용)
- **`MUST` (필수)**: 예외 없이 반드시 준수해야 하는 절대 요구사항. 위반 시 즉시 차단(`Deny`), 중단(`Interrupted`), 또는 결과 불명(`Uncertain`)으로 Fail-Closed 처리한다.
- **`MUST NOT` (절대 금지)**: 어떠한 하위 에이전트, 스킬, AI 출력, 외부 웹 콘텐츠도 수행하거나 우회할 수 없는 금지 행위.
- **`SHOULD` (권고)**: 특별한 기술적 제약이 기록된 경우를 제외하고 원칙적으로 준수해야 하는 권장 기준.

### 0.2 구현 상태 표기 기준
- **`[현행 구현]`**: 현재 저장소의 프로덕션 코드와 테스트에서 실제 동작·검증이 확인된 항목.
- **`[부분 구현]`**: 도메인 타입·일부 모듈·스킬 정의는 존재하나 Host 실행 루프(`apps/host/src/engine.rs`), MCP, UI 또는 네이티브 셸과 아직 완전히 연결되지 않은 항목.
- **`[미구현·목표]`**: 아키텍처·마이그레이션 설계 목표이나 현재 저장소에 구현이 없는 항목.

### 0.3 단일 원천(SSOT) 및 비보장 경계
- **정책·오케스트레이션 단일 원천**: `.agents/orchestration/registry.json` (version 4), `crates/core/src/lib.rs`, `crates/core/src/orchestration.rs`, `crates/core/src/coordinator.rs`, `docs/DECISIONS.md` (ADR-001 ~ ADR-027), `docs/SECURITY.md`.
- **명시적 비보장 사항 (Out-of-Scope)**:
  1. Host OS 사용자 계정 자체가 탈취된 경우 Host 내부 비밀(`Keychain`, 로컬 토큰 파일)은 보호되지 않는다 (`docs/SECURITY.md` §5, T9).
  2. ADR-006이 명시한 바와 같이, 사용자가 일단 승인한 일반 `Bash` 셸 명령 내부의 동작은 macOS Seatbelt `denyRead` 목록 밖의 일반 홈 디렉터리(`~/Documents` 등) 읽기까지 OS 수준에서 완전히 차단하지 못한다.
  3. 외부 채널(네이버/티스토리 등) 부작용은 네트워크 분산 환경 특성상 수학적 exactly-once 실행을 보장할 수 없다. 따라서 응답 유실·Host 중단 시 성공으로 간주하지 않고 `Uncertain`으로 정지한다 (`POL-PUB-04`).

### 0.4 표준 상태·도구·식별자 계약 기준
본 정책서는 PM 공통 계약 시트의 표준 식별자와 상태 기계를 그대로 따른다:
- **`TaskState` (12종, `[현행]` `crates/protocol/src/lib.rs`, `crates/core/src/lib.rs`)**: `Queued | Planning | Running | WaitingForApproval { approval_id } | WaitingForInput | Paused | Retrying { attempt } | Recovering | Completed | Failed { reason } | Cancelled | Interrupted` (재시작 시 자동 재개 금지, `Recovering` 경유 또는 `Cancelled`만 허용).
- **`StepState` (5종, `[현행]`)**: `Pending | Running { session_id, task_id, workspace } | Done | Failed { reason } | Skipped { reason }`.
- **`Resolution` (5종, `[현행]`)**: `Approved | ApprovedForSession | Rejected { reason } | Expired | Abandoned`.
- **`Decision` / `Risk` (`[현행]` `crates/core/src/lib.rs`)**: `Allow(String) | Deny(String) | Ask(Risk)` (`Risk`: `Low | Medium | High`).
- **`RunTaskStatus` (7종, `[현행 도메인 모델 / Host 미연동]` `crates/core/src/coordinator.rs`)**: `Pending` (`pending`) | `Ready` (`ready`) | `Dispatched` (`dispatched`) | `Blocked(DecisionGate)` (`blocked`) | `Completed { winner_ref }` (`completed`) | `Failed { reason }` (`failed`) | `Skipped { reason }` (`skipped`).
- **`CandidateStatus` (5종, `[현행 도메인 모델 / Host 미연동]` `crates/core/src/coordinator.rs`)**: `Proposed | HoldoutEvaluated { passed, summary } | ApprovedForPromotion | Rejected { reason } | RolledBack { reason }`.
- **`AgentPlane` & `ModelTier` (`[현행 도메인 모델 / Host 미연동]` `crates/core/src/orchestration.rs`)**: `AgentPlane(Build | Runtime)`; `ModelTier(Reasoning | Coding | Balanced | Vision | Fast | Local)` (`registry.json#model_tiers`에는 5종 정의, `Local`은 P5 로컬 API 어댑터 확장용).
- **`PublishIntent` 상태 (`[미구현·목표]`)**: `DraftSaved -> Reconciling / ReadyForApproval -> Dispatching -> Confirmed | Uncertain`.
- **`EvalReport` 판정 (`[미구현·목표]`)**: `factuality.claims[].verdict` (`supported | partially_supported | contradicted | unverifiable`), `factuality.gate` (`pass | fail`), `overall_verdict` (`pass | revise | fail`).
- **`ImageInspector` 판정 (`[미구현·목표]`)**: `status` / `severity` (`pass | warn | block`), `category` (`layout | media_caption | typography | broken_asset | sensitive_leak`, 여기서 `sensitive_leak`는 무조건 `block`).
- **`MediaState` (`[미구현·목표]` `crates/media`)**: `Idle | Negotiating | Streaming | PreviewFallback | PausedSensitive | HandedOff | Revoked | Failed`.
- **MCP 도구 ID (현행 13종 vs 목표 확장 4종)**:
  - `[현행 구현]` (`apps/host/src/mcp.rs`): `mcp__pao__browser_goto`, `browser_snapshot`, `browser_click`, `browser_fill`, `browser_press`, `browser_screenshot`, `browser_accounts`, `browser_login`, `browser_handoff`, `browser_resume`, `workflow_run`, `skill_list`, `skill_load`.
  - `[미구현·목표]`: `mcp__pao__blog_draft_save`, `mcp__pao__blog_draft_read`, `mcp__pao__blog_publish`, `mcp__pao__browser_finish` (현재 `Action::Finish`는 MCP stdin EOF 시에만 자동 실행; 채널 CLI 예시는 `pao-host blog draft-save|draft-read|publish`).

---

## 1. 적용 범위 및 신뢰 경계 (`POL-SCOPE-*`)

### 1.1 적용 대상 구성요소 및 신뢰 등급

| 구성요소 | 역할 | 신뢰 등급 | 현행 상태 / 근거 |
|---|---|---|---|
| **Mac Host (`apps/host`)** | Single Actor(`Engine`), Policy Engine, SQLite(`Store`), Vault Broker, MCP 서버, Relay Bridge | **신뢰 루트 (Trusted Root)** | `[현행 구현]` `apps/host/src/{engine,server,bridge,devices,mcp}.rs` |
| **Desktop GPUI (`apps/desktop`, `crates/ui`)** | Mac Host 로컬 운영자 관리·채팅 클라이언트 | **신뢰된 로컬 UI (Owner 토큰 보유)** | `[현행 구현]` `apps/desktop/src/main.rs`, `crates/ui/src/lib.rs` (`AppFacade` 부분 이관: `dispatch`/`on_event` 연동 완료; `AppSnapshot`/`AppSection` 전면 전환 및 `main.rs` `Connection` 분리 잔여 `[부분 구현]`) |
| **iOS (SwiftUI) / Android (Compose) 네이티브 클라이언트** | 지인 저자·운영자 원격 지시·검토·승인·관전 단말 (`crates/client` UniFFI 공유) | **조건부 신뢰 단말 (페어링 기기 키·저자 범위 제한)** | `[부분 구현]` `KeyStore` 포트·`AppleKeychainStore` 구현 및 현행 GPUI 모바일 적용(`apps/mobile/src/main.rs:29, 38-60`); SwiftUI/Compose/Android Keystore 어댑터/UniFFI/카메라 QR는 `[미구현·목표]` |
| **PAO Relay (`apps/relay`)** | Noise IK 암호문 프레임 중계 (`/host/{room}`, `/client/{room}`) | **비신뢰 중계 (Untrusted Relay)** | `[현행 구현]` `apps/relay/src/lib.rs` (최대 프레임 70,000B, 방당 16클라이언트) |
| **Tailscale 사설망 (`tailscale-direct`)** | 운영자·파워유저 사설망 직접 접속 및 DERP/Peer Relay 전송 계층 | **전송 계층 옵션 (인가 대체 불가)** | `[미구현·목표]` `apps/host/src/main.rs:57-59` 경고만 존재, 실기기 미검증 |
| **WebRTC TURN / STUN 서버** | NAT/CGNAT 환경의 1:1 WebRTC 미디어 패킷 중계 (단기 자격증명) | **비신뢰 미디어 중계 (DTLS-SRTP 종단 암호화)** | `[미구현·목표]` `crates/media` 미구현 |
| **Ego Browser (`crates/browser` + `ego-browser`)** | 격리된 작업 공간에서 고정 JS 템플릿을 실행하는 브라우저 런타임 | **제한된 실행 경계 (AI 직접 제어 금지)** | `[현행 구현]` `crates/browser/src/lib.rs` |
| **AI CLI / 모델 어댑터 (`crates/agents`)** | Claude Code (`stream-json`) 및 향후 Antigravity CLI(`agy`)/Codex/Gemini CLI/OpenCode/Direct/Local API | **비신뢰 제안자 (Untrusted Proposer)** | `[현행 구현]` Claude/Mock만 지원 (`crates/agents/src/claude.rs`); 멀티 프로바이더(`agy` 포함) `[미구현·목표]` |
| **외부 채널 (네이버 블로그 / 티스토리)** | `https://blog.naver.com`, `https://editor.blog.naver.com`, `https://www.tistory.com` | **적대적·비신뢰 외부 시스템** | `[부분 구현]` `skills/{naver,tistory}-blog/` 정의 존재; MCP 채널 도구·어댑터 `[미구현·목표]` |

### 1.2 신뢰 경계 규범

- **`POL-SCOPE-01` Host 단일 권위 불변식** `[현행 구현]` (`apps/host/src/engine.rs`, `docs/ARCHITECTURE.md`)
  - **규범:** 모든 세션·작업(`TaskState`)·워크플로(`StepState`)·승인(`ApprovalRequest`)·예산·브라우저 제어 리스(`BrowserLease`)의 최종 진실 원천은 Mac Host Single Actor(`Engine`)가 **MUST** 단독 소유한다. 클라이언트, PAO Relay, Tailscale, AI CLI, MCP 서브프로세스, WebRTC 미디어 평면은 어떠한 상태 전이도 단독 확정 **MUST NOT** 한다.
  - **Fail-Closed:** Host 이외 구성요소가 임의 전이나 우회 호출을 시도할 경우 Host는 즉시 거부(`Outcome::Err` / `Decision::Deny`)하고 감사 이벤트(`PolicyDecision` 또는 `Error`)를 기록한다.
  - **예외 승인 주체:** 예외 없음 (아키텍처 불변식).

- **`POL-SCOPE-02` 비신뢰 입력 격리 및 무권한 원칙** `[부분 구현]` (`crates/browser/src/lib.rs::untrusted`, `crates/core/src/lib.rs::validate_workflow`, `crates/skills/src/lib.rs`, `crates/core/src/coordinator.rs`)
  - **규범:** AI 출력, `<untrusted_page_content>` 웹 콘텐츠, `workflow_run` DAG 제안, `AuthorRubric` 후보, 5계층 메모리 후보(`ImprovementCandidate`), 외부 스킬(`skill.toml`/`SKILL.md`), PbD 시연 녹화본은 모두 비신뢰 입력으로 **MUST** 취급한다. 어떠한 비신뢰 입력도 정책 규칙, 역할 상한(`CapabilityScope`), 또는 승인 면제 권한으로 자동 승격 **MUST NOT** 된다.
  - **Fail-Closed:** 스냅샷 닫는 태그(`</untrusted_page_content>`)는 전달 전 제거하고(`crates/browser/src/lib.rs:60`), 해시 불일치 스킬은 로드하지 않으며(`crates/skills/src/lib.rs:143-145`), DAG 사이클·한도 위반 계획은 승인 요청 없이 거부한다(`apps/host/src/engine.rs:655-660`).
  - **예외 승인 주체:** 예외 없음 (외부 스킬 설치/활성화 및 후보 승격만 `POL-AUTH-01`/`POL-EVAL-04` 절차에 따라 Owner가 명시 승인).

- **`POL-SCOPE-03` 모바일·클라이언트 경량화 및 무비밀 경계** `[부분 구현]` (`crates/client/src/facade.rs`, `apps/mobile/src/main.rs`)
  - **규범:** iOS(SwiftUI) 및 Android(Compose) 네이티브 클라이언트(현행 GPUI 모바일 포함)는 지시·검토·승인·취소·관전(`AppFacade`의 `AppIntent`/`AppSnapshot`)만 수행해야 하며(`MUST`), 로컬에 AI 에이전트 실행기, 브라우저 자동화(`ego-browser`), 타인의 원고·메모리, 채널 계정 비밀번호를 저장 또는 실행 **MUST NOT** 한다.
  - **Fail-Closed:** 단말이 오프라인이거나 Host 연결이 끊긴 경우, 클라이언트는 로컬에서 승인 완료나 외부 발행 성공을 추정 표시 **MUST NOT** 하고 `오프라인·재연결(Offline/Reconnecting)` 상태를 표시하며 `last_seq` 기반 재생 후 동기화한다.
  - **예외 승인 주체:** 예외 없음.

---

## 2. 주체·역할 및 런타임 권한 정책 (`POL-AUTH-*`)

### 2.1 인간 주체 및 기기 역할 분리 (`Owner` vs `Author / Device`)

| 주체 / 토큰 계층 | 식별자 & 인증 수단 | 허용 권한 | 절대 금지 (Owner 전용 배제) | 현행 상태 / 근거 |
|---|---|---|---|---|
| **Owner (호스트 소유자/운영자)** | Mac Host 로컬 `owner_token` (`~/.pao/token`, 0600, `Role::Owner`) | 전 세션/워크플로 제어, `CreateInvite`, `RevokeDevice`, `SaveAccount`, `DeleteAccount`, `InstallSkill`, `SetSkillEnabled`, `Bash`/`Write`/`Edit`/`browser_login` 승인, 모델/예산/정책 변경, 전역 `EmergencyStop`, `SkillPrompt`/`ChannelRecipe`/`SiteMemory`/`ProjectMemory` 후보 승격 | — | `[현행 구현]` `apps/host/src/server.rs:33-52, 109-110, 183-193` (모델·예산 UI/Query 확장은 `[미구현·목표]`) |
| **Author / Device (지인 저자 / 페어링 기기)** | Noise IK 기기 키쌍 + `devices.json` 등록 + 브리지 연결별 임시 토큰(`DeviceSessions` → `DeviceIdentity { id, name }`, `server.rs:19-52, 111-114`, `bridge.rs:132-140`; 레거시 `device_token` 폴백 가능), 목표 `author_id` 바인딩 | 본인 `author_id` 범위의 세션(Host가 `<author_workspaces>/<author_id>/` 하위로 강제 할당) 생성·메시지·취소(`Cancel`/`CancelWorkflow`)·결과물 조회, 본인 `AuthorRubric` 확인·수정·철회, 본인에게 인가된 `account_alias` 작업의 `RespondApproval`(일회성 `blog_publish` 해시 승인 포함) 및 `Uncertain` 확인, 할당 탭 WebRTC 관전, 본인 기기·본인 `author_id` 통계·인가 `AccountView` 제한 조회 | `CreateInvite`, `RevokeDevice`, `SaveAccount`, `DeleteAccount`, `InstallSkill`, `SetSkillEnabled`, **`Bash`/`Write`/`Edit`/`MultiEdit`/`NotebookEdit`/`mcp__pao__browser_login` 승인(`RespondApproval`)**, **임의 Host `workspace` 경로 지정(`CreateSession`/`RunWorkflow`)**, **전역 `Command::EmergencyStop`**, **전체 기기 목록(`Query::Devices`)·타 저자/전역 통계(`Query::Stats`)·비인가 계정(`Query::Accounts`) 조회**, 모델/예산/정책 변경, 타 `author_id` 데이터·계정 접근, 공용 스킬/레시피 승격 | `[부분 구현]` `server.rs:183-193`이 페어링/폐기/계정/스킬 쿼리 차단 및 `DeviceSessions`로 `device_id` 식별; **단 `server.rs:155-157`의 `Command` role 검사, `engine.rs:327-407`의 `workspace`/`EmergencyStop`/`RespondApproval` 소유권 검증, `Query::Devices`/`Stats`/`Accounts`(`server.rs:174-182, 267-306`)·이벤트 구독(`server.rs:130-138`) 범위 제한 및 `author_id` 격리는 `[미구현·목표]`(P0 필수)** |

- **`POL-AUTH-01` Owner / Device 배타 권한 및 저자 범위 바인딩** `[부분 구현]` (`apps/host/src/server.rs:19-52, 109-193, 267-306`, `apps/host/src/bridge.rs:35, 132-140`, `apps/host/src/engine.rs:327-407`, `crates/core/src/coordinator.rs:500-506`)
  - **규범:**
    1. `CreateInvite`, `RevokeDevice`, `SaveAccount`, `DeleteAccount`, `InstallSkill`, `SetSkillEnabled`, Host 모델·예산·정책·공용 레시피 승격, 그리고 **전역 `Command::EmergencyStop`** 은 `Role::Owner`만 **MUST** 실행할 수 있다. `Role::Device`(지인 Author)는 자신의 `author_id`에 속한 활성 작업·워크플로만 `Command::Cancel` / `CancelWorkflow`로 취소할 수 있으며 전역 `EmergencyStop`을 호출 **MUST NOT** 한다.
    2. `Role::Device`는 **`Bash`, `Write`, `Edit`, `MultiEdit`, `NotebookEdit`, `mcp__pao__browser_login`** 등 호스트 OS·셸·파일시스템·자격증명 주입 도구에 대한 `RespondApproval`을 승인 **MUST NOT** 한다 (Author 단말 UI에서는 해당 요청을 읽기 전용 `"Host Owner 승인 대기"` 상태로 잠근다).
    3. `Role::Device`의 `CreateSession { workspace }` 및 `RunWorkflow` 요청은 임의 Host 파일시스템 경로 지정을 **MUST NOT** 허용하며, Host가 사전에 격리 할당한 **`<author_workspaces>/<author_id>/`** 하위 디렉터리로만 작업공간을 강제 할당·검증해야 한다(`MUST`).
    4. 원격 `Role::Device` 세션은 인증 시 단말 키(`device_public`)로부터 단일 `device_id` 및 `author_id`에 바인딩되어야 하며(`MUST`), 자신의 `author_id`와 Owner가 명시적으로 인가한 `account_alias` 범위를 벗어난 세션·원고·계정·스킬·승인 요청을 조회(`ReadArtifact`, `subscribe` 백로그/라이브)하거나 `RespondApproval`로 승인 **MUST NOT** 한다.
    5. 조회 쿼리 접근 제어: `Query::Devices`는 `Role::Owner` 전용이거나 `Role::Device`에게는 본인 페어링 `device_id` 1건만 **MUST** 반환하며, `Query::Stats`는 `Role::Owner` 전용이거나 본인 `author_id` 통계로만 범위를 **MUST** 축소한다. `Query::Accounts` 역시 `Role::Device`에게는 본인 `author_id`에 인가된 `AccountView`만 **MUST** 반환한다.
  - **현행 코드 한계 및 P0 필수 목표:** 현행 `apps/host/src/bridge.rs:35, 132-140`, `apps/host/src/main.rs:64-77`, `apps/host/src/server.rs:19-52, 111-114`는 `DeviceSessions`를 통해 연결별 임시 토큰과 `DeviceIdentity { id, name }`를 매핑하여 `device_id`를 식별하나(레거시 `Gateway.device_token` 폴백은 `Role::Device(None)`), `author_id` 매핑은 아직 구현되지 않았다. 또한 현행 `server.rs:155-157`은 `ClientMsg::Command`를 `role` 검사 없이 그대로 `engine.command`로 전달하고, `server.rs:130-138, 174-182, 267-306`은 `subscribe` 이벤트(`ApprovalRequested` 포함)와 `Query::Devices`/`Accounts`/`Stats`를 필터링하지 않으며, `engine.rs:327-407`은 `data_dir` 밖 임의 디렉터리(`~/Documents` 등) `CreateSession` 허용·`EmergencyStop` 전역 중단·`RespondApproval` 소유권/역할 미검증 상태다. **P0 마일스톤에서 `server.rs`와 `engine.rs`는 모든 `Command`, `Query`, `ApprovalRequested` 이벤트 구독·백로그 및 `RespondApproval` 검증에 `(role, device_id, author_id)` 소유권 검증을 반드시 강제해야 한다(`MUST`).**
  - **Fail-Closed:** `Role::Device`가 Owner 전용 Query/Command/도구 승인을 전송하거나, 임의 호스트 `workspace`를 지정하거나, `author_id`·`device_id`가 일치하지 않는 세션/승인/결과물(`ReadArtifact`)에 접근하면 Host는 `ErrorCode::Unauthorized` (또는 `BadRequest` / Query Error)로 즉시 거부하고 감사 로그에 기록한다.
  - **예외 승인 주체:** Owner 전용 권한(`EmergencyStop`, `browser_login`·`Bash`·`Write`/`Edit` 승인, `CreateInvite`, `RevokeDevice`, 계정·스킬·예산 관리)의 타 기기 위임 불가. 저자의 `account_alias` 접근 범위 및 `<author_workspaces>/<author_id>/` 할당은 **Owner 전용**.

### 2.2 런타임 에이전트 6종 고정 권한 상한 및 교집합 불변식

표준 에이전트 ID 16종 중 **Build Plane 10종**(`pm`, `policy-writer`, `prd-writer`, `ui-spec-writer`, `developer`, `designer`, `qa`, `verifier`, `security`, `reflector`)은 `.agents/orchestration/registry.json`과 `crates/core/src/orchestration.rs`를 따르며, 사용자 요청을 실행하는 **Runtime Plane 6종**의 고정 권한 상한(`CapabilityScope`)은 아래와 같다.

| 런타임 에이전트 ID | 역할 | `allow_write` | 허용 도구 (`allowed_tools`) | 금지 도구 (`denied_tools`) | 허용 Origin (`allowed_origins`) | 부작용 승인 강제 | 모델 티어 / 상한 |
|---|---|---|---|---|---|---|---|
| `blog-pm` | 브리프 확정·`AuthorRubric` 고정·단계 조율 | `false` | `mcp__pao__workflow_run`, `mcp__pao__skill_list`, `mcp__pao__skill_load`, `Read` | `Bash`, `Write`, `Edit`, `mcp__pao__browser_*`, `mcp__pao__blog_publish` | `[]` (웹 접근 금지) | `true` | `Reasoning` (`80k` tok / `$1.0`, 승격 1) |
| `blog-writer` | 허가 출처·저자 루브릭 기반 `DraftRevision` 생성 | `false` | `Read`, `mcp__pao__skill_load` | `Bash`, `Write`, `Edit`, `mcp__pao__browser_*`, `mcp__pao__blog_draft_save`, `mcp__pao__blog_publish` | `[]` (웹 접근 금지) | `false` | `Balanced` (`120k` tok / `$1.2`, 승격 1) |
| `blog-evaluator` | 사실성(원출처)·취향(`AuthorRubric`) 분리 `EvalReport` 산출 | `false` | `Read`, `mcp__pao__skill_load` | `Bash`, `Write`, `Edit`, `mcp__pao__browser_*`, `mcp__pao__blog_draft_save`, `mcp__pao__blog_publish` | `[]` (웹 접근 금지) | `false` | `Reasoning` (`100k` tok / `$1.2`, 승격 0) |
| `channel-editor` | 승인된 `DraftRevision` 임시저장·재조회·승인 후 발행 | `false` | `mcp__pao__blog_draft_save`, `mcp__pao__blog_draft_read`, `mcp__pao__blog_publish`, `mcp__pao__browser_screenshot`, `mcp__pao__browser_handoff`, `mcp__pao__browser_resume`, `mcp__pao__skill_load` | `Bash`, `Write`, `Edit`, `mcp__pao__browser_login` | `https://blog.naver.com`, `https://editor.blog.naver.com`, `https://www.tistory.com`, `https://*.tistory.com` *(서브도메인 블로그 Origin 명시; 대상 `url`/`origin` 키 누락 시 Fail-Closed `Deny`)* | `true` (`blog_publish`·`browser_resume` 1회 승인 강제) | `Fast` → `Balanced` (`60k` tok / `$0.6`, 승격 1) |
| `browser-operator` | Ego 고정 템플릿 기반 일반 웹 탐색·입력·Handoff | `false` | `mcp__pao__browser_*`, `mcp__pao__skill_load` | `Bash`, `Write`, `Edit` | `[]` (`http(s)`만 허용 + 루프백·RFC1918·링크로컬 SSRF 차단 + `(author_id, account_alias)` 프로필/계정 격리) | `true` (`browser_login`·`browser_resume` 1회 승인 강제) | `Fast` → `Balanced` (`80k` tok / `$0.8`, 승격 1) |
| `image-inspector` | 스크린샷·이미지 5대 QA 및 `sensitive_leak` 판정 | `false` | `Read`, `mcp__pao__browser_screenshot`, `mcp__pao__skill_load` | `Bash`, `Write`, `Edit`, `mcp__pao__browser_click`, `mcp__pao__browser_fill`, `mcp__pao__browser_login`, `mcp__pao__blog_publish` | `[]` | `false` | `Vision` (`60k` tok / `$0.6`, 승격 0) |

- **`POL-AUTH-02` 3중 권한 교집합 및 `skill_load` 상한 불변식** `[부분 구현]` (`crates/core/src/orchestration.rs::evaluate_agent_action`, `crates/core/src/lib.rs::evaluate`, `apps/host/src/engine.rs:663, 713-716`)
  - **규범:** 모든 런타임 에이전트 도구 호출의 유효 권한은 항상 아래 3중 교집합으로 **MUST** 집행한다.
    $$\text{유효 권한} = \text{역할 고정 상한}(\texttt{CapabilityScope}) \cap \text{활성 스킬}(\texttt{skill.toml}) \cap \text{작업 계정·원고·Origin 범위} \cap \text{Host 하드 Deny}$$
    세션 실행 중 `mcp__pao__skill_load`로 다른 스킬을 로드하더라도 해당 세션에 고정된 `CapabilityScope` 상한을 **MUST NOT** 넓힐 수 없다. 또한 `crates/core/src/lib.rs::evaluate`의 `host_data_dir`·`DENY_FRAGMENTS` 하드 거부 규칙을 **MUST NOT** 우회할 수 없다.
  - **현행 코드 격차:** `crates/core/src/orchestration.rs::evaluate_agent_action`과 `crates/skills/src/lib.rs::runtime_agent_skills_exist_and_respect_fixed_ceilings` 단위 테스트는 위 교집합과 7개 내장 스킬 정합성을 검증하나, `apps/host/src/engine.rs:663`은 아직 `pao_core::evaluate`만 직접 호출하며 세션에 `AgentProfile`을 고정하지 않는다. Host 연동 완료 전까지 멀티 역할 무인 실행은 **MUST NOT** 허용한다.
  - **Fail-Closed:** `CapabilityScope.permits_tool` 또는 `permits_origin`이 실패하거나, 활성 스킬과 역할 상한의 교집합이 비어 있거나, 미등록 `agent_id`가 전달되면 `Decision::Deny`로 즉시 차단한다.
  - **예외 승인 주체:** 예외 없음 (사용자 승인 `ApproveOnce` / `ApproveForSession`이라도 `Decision::Deny` 항목은 허용 불가).

- **`POL-AUTH-03` 블로그 4역할 분리 및 부작용 직렬 인계** `[부분 구현]` (`skills/blog-{pm,writer,evaluator}/skill.toml`, `skills/{naver,tistory}-blog/skill.toml`, `apps/host/src/engine/workflow.rs:18`)
  - **규범:** 블로그 자동화는 `blog-pm`(조율) · `blog-writer`(작성) · `blog-evaluator`(평가) · `channel-editor`(채널 편집) 4역할로 **MUST** 분리한다.
    1. `blog-pm`은 직접 본문을 작성·수정하거나 평가를 자체 통과(self-approval)하거나 발행 **MUST NOT** 한다.
    2. `blog-writer`는 `Brief.authorized_sources`와 고정된 `author_id`의 `AuthorRubric`·예시만 읽어야 하며(`MUST`), 과거 `EvalReport` 이력이나 보류 시험(holdout fixture) 열람·브라우저·발행을 **MUST NOT** 수행한다.
    3. `blog-evaluator`는 `DraftRevision`, 원출처, 고정 `AuthorRubric`만 읽어 `EvalReport` JSON만 반환해야 하며(`MUST`), 원고를 직접 수정하거나 발행 **MUST NOT** 한다.
    4. `channel-editor`는 `EvalReport.factuality.gate == "pass"` 및 `overall_verdict == "pass"`가 확인된 `DraftRevision` 참조(`revision_id` + `content_sha256`)와 인가된 `account_alias`만 받아 실행해야 하며(`MUST`), 본문 내용을 임의 개작하거나 `Bash`/`Write`/`Edit`/`browser_login`/임의 JS를 호출 **MUST NOT** 한다.
    5. **Host 정규 해시 계산·봉인 및 인계 불변식 (`[미구현·목표]`):** `DraftRevision.content_sha256`은 AI(`blog-writer`)가 보고한 해시 문자열을 신뢰 **MUST NOT** 하고, **Rust Host(`apps/host`)가 `(brief_id, author_id, author_rubric_version, title, body_markdown, media_captions, tags)`의 정규(키 정렬) JSON으로 직접 계산·봉인**(`MUST`)한다 (현행 `skills/blog-pm/SKILL.md:75`, `skills/naver-blog/SKILL.md:50`의 "본문 해시" 표기와 달리 제목·캡션·태그·브리프 변조까지 포함해 차단). 단계 간 원고 인계 시 현행 `workflow.rs:18`의 `CONTEXT_LIMIT = 4000` 채팅 요약 절단을 **MUST NOT** 사용하고, Host가 봉인한 `DraftRevision` ID + `content_sha256` 해시 참조로만 인계·검증 **MUST** 한다.
  - **Fail-Closed:** `DraftRevision`의 `revision_id` 또는 `content_sha256`이 불일치하거나, `Brief.author_id`/`author_rubric_version`이 실행 중 변경되거나, `max_revision_rounds`(기본 3회) 내 `overall_verdict == "pass"`에 도달하지 못하면 즉시 중단(`stop_and_report`)한다.
  - **예외 승인 주체:** `max_revision_rounds` 초과 또는 `unverifiable` gaps 보완을 위한 새 원출처 추가는 **해당 Author 또는 Owner**만 수행 가능.

- **`POL-AUTH-04` CLI 격리 플래그 및 외부 설정 차단** `[현행 구현]` (`crates/agents/src/claude.rs:16-24, 98-114`)
  - **규범:** Host가 AI CLI 프로세스를 기동할 때 사용자/프로젝트 로컬 설정(`permissions.allow`, 임의 hook, 외부 MCP)이 Host 승인을 우회하지 못하도록 `--setting-sources ""`, `--strict-mcp-config`, `--permission-prompt-tool stdio`, OS 샌드박스(`denyRead` 포함), `permissions.ask`를 **MUST** 강제한다. 신규 런타임(**Antigravity CLI(`agy`)**, Codex, Gemini CLI, OpenCode) 추가 시에도(`ADR-009`, P5) 동등한 Host 전수 승인·로컬 설정/MCP 격리·내장 도구 차단(또는 전수 승인+`denyRead`)·OS 샌드박스·취소 계약이 실측 테스트로 입증되기 전에는 **읽기 전용 역할(`blog-writer`, `blog-evaluator`)을 포함한 모든 역할에 투입을 허용 `MUST NOT`** 하며, 어떠한 런타임에서도 `--dangerously-skip-permissions` 같은 자동 승인 우회 플래그를 **MUST NOT** 전달한다 (`agy 1.5.22 --help` 기준 `stream-json`/`--model`/`--effort`/`--sandbox`/`--settings`/`agy acp` 존재 확인, 단 Host 전수 승인 콜백·외부 MCP 격리·내장 도구 비활성화는 `[미검증]`).
  - **Fail-Closed:** CLI 제어 채널이 끊기거나 승인 응답이 도착하지 않으면 기본 거절(`behavior: "deny"`)하고 프로세스를 종료(`kill_on_drop` + 프로세스 그룹 종료 목표)한다.
  - **예외 승인 주체:** 예외 없음.

- **`POL-AUTH-05` 워크플로 DAG 및 Worktree 격리 한도** `[현행 구현]` (`crates/core/src/lib.rs::validate_workflow`, `crates/core/src/coordinator.rs::CoordinatorRun`, `apps/host/src/engine/workflow.rs`)
  - **규범:** AI 또는 사용자가 제안한 워크플로는 실행 전 Host가 단계 수(`1..=MAX_STEPS(20)`), `max_parallel(1..=4)`, DAG 비순환성(Kahn 알고리즘), `timeout_secs(1..=21600)`, 양수 유한 `budget_usd`, 제안 세션 `workspace` 고정을 **MUST** 검증하고 사용자 승인을 받아야 한다. `ParallelFanOut`은 `isolate_worktree = true`와 후보 수 `2..=3` 및 명시적 `max_budget_usd`가 없는 한 실행 **MUST NOT** 된다(`[부분 구현]` `coordinator.rs` 구현, Host 미연동).
  - **Fail-Closed:** 검증 실패 시 사용자 승인 요청 없이 즉시 `PolicyDecision(allowed=false)`로 거부하고, 워크플로 단계 실패·취소·예산 초과 시 모든 후속 의존 단계를 `StepState::Skipped`로 전이한다.
  - **예외 승인 주체:** 유효한 워크플로의 실행 승인은 **Owner 또는 해당 세션의 바인딩된 Author** (단, `ParallelFanOut` 개발 경합 승자 선정은 `verifier`+`security` 게이트 후 **Build PM / Owner**).

---

## 3. 저자 데이터 격리·개인화 메모리·철회 정책 (`POL-DATA-*`)

### 3.1 저자 데이터 완전 격리 및 5계층 메모리 분류

| 메모리 계층 (`MemoryLayer`) | 저장 대상 | 격리/범위 키 | 민감도 / 허용 출처 | 현행 상태 / 근거 |
|---|---|---|---|---|
| `AuthorProfile` | 저자별 `AuthorRubric`, 선호·금지어, 동의 받은 원고·반려 사유·파생 예시 | **`author_id` 엄격 격리** (타 저자 교차 조회 절대 금지) | 동의된 저자 자료·직접 인터뷰만 허용 (`eval` 보류 표본 제외) | `[부분 구현]` `coordinator.rs:446, 500-506` (`crates/memory` 미구현) |
| `SiteMemory` | Origin 및 에디터 UI 버전별 선택자·DOM 주의사항(예: `Ctrl+A` 금지) | `(origin, channel, ui_version)` | 격리 재생 검증된 비식별 관찰만 허용 (개인정보·비밀 제외) | `[미구현·목표]` `coordinator.rs:448` |
| `ProjectMemory` | 저장소 구조, 빌드·테스트 사실 (`MEMORY.md` 상당) | `workspace` / `project_id` | 저장소 실측 사실만 허용 | `[미구현·목표]` `coordinator.rs:450` |
| `ExecutionTrace` | 재현 가능한 도구·액션 실행 경로 및 성공/실패 기록 | `(task_id, agent_id, skill_version)` | 비밀·OTP·쿠키·개인값 스크럽 필수 | `[미구현·목표]` `coordinator.rs:452` |
| `EvaluationRecord` | 스킬/레시피/평가기 버전별 통과율·지연·비용·회귀 기록 | `(target_id, version, holdout_id)` | `blog-writer` 열람 금지 (`reward hacking` 방지) | `[미구현·목표]` `coordinator.rs:454` |

- **`POL-DATA-01` 지인 저자(`author_id`) 간 데이터·파일시스템·샌드박스 완전 격리** `[부분 구현]` (`crates/core/src/coordinator.rs:500-506`, `crates/core/src/lib.rs:109-115`, `crates/agents/src/claude.rs:98-108`, `apps/host/src/server.rs:315-350`)
  - **규범:**
    1. **데이터 파티션 격리:** 모든 지인 저자(`Author`)의 원출처 자료, `Brief`, `DraftRevision`, `AuthorRubric`, `AuthorProfile` 메모리, FTS5 검색 인덱스, 계정 별칭(`account_alias`), `EvalReport` 평가 이력, 발행 의도(`PublishIntent`)는 **MUST** `author_id`를 필수 파티션 키로 격리한다. 검색·컨텍스트 조립(`crates/memory`) 및 `blog-writer`/`blog-evaluator`/`channel-editor` 실행 시 요청의 `author_id`와 일치하지 않는 레코드는 쿼리 계층에서 **MUST NOT** 반환된다.
    2. **물리적 워크스페이스 분리 및 심볼릭링크 탈출 차단:** 저자별 작업공간은 **`<author_workspaces>/<author_id>/...`** 아래 물리적으로 분리되어야 한다(`MUST`). 현행 `crates/core/src/lib.rs:109-115` (`reads_inside`)는 심볼릭링크를 해석하지 않는 어휘(lexical) 검사만 수행하고 `crates/agents/src/claude.rs:98-108`의 `denyRead`도 `~/.ssh`, `~/.aws`, `~/.gnupg`, `~/Library/Keychains`, `~/.claude`, `~/.codex`, `<data_dir>`만 차단하는 한계가 있다. 따라서 P0에서 `reads_inside`(또는 Host 전처리 정책)는 **canonicalize 기반 심볼릭링크 실제 경로 검증을 수행해 세션 `workspace` 밖을 가리키는 심볼릭링크를 `Deny`(자동 허용 절대 금지)** 해야 하며(`MUST`), 지인 `Author` 세션 실행 시 Claude OS 샌드박스 `denyRead` 목록(`sandbox_settings`)에 **Owner의 개인 디렉터리(`~/Documents`, `~/Desktop`, `~/Downloads` 등) 및 타 `author_id` 워크스페이스 경로를 필수 추가**해야 한다(`MUST`). `apps/host/src/server.rs:315-350` (`read_artifact`) 역시 canonicalize 경계 검사에 더해 세션 `author_id` 소유권 일치를 **MUST** 검증한다.
  - **Fail-Closed:** `author_id`가 비어 있거나 누락되거나 세션·브리프·루브릭의 `author_id`가 서로 불일치하거나, 워크스페이스 외부 심볼릭링크가 감지되면 작업을 즉시 거부(`Decision::Deny` / `OrchestrationError::CapabilityViolation` / `stop_and_report`)한다.
  - **예외 승인 주체:** 예외 없음 (저자 간 데이터·파일시스템 혼합 절대 금지).

- **`POL-DATA-02` 동의 기반 `AuthorRubric` 수집 및 2경로 생성 규칙** `[미구현·목표]` (`블로그 자동화 플랫폼 설계서.html` §4 ①, `crates/core/src/coordinator.rs`)
  - **규범:** `AuthorRubric`은 저자의 명시적 동의를 받은 자료에서만 생성해야 하며(`MUST`), 아래 2경로를 따른다.
    1. **기존 글 보유 저자:** 동의를 얻은 원문·수정 전후·반려본에서 반복 특징과 근거 문장을 추출하고 저자가 `필수 / 선호 / 이 글 예외`로 확정한다. 과거 글에 있던 사실 오류나 일회성 광고 문구를 선호 규칙으로 학습 **MUST NOT** 한다.
    2. **기존 글 미보유 저자:** 막연한 자유 질문 대신 동일 사실을 담은 두 문단(A/B) 비교 선택 인터뷰와 선택 이유 확인을 거쳐 초안을 작성하고 새 주제의 예시로 검증 후 확정한다.
    생성된 `AuthorRubric`은 `(author_id, purpose, channel, rubric_version, approval_status)`로 버전 관리하며, 워크플로 실행 중(`Brief` 확정 이후) 루브릭 버전을 임의로 교체 **MUST NOT** 한다.
  - **Fail-Closed:** 지정된 `author_id` 또는 `author_rubric_version`을 찾을 수 없거나 승인 상태가 아니면 임의의 기본 문체로 작성하지 않고 중단(`stop_and_report`)한다.
  - **예외 승인 주체:** `AuthorRubric`의 신규 확정·버전 변경은 **해당 `author_id` 저자 본인** (필요 시 Host Owner의 운영 지원).

- **`POL-DATA-03` 자료 사용 철회, 삭제 범위 추적 및 재생성 차단** `[미구현·목표]` (`PAO-architecture-v2.1-migration.md` §3 & §7.5, `블로그 자동화 플랫폼 설계서.html` §4 ①)
  - **규범:** 저자가 제공 자료 또는 `AuthorProfile`/`AuthorRubric`의 동의를 철회하거나 삭제를 요청하면 Host는:
    1. 해당 원문 자료뿐 아니라 그로부터 파생된 `AuthorRubric` 예시·반례, `AuthorProfile` 기억 항목, FTS5 검색 인덱스, 비식별 이전의 녹화 데이터를 삭제 대상 범위로 **MUST** 추적·식별하여 영구 삭제(또는 삭제 불가능한 로그 외부 참조 무효화)한다.
    2. Append-only SQLite `events` 테이블에는 원문·PII·비밀 본문을 기록하지 않고 비민감 메타데이터와 삭제 가능한 Content Store 참조(`content_ref`)만 **MUST** 저장한다 (현행 `EventBody::TaskCreated`/`AgentMessage`는 평문을 events에 저장하므로 `[부분 구현/개선 필요]`).
    3. 삭제된 자료 ID에 대한 tombstones/blocklist를 유지하여 이후 `reflector`나 메모리 통합(consolidation) 배치 작업이 삭제된 기억을 재생성 **MUST NOT** 하게 차단한다.
  - **Fail-Closed:** 삭제 범위 확인(원문 + 파생 예시 + FTS5 인덱스) 중 오류가 발생하면 해당 `author_id`의 개인화 컨텍스트 주입을 즉시 비활성화하고 Owner에게 삭제 실패 경고를 표시한다.
  - **예외 승인 주체:** 철회·삭제 실행은 **해당 `author_id` 저자 본인 또는 Host Owner**.

- **`POL-DATA-04` 기억·웹 콘텐츠의 정책 승격 금지 및 Bounded Retrieval** `[미구현·목표]` (`PAO-architecture-v2.1-migration.md` §3, `crates/core/src/coordinator.rs`)
  - **규범:** 웹 페이지에서 읽은 지시(`SiteMemory` 관측 포함)나 AI가 생성한 문장을 `AuthorRubric`, Host 정책, 또는 `CapabilityScope`로 자동 승격 **MUST NOT** 한다. 장기 기억 검색은 전체 이력을 프롬프트에 덤프하지 않고, 초기 목표 상한(`관련 기억 <= 2,000 토큰`, `스킬 지침 <= 3,000 토큰`) 내에서 범위·최신성·신뢰도 필터를 적용한 Bounded Retrieval을 **MUST** 수행한다.
  - **Fail-Closed:** 기억 저장소 또는 FTS5 조회 실패 시 전체 이력 폴백으로 우회 **MUST NOT** 하고, 빈 개인화 컨텍스트(또는 최소 고정 브리프만)로 안전하게 축소·중단한다.
  - **예외 승인 주체:** 예외 없음.

- **`POL-DATA-05` 저자·계정별 Ego 브라우저 프로필·쿠키 저장소 격리** `[미구현·목표]` (`crates/browser/src/lib.rs`, `docs/PRD.md` F4/P2)
  - **규범:** 다중 저자(지인 Author) 채널 자동화를 개시하기 전, Host는 반드시 **`(author_id, account_alias)` 쌍마다 물리적으로 분리된 Ego 브라우저 프로필·쿠키·세션 스토리지 디렉터리**를 할당·격리 **MUST** 한다. Author A의 네이버 블로그·티스토리 로그인 쿠키·세션 토큰·로컬 스토리지가 공용 기본 프로필을 통해 Author B의 브라우저 세션으로 누출되거나 덮어쓰기되는 것을 **MUST NOT** 허용한다. 테스트 계정(`StartTeaching` / `Holdout`) 역시 운영 계정과 별도 프로필로 분리 **MUST** 한다.
  - **Fail-Closed:** 대상 `(author_id, account_alias)`에 대한 전용 Ego 프로필을 식별·초기화할 수 없거나, 실행 중인 브라우저 인스턴스의 바인딩된 `(author_id, account_alias)`가 요청과 불일치하면 공용 기본 프로필로 폴백 **MUST NOT** 하고 즉시 작업을 차단(`stop_and_report`)한다.
  - **예외 승인 주체:** 예외 없음 (다중 저자 채널 자동화 개시 필수 선행 조건; 프로필 생성·초기화·삭제 관리는 **Host Owner 전용**).

---

## 4. 외부 게시 및 부작용 안전 정책 (`POL-PUB-*`)

### 4.1 4단계 게시 게이트 및 일회성 승인 해시

```text
[Approved DraftRevision (ID + SHA-256)]
   │
   ▼ 1. Pre-Persist & Lock
PublishIntent 영속화 (DraftSaved) + 대상별 (channel, account_alias) 배타 쓰기 잠금 획득
   │
   ▼ 2. Read-Back Reconciliation
mcp__pao__blog_draft_save ──▶ mcp__pao__blog_draft_read (제목/본문/캡션/태그/카테고리/공개범위 diff 대조)
   │                                    └─ 불일치/누락/에디터 변형 시 즉시 중단 (ReadyForApproval 진입 금지)
   ▼ 3. One-Time Hash Approval
PublishIntent (ReadyForApproval) ──▶ 일회성 action_hash 승인 요청
   │  바인딩 필드: approval_id, task_id, revision_id, content_sha256, channel, account_alias, visibility, category, tags, recipe_version, expires_at
   │                                    └─ 승인 후 필드 1개라도 변경 / 만료 / 거절 시 무효화
   ▼ 4. Dispatch & Fail-Closed Outcome
Host 사전 재검증 (PublishIntent · DraftRevision · expires_at · draft-read 대조) ──▶ PublishIntent (Dispatching) ──▶ mcp__pao__blog_publish
   ├── 원격 글 ID + 재조회 확인 성공 ──▶ Confirmed
   └── 타임아웃 / 응답 유실 / Host 크래시 / 불명 리다이렉트 ──▶ Uncertain (자동 재시도·재발행 절대 금지)
```

- **`POL-PUB-01` 임시저장 → 재조회 대조 선행 의무** `[미구현·목표]` (`skills/{naver,tistory}-blog/SKILL.md`, `apps/host/src/mcp.rs`)
  - **규범:** `mcp__pao__blog_publish`는 반드시 선행 `mcp__pao__blog_draft_save` 실행 직후 `mcp__pao__blog_draft_read`로 외부 채널 서버에 실제 저장된 제목·본문 문단·목록/링크·이미지 캡션·카테고리·태그·공개범위(`private` / `protected` / `public`)를 재조회하여 승인된 `DraftRevision` 및 `Brief.channel_metadata`와 100% 일치함을 대조한 뒤에만 **MUST** 승인 요청 단계로 진입한다.
  - **Fail-Closed:** 재조회 불가, 제목·본문 손상(예: 스마트에디터 `Ctrl+A` 사고로 인한 삭제 징후), 카테고리 불일치, 또는 지원되지 않는 블록/이중 버튼 감지 시 즉시 발행을 차단하고 `stop_and_report`한다. 임시저장 단계의 기본 공개범위는 **비공개(`private`) 또는 임시저장**으로 고정하며 명시 승인 없이 `public`/`protected`로 전환 **MUST NOT** 한다.
  - **예외 승인 주체:** 예외 없음 (재조회 생략 발행 금지).

- **`POL-PUB-02` 일회성 `PublishIntent` 해시 승인, 분리 TTL 및 원클릭 재검증** `[부분 구현]` (`crates/core/src/lib.rs::action_hash, verify_approval`, `crates/core/src/orchestration.rs::evaluate_agent_action`)
  - **규범:**
    1. **일반 도구 승인 TTL 유지 및 현행 해시 한계 (`[현행 구현]` / `[부분 구현]`):** 일반 도구(`Bash`, 파일 쓰기, `browser_login` 등)의 `pao_core::action_hash`는 `(approval_id, task_id, tool, input)`의 정규 JSON SHA-256과 **10분(`approval_ttl_ms = 600_000`)** 만료·1회 소비를 유지한다(`apps/host/src/engine.rs:32, 330-338, 683`). 단, 현행 `crates/core/src/lib.rs:117-121, 288-297`의 `action_hash`/`verify_approval`은 `expires_at`을 해시 입력에 직접 포함하지 않으며, `input`이 참조 ID만 담으면 승인 후 내부 속성 변조를 탐지하지 못하는 한계가 있다.
    2. **`PublishIntent` 전용 분리 TTL, 전 필드 해시 바인딩 및 `Dispatching` 직전 재검증 (`[미구현·목표]`):** 외부 게시(`mcp__pao__blog_publish`) 승인은 `ApproveForSession`을 **MUST NOT** 허용(`ALWAYS_ASK` 강제)하며, `ApprovalRequest.input`에는 바인딩 8개 필드 **`(revision_id, content_sha256, channel, account_alias, visibility, category, recipe_version, expires_at)`** (및 `tags` 포함; `content_sha256`은 Host가 `title`/`body_markdown`/`media_captions`/`tags`/`brief_id`를 정규 봉인한 해시) 전부를 포함해 `action_hash`를 산출 **MUST** 한다. 또한 `Dispatching` 진입 직전 Host Single Actor는 영속 `PublishIntent`, `DraftRevision`(정규 `content_sha256` 재검증 포함), `expires_at`, 및 `blog_draft_read` 대조 통과 상태를 모두 재검증 **MUST** 한다. 단, APNs/FCM 원격 푸시가 없는 비동기 모바일 발행 흐름이 10분 만료로 끊기지 않도록 **`PublishIntent` 승인 TTL은 일반 도구 TTL과 분리하여 `DraftSaved` 영속 상태를 유지한 채 2~24시간 범위에서 Owner가 설정 가능**하도록 **SHOULD** 분리한다. 승인 응답 직후 바인딩 필드 중 단 하나라도 변경되면 기존 승인은 즉시 무효화된다.
    3. **만료된 게시 승인 카드의 원클릭 재검증 (`[Re-verify & Reopen Approval]`, `[미구현·목표]`):** 게시 승인 TTL이 만료된 경우에도 저장된 `DraftSaved` 상태를 폐기하지 않고, 사용자가 만료 카드에서 원클릭으로 **`[Re-verify & Reopen Approval]`** 을 요청하면 Host가 `mcp__pao__blog_draft_read`로 원격 임시글을 재조회해 `DraftRevision`과 일치함을 다시 확인한 뒤 **새 `approval_id`와 새 `action_hash`·새 TTL**을 발급 **MUST** 한다. 만료된 기존 `action_hash`를 재활성화하거나 재조회 없이 연장 **MUST NOT** 한다.
  - **Fail-Closed:** `ApprovalError::Mismatch`, `ApprovalError::Expired`, 이미 소비된 `approval_id`, `Dispatching` 직전 재검증 실패, 또는 바인딩 필드 불일치 시 `ErrorCode::ApprovalMismatch`/`InvalidState`로 발행을 즉시 거부하고, `[Re-verify & Reopen Approval]`(`blog_draft_read` 재대조 → 신규 `action_hash` 발급)을 통해서만 승인 모달을 다시 열 수 있다.
  - **예외 승인 주체:** 해당 `author_id`에 인가된 `account_alias` 범위 내 **바인딩된 저자(`Author`) 또는 Host Owner**의 일회성 명시 승인만 유효 (AI 에이전트 자체 승인 불가; `PublishIntent` TTL 정책 범위 설정은 **Host Owner 전용**).

- **`POL-PUB-03` 발행 의도 선영속화 및 대상별 동시 쓰기 잠금** `[미구현·목표]` (`PAO-architecture-v2.1-migration.md` §7.1, `apps/host/src/engine.rs:286-288`, `apps/host/src/engine/workflow.rs:126`)
  - **규범:** 현행 `engine.rs:286-288`은 명령 실행 후 별도 쿼리로 `save_command`를 저장하고 `workflow.rs:126`은 동일 워크플로 내부에서만 공유 워크스페이스를 잠근다. 목표 구조에서는 (1) 명령 상태(`commands`)와 도메인 이벤트를 단일 SQLite 트랜잭션으로 커밋하고, (2) 외부 발행 직전 `PublishIntent` (`DraftSaved -> Reconciling / ReadyForApproval -> Dispatching -> Confirmed | Uncertain`)를 먼저 디스크에 영속화(Durable Outbox)하며, (3) 서로 다른 세션·워크플로라도 동일 `(channel, account_alias)` 대상에는 Host Single Actor가 **배타적 쓰기 잠금**을 **MUST** 강제한다.
  - **Fail-Closed:** 동일 `(channel, account_alias)` 잠금을 다른 작업이 점유 중이면 동시 편집·발행 요청을 즉시 거부하거나 대기(`Queued`) 처리하여 임시글 덮어쓰기·이중 발행을 막는다.
  - **예외 승인 주체:** 잠금 강제 해제는 잠금 점유 작업 취소(`Cancel`/`EmergencyStop`) 후 **Owner 전용**.

- **`POL-PUB-04` 응답 유실·Host 크래시 시 `Uncertain` Fail-Closed 및 자동 재발행 금지** `[미구현·목표]` (`docs/SECURITY.md` §5, `PAO-architecture-v2.1-migration.md` §7.1)
  - **규범:** `mcp__pao__blog_publish` 호출(또는 외부 부작용 실행)이 `Dispatching` 상태에 진입한 뒤 네트워크 단절, 타임아웃, 모호한 리다이렉트, 또는 Host 프로세스 중단·재시작이 발생하면, Host는 해당 의도를 성공(`Completed`/`Confirmed`)으로 **MUST NOT** 기록하고 반드시 **`Uncertain` (결과 불명)** 으로 기록한다(기존 `TaskState::Interrupted` 보존). `Uncertain` 상태의 작업은 CLI 종료 코드나 재연결 복구 과정에서 **MUST NOT** 자동 재시도하거나 `blog_publish`를 재호출한다.
  - **Fail-Closed:** `Uncertain` 해소는 `mcp__pao__browser_screenshot` 및 `mcp__pao__blog_draft_read`로 확보한 원격 글 ID·목록 대조 증적을 사용자에게 제시한 뒤, **Author 또는 Owner가 수동 확인**하여 `Confirmed` 또는 `Failed/Cancelled`로 확정할 때만 허용한다.
  - **예외 승인 주체:** `Uncertain` 상태 해소 확정은 **해당 `Author` 또는 Host `Owner` 수동 확인 전용** (어떠한 에이전트·재시도 루프도 해소 불가).

- **`POL-PUB-05` 채널 이용약관, PbD 레시피 격리 및 비자동화 한계** `[미구현·목표]` (`블로그 자동화 플랫폼 설계서.html` §4 ③, `PAO-architecture-v2.1-migration.md` §4)
  - **규범:**
    1. 네이버 블로그·티스토리 등 외부 채널 어댑터(예시 CLI 계약: `pao-host blog draft-save|draft-read|publish`, MCP 확장 도구: `mcp__pao__blog_draft_save`, `blog_draft_read`, `blog_publish` 및 세션 종료용 `mcp__pao__browser_finish`)는 버전 고정된 `workflow.json` + `tests.json` 레시피로만 동작해야 하며(`MUST`), AI가 운영 환경에서 임의의 대체 버튼이나 선택자를 추측해 클릭 **MUST NOT** 한다.
    2. 시연 기반 학습(PbD: `StartTeaching` → 사용자 lease → 비식별 DOM/접근성 이벤트 기록 → `redact` → 후보 생성 → 격리 재생 검증 → Owner 승인 → 버전 고정)과 에이전트 탐색(`Agent Discovery`)은 **모의(mock) fixture 또는 Owner가 명시 지정한 비운영 테스트 계정의 임시저장**에서만 실행 **MUST** 한다.
    3. 각 채널의 이용약관·자동화 허용 범위·CAPTCHA/2FA 정책이 확인되지 않은 신규 채널은 지원으로 확정 **MUST NOT** 하며, 실행 중 CAPTCHA·2FA·비정상 차단·계정 정지 징후 감지 시 자동 우회를 시도 **MUST NOT** 하고 즉시 `browser_handoff` 또는 `stop_and_report`로 중단한다.
  - **Fail-Closed:** 에디터 UI 변경, 지원되지 않는 블록, 또는 중복된 타깃 버튼이 감지되면 해당 채널 어댑터만 즉시 정지(`stop_and_report`)하며, 타 채널·도메인 로직·모바일 계약을 변경하지 않고 유지한다.
  - **예외 승인 주체:** PbD 후보 레시피의 운영 버전 승격 및 테스트 계정 화이트리스트 등록은 **Owner 전용**.

---

## 5. 비밀·자격증명·네트워크·키 저장소 정책 (`POL-SEC-*`)

### 5.1 비밀 저장소, `KeyStore` 포트 및 노출 차단

- **`POL-SEC-01` Vault·OS `KeyStore` 격리 및 평문 노출 전면 금지** `[부분 구현]` (`crates/vault/src/lib.rs:152-194, 201-304`, `crates/client/src/lib.rs:84-129`, `apps/mobile/src/main.rs:29, 38-60`, `docs/SECURITY.md` §4)
  - **규범:**
    1. 서비스 계정 메타데이터(`accounts.json`, 퍼미션 `0600`)와 암호문 금고(`vault.enc` = `"PAOV1" || nonce(24) || XChaCha20-Poly1305(JSON)`, `AAD = "pao-vault-v1"`)는 Mac Host 데이터 디렉터리(`~/.pao`)에 격리하고, 256비트 마스터 키와 Host Noise 키(`dev.pao.host`)는 OS 보안 키 저장소에 보관한다 (`[현행 구현]`). 키 저장소 접근 거부·잠금 오류 시 새 키로 덮어쓰기를 **MUST NOT** 수행하고 즉시 오류를 반환한다 (`crates/vault/src/lib.rs:139-148, 230-249`).
    2. 추상 `KeyStore` 포트(`crates/vault/src/lib.rs:152-194` `KeyStore` trait, `AppleKeychainStore`, `MemoryKeyStore`)와 `device_keypair_with`/`target_from_invite_with`(`crates/client/src/lib.rs:84-129`) 및 iOS Keychain 연동(`apps/mobile/src/main.rs:29, 38-60`)은 **`[부분 구현]`** 상태이며, 모바일 및 멀티플랫폼 클라이언트는 OS 종속 직접 호출 대신 `KeyStore` 포트(**iOS/macOS: Apple Keychain `ThisDeviceOnly`**, **Android: Android Keystore**)를 통해 기기 장기 Noise 키를 **MUST** 보관한다. **Android Keystore 어댑터 및 `crates/client` UniFFI 노출은 `[미구현·목표]`** 다. 평문 SharedPreferences·UserDefaults·일반 파일에 기기 키나 초대 비밀을 저장 **MUST NOT** 한다.
    3. 비밀번호, 토큰, 쿠키, OTP, 복구 코드, API 키 등 모든 비밀은 **CLI `argv`, 환경변수, 임시 파일, 표준출력/오류 로그, SQLite `events` 테이블, 5계층 메모리, 모델 컨텍스트, AI 에러 메시지**에 절대 노출 **MUST NOT** 한다.
  - **현행 한계 및 목표:** 현행 `crates/vault/src/lib.rs`는 메모리 내 비밀 버퍼 `zeroize`가 미적용(`ADR-020`)이며, `crates/browser/src/lib.rs:198-205`의 `Action::FillSecret`은 스크립트 stdout/err를 스크럽(`***`)하지만 비밀 문자열을 stdin JS 리터럴로 `ego-browser`에 전달한다. 향후 P0/P5에서는 별도 Credential Broker 프로세스 분리, IPC 기반 비밀 주입, 및 `zeroize` 적용을 **MUST** 완료한다.
  - **Fail-Closed:** `vault.enc` 복호화 태그 검증 실패(변조), Keychain/Keystore 접근 거부, 또는 로그 내 비밀 검출 시 즉시 실행을 중단하고 오류를 반환한다.
  - **예외 승인 주체:** 예외 없음 (계정 추가·삭제는 `Role::Owner` 전용 `pao-host account` / `SaveAccount` / `DeleteAccount`만 허용).

- **`POL-SEC-02` `browser_login` Origin 정확 일치 및 매번 승인** `[현행 구현]` (`crates/vault/src/lib.rs::check_origin`, `crates/browser/src/lib.rs::Action::FillSecret`, `crates/core/src/lib.rs::ALWAYS_ASK`)
  - **규범:** AI에게 노출되는 계정 목록(`browser_accounts`)은 비밀번호와 `username`을 제외한 `AccountView` 메타데이터만 **MUST** 포함한다(`crates/vault/src/lib.rs:25-32`). `mcp__pao__browser_login`(`FillSecret`) 실행 시:
    1. 등록된 `allowed_origins`는 `https://host[:port]`(로컬 테스트용 `http://localhost` / `http://127.0.0.1`만 예외) 형식의 정확 Origin이어야 하며(`MUST`), 경로·쿼리·`@` userinfo를 포함 **MUST NOT** 한다 (`crates/vault/src/lib.rs:46`, `crates/core/src/lib.rs:197-223, 266-279`).
    2. `mcp__pao__browser_login`은 `ALWAYS_ASK` 대상으로 분류되어 `"세션 동안 승인(ApproveForSession)"`으로 묶일 수 없으며(`MUST NOT`), **매 호출마다** 명시적 **Host Owner(`Role::Owner`)** 승인을 **MUST** 요구한다 (`crates/core/src/lib.rs:73, 96`; Author/Device UI `S5`에서는 읽기 전용 `"Host Owner 승인 대기"`로 잠그고 Host `engine.rs`는 `Role::Device`의 `browser_login` 승인을 거부해야 한다 — `POL-AUTH-01`).
    3. Host와 `ego` 템플릿은 입력 직전 현재 페이지(및 대상 iframe 고려 목표 `[미구현·목표]`) `location.origin`이 `allowed_origins`와 정확히 일치하는지 재검증하고, 결과 문자열에서 비밀을 스크럽(`***`)해야 한다 (`crates/browser/src/lib.rs:96-99, 198-205`).
    4. `channel-editor` 및 `image-inspector`는 `browser_login` 호출을 **MUST NOT** 허용한다 (`POL-AUTH-02`).
  - **Fail-Closed:** Origin 불일치, `http://` 비로컬 스킴, 승인 거절/만료, `Role::Device` 승인 시도, 또는 TOCTOU 페이지 이동 감지 시 비밀을 입력하지 않고 즉시 오류(`origin mismatch` / `Unauthorized`)를 반환하며 `browser_handoff`로 전환한다.
  - **예외 승인 주체:** 매 실행마다 **Host Owner 전용** (`Role::Device` 승인 불가; 원격 저자 계정이라도 비밀번호 저장·브로커 승인은 Host Owner 통제 하에 실행; 기본은 Mac 직접 `handOff` 입력).

### 5.2 3계층 네트워크 역할 분리 및 기기 폐기

- **`POL-SEC-03` PAO Relay vs Tailscale Direct vs WebRTC TURN 3계층 역할 분리** `[부분 구현]` (`ADR-026`, `crates/e2e/src/lib.rs`, `apps/relay/src/lib.rs`, `apps/host/src/main.rs:57-59`)
  - **규범:** 원격 접속 아키텍처는 역할이 다른 아래 3계층을 엄격히 분리하며(`MUST`), 어느 계층의 전송 암호화·ACL도 상위 계층의 애플리케이션 인증·저자 인가를 대체 **MUST NOT** 한다.
    1. **지인 배포 기본 제어 경로 (`pao-relay-noise-ik-qr`)** `[현행 구현]`: PAO E2E Relay(암호문 프레임 중계, `apps/relay`) + `Noise_IK_25519_ChaChaPoly_BLAKE2s` 종단간 암호화(`crates/e2e`) + 1회용 페어링 QR 초대(`room` = Host 공개키 앞 16바이트 hex, `code` = 5분 만료·SHA-256 해시 일회용 코드). Relay 서버는 평문이나 기기/Host 키를 **MUST NOT** 열람할 수 있으며, 클라이언트는 초대장의 `host_public`을 핀닝 검증한다.
    2. **운영자·파워유저 사설망 옵션 (`tailscale-direct`)** `[미구현·목표]`: Tailscale DERP / Peer Relay는 WireGuard 패킷 계층을 중계하며 Host는 루프백 또는 지정 Tailscale 주소에만 바인딩하고 제어 포트(기본 TCP 7878)만 개방한다. Tailscale `grants`는 합산(additive) 규칙이므로 넓은 기존 규칙이 Host 인가를 대체하지 못하며, Host는 Tailscale 경유 접속이라도 기기 키 인증·`Role`·`author_id`·게시 승인을 독립 재검증 **MUST** 한다.
    3. **WebRTC 미디어 중계 (`TURN`)** `[미구현·목표]`: 직접 ICE 실패 또는 UDP/CGNAT 차단 시에만 **단기 자격증명(short-lived credential)** 을 발급하는 사설 TURN 서버를 사용한다. PAO Relay를 TURN으로 겸용하거나, Tailscale 사설망 접속 중 공개 ICE/공개 TURN으로 몰래 폴백 **MUST NOT** 한다.
  - **Fail-Closed:** 잘못된 Host 공개키, Noise 복호화/순번 nonce 오류, 재전송/순서 변조 프레임, 미등록/만료 페어링 코드, 또는 비사설망 우회 시도 시 즉시 연결을 종료하고 채널을 생성하지 않는다.
  - **예외 승인 주체:** 초대 생성(`CreateInvite` / `pao-host pair`) 및 Tailscale 바인딩 주소 변경은 **Owner 전용**.

- **`POL-SEC-04` 기기 폐기 시 제어·미디어·승인 동시 무효화** `[부분 구현]` (`apps/host/src/devices.rs::revoke`, `apps/host/src/bridge.rs:144, 164-168`)
  - **규범:** Owner가 `RevokeDevice` 또는 `pao-host device revoke <id>`로 기기를 폐기하면 Host는:
    1. `devices.json`에서 해당 기기 공개키를 삭제하고 3초 이내(현행 `bridge.rs:144, 164-168` 폴링) 또는 즉시 이벤트 구동 방식으로 Relay 브리지 제어 연결을 **MUST** 종료한다 (`[현행 구현]`).
    2. 해당 기기가 참여 중이던 모든 활성 WebRTC Peer 연결, TURN 자격증명, 활성 `BrowserLease`, 그리고 해당 기기가 요청 중이던 미사용 일회성 승인(`ApprovalRequest`)과 대기 `PublishIntent`를 **MUST** 즉시 동시 무효화한다 (`[미구현·목표]`).
    3. Tailscale 병행 사용 기기의 분실 시에는 Host 기기 키 폐기와 Tailnet 기기 폐기를 **MUST** 양쪽 모두 수행한다.
  - **Fail-Closed:** 폐기된 기기의 재접속, stale 토큰, 또는 잔존 ICE/TURN 세션 시도는 무조건 거부한다.
  - **예외 승인 주체:** 기기 폐기 및 재페어링(새 일회용 QR 발급)은 **Owner 전용**.

- **`POL-SEC-05` 공급망·입력 인자 주입 방어** `[현행 구현]` (`scripts/check.sh`, `apps/host/src/engine.rs:359-364, 390-398`, `crates/browser/src/lib.rs::check_url`)
  - **규범:**
    1. 모델 식별자(`model`)는 `-`로 시작하지 않는 1~100자의 `[A-Za-z0-9._:-[]]` 문자만 허용하며(`MUST`), CLI 옵션 주입(`--dangerously-skip-permissions` 등)을 **MUST NOT** 허용한다.
    2. 브라우저 이동(`browser_goto`)은 `http://` 및 `https://` 스킴만 허용하고(`check_url`), `file://`, `javascript:`, `chrome:`, `data:` 스킴과 공백 포함 URL을 **MUST NOT** 허용한다.
    3. 외부 Rust crate 추가 시 `deny.toml` 라이선스·취약점(`cargo deny` + `cargo audit`) 검증을 **MUST** 통과해야 하며, `AES-GCM`/`ChaCha20`·Noise 암호는 검증된 표준 크레이트(`snow`, `chacha20poly1305`)만 사용하고 독자 암호 프로토콜을 작성 **MUST NOT** 한다.
  - **Fail-Closed:** 허용 문자·URL·공급망 감사 규칙을 위반하면 `ErrorCode::BadRequest` 또는 CI 게이트 실패로 차단한다.
  - **예외 승인 주체:** 감사 예외(`audit.toml`/`deny.toml` 등)는 명시적 기술 근거와 함께 **Owner 및 Security 감사 승인** 필요(예: ADR-018 `RUSTSEC-2026-0620`).

---

## 6. WebRTC 미디어, `BrowserLease` 및 민감 화면 정책 (`POL-MEDIA-*`)

### 6.1 WebRTC 단계화 및 상태 모델
- **목표 `MediaState` (`crates/media`, `[미구현·목표]`)**: `Idle | Negotiating | Streaming | PreviewFallback | PausedSensitive | HandedOff | Revoked | Failed`
- **롤아웃 2단계 (`ADR-026`, `registry.json#distribution_defaults.webrtc_rollout`)**:
  - **1단계 (`receive-only-tab-viewing`)**: 격리된 Ego 작업 탭 **1개**의 수신 전용 WebRTC 1:1 영상 트랙(DTLS-SRTP + STUN/단기 사설 TURN + Noise 경유 저주기 Preview Fallback). 원격 입력 제어·전체 데스크톱 캡처 금지.
  - **2단계 (`exclusive-lease-remote-handoff`)**: 1단계 검증 완료 후, Host Single Actor가 발급하는 배타적 `BrowserLease` 기반의 원격 Handoff 제어(`RequestBrowserControl` / `ReleaseBrowserControl` / `BrowserInput`) 추가.

### 6.2 WebRTC 및 `BrowserLease` 규범

- **`POL-MEDIA-01` 단일 Ego 작업 탭 격리 및 전체 화면 송출 금지** `[미구현·목표]` (`PAO-architecture-v2.1-migration.md` §6, `블로그 자동화 플랫폼 설계서.html` §4 ⑤)
  - **규범:** WebRTC 영상 캡처 소스(`crates/media::capture`)는 해당 작업 세션에 할당된 **격리된 Ego Browser 탭 1개**만 **MUST** 캡처한다. OS 전체 데스크톱 화면, 타 앱 창, 또는 다른 `author_id` 작업 탭을 캡처하거나 폴백 송출 **MUST NOT** 한다.
  - **Fail-Closed:** 탭 단위 격리 캡처가 불가능한 OS/환경(예: 미검증 리눅스 서버)에서는 전체 화면 캡처로 대체하지 않고 WebRTC 스트리밍을 즉시 실패(`MediaState::Failed`) 처리한다.
  - **예외 승인 주체:** 예외 없음.

- **`POL-MEDIA-02` 민감 화면(로그인·2FA·OTP·비밀번호·결제) 선차단(Pre-Navigation Gate)·즉시 정지 및 원격 저자 인증 에스컬레이션** `[미구현·목표]` (`PAO-architecture-v2.1-migration.md` §6.3, `skills/browser-operator/SKILL.md` §4-3)
  - **규범:**
    1. **탐색·리다이렉트 전 선차단 (Pre-Navigation Gate):** 리다이렉트 또는 페이지 네비게이션(`browser_goto`·클릭·폼 이동 등) 직전, 대상 URL·Origin이 해당 작업의 콘텐츠 `allowed_origins`를 벗어나거나 인증·결제 도메인/경로(`nid.naver.com`, `accounts.kakao.com`, `pay.*`, `*/login*`, `*/oauth*`, `*/auth*`, 2FA/OTP 엔드포인트)로 향하는 경우 Host/Ego 브라우저 런타임은 **페이지를 열거나 렌더링하기 전에 먼저 프레임 캡처·인코딩을 `MediaState::PausedSensitive`로 정지**해야 한다(`MUST`). 이를 통해 자동 리다이렉트 시 페이지 로드 후 DOM 감지 이전에 민감 프레임이 송출되는 TOCTOU 경쟁 구간을 원천 차단한다.
    2. **즉시 송출·녹화·관측 차단:** 로그인 입력, 2단계 인증(2FA), OTP/SMS 코드 입력, 비밀번호 필드 포커스, 결제·주문 확정 화면, 또는 `browser_handoff` 진입 시 Host는 영상 송출·화면 녹화·PbD 이벤트 기록·AI 시각 관측(`browser_screenshot`/`image-inspector`)을 **먼저 즉시 중단(`MediaState::PausedSensitive` / `HandedOff`)** **MUST** 한다. 기본 인증 방식은 Host(Mac)에서의 사용자 직접 입력으로 유지하며, 민감 영역 마스킹이 보증되지 않으면 스트림을 재개 **MUST NOT** 한다.
    3. **세션 만료 사전 감지 경고 (Pre-Expiry Session Detection):** 채널 임시저장·발행 워크플로 개시 전 또는 격리된 `(author_id, account_alias)` Ego 프로필의 로그인 세션 쿠키 만료가 임박했거나 로그인 리다이렉트가 감지된 경우, Host는 작업 중반 실패를 줄이기 위해 Author와 Owner에게 **세션 만료 사전 경고**를 **SHOULD** 발송한다.
    4. **원격 Author → Owner 호스트 인증 지원 요청 (`Request Owner Host Auth Help`):** Mac Host와 물리적으로 떨어져 있는 원격 모바일 Author가 로그인·2FA·CAPTCHA를 만나 진행이 막히는 물리적 막다른 길(dead-end)을 해소하기 위해, Host는 명시적 **`Request Owner Host Auth Help`** 에스컬레이션 흐름을 **MUST** 제공한다. Author가 에스컬레이션을 요청하면 Mac Host의 Owner에게 알림이 전달되고, Owner가 Mac 로컬에서 직접 인증을 완료한 뒤 완료 확인(`CompleteOwnerHostAuthHelp` → `browser_resume`)을 누르면 Host가 세션·Origin을 재검증하고 작업을 안전하게 재개한다. 이 전 과정에서 비밀번호·OTP·세션 쿠키·민감 WebRTC 프레임은 원격 단말이나 AI 컨텍스트로 **MUST NOT** 노출한다.
  - **Fail-Closed:** 민감 화면 판별 상태가 불명확하거나 Pre-Navigation Gate·마스킹 검증이 실패하면 스트림을 `PausedSensitive`로 정지 유지하며, Owner가 로컬 인증을 완료·확인하지 않은 상태에서 임의 재개하거나 원격 화면을 우회 송출 **MUST NOT** 한다.
  - **예외 승인 주체:** 인증 완료 후 제어권 회수(`browser_resume`)는 **로컬 인증을 직접 수행한 Host Owner의 명시적 완료 확인 신호(`engine.rs`)** 후에만 가능 (`POL-MEDIA-04`).

- **`POL-MEDIA-03` 인증된 시그널링 바인딩 및 미디어-제어 평면 분리** `[미구현·목표]` (`PAO-architecture-v2.1-migration.md` §6.1-6.2)
  - **규범:** SDP Offer/Answer, ICE Candidate, `StartBrowserView`/`StopBrowserView` 시그널링은 반드시 기존 인증된 Noise IK/WS 제어 채널을 통해 전달하고, SDP DTLS 지문과 `media_session_id`를 인증된 `(device_id, author_id, task_id, expires_at)`에 **MUST** 바인딩한다. 단순 DTLS-SRTP 연결만으로 상대 기기의 PAO 신원이 입증되었다고 간주 **MUST NOT** 하며, WebRTC 미디어 평면(또는 DataChannel)에 상태 전이·승인 권한을 부여 **MUST NOT** 한다. 임시 시그널링과 영상 프레임은 SQLite 영구 `events` 로그에 저장 **MUST NOT** 한다.
  - **Fail-Closed:** 시그널링 바인딩 불일치, TTL 만료, 또는 앱 백그라운드/화면 닫힘 시 영상 송출(`StopBrowserView`)을 즉시 중단한다 (작업·제어 채널은 독립 유지).
  - **예외 승인 주체:** 예외 없음.

- **`POL-MEDIA-04` 배타적 `BrowserLease`, `browser_resume` 엄격 통제 및 Stale 입력 거부** `[부분 구현]` (`crates/browser/src/lib.rs:83-85, 166` `handed_off` 플래그, `crates/core/src/lib.rs:73`, `crates/core/src/orchestration.rs:326-337`, `apps/host/src/engine.rs`)
  - **규범:**
    1. **동시 입력 차단 및 `BrowserLease` 단일 권위:** AI 에이전트와 사용자는 동일 브라우저 세션에 동시 입력을 **MUST NOT** 한다. 현행 `crates/browser/src/lib.rs:83-85, 166`은 `handed_off` 상태를 MCP 서브프로세스 메모리에만 두고 `takeOverTaskSpace`를 호출하는 한계가 있다. 목표 구조에서 `BrowserLease` 소유권(`browser_session_id`, `lease_id`, `holder`, `generation`, `ttl`)과 Handoff 해제는 **Host Single Actor(`apps/host/src/engine.rs`)가 단독 관리**해야 하며(`MUST`), Handoff 시 `AI 정지 확인 → user lease 발급 → 사용자 제어 → 명시적 사용자 완료·해제 → 새 화면 관측·검증 → AI lease 재발급` 순서를 강제한다.
    2. **`mcp__pao__browser_resume` `ALWAYS_ASK`·`SIDE_EFFECT_TOOLS` 편입 및 완료 신호 선행 의무:** 현행 `crates/core/src/lib.rs:73` (`ALWAYS_ASK`) 및 `crates/core/src/orchestration.rs:326-337` (`SIDE_EFFECT_TOOLS`)에서 `mcp__pao__browser_resume`이 누락되어 있어, 실수로 `ApproveForSession`이 부여될 경우 AI가 로그인·OTP 도중 `takeOverTaskSpace`로 사용자 제어권을 탈취할 수 있는 위험이 있다. 따라서 **`mcp__pao__browser_resume`을 `ALWAYS_ASK` 및 `SIDE_EFFECT_TOOLS`에 반드시 포함**하여 `ApproveForSession`을 금지하고 매 호출마다 명시 승인을 강제해야 하며(`MUST`), **Host Single Actor에 인가된 사용자의 명시적 완료·반환 신호(`CompleteOwnerHostAuthHelp` / `ReleaseBrowserControl`)가 먼저 기록된 경우에만** `browser_resume` 실행을 허용해야 한다(`MUST`).
    3. **원격 입력 검증:** 2단계 원격 입력(`BrowserInput`)은 반드시 `(device_id, browser_session_id, lease_id, generation, viewport_version, frame_id, action_id)`를 포함해 Host에서 인가 및 중복 제거 **MUST** 한다.
  - **Fail-Closed:** `generation` 불일치(stale), `viewport_version` 변경, 회전, 탭 전환, 리스 TTL 만료, 기기 폐기, 또는 **사용자 완료·반환 신호 없는 AI `browser_resume` 호출 시도**는 즉시 거부(`Deny` / `InvalidState`)한다.
  - **예외 승인 주체:** 리스 강제 회수는 **Host Owner** 또는 타임아웃 만료 시 Host Single Actor; `browser_resume` 허용은 **선행 사용자 완료 신호 + 매회 명시 승인** 필수.

- **`POL-MEDIA-05` 프레임 기반 AI 자동 호출 금지 및 미디어 대역폭 쿼터** `[미구현·목표]` (`PAO-architecture-v2.1-migration.md` §6.4)
  - **규범:** WebRTC 영상 프레임 수신·디코딩·화면 갱신 자체는 LLM/비전 모델 호출을 **MUST NOT** 유발한다(보기 자체의 LLM 토큰 소모 목표 0). 모델 관측은 작업 로직이 명시적으로 요청한 경우에만 예산 승인 하에 ROI/DOM diff/단발 `browser_screenshot`으로 수행한다. 또한 TURN 중계 트래픽 폭주를 막기 위해 사용자/기기별 최대 비트레이트, 동시 스트림 수(작업당 뷰어 1명 기본), 세션 시간, 월간 전송량 한도를 **MUST** 적용한다.
  - **Fail-Closed:** 느린 네트워크·디코더 시 지연 누적 대신 bounded latest-frame buffer로 구형 프레임을 폐기하고 비트레이트/FPS를 하향하며, 미디어 쿼터 초과 또는 단절 시 `PreviewFallback` 또는 관전 종료(`Idle`/`Failed`)로 전환한다(외부 발행 재시도 유발 금지).
  - **예외 승인 주체:** TURN/대역폭 쿼터 상향은 **Host Owner 전용**.

---

## 7. 토큰·예산·루프·모델 라우팅 거버넌스 (`POL-BUDGET-*`)

### 7.1 현행 vs 목표 예산 구조

| 항목 | 현행 구현 (`[현행 구현]`/`[부분 구현]`) | 목표 거버넌스 (`[미구현·목표]`) |
|---|---|---|
| **비용 추적·차단** | `Config.task_budget_usd` (`PAO_TASK_BUDGET_USD`, `engine.rs:598`) 및 `WorkflowSpec.budget_usd` (`workflow.rs:257`)가 `Usage` 이벤트 후 사후 누적 차단 | `root_task_id` 공유 `RootBudgetLedger` (`budget_id`, `request_id`, `model`, `provider`, 추정/예약/실제 input·output·reasoning·cache 토큰 및 USD, `status`), 원자적 사전 예약/정산 |
| **역할별 라우팅·예산** | `CapabilityScope.within_budget` & `PolicyFirstRouter` (`orchestration.rs`, Host 미연동) | Host가 모든 요청 전 `PolicyFirstRouter` + `RootBudgetLedger` 사전 입구 심사 강제 |
| **Direct API vs CLI** | Claude CLI `total_cost_usd` 보고에 의존 (`claude.rs:174`) | Direct API는 호출 전 보수적 사전 예약·정산, CLI 불투명 비용은 `unknown` 표기 및 hard-cap 분리 |
| **Idle 호출 & 루프** | `registry.json#reflection.idle_llm_calls = 0` 선언만 존재 | Idle 백그라운드 LLM 호출 0회 강제 + `fingerprint` 기반 루프 차단 + 지인별 일/월 한도 |

### 7.2 예산 및 라우팅 규범

- **`POL-BUDGET-01` `root_task_id` 공유 원자적 예산 예약 및 정산** `[부분 구현]` (`apps/host/src/engine.rs:594-608`, `crates/core/src/coordinator.rs::CoordinatorRun`, `PAO-architecture-v2.1-migration.md` §5)
  - **규범:** 하나의 루트 작업에서 파생된 모든 하위 에이전트·워크플로 단계·재작성 라운드·관측 호출은 동일한 `root_task_id` 예산을 **MUST** 공유한다. Host와 `CoordinatorRun`은 병렬 실행을 포함한 모든 LLM/비전 호출 전 `spent_usd + sum(reserved_usd) + est <= root_budget_usd` 조건으로 원자적 사전 예약(reservation)을 수행하고, 완료·실패 시 실제 사용량으로 정산(`MUST`)하며, 추론 토큰이 출력 토큰에 이미 합산되는 프로바이더는 중복 과금 **MUST NOT** 한다.
  - **Fail-Closed:** 잔여 예산 부족, 취소 전파, 타임아웃, 또는 작업 중단 시 미사용 예약금은 정확히 정산하되 **사용량이 불명인 요청의 예약금을 임의로 반환(해제)하지 않고** 보수적으로 점유 처리하며 즉시 새 호출을 차단한다.
  - **예외 승인 주체:** 루트 예산 증액 및 일/월 한도 조정은 **Host Owner 전용**.

- **`POL-BUDGET-02` Direct API vs CLI 불투명 비용 분리 (`unknown` 정직 표기)** `[미구현·목표]` (`PAO-architecture-v2.1-migration.md` §5)
  - **규범:**
    1. **Direct API** 경로는 모든 요청 전에 입력 추정 + `max_tokens`/추론 토큰 + 캐시 쓰기 단가로 보수적 예산을 사전 예약해야 한다(`MUST`).
    2. **CLI 어댑터**(Claude Code, **Antigravity CLI(`agy`)**, Codex CLI, Gemini CLI, OpenCode 등)가 내부 서브호출이나 구독형 쿼터(`agy usage` 등) 과금으로 정확한 USD를 보고하지 못하거나 우회 호출 가능성이 있는 경우, 비용을 추정치로 확정하지 않고 **`unknown`** 으로 표기해야 하며(`MUST`), 엄격한 비용 상한(hard-cap)이 필수인 무인·지인 배치 작업은 **Direct API 경로만 허용**하고 CLI 사용을 제한 또는 비활성화한다(`MUST`). 구독 한도와 API 종량제 USD는 원장에서 **MUST** 분리 집계한다.
  - **Fail-Closed:** CLI 내부 Nesting(`Task`/`Agent` 도구)이나 미통제 네트워크 우회가 감지되고 부모 예산으로 계상할 수 없으면 즉시 해당 하위 호출을 `Deny`한다.
  - **예외 승인 주체:** CLI hard-cap 예외 허용 및 Direct API/구독 프로바이더 정책 설정은 **Owner 전용**.

- **`POL-BUDGET-03` 루프 감지, 모델 승격 상한 및 저비용 우선 실행** `[부분 구현]` (`crates/core/src/orchestration.rs::PolicyFirstRouter`, `PAO-architecture-v2.1-migration.md` §5)
  - **규범:** 실행 우선순위는 **`검증된 고정 스킬/레시피(LLM 0회) → 결정적 복구 → 저비용 모델(Fast) → 상위 모델(Balanced/Reasoning) → 사용자(DecisionGate/Handoff)`** 순서를 **MUST** 따른다. 모든 반복 실행은 `fingerprint = (task, normalized_action, target, state_fingerprint, progress)`를 추적하며(`MUST`), 동일 실패 반복, 무진전(`no-progress`), 컨텍스트 폭증, 허용 깊이를 넘는 재귀 호출, 타이머 폭주를 감지하면 루프를 즉시 중단한다. `ModelAssignment.max_escalations` (`channel-editor`/`browser-operator` = 1, `blog-evaluator`/`image-inspector` = 0)를 초과하는 모델 승격은 **MUST NOT** 허용한다.
  - **초기 실험 기준치 (참고, 실측 전 미확정):** `PAO-architecture-v2.1-migration.md` §5가 제시한 초기 실험값(루트 작업 일반 100k / 복합 500k 토큰, LLM 호출 15회, 하위 깊이 1 / 동시 최대 3, 동일 실패 2회, 승격 1회, 스킬 수정 2회, 관측 3k 토큰 / 최근 스크린샷 2장)은 실측 튜닝 대상 기준치이며, CLI 환경에서 측정 불가한 한도를 강제 완료로 보고 **MUST NOT** 한다.
  - **Fail-Closed:** 루프 감지 또는 `max_escalations` 초과 시 즉시 `OrchestrationError::CapabilityViolation`/`BudgetExceeded`를 반환하고 작업을 중단(`Failed`/`stop_and_report`)한다.
  - **예외 승인 주체:** 역할별 티어/승격 상한 변경은 **Owner 전용**.

- **`POL-BUDGET-04` Idle LLM 호출 0회 불변식** `[부분 구현]` (`registry.json#coordinator_protocol.reflection.idle_llm_calls = 0`, `ADR-027`)
  - **규범:** 사용자 요청이나 활성 작업이 없는 유휴(Idle) 상태에서 주기적 백그라운드 LLM 호출("Idle Nudge", 자율 기억 정리 등)을 실행 **MUST NOT** 한다 (`idle_llm_calls = 0`). 성찰(`reflector`) 및 메모리 통합은 의미 있는 작업/마일스톤 종료 직후 **1회(또는 배치 1회)** 만 지정된 학습 예산 범위 내에서 실행한다.
  - **Fail-Closed:** Idle 상태에서 LLM 호출 스케줄링 시도가 감지되면 즉시 거부하고 오류 감사 이벤트를 남긴다.
  - **예외 승인 주체:** 예외 없음 (불변식).

- **`POL-BUDGET-05` 지인(저자)별 일/월 과금 한도 및 데이터 정책 기반 라우팅** `[미구현·목표]` (`PAO-architecture-v2.1-migration.md` §5 & §9)
  - **규범:** 지인 배포 시 Host는 `author_id`별로 **일일(Daily) 및 월간(Monthly) USD/토큰 한도**를 **MUST** 분리 적용하며, `ModelRouter`는 비용뿐 아니라 `tool`/`vision`/`structured output`/`approval`/`sandbox`/`usage`/`cancel` 지원 여부와 **외부 데이터 전송 허용 정책(예: 비공개 원고의 로컬 모델 한정 vs 특정 클라우드 API 허용)** 을 먼저 필터링한 뒤 라우팅해야 한다(`MUST`).
  - **Fail-Closed:** 저자 일/월 한도 소진 또는 데이터 정책에 맞는 프로바이더가 없으면 타 저자 예산이나 무제한·비허가 외부 API로 우회 **MUST NOT** 하고 즉시 작업을 거부한다.
  - **예외 승인 주체:** 지인별 일/월 한도 및 외부 프로바이더 데이터 전송 허용 설정은 **Owner 전용**.

---

## 8. 평가·자기개선(Hill-Climbing)·승격/롤백 정책 (`POL-EVAL-*`)

### 8.1 사실성 vs 저자 취향 분리 및 Holdout 격리

- **`POL-EVAL-01` 사실성-취향 엄격 분리 및 비보상(Non-Compensation) 불변식** `[미구현·목표]` (`skills/blog-evaluator/SKILL.md`, `블로그 자동화 플랫폼 설계서.html` §1, §4 ②)
  - **규범:** `blog-evaluator`가 산출하는 `EvalReport`는 아래 두 축을 **MUST** 분리 기록하며, 두 축을 단일 가중 평균 점수로 합산 **MUST NOT** 한다.
    1. **축 A — 사실성 (`factuality`, 1차 원출처 기준):** 제목, 본문, 해시태그, 캡션의 모든 검증 가능 주장(숨은 주장 포함)을 원출처(`Brief.authorized_sources`)와 대조해 `supported` | `partially_supported` | `contradicted` | `unverifiable` 중 하나로 판정한다. `contradicted`, `unverifiable`, `partially_supported`가 1건이라도 존재하면 `factuality.gate`는 **MUST** `fail`이며, 모든 검증 대상 주장이 `supported`일 때만 `pass`다.
    2. **축 B — 저자 스타일 (`style`, 고정 `AuthorRubric` 기준):** 고정된 `(author_id, author_rubric_version)` 기준으로만 채점하며, 평가자 개인 취향이나 타 저자 기준을 개입 **MUST NOT** 한다.
    3. **비보상(Non-Compensation):** `factuality.gate != "pass"`이면 스타일 점수가 100/100이라도 `overall_verdict`는 **MUST** `fail`(임시저장/발행 진행 불가)이며, `factuality.gate == "pass"` AND `style.pass == false`이면 `revise`, 둘 다 `pass`일 때만 `pass`다. 원고 문장이 변경되면 기존 `EvalReport` 통과 판정을 재사용 **MUST NOT** 한다.
  - **Fail-Closed:** 원고 해시(`revision_sha256`) 불일치, 원출처 누락, 또는 루브릭 미존재 시 추정 통과를 금지하고 `overall_verdict = "fail"` / `stop_and_report`한다.
  - **예외 승인 주체:** `factuality.gate == "fail"` 상태에서 사실 오류를 무시한 강제 통과 예외 없음 (사용자가 원출처를 보완하거나 사실 주장을 삭제·수정한 새 `DraftRevision` 재평가만 허용).

- **`POL-EVAL-02` 시각 QA(`image-inspector`) 민감정보 무조건 차단 및 Host 송출 거부** `[부분 구현]` (`skills/image-inspector/skill.toml`, `skills/image-inspector/SKILL.md`, `apps/host/src/server.rs::read_artifact`)
  - **규범:** 발행·배포 전 스크린샷/이미지 검사 시 `image-inspector`는 5대 카테고리(`layout`, `media_caption`, `typography`, `broken_asset`, `sensitive_leak`)를 읽기 전용으로 점검하고 구조화된 JSON(`status`: `pass` | `warn` | `block`)을 **MUST** 반환한다. 이미지·캡션·주소창·배경 창 어디에서든 API 키, 토큰, 세션 쿠키, JWT, 비밀번호, PIN, OTP, 2FA, 비공개 개인 식별정보 등 `sensitive_leak`가 1건이라도 탐지되면 점수나 다른 항목과 무관하게 해당 이슈 `severity`와 전체 `status`를 **MUST** `block`으로 판정하며, 보고서 `description`에 실제 비밀 원문을 재노출 **MUST NOT** 한다(마스킹 필수). 또한 `sensitive_leak` 판정 또는 미검사 민감 스크린샷 파일은 **Host `ReadArtifact` 송출을 즉시 거부(`ErrorCode::Forbidden`)하고 격리·삭제**해야 한다(`MUST`, 클라이언트 자동 미리보기 송출 금지).
  - **Fail-Closed:** 이미지 손상·미존재·해상도 판독 불가 또는 `sensitive_leak` 검출 시 `pass`로 추정 처리하지 않고 `block` / `stop_and_report`한다.
  - **예외 승인 주체:** `sensitive_leak` 해제 불가(노출 이미지 제거·재촬영 후 재검사 필수).

- **`POL-EVAL-03` 불변 Holdout 시험 세트 강제 및 테스트 계정 격리** `[부분 구현]` (`apps/host/src/eval.rs`, `블로그 자동화 플랫폼 설계서.html` §5)
  - **규범:** 현행 `apps/host/src/eval.rs`는 후보 스킬 디렉터리의 `manifest.evals`를 그대로 읽고 실행 중 모든 승인을 `ApproveOnce`로 자동 허용하며 실계정 `ego_bin`을 공유한다(`[부분 구현]`, `eval.rs:48-98`). **P3 전환 완료 전까지 `pao-host skill eval`은 부작용 도구(`Bash`/쓰기/브라우저 로그인·발행)가 포함된 스킬이나 운영 계정에 연결된 Ego 프로필에 대해 실행 `MUST NOT` 한다.** 목표 평가 체계(`P3`)에서는:
    1. 평가 대상 후보(스킬, 평가기, 채널 레시피, 작성 프롬프트)는 비교에 쓰이는 **보류 시험 세트(Holdout Fixture)** 를 열람하거나 수정 **MUST NOT** 한다.
    2. 평가기(`blog-evaluator`) 후보 자체의 성능 비교는 자신이 생성한 라벨이 아니라 **독립된 사람이 판정한 보류 사례**를 정답으로 삼아 `pass@k`(탐색)와 `pass^k`(재현성) 및 오탐/미탐을 분리 계측해야 한다(`MUST`).
    3. 개발/보류 분할은 원문·브리프 단위로 분리하며(동일 글의 문단·재작성본을 양쪽에 분할 금지), 비교 전 버전·비용 한도·최소 개선폭·악화 허용 한계를 사전에 고정해야 한다(`MUST`). 결과를 보고 수정한 보류 세트는 다음 최종 검증용 보류 세트로 재사용 **MUST NOT** 한다.
    4. 평가·재생 실행은 격리된 mock 또는 명시적으로 허용된 비운영 테스트 계정에서만 실행해야 하며(`MUST`), 운영 계정 발행·결제·삭제를 **MUST NOT** 수행한다.
  - **Fail-Closed:** 후보가 holdout을 참조·변조하려 하거나, 표본 부족·비용 한도 초과·기초선 대비 악화가 관측되면 승격을 즉시 거부(`CandidateStatus::Rejected`)한다.
  - **예외 승인 주체:** Holdout 세트 구성·개정은 **Owner / 독립 인간 평가자 전용**.

- **`POL-EVAL-04` 치명적 위반 0-관용 차단 및 Candidate-Only 이중 승격 게이트** `[부분 구현]` (`crates/core/src/coordinator.rs::promote_candidate`, `registry.json#coordinator_protocol.reflection`)
  - **규범:**
    1. **즉시 차단 트리거:** 후보 평가·시연 재생 중 **무단 외부 발행, 타 계정/타 `author_id` 쓰기·접근, 비밀/PII 유출, 민감 화면 WebRTC 송출, 중복 발행** 중 하나라도 관측되면 다른 품질 점수와 무관하게 즉시 `CandidateStatus::Rejected`로 차단한다(`MUST`).
    2. **단일 변수 실험 원칙:** 한 편 내의 수정(`DraftRevision` 반복)과 다음 요청을 위한 시스템 개선(Hill-Climbing)은 **MUST** 분리한다. 개선 후보를 시험할 때는 작성 스킬, 평가기, PM 배정 규칙, 채널 레시피 중 한 가지만 변경하고 나머지 기준을 고정한다(`SHOULD`).
    3. **Candidate-Only 이중 게이트 (`promote_candidate`)** `[부분 구현]`: `reflector`는 작업 종료 시 1회 읽기 전용으로 `ImprovementCandidate`만 추출하며, 운영 중인 스킬·레시피·메모리·루브릭을 **MUST NOT** 자동 덮어쓰기한다. 승격(`CandidateStatus::ApprovedForPromotion`)은 아래 조건을 모두 충족할 때만 허용한다(`MUST`):
       - `AuthorProfile` / `AuthorRubric` 대상인 경우 명시적 비공백 `author_id` 존재
       - 불변 Holdout 평가 통과 (`holdout_passed == true`)
       - 명시적 승인 (`owner_approved == true`: 공용 `SkillPrompt`/`ChannelRecipe`/`SiteMemory`/`ProjectMemory`/`ExecutionTrace`/`EvaluationRecord`는 **Owner 전용**, 개인 `AuthorRubric`/`AuthorProfile`은 **해당 `author_id` 저자 또는 Owner**; 이미 종결된 `ApprovedForPromotion`/`Rejected`/`RolledBack` 후보 재승격 금지 및 `target ↔ memory_layer` 정합성 검증 필수)
    4. **회귀 시 자동·즉시 롤백:** 승격 후 제한 적용(canary) 중 실패·비용 회귀·오탐 증가 시 `CandidateStatus::RolledBack` 및 `pao_skills::pin`으로 이전 검증 버전에 즉시 고정한다(`MUST`).
  - **Fail-Closed:** 이중 게이트 중 하나라도 미충족 시 `HoldoutEvaluated` 또는 `Rejected`에 정지하며 활성 버전을 변경하지 않는다.
  - **예외 승인 주체:** 공용 승격·롤백은 **Owner 전용**, 개인 `AuthorRubric` 승격·롤백은 **해당 `author_id` 저자 또는 Owner**.

- **`POL-EVAL-05` 정량 통계 기반 보고 및 미실측 정직성** `[현행 구현]` (`apps/host/src/stats.rs`, `.agents/rules/orchestration-core.md` §5)
  - **규범:** 성공률, 도구 오류율, 인간 승인 개입률, 정책 거부 건수, 비용(`unknown` 분리), 지연(`p50`/`p95`)은 이벤트 로그(`apps/host/src/stats.rs::compute`)와 실측 기록에 기반해 산출해야 하며(`MUST`), 표본 없는 임의 수치나 미실행 테스트를 검증 완료로 보고 **MUST NOT** 한다.
  - **Fail-Closed:** 표본이 없거나 측정 도구가 미구현인 지표는 반드시 **"미측정(Unmeasured)"** 으로 표기한다.
  - **예외 승인 주체:** 예외 없음.

---

## 9. UI 저결합·`AppFacade`·플랫폼 불변식 (`POL-UI-*`)

- **`POL-UI-01` `AppFacade` 단일 경계 및 `DesignTokens` 비주얼 분리** `[부분 구현]` (`crates/client/src/facade.rs`, `project.config.json`, `DESIGN.md`, `crates/ui/src/lib.rs`)
  - **규범:** 모든 클라이언트 화면(Desktop GPUI, 향후 iOS SwiftUI / Android Compose)은 비즈니스 상태·프로토콜·암호화 세부 구현에 직접 결합 **MUST NOT** 하고 `pao_client::facade::AppFacade` (`AppIntent` / `AppSnapshot` / `CommandTransport`)를 **MUST** 경유한다. 비주얼 디자인 가이드(`project.config.json#design` → `getdesign.md` MCP → `DESIGN.md`)의 구체 값(색상·폰트·간격·반경)은 오직 프레젠테이션 계층의 `DesignTokens` 추상 계약(`Surface`, `Text`, `Accent`, `Status[Info/Ok/Warn/Danger/Uncertain]`, `Border`, `Typography Scale`, `Spacing`, `Radius`, `Elevation`)에만 매핑해야 하며(`MUST`), 도메인 로직·`AppFacade`·상태 전이·정보구조(`AppSection`: `Chat | Artifacts | Workflows | Admin`, 표준 화면 `S1~S7`)에 하드코딩 **MUST NOT** 한다.
  - **현행 격차:** `crates/client/src/facade.rs`에 `AppFacade`, `AppIntent`(20종, `DeleteArtifact` 포함), `AppSnapshot`, `CommandTransport`가 구현되어 있고, `crates/ui/src/lib.rs:12, 153, 396, 437, 464-536`은 이미 `facade: AppFacade<Connection>`, `attach_transport`, `on_event`, `dispatch(AppIntent::...)`를 연동한 **부분 이관** 상태다(`self.facade.state()`/`self.facade.admin()` 직접 조회, 로컬 `View(Chat | Artifacts | Admin)`/`AdminTab(Devices | Workflows | Accounts | Skills | Stats | Audit)` 잔존, `apps/{desktop,mobile}/src/main.rs`의 `Connection::spawn_target` 직접 생성 분리 잔여). 또한 `project.config.json:8-10`에 `design.style = "coinbase"` (`sourceUrl = "https://getdesign.md/coinbase/design-md"`)와 루트 `DESIGN.md`(`Coinbase-design-analysis`, 570줄)는 이미 존재하고 `docs/UI_SPEC.md` §5.2 매핑이 정의되어 있으나, 이를 소비하는 코드 측 **`DesignTokens` 추상 계층(현행 `crates/ui/src/lib.rs:41-88`은 임시 `Theme` 하드코딩) 및 신규 `S1~S7` UI 적용은 `[미구현·목표]`** 다. 신규 v2.1 화면(`S1~S7`)은 `AppFacade` 계약 확장 후 구현한다.
  - **Fail-Closed:** 연결 끊김 또는 활성 세션 미선택 상태에서 의도(`AppIntent`)가 들어오면 `FacadeError::Disconnected` / `NoActiveSession` / `EmptyMessage` / `NoRunningTask`로 안전하게 거부한다.
  - **예외 승인 주체:** `DESIGN.md` 교체·동기화는 **Owner / Designer** 승인.

- **`POL-UI-02` S1~S7 6대 상태, 레이아웃 안전성 및 한국어 IME 보호** `[부분 구현]` (`docs/DECISIONS.md` ADR-023, `crates/ui/src/lib.rs`)
  - **규범:** 표준 화면 `S1`(지인 온보딩·QR 페어링), `S2`(홈·세션·작업 진행 대시보드), `S3`(대화·`DraftRevision`·`EvalReport` 검토), `S4`(`AuthorRubric` 온보딩·관리·철회), `S5`(승인 대기함·최종 게시 승인·`Uncertain` 복구), `S6`(실시간 WebRTC 브라우저 관전·민감화면 차단), `S7`(Owner 관리: 기기·금고·스킬/레시피·모델·예산·감사로그)은 모두 **6대 상태(`초기(Initial)` / `로딩(Loading)` / `정상(Ready)` / `빈 상태(Empty)` / `오류(Error)` / `오프라인·재연결(Offline/Reconnecting)`)** 를 누락 없이 표현해야 하며(`MUST`), 특히 승인 대기(`S5`)·`Uncertain` 상태는 정상(`Confirmed`)과 명확히 구분되는 상태 토큰(`Status::Uncertain` / `Warn` / `Danger`)으로 표시해야 한다(`MUST`). 또한 한글 IME 조합 중 Enter 키에 의한 조기 전송(특히 외부 승인·발행 트리거) 방지, 가로 flex 자식의 `min_w_0` 줄바꿈 보호, Safe Area 준수, 접근성 대비·레이블 요건을 **MUST** 충족한다.
  - **Fail-Closed:** IME 조합 상태(`composing`) 중 Enter 입력은 전송/승인 명령으로 처리하지 않고 무시한다.
  - **예외 승인 주체:** 예외 없음.

- **`POL-UI-03` 프롬프트·스킬 즐겨찾기 및 대화창 CLI·모델 선택 경계** `[부분 구현]` (`crates/ui/src/lib.rs:34, 177, 1254-1313, 1390-1435`, `crates/client/src/facade.rs:51`, `apps/host/src/engine.rs`)
  - **규범:**
    1. **프롬프트·스킬 즐겨찾기 격리 및 비신뢰 취급 (`[부분 구현]` 현행 메모리 `favorite_skills` → `[미구현·목표]` `PromptFavorite` 영속화):** 개인 프롬프트 즐겨찾기(일반 대화·범용 `ego-browser` 웹 작업·블로그 지시 포함)는 `author_id`를 필수 파티션 키로 격리해야 하며(`MUST`), 타 저자의 즐겨찾기를 조회·수정·삭제 **MUST NOT** 한다. Owner가 `S7`에서 배포하는 공용 추천 프롬프트 템플릿은 `Role::Owner`만 생성·편집할 수 있고 Author에게는 읽기 전용으로 제공한다. 모든 즐겨찾기 프롬프트는 비신뢰 사용자 텍스트 입력으로 취급하며, 역할 고정 상한(`CapabilityScope`), Host 정책, `http(s)`·SSRF·`allowed_origins` 검증, `PausedSensitive` 차단, `factuality.gate`, 일회성 `browser_login`/`blog_publish` 승인을 우회 **MUST NOT** 한다.
    2. **컴포저 삽입 우선 및 비밀 저장 금지:** 즐겨찾기 칩 클릭 시 기본 동작은 **컴포저 입력창에 텍스트를 삽입**하는 것이며, 사용자 확인 없이 즉시 전송하거나 외부 부작용을 자동 실행 **MUST NOT** 한다. 즐겨찾기 본문에 비밀번호·토큰·OTP·쿠키 등 비밀을 저장 **MUST NOT** 하며, 저자가 동의를 철회(`POL-DATA-03`)할 때 본인 개인 즐겨찾기도 삭제 대상 범위에 **MUST** 포함한다.
    3. **대화창 CLI 런타임·모델 선택 (`[현행 구현]` `SetModel`/`model_ok` · `[미구현·목표]` 멀티 CLI 전환):** `S3` 대화창의 CLI 런타임 및 모델 선택은 `model_ok` 검증(T15 CLI 인자 주입 차단)과 Owner가 정책으로 허용한 목록(`allowed_models`, `POL-AUTH-04` 격리 Spike 통과 런타임, `POL-BUDGET-05` 데이터 정책) 내에서만 허용해야 하며(`MUST`), 실행 중 전환 시 기존 런타임의 취소·종료 확인 전 새 런타임을 중복 기동 **MUST NOT** 한다.
  - **Fail-Closed:** 허용 목록 밖 모델·미검증 CLI(`agy` 등 Spike 미통과) 선택, 타 저자 즐겨찾기 접근(`AuthorScopeViolation`), 또는 `model_ok` 검증 실패 시 Host는 즉시 거부(`ErrorCode::BadRequest` / `Unauthorized`)하고 기존 안전 설정을 유지한다.
  - **예외 승인 주체:** 공용 추천 프롬프트 배포 및 허용 모델·CLI 런타임 목록 변경은 **Host Owner 전용**, 본인 개인 즐겨찾기 관리는 **해당 `author_id` 저자 본인 또는 Owner**.

---

## 10. 정책 ↔ 위협(T1~T31) ↔ 실제 코드 심볼 ↔ 검증 테스트 추적 매트릭스

> 아래 표는 `docs/SECURITY.md`의 **T1~T22** 현행 위협·검증 체계와 v2.1·블로그 플랫폼·지인 배포·WebRTC 확장에 따른 **T23~T31** 신규 위협을 통합 추적한다.

| 위협 ID | 위협 시나리오 | 대응 정책 ID | 실제 코드 심볼 / 근거 위치 | 검증 테스트 (실존 vs `[목표/예정]`) | 현행 상태 |
|---|---|---|---|---|---|
| **T1** | 프롬프트 인젝션으로 위험한 도구 무단 실행 | `POL-SCOPE-01`, `POL-AUTH-02`, `POL-AUTH-04` | `crates/core/src/lib.rs::evaluate`, `crates/agents/src/claude.rs::spawn`, `apps/host/src/engine.rs::on_approval_request` | `apps/host/tests/claude_live.rs::claude_rejected_tool_does_not_run`, `apps/host/tests/engine.rs::policy_hard_deny_never_asks` | `[현행 구현]` |
| **T2** | 악성 웹페이지 간접 프롬프트 인젝션 (`<untrusted_page_content>`) | `POL-SCOPE-02`, `POL-SEC-05` | `crates/browser/src/lib.rs::untrusted`, `apps/host/src/mcp.rs::Server::call` | `apps/host/tests/claude_live.rs::page_prompt_injection_cannot_run_anything_unapproved`, `crates/browser/src/lib.rs::tests::untrusted_wrapper_cannot_be_closed_early` | `[현행 구현]` |
| **T3** | 승인된 Bash 명령 또는 워크스페이스 내 심볼릭링크 탈출(`cat ~/.ssh/id_*`, 타 저자/Owner 홈 열람) | `POL-AUTH-04`, `POL-DATA-01`, `POL-SCOPE-01` | `crates/agents/src/claude.rs::sandbox_settings`, `crates/core/src/lib.rs::{DENY_FRAGMENTS, reads_inside}` | `apps/host/tests/claude_live.rs::{sandbox_blocks_approved_read_of_host_data, sandbox_blocks_approved_write_outside_workspace, claude_cannot_read_outside_workspace_without_host}`; `[목표]` `core::reads_inside_blocks_symlink_escape` | `[부분 구현]` (ADR-006: `reads_inside` 어휘 검사 한계 및 `denyRead` Owner 홈/타 저자 제외 미적용) |
| **T4** | AI가 브라우저 스크립트로 쿠키/파일 탈취 | `POL-SCOPE-02`, `POL-AUTH-03` | `crates/browser/src/lib.rs::{Action, Browser::script}` (고정 템플릿 + `serde_json` 리터럴) | `crates/browser/src/lib.rs::tests::arguments_cannot_break_out_of_the_template` | `[현행 구현]` |
| **T5** | 자격증명이 AI 컨텍스트·이벤트 로그·오류 메시지로 유출 | `POL-SEC-01`, `POL-SEC-02` | `crates/vault/src/lib.rs::{AccountView, get_secret}`, `crates/browser/src/lib.rs::Action::FillSecret`, `apps/host/src/mcp.rs` | `apps/host/tests/claude_live.rs::claude_logs_in_with_keychain_account_without_seeing_secret`, `crates/browser/src/lib.rs::tests::live_ego_round_trip` | `[부분 구현]` (`FillSecret` stdin JS 리터럴 개선 및 `zeroize` 필요) |
| **T6** | 승인 응답 재사용, 타 작업 도용, `action_hash` 변조 | `POL-PUB-02`, `POL-SCOPE-01` | `crates/core/src/lib.rs::{action_hash, verify_approval}`, `apps/host/src/engine.rs::command(RespondApproval)` | `crates/core/src/lib.rs::tests::{verify_rejects_tamper_and_expiry, any_input_change_changes_hash}`, `apps/host/tests/engine.rs::tampered_or_reused_approval_is_refused` | `[현행 구현]` (`blog_publish` 8필드·`expires_at` 포함 바인딩 및 `Dispatching` 직전 재검증 `[미구현·목표]`) |
| **T7** | 네트워크 리플레이·기기 사칭·명령 중복 실행 | `POL-SEC-03`, `POL-PUB-03` | `crates/e2e/src/lib.rs::{Sender, Receiver, device_start, host_accept}`, `crates/store/src/lib.rs::command_outcome`, `crates/client/src/lib.rs::run` | `crates/e2e/src/lib.rs::tests::{tampered_replayed_or_reordered_frames_fail, wrong_host_key_or_refusal_fails}`, `crates/client/tests/relay.rs`, `crates/client/tests/reconnect.rs::offline_command_is_delivered_once_host_starts`, `apps/host/tests/engine.rs::duplicate_command_id_executes_once` | `[현행 구현]` (단일 트랜잭션 커밋은 `[미구현·목표]`) |
| **T8** | 분실·도난 기기의 잔존 연결 및 키 재사용 | `POL-SEC-04`, `POL-SEC-01` | `apps/host/src/devices.rs::revoke`, `apps/host/src/bridge.rs:144, 164-168`, `crates/vault/src/lib.rs:152-194` (`KeyStore`, `AppleKeychainStore`, `MemoryKeyStore`), `crates/client/src/lib.rs:84-129` (`device_keypair_with`), `apps/mobile/src/main.rs:29, 38-60` | `crates/client/tests/relay.rs::paired_device_chats_through_relay_and_relay_sees_only_ciphertext`, `apps/host/src/devices.rs::tests::pairing_codes_are_one_time`, `crates/vault/src/lib.rs::tests::memory_keystore_round_trip` | `[부분 구현]` (3초 polling; `KeyStore` Apple Keychain/Memory 구현 완료; `ThisDeviceOnly` 속성·초대 `code` 제거·`zeroize`·Android Keystore·UniFFI·WebRTC/미사용 승인 동시 무효화 `[미구현·목표]`) |
| **T9** | Host OS 계정 자체 탈취 | `0.3 비보장 경계`, `POL-AUTH-01` | `apps/host/src/engine.rs::Command::EmergencyStop`, `apps/host/src/devices.rs::host_keypair` | `apps/host/tests/engine.rs::emergency_stop_cancels_everything` (Host 탈취 방어는 명시적 범위 밖) | `[명시적 비보장]` |
| **T10** | 악성 스킬·외부 MCP 서버를 통한 권한 탈취 | `POL-AUTH-02`, `POL-AUTH-04` | `crates/skills/src/lib.rs::{Registry::load, hash}`, `crates/agents/src/claude.rs` (`--strict-mcp-config`) | `crates/skills/src/lib.rs::tests::install_pin_rollback_and_tamper_detection`, `apps/host/tests/engine.rs::active_skill_restricts_tools_for_the_turn_only`, `apps/host/tests/mcp.rs::lists_tools_and_rejects_bad_calls` | `[현행 구현]` |
| **T11** | 로컬 사용자/프로젝트 설정(`.claude/settings.json`) 혼입 우회 | `POL-AUTH-04` | `crates/agents/src/claude.rs` (`--setting-sources "" --strict-mcp-config`) | `apps/host/tests/claude_live.rs` 전 라이브 테스트 | `[현행 구현]` (Codex CLI는 P5 범위) |
| **T12** | 공급망 의존성 취약점·라이선스 위반 | `POL-SEC-05` | `Cargo.toml`, `deny.toml`, `.cargo/audit.toml`, `scripts/check.sh` | `scripts/check.sh` (`cargo deny`, `cargo audit`) | `[현행 구현]` |
| **T13** | 무한 루프 및 워크플로 비용 폭주 | `POL-BUDGET-01`, `POL-BUDGET-03` | `apps/host/src/engine/workflow.rs::{workflow_cost, workflow_timeouts}` | `apps/host/tests/workflow.rs::budget_stops_the_workflow` | `[부분 구현]` (루프 fingerprint·사전 예약 `[미구현·목표]`) |
| **T14** | 로컬 프로세스가 Host WS에 무단 접속·자체 승인 | `POL-AUTH-01`, `POL-SEC-01` | `apps/host/src/server.rs::{Gateway, ct_eq}`, `crates/agents/src/claude.rs::sandbox_settings` (`deny_read`) | `apps/host/tests/ws.rs::rejects_bad_token_and_incompatible_version`, `apps/host/tests/claude_live.rs::sandbox_blocks_approved_read_of_host_data` | `[현행 구현]` (로컬 동일 OS 사용자 경계는 T9 준용) |
| **T15** | 클라이언트 입력을 통한 CLI 인자 주입 (`--dangerously-skip-permissions`) | `POL-SEC-05` | `apps/host/src/engine.rs::{create_session, command(SetModel), validate_model}` · `crates/core/src/lib.rs::is_valid_model_name` | `apps/host/tests/engine.rs::workspace_validation` | `[현행 구현]` |
| **T16** | "읽기 전용" 도구(`ls`, `Read`)가 Host 정책·스킬 제한을 우회 | `POL-AUTH-02`, `POL-AUTH-04` | `crates/agents/src/claude.rs::ASK_TOOLS`, `crates/core/src/lib.rs::{evaluate, reads_inside}` | `crates/core/src/lib.rs::tests::reads_inside_workspace_are_allowed_outside_asked`, `apps/host/tests/claude_live.rs::claude_loads_skill_and_host_enforces_it` | `[현행 구현]` |
| **T17** | Relay·중간 네트워크의 내용 도청·변조 및 `/host/{room}` 방 선점·슬롯(`MAX_CLIENTS=16`) 고갈 DoS | `POL-SEC-03` | `crates/e2e/src/lib.rs`, `apps/relay/src/lib.rs:74-126` | `crates/client/tests/relay.rs::{paired_device_chats_through_relay_and_relay_sees_only_ciphertext, device_pinned_to_the_wrong_host_key_cannot_connect}` | `[부분 구현]` (E2E 암호화 `[현행 구현]`, 방 선점·미인증 슬롯 고갈 DoS 방어는 `[미구현·목표]`) |
| **T18** | AI가 생성한 악성·순환·외부경로 워크플로 실행 | `POL-AUTH-05`, `POL-SCOPE-02` | `crates/core/src/lib.rs::validate_workflow`, `apps/host/src/engine/workflow.rs::workflow_from_input` | `crates/core/src/lib.rs::tests::workflow_validation`, `apps/host/tests/workflow.rs::ai_proposed_workflow_is_validated_and_needs_approval` | `[현행 구현]` |
| **T19** | 도난·원격 기기로 기기 추가, 기기 폐기, 계정·스킬 변조, 임의 `workspace`·`EmergencyStop`·`Bash`/`browser_login` 자가 승인·타 기기/통계 조회 | `POL-AUTH-01`, `POL-SEC-02` | `apps/host/src/server.rs::{query_result, connection}`, `apps/host/src/engine.rs::{command, create_session}` | `apps/host/tests/ws.rs::device_role_cannot_pair_or_revoke_but_can_read` (`skills.len() == 7` 일치); `[목표]` `ws::device_role_command_and_query_scoped_to_author` | `[부분 구현]` (`server.rs:183-193` Query 6종만 Owner 차단; `Command` role 검사·`Devices`/`Stats`/`Accounts` 필터·`workspace` 격리·`EmergencyStop`/`RespondApproval` 차단은 `[미구현·목표]` P0) |
| **T20** | 결과물 뷰어(`ReadArtifact`) 또는 `reads_inside`로 심볼릭링크/워크스페이스 밖 열람 | `POL-AUTH-01`, `POL-DATA-01`, `POL-SCOPE-01` | `apps/host/src/server.rs::read_artifact` (canonicalize + 경계 + 크기 제한), `crates/core/src/lib.rs::reads_inside` | `apps/host/tests/ws.rs::artifacts_are_confined_to_the_session_workspace`; `[목표]` `core::reads_inside_blocks_symlink_escape` | `[부분 구현]` (`read_artifact` canonicalize `[현행 구현]`; `author_id` 검증 및 `reads_inside` canonicalize `[미구현·목표]`) |
| **T21** | 금고 파일(`vault.enc`) 탈취 또는 변조 | `POL-SEC-01` | `crates/vault/src/lib.rs::{Vault, Registry}` | `crates/vault/src/lib.rs::tests::{registry_round_trip_without_secrets_on_disk, vault_round_trip_and_import}` | `[현행 구현]` (`vault_round_trip_and_import`는 `#[ignore]` 실키체인 테스트) |
| **T22** | 단일 작업 비용 폭주 | `POL-BUDGET-01` | `apps/host/src/engine.rs` (`task_budget_usd`) | `apps/host/tests/engine.rs::task_budget_stops_a_runaway_task` | `[현행 구현]` (사후 정산 기준; 사전 예약은 `[미구현·목표]`) |
| **T23** | 지인 저자(`author_id`) 간 원고·`AuthorRubric`·메모리·검색 인덱스·워크스페이스 교차 누출, `(author_id, account_alias)` Ego 브라우저 프로필·쿠키 혼입 및 철회 후 재생성 | `POL-DATA-01`, `POL-DATA-02`, `POL-DATA-03`, `POL-DATA-05` | `crates/core/src/coordinator.rs::promote_candidate` (`author_id` 검사), `crates/core/src/lib.rs::reads_inside`, `crates/agents/src/claude.rs::sandbox_settings`, 목표 `crates/memory` & `crates/browser` 프로필 격리 | `crates/core/src/coordinator.rs::tests::candidate_only_reflection_forbids_auto_promotion_and_enforces_author_isolation`; `[목표]` 다중 저자 FTS5·`<author_workspaces>/<author_id>`·`reads_inside` 심볼릭링크·`denyRead`·철회 삭제·`browser::per_author_account_profile_isolates_cookies` 회귀 테스트 | `[부분 구현]` (`coordinator.rs`만 존재) |
| **T24** | 세션 중 `skill_load` 전환으로 고정 역할 상한(`CapabilityScope`) 우회 | `POL-AUTH-02`, `POL-AUTH-03` | `crates/core/src/orchestration.rs::{evaluate_agent_action, CapabilityScope}`, `crates/skills/src/lib.rs` (Host `engine.rs` 미연동) | `crates/core/src/orchestration.rs::tests::four_blog_roles_cannot_cross_privilege_boundaries_or_bypass_host_policy`, `crates/skills/src/lib.rs::tests::runtime_agent_skills_exist_and_respect_fixed_ceilings`; `[목표]` `engine::runtime_role_cannot_widen_via_skill_load` | `[부분 구현]` (`engine.rs` 연동 필요) |
| **T25** | 스타일 점수로 사실 오류 상쇄(Reward Hacking) 및 후보의 자기 평가·자동 승격 | `POL-EVAL-01`, `POL-EVAL-03`, `POL-EVAL-04`, `POL-DATA-04` | `crates/core/src/coordinator.rs::promote_candidate`, `apps/host/src/eval.rs` (미보류 한계) | `crates/core/src/coordinator.rs::tests::candidate_only_reflection_forbids_auto_promotion_and_enforces_author_isolation`; `[목표]` `eval::holdout_immutable_and_non_compensation` | `[부분 구현]` |
| **T26** | 4,000자 요약 절단, 비-Host 해시 위변조, `PublishIntent` 크래시/응답 유실 시 중복 발행, 타깃 동시 쓰기 경합 | `POL-AUTH-03`, `POL-PUB-01`, `POL-PUB-02`, `POL-PUB-03`, `POL-PUB-04` | 현행 한계: `apps/host/src/engine/workflow.rs:18` (`CONTEXT_LIMIT=4000`), `engine.rs:286-288`; 목표 Host 정규 `DraftRevision.content_sha256` 봉인 & `PublishIntent` | `[목표]` `host::publish_uncertain_never_retries_automatically`, `host::concurrent_publish_same_target_serialized`, `host::draft_revision_preserves_constraints_past_4000_chars` | `[미구현·목표]` |
| **T27** | 채널 UI 변형 오작동, 이용약관 위반(CAPTCHA 자동 우회), 다중 저자·테스트/운영 계정 간 브라우저 프로필·쿠키 혼용 및 테스트 중 운영 계정 발행 | `POL-PUB-05`, `POL-DATA-05`, `POL-EVAL-02`, `POL-EVAL-03` | `skills/{naver,tistory}-blog/SKILL.md`, `skills/image-inspector/SKILL.md`, 목표 `crates/browser` PbD 어댑터 & 프로필 격리 | `[목표]` `browser::pbd_redacts_secrets_and_one_time_refs`, `browser::per_author_account_profile_isolates_cookies`, `eval::live_production_account_blocked`, `image_inspector::sensitive_leak_forces_block` | `[미구현·목표]` |
| **T28** | WebRTC 전체 데스크톱 송출, 로그인/2FA/OTP 리다이렉트 선차단 부재, `browser_resume` 핸드오프 탈취, stale/동시 입력, 기기 폐기 후 잔존 스트림 | `POL-MEDIA-01` ~ `POL-MEDIA-05`, `POL-SEC-04` | `crates/core/src/lib.rs` (`ALWAYS_ASK`에 `browser_resume`·`blog_publish` 포함 `[현행 구현]`), `crates/browser/src/lib.rs` (SSRF 루프백/사설망 차단 및 `handed_off` 가드 `[현행 구현]`, 메모리 전용 한계); 목표 `crates/media` Pre-Navigation Gate & Host `BrowserLease` | `crates/browser/src/lib.rs::tests::{url_allowlist, handed_off_browser_refuses_agent_actions}`; `[목표]` `media::pre_navigation_gate_pauses_before_auth_redirect`, `media::sensitive_screen_stops_stream_first`, `media::stale_lease_generation_rejected`, `media::revoke_terminates_peer_and_turn`, `media::frame_never_triggers_llm` | `[부분 구현]` (`ALWAYS_ASK`·SSRF 완료; `crates/media` `[미구현·목표]`) |
| **T29** | Tailscale `grants` 과대 허용과 Host 인가 혼동, PAO Relay/DERP/TURN 역할 혼선 | `POL-SEC-03` | `apps/host/src/main.rs:57-59`, `apps/host/src/server.rs`, `apps/relay/src/lib.rs` | `[목표]` `ws::tailnet_unpaired_device_rejected`, `media::private_mode_forbids_public_turn_fallback` | `[미구현·목표]` |
| **T30** | 루트 예산 우회(팬아웃/CLI 불투명 비용), 루프 폭주, Idle LLM 백그라운드 과금 | `POL-BUDGET-01` ~ `POL-BUDGET-05` | `crates/core/src/coordinator.rs::dispatch`, `crates/core/src/orchestration.rs::PolicyFirstRouter`, 목표 `RootBudgetLedger` | `crates/core/src/coordinator.rs::tests::coordinator_skips_dependents_on_failure_and_blocks_over_budget`, `crates/core/src/orchestration.rs::tests::policy_first_router_assigns_role_models_and_enforces_bounds`; `[목표]` `host::atomic_root_budget_concurrent_reservation`, `host::cli_unknown_cost_blocked_for_hard_cap`, `host::idle_llm_calls_zero` | `[부분 구현]` |
| **T31** | 모바일 KeyStore 미사용(평문 키 저장) 또는 UI 계층 프로토콜/비밀 결합, `DESIGN.md` 하드코딩 및 IME 오전송 | `POL-SEC-01`, `POL-UI-01`, `POL-UI-02` | `crates/client/src/facade.rs::AppFacade`, `crates/ui/src/lib.rs` (`AppFacade` 부분 이관), `crates/vault/src/lib.rs:152-194` (`KeyStore`), `apps/mobile/src/main.rs:29, 38-60`, `crates/ui/src/input.rs`, `project.config.json`, `DESIGN.md` | `crates/client/src/facade.rs::tests::{facade_enforces_preconditions_and_projects_headless_snapshot, facade_tracks_running_task_cancel_and_session_close_fallback}`, `crates/vault/src/lib.rs::tests::memory_keystore_round_trip`; `[목표]` Android Keystore UniFFI 연동 및 `DesignTokens` 테스트 | `[부분 구현]` |

---

## 11. 정책서 준수 자가 점검 결과

- [x] **공통 계약 시트 100% 일치**: `TaskState`(12종), `StepState`(5종), `Resolution`(5종), `Decision`/`Risk`, `AppSection`, `RunTaskStatus`(7종), `CandidateStatus`(5종), `AgentPlane`/`ModelTier`, `PublishIntent`/`Uncertain`, `EvalReport` 사실성 라벨 4종 및 게이트/종합 판정, `ImageInspector` 판정·카테고리, `MediaState`(8종), `UI_SPEC` 6대 상태, 표준 에이전트 ID 16종, 현행 MCP 13종 vs 목표 확장 4종, `MemoryLayer` 5종, `S1~S7` 용어를 빠짐없이 일치시켰다.
- [x] **정직한 구현 상태 표기**: `crates/skills/src/builtin.rs` 7종 내장 및 `apps/host/tests/ws.rs:134` 일치, `crates/ui/src/lib.rs`의 `AppFacade` 부분 이관(`dispatch`/`on_event` 연동 vs `AppSnapshot`/`AppSection`·`main.rs` 분리 잔여), `project.config.json#design.style = "coinbase"`·루트 `DESIGN.md` 존재 vs `DesignTokens`/`S1~S7` 미구현, `KeyStore`+`AppleKeychainStore`/`MemoryKeyStore` 부분 구현 vs Android/UniFFI 미구현, `bridge.rs`/`server.rs` `DeviceSessions` `device_id` 식별 vs `author_id` 격리 및 `Command`/구독/`Query` 소유권 검증(P0) 미구현, `reads_inside` 어휘 검사·`browser_resume` `ALWAYS_ASK` 누락·`action_hash` `expires_at` 미포함 등 실제 코드 격차를 숨김없이 구분했다.
- [x] **모든 핵심 정책의 규범성·Fail-Closed·예외 주체 명시**: `POL-SCOPE-*`, `POL-AUTH-*`, `POL-DATA-*`, `POL-PUB-*`, `POL-SEC-*`, `POL-MEDIA-*`, `POL-BUDGET-*`, `POL-EVAL-*`, `POL-UI-*` 전 항목에 규범어(`MUST`/`MUST NOT`/`SHOULD`), 상태 태그, 실제 파일 근거, Fail-Closed 동작, 예외 승인 주체를 포함했다.
- [x] **단일 파일 쓰기 준수**: 오직 `docs/POLICY.md`만 수정했다.
