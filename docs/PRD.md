# PRD — Personal Agent OS (PAO) v2.1 통합 제품 기획서

> **문서 지위:** PAO v2.1 범용 개인 에이전트 런타임과 첫 번째 수직 제품(**근거 추적형 개인화 블로그 자동화 플랫폼**)을 하나로 통합한 제품 요구사항 정의서(PRD)다. 비개발자 이해관계자부터 Rust·iOS·Android 개발자, QA·보안·디자인 에이전트까지 동일한 제품 비전, 우선순위, 안전 경계, 출시 판정 기준을 공유하는 단일 제품 기획 기준선이다.
>
> **구현 상태 범례:** 본 문서의 모든 기능·계약·지표는 실제 저장소 코드 및 테스트 실측 여부를 기준으로 아래 4가지 태그로 엄격히 구분한다.
> - **`[현행]`**: 현재 저장소에 구현되어 코드 또는 테스트로 존재가 확인된 항목.
> - **`[부분 구현/미연동]`**: 순수 도메인 모델·스킬 파일·퍼사드 골격은 존재하나 Host 엔진 또는 UI와 종단간(E2E) 연동되지 않은 항목.
> - **`[확정설계]`**: ADR-024~027, `.agents/orchestration/registry.json`, v2.1 마이그레이션 명세 및 PM 공통 계약으로 채택되었으나 코드 구현이 남은 목표 항목.
> - **`[미검증]`**: 실기기(iPhone/Android), 외부 네트워크(셀룰러/TURN/Tailscale), 외부 채널 정책, 또는 표본 기반 정량 실험이 수행되지 않아 실측 검증이 필요한 항목.

---

## 0. 기준선 및 계약 정렬 (Contract Alignment)

본 기획서는 다음 단일 원천(SSOT)과 100% 용어·상태·식별자 일치를 유지한다.

- **이중 오케스트레이션 정의:** [.agents/orchestration/registry.json](../.agents/orchestration/registry.json) (v4) · `crates/core/src/orchestration.rs` · [docs/ORCHESTRATION.md](ORCHESTRATION.md)
  - **Build Plane (구축 평면 10종):** `pm`, `policy-writer`, `prd-writer`, `ui-spec-writer`, `developer`, `designer`, `qa`, `verifier`, `security`, `reflector`
  - **Runtime Plane (런타임 평면 6종):** `blog-pm`, `blog-writer`, `blog-evaluator`, `channel-editor`, `browser-operator`, `image-inspector`
- **아키텍처·보안·로드맵 기준:** [docs/ARCHITECTURE.md](ARCHITECTURE.md) · [docs/DECISIONS.md](DECISIONS.md) (ADR-001~027) · [docs/SECURITY.md](SECURITY.md) · [docs/PROTOCOL.md](PROTOCOL.md) · [docs/ROADMAP.md](ROADMAP.md)
- **상세 설계 참고:** `PAO-architecture-v2.1-migration.md` (P0~P5 범용 런타임 보완), `블로그 자동화 플랫폼 설계서.html` (근거 추적형 블로그 자동화 설계)

---

## 1. 제품 비전과 범위 (In-Scope / Out-of-Scope)

### 1.1 제품 비전: 범용 PAO v2.1 엔진과 첫 번째 수직 제품의 관계

Personal Agent OS(PAO)가 해결하려는 핵심 문제는 두 가지가 분리된 별개 시스템이 아니라는 점이다.

1. **범용 PAO v2.1 런타임 엔진 (기반 플랫폼):**
   - 사용자의 Mac Host가 상태·승인·권한·예산·브라우저 소유권의 단일 권위(`Single Actor`)를 보유하고, 지인의 iOS/Android 단말은 암호화된 원격 조종기·관전 화면·승인 장치로 동작한다.
   - 개인화 메모리(`crates/memory`), 시연 기반 브라우저 학습(PbD), 루트 예산 원장(`Root Budget Ledger`) 및 루프 거버넌스, WebRTC 실시간 탭 관전·Handoff(`crates/media`), 멀티 모델/프로바이더 라우팅을 통해 어떤 개인 자동화 작업도 **권한 교집합 안에서 통제·추적·복구**할 수 있는 범용 실행 OS를 제공한다.
2. **첫 번째 수직 제품: 근거 추적형 개인화 블로그 자동화 플랫폼:**
   - 공통으로 만들 것은 획일적인 "글 쓰는 공식"이 아니다. 핵심 가치는 **"누구의 기준(`AuthorRubric`)으로, 어느 원출처에 기대어 어느 원고(`DraftRevision`)를 평가(`EvalReport`)했고, 어느 계정에 무엇을 임시저장·재조회·승인(`PublishIntent`)했는지 끝까지 추적하는 절차"**다.
   - 블로그 자동화는 PAO v2.1의 모든 위험 경계(4,000자 이상 긴 문맥 인계, 역할별 권한 상한 격리, 사실성과 저자 취향의 분리 평가, 외부 부작용의 `Uncertain` Fail-Closed 복구, 저자별 데이터 격리, 실시간 브라우저 탭 관전)를 실전 검증하는 첫 번째 수직 슬라이스다.

### 1.2 범위 내 (In-Scope)

| 영역 | 포함 항목 | 구현 상태 |
| --- | --- | --- |
| **코어 실행·신뢰 경계** | Mac Host `Single Actor`(`apps/host/src/engine.rs`), SQLite 이벤트 로그(`crates/store`), Policy/Approval 해시(`crates/core`) | `[현행]` |
| **v2.1 코어 거버넌스 (P0/P3)** | Host `(role, device_id, author_id)` 소유권 격리(`OwnershipScope`), 단일 SQLite 트랜잭션 명령-이벤트 커밋, `PublishIntent` 영속 Outbox + `Uncertain` 복구(`crates/store`), `RootBudgetLedger` + `LoopGuard`(`crates/core`) `[현행]` · `AgentRegistry` Host 전수 강제, Credential Broker IPC 분리, `Holdout Fixture` + Candidate-Only 성찰(`reflector`) `[부분 구현/미연동]` · `[확정설계]` | `[현행]`(P0 코어·격리·저장소) · `[부분 구현/미연동]` · `[확정설계]`(P3/IPC) |
| **개인화 메모리 & 평가서 (P1)** | `crates/memory`(5계층, SQLite FTS5, `author_id` 격리, 2,000토큰 상한 검색, `revoke_author_consent` + tombstone), `AuthorRubric` 2경로 온보딩·버전·롤백, `PromptFavorite` 비밀 가드·`UserPreferences` | `[현행]`(도메인·SQLite FTS5 저장소) · `[부분 구현/미연동]`(Host 엔진 E2E 연결) |
| **블로그 4역할 E2E 파이프라인** | `blog-pm` → `blog-writer` → `blog-evaluator` → `channel-editor` (+ `browser-operator`, `image-inspector`), `Brief`·`DraftRevision`(ID+정규 SHA-256 봉인, 4,000자 무손실)·`EvalReport`(사실성 비보상/취향 분리)·`PublishApprovalPayload` | `[현행]`(도메인 타입·7종 내장 스킬·역할 상한) · `[부분 구현/미연동]`(Host E2E 실행) |
| **채널 PbD 및 어댑터 (P2/P5)** | Ego 시연 녹화(`StartTeaching`/`StopTeaching`), 버전 고정 레시피(`workflow.json`+`tests.json`), 목표 확장 MCP 도구 4종(`mcp__pao__blog_draft_save`, `mcp__pao__blog_draft_read`, `mcp__pao__blog_publish`, `mcp__pao__browser_finish`), 네이버 → 티스토리 어댑터, `PublishIntent` + `Uncertain` 복구(`crates/store` `[현행]`) | `[현행]`(`PublishIntent` 저장소) · `[확정설계]`(PbD·MCP 4종·어댑터) |
| **지인 배포·모바일·원격 전송** | PAO E2E Relay(Noise IK) + QR 1회 스캔 기본 경로, Tailscale Direct 운영자 옵션, iOS(`Swift/SwiftUI`) + Android(`Kotlin/Jetpack Compose`) 네이티브 앱 + `crates/client`(`AppFacade`/UniFFI) 공유, `KeyStore` 포트(`AppleKeychainStore` `ThisDeviceOnly`·iCloud 미동기화·`zeroize`·`pair_code` 미저장·`MemoryKeyStore` `[현행]` / Android Keystore `[확정설계]`), Mac 데스크톱(GPUI) 콘솔(`AppFacade` 읽기모델 전환 완료) | `[현행]`(Relay/E2E/iOS GPUI/Mac/`KeyStore` 강화/`AppFacade` 읽기모델) · `[확정설계]`(SwiftUI/Compose 네이티브·Android Keystore·UniFFI) |
| **WebRTC 탭 관전·Handoff (P4)** | `crates/media`: 1단계 수신 전용 Ego 단일 탭 관전(`receive-only-tab-viewing`) + Preview Fallback + 민감 화면 차단(`PausedSensitive` 최우선) → 2단계 배타적 `BrowserLease` 원격 Handoff(`exclusive-lease-remote-handoff`, 비민감 편집·비로그인 CAPTCHA 보조 한정) | `[확정설계]` · `[미검증]` |
| **디자인 저결합·멀티 모델 (P1/P5)** | `project.config.json#design` ↔ 루트 `DESIGN.md`(`coinbase`, 570줄) 및 `crates/ui/src/tokens.rs`(`DesignTokens::coinbase_light/dark` 23토큰·이모지 0건) `[현행]`, 멀티 Provider/Runtime(Claude Code/Antigravity CLI(`agy`)/Codex/Gemini CLI/OpenCode/Direct/Local API) | `[현행]`(`DESIGN.md`·`DesignTokens` GPUI) · `[확정설계]`(네이티브 토큰/멀티 Provider) · `[미검증]` |

### 1.3 의도적 범위 제외 (Out-of-Scope)

아래 항목은 구현 난이도 때문이 아니라 보안 불변식, 비용 통제, 품질 철학(근거 추적·저자 격리)을 지키기 위해 **이번 제품 범위에서 명시적으로 제외**한다.

1. **다중 테넌트 클라우드 DB 및 서버 에이전트 호스팅:** PostgreSQL 다중 테넌트 클라우드 Gateway(`ADR-004`, `ROADMAP.md` Phase 5 미완 항목)나 클라우드 서버 상의 브라우저·에이전트 실행은 이번 범위에 포함하지 않는다. 실행의 진실 원천은 Owner의 Mac Host다.
2. **무승인 자동 공개 발행:** 브리프 지시나 "좋은 점수"만으로 사용자 일회성 `action_hash` 승인 및 `blog_draft_read` 재조회 대조 없이 `blog_publish`를 실행하는 자동 발행 기능은 기획하지 않는다.
3. **모바일 단말 내 에이전트·브라우저·비밀번호 저장:** iOS/Android 앱에 AI CLI 프로세스, Ego 브라우저 자동화, 채널 계정 비밀번호·쿠키를 저장하거나 실행하지 않는다. 모바일은 지시·관전·검토·승인·취소 단말이다.
4. **전체 데스크톱 화면 송출 및 민감 화면 원격 노출:** 탭 격리를 보증할 수 없는 상태에서 Mac 전체 화면이나 타 창을 WebRTC로 대신 전송하지 않으며, 로그인·2FA·OTP·비밀번호·결제 화면은 원격 송출·녹화·AI 관측을 금지한다.
5. **다중 뷰어 WebRTC SFU 및 프레임마다 AI 자동 호출:** 1:1 Peer 연결을 기본으로 하며, 스트림 프레임을 매 주기 VLM/LLM에 전송해 과금을 유발하는 상시 관측은 금지한다.
6. **보편 단일 문체 점수 및 모델 가중치 재학습:** "좋은 블로그 문체"를 단일 평균 점수로 합산해 사실 오류를 덮거나, 개인 글쓰기 선호 학습을 LLM 파인튜닝(가중치 업데이트)으로 처리하지 않는다.
7. **무감독 자율 개선(Auto-Promotion):** `Holdout Fixture` 통과와 Owner/저자 명시 승인 없이 `reflector` 후보나 AI가 자체 스킬·루브릭·메모리·평가 기준을 자동 덮어쓰는 기능은 금지한다.
8. **일반 Linux/서버 실행 노드의 즉시 프로덕션 인정:** Mac Host(Mac mini 포함)를 1차 실행 노드로 검증하며, 일반 Linux/서버 노드는 Ego 실행, 탭 단위 캡처, 비밀 저장소, 재부팅 후 로그인 세션을 별도 입증하기 전까지 지원 노드로 간주하지 않는다 `[미검증]`.

---

## 2. 타깃 페르소나 및 지인 배포 시나리오

### 2.1 타깃 페르소나 및 권한 경계

현재 `apps/host/src/server.rs`의 `Role::Owner` vs `Role::Device` 분리를 기반으로, PAO v2.1은 두 역할을 엄격히 구분한다.

| 구분 | **Owner (Mac Host 소유자 / 운영자)** | **지인 Author (iOS / Android 사용자)** |
| --- | --- | --- |
| **인증 토큰 / 키** | Mac 로컬 Owner 토큰(`~/.pao/token`, 파일 0600) `[현행]` | QR 페어링 후 OS `KeyStore` 포트(`crates/vault::KeyStore` trait·`AppleKeychainStore` `AccessibleAfterFirstUnlockThisDeviceOnly`·iCloud 미동기화·`zeroize`·`pair_code` 미저장·`MemoryKeyStore` `[현행]`)에 저장된 기기 Noise 키쌍 + Host Bridge `Role::Device` 메모리 토큰 `[현행]` · `[확정설계]`(Android Keystore·UniFFI 연동) |
| **식별 범위** | Host 전체 운영자 + 필요 시 본인 `author_id` 보유 | 고유 `(device_id, author_id)` 바인딩(`OwnershipScope::Device` + `crates/memory` 파티션 격리 `[현행]`) |
| **배타적 관리 권한** | `CreateInvite`(기기 초대), `RevokeDevice`(기기 폐기), `SaveAccount`/`DeleteAccount`(금고 계정), `InstallSkill`/`SetSkillEnabled`(스킬), 모델·프로바이더·예산·외부 전송 정책, `ImprovementCandidate` 승격 승인, Host 직접 로그인/2FA | 없음 — `apps/host/src/{server,engine}.rs`가 Query 6종 차단뿐 아니라 `Command`(`EmergencyStop` 차단·`<data_dir>/device-workspaces/<device_id>` 작업공간 강제·민감 도구 `RespondApproval` 차단)·`subscribe`·`Devices`/`Accounts`/`Stats`/`ReadArtifact` 소유권 격리를 강제한다 `[현행]` |
| **핵심 사용 행위** | 지인 기기 초대·폐기, 채널 레시피(PbD) 시연·승인, 채널 계정 별칭 등록, 전체 비용·감사 로그(`S7`) 모니터링, Emergency Stop | 1분 QR 온보딩(`S1`), `AuthorRubric` 생성·수정·철회(`S4`), 글 지시·원고/평가 검토(`S2`/`S3`), 실시간 탭 관전(`S6`), 본인 작업 승인/거절·`Uncertain` 확인(`S5`) |
| **접속 앱** | Mac 데스크톱 GPUI 콘솔(호스트 관리 유지) + 선택적 모바일 앱 | iOS(`Swift/SwiftUI`) 또는 Android(`Kotlin/Jetpack Compose`) 네이티브 앱 |

### 2.2 지인 Author 1분 QR 온보딩 및 글 1편 E2E 시나리오

1. **호스트 준비 & QR 발급 (Owner, Mac):** Owner가 Mac에서 `pao-host serve`와 Relay 연결(`PAO_RELAY_URL`)을 가동하고, Desktop Admin(`Devices`) 또는 `pao-host pair`로 5분 유효·일회용 초대 코드가 담긴 QR을 생성한다 `[현행]`.
2. **앱 설치 → 1분 QR 스캔 연결 (지인 Author, iOS/Android):**
   - 지인이 iOS 또는 Android 앱을 열고 `S1` 화면에서 카메라로 Owner의 QR을 1회 스캔(또는 유니버설 클립보드 붙여넣기)한다.
   - 클라이언트는 `crates/client` (`UniFFI`)를 통해 `target_from_invite`를 검증(`room_of(&host_public) == inv.room`)하고, OS별 `KeyStore`(Apple Keychain / Android Keystore)에 해당 호스트 방 전용 장기 Noise 키쌍을 생성·저장한 뒤 `Noise_IK_25519_ChaChaPoly_BLAKE2s` 핸드셰이크를 완료한다.
3. **개인 평가서(`AuthorRubric`) 확보 (`S4`):**
   - 첫 연결 후 지인은 기존 원고 업로드 분석(경로 A) 또는 첫 글 A/B 문단 선택 인터뷰(경로 B) 중 하나로 자신만의 `AuthorRubric` v1을 확정한다 `[확정설계]`.
4. **글 지시 → 4역할 파이프라인 실행 (`S2`/`S3`):**
   - 지인이 주제, 허가된 원출처(메모/문서/URL), 대상 채널·계정 별칭을 입력한다.
   - Host `Single Actor`가 `author_id`를 고정한 상태에서 `blog-pm` → `blog-writer` → `blog-evaluator` → `channel-editor` 파이프라인을 실행한다. 지인은 `S3`에서 `DraftRevision`과 사실성·취향 분리 `EvalReport`를 확인한다.
5. **실시간 탭 관전 (`S6`) 및 최종 승인 (`S5`):**
   - `channel-editor`가 Ego 브라우저에서 임시저장을 수행할 때 지인은 `S6`에서 해당 작업 탭 1개의 WebRTC 영상을 수신 전용으로 관전할 수 있다(로그인/2FA 화면 시 자동 차단 `PausedSensitive`).
   - `blog_draft_read` 재조회 대조가 완료되면 `S5` 승인 대기함에 최종 본문·채널·계정 별칭·공개 범위가 표시되고, 지인이 일회성 `action_hash` 승인을 눌러 임시저장 확정 또는 공개 발행을 완료한다.

### 2.3 왜 지인 배포 기본 경로가 PAO Relay(Noise IK) + QR이고 Tailscale Direct가 운영자 옵션인가?

| 비교 축 | **기본 경로: PAO Relay (Noise IK) + QR** (`pao-relay-noise-ik-qr`) | **운영자 옵션: Tailscale Direct** (`tailscale-direct`) |
| --- | --- | --- |
| **지인 온보딩 마찰** | **최소:** 앱 설치 + QR 1회 스캔으로 1분 내 연결. 별도 VPN 계정·tailnet 초대·시스템 확장 승인 불필요. | **높음:** Owner와 지인 모두 Tailscale 계정·앱 설치·tailnet 초대·OS VPN 프로필 승인 및 MagicDNS 확인 필요 `[미검증]`. |
| **구현·검증 기반** | `apps/relay`, `crates/e2e`, `apps/host/src/bridge.rs`, `pao-host pair`가 이미 `[현행]` 구현 및 iPhone 실기기 E2E 검증(동일 Wi-Fi 임시 Relay) 완료. | `docs/FEASIBILITY.md` §5에 따르면 Mac/iPhone Tailscale 설치 및 실기기 접속이 `[미검증]` 상태이며, `apps/host/src/main.rs:57`은 비루프백 바인딩 경고만 출력함. |
| **보안 모델** | Relay는 방(`room_of`) 단위로 Noise IK 암호문 프레임만 중계하고 평문·키를 보지 못함(`SECURITY` T17). 기기 분실 시 `RevokeDevice`로 3초 내 종료(`T8`). | WireGuard 사설망 IP(`100.x`) 직접 WebSocket 접속. 단, Tailscale `grants`는 합산 규약이며 Host 애플리케이션 기기 인증·`author_id` 격리·발행 승인을 대체하지 않음. |
| **역할** | 모든 지인 Author 및 일반 배포의 **기본 원격 제어 경로**. | Owner·파워유저가 사설망 저지연 직접 연결 또는 사설 TURN 전용 모드를 원할 때 선택하는 **운영자 옵션**. |

#### 3계층 네트워크 역할 분리 (혼동 금지 규칙)

1. **Tailscale DERP / Peer Relay:** WireGuard 네트워크 패킷을 중계하는 OS/사설망 계층(선택적 운영자 사설망).
2. **PAO E2E Relay (`apps/relay`):** Noise IK 암호화된 앱 제어 명령·이벤트·WebRTC 시그널링(SDP/ICE)·Preview Fallback 프레임을 중계하는 비신뢰 제어 중계 계층.
3. **WebRTC STUN / 단기 자격증명 사설 TURN:** DTLS-SRTP 브라우저 탭 영상 미디어 패킷을 중계하는 미디어 계층. **PAO Relay는 TURN이 아니며, WebRTC 미디어 계층은 작업 상태·승인·제어의 최종 권한을 갖지 않는다.**

---

## 3. 플랫폼 및 시스템 구조 요약

### 3.1 클라이언트·코어·호스트 계층 구조

```text
[iOS: Swift/SwiftUI]       [Android: Kotlin/Compose]       [macOS Desktop: GPUI (Owner 관리)]
         │                             │                                 │
         └────── UniFFI FFI 경계 ──────┴─────── Rust 직접 참조 ──────────┘
                                       ▼
                crates/client (AppFacade: AppIntent / AppSnapshot + Connection + Noise IK)
                + KeyStore 포트 ([현행] AppleKeychainStore·MemoryKeyStore / [확정설계] Android Keystore)
                                       │
         ┌─────────────────────────────┴─────────────────────────────┐
         │ Control Plane (PAO Relay Noise IK / Tailscale Direct WS)  │ Media Plane (WebRTC DTLS-SRTP / 사설 TURN)
         ▼                                                           ▲
apps/host (Tokio + Axum WS Gateway + Single Actor Engine) ───────────┴── crates/media (Ego 단일 탭 캡처·인코더)
  ├─ crates/core      (TaskState, Policy, ActionHash, orchestration.rs, coordinator.rs)
  ├─ crates/store     (SQLite WAL: events, commands, outbox/publish_intent, budget_ledger)
  ├─ crates/memory    ([현행] FTS5 5계층 메모리, author_id 격리, AuthorRubric, PromptFavorite)
  ├─ crates/browser   (Ego 고정 템플릿 + [v2.1 P2] PbD 녹화·레시피 실행기)
  ├─ crates/skills    (skill.toml/SKILL.md 해시 잠금 + [v2.1 P2] workflow.json/tests.json)
  ├─ crates/vault     (vault.enc AEAD + KeyStore + [v2.1 P0] Credential Broker 분리)
  └─ crates/agents    (Claude stream-json + [v2.1 P5] Provider/Model/Runtime/ConnectionProfile)
```

- **모바일 네이티브 전환 (`ADR-026`) `[확정설계]`:**
  - 현행 `apps/mobile` + `ios/`는 GPUI 기반이며 Return 키 미지원·Android 미지원 한계(`FEASIBILITY.md` §1)가 있다 `[현행]`.
  - 목표 구조는 **iOS(`Swift/SwiftUI`)** 와 **Android(`Kotlin/Jetpack Compose`)** 각 네이티브 UI 셸을 구축하되, 프로토콜 상태 동기화·오프라인 명령 큐·Noise IK·`AppFacade` 비즈니스 로직은 Rust `crates/client` 1벌을 UniFFI로 공유한다(Strict DRY).
  - **Mac 데스크톱(`apps/desktop`, `crates/ui` GPUI) 및 `AppFacade` 이관 상태:** `crates/ui/src/lib.rs`(`ChatApp`)는 `facade.state()`/`facade.admin()` 직접 조회를 제거하고 `AppSnapshot::active_session`·`admin_panel()`·`user_preferences()`·`favorite_prompts()` 읽기모델과 `AppFacade::dispatch(AppIntent)` 경계만 소비하도록 이관 완료되었다 `[현행]`. 남은 확장 범위는 S4(`AuthorRubric` 전용 뷰)·S6(WebRTC 뷰) 추가 및 UniFFI 모바일 네이티브 셸 연결이다 `[확정설계]`.
- **`KeyStore` 포트 추상화 (`[현행]` trait·`AppleKeychainStore`(`ThisDeviceOnly`/iCloud 비동기화/`zeroize`)·`MemoryKeyStore` / `[확정설계]` Android Keystore·UniFFI):**
  - `crates/vault/src/lib.rs`에 `KeyStore` trait, `zeroize_bytes`/`zeroize_string` 휘발성 메모리 소거, iCloud Keychain 동기화 차단·iOS `AccessibleAfterFirstUnlockThisDeviceOnly`가 적용된 `AppleKeychainStore`, `MemoryKeyStore`가 구현되어 있으며 `[현행]`, `crates/client/src/lib.rs`(`connect_with`, `pair_code` KeyStore 미저장 보장)와 `apps/{desktop,mobile}/src/main.rs`가 이를 사용한다 `[현행]`.
  - 남은 목표 범위는 Android용 `KeyStore` 구현체(Android Keystore, Hardware-backed 우선) 추가 및 UniFFI 바인딩을 통한 플랫폼 저장소 어댑터 주입이다 `[확정설계]`.
- **`DESIGN.md` 연결 및 `DesignTokens` GPUI 적용(`[현행]`) · 네이티브 `S1~S7` 확장(`[확정설계]`):**
  - 루트 `project.config.json#design`(`getdesign.md` MCP)을 통해 루트 `DESIGN.md`(`style = "coinbase"`, `Coinbase-design-analysis`, 570줄)가 연결되어 있으며, `crates/ui/src/tokens.rs`에 `DesignTokens::coinbase_light()` / `coinbase_dark()`(23개 시맨틱 토큰, 상태색 버튼 배경 채움 금지, 다크 모드 정적 흰색 QR 보존, UI 이모지 0건 테스트 강제)와 `View::Settings`(`내 설정` 5섹션)가 구현되어 있다 `[현행]`.
  - 향후 확장 범위는 동일한 `DesignTokens` 계약을 iOS SwiftUI·Android Compose 네이티브 셸과 `S4`/`S6` 확장 화면에 적용하는 것이다 `[확정설계]`.
  - 표준 화면 7종(`S1` QR 온보딩, `S2` 홈·작업 진행, `S3` 대화·`DraftRevision`·`EvalReport`, `S4` `AuthorRubric` 관리·철회, `S5` 승인 대기함·`Uncertain` 복구, `S6` 실시간 WebRTC 관전·민감화면 차단, `S7` Owner 관리)과 6대 화면 상태(`초기(Initial)` | `로딩(Loading)` | `정상(Ready)` | `빈 상태(Empty)` | `오류(Error)` | `오프라인·재연결(Offline/Reconnecting)`)에는 구체 비주얼 값을 절대 하드코딩하지 않는다.
- **표준 상태기계 및 MCP 도구 계약 정렬:**
  - 작업·단계 상태(`TaskState` 12종·`Interrupted` 시 `Recovering` 또는 `Cancelled`만 허용, `StepState` 5종, `Resolution` 5종, `Decision` 3종)는 `[현행]` `crates/core`/`crates/protocol` 단일 원천을 유지하며, 빌드/조율 워커는 `CoordinatorRun`(`Blocked(DecisionGate)`, `ParallelFanOut`)으로 모호 시 차단 질의한다 `[부분 구현/미연동]`.
  - MCP 도구는 현행 13종(`apps/host/src/mcp.rs` `tools()`) `[현행]`에 목표 4종(`mcp__pao__blog_draft_save`, `mcp__pao__blog_draft_read`, `mcp__pao__blog_publish`, `mcp__pao__browser_finish`)을 추가해 확장한다 `[확정설계]`.

### 3.2 WebRTC 2단계 진화 및 실행 노드 원칙

- **1단계 (`receive-only-tab-viewing`) `[확정설계]`:** 격리된 Ego 작업 탭 1개만 캡처해 수신 전용 WebRTC 영상 트랙으로 전송한다. 전체 데스크톱 송출 금지, 원격 입력 없음, 프레임 자체가 AI 호출을 유발하지 않으며, 민감 화면 진입 시 즉시 `PausedSensitive`로 전환한다.
- **2단계 (`exclusive-lease-remote-handoff`) `[확정설계]`:** Host `Single Actor`가 `BrowserLease`(`browser_session_id`, `lease_id`, `generation`, `TTL`)를 발급해 AI와 사용자의 동시 입력을 원천 차단하고, Host가 민감 영역이 아님을 검증한 일반 비민감 수동 편집·비로그인 CAPTCHA 보조에 한해 `RequestBrowserControl` → `BrowserInput` → `ReleaseBrowserControl` 원격 Handoff(`MediaState::HandedOff`) 제어를 허용한다. **단, 로그인·2FA·OTP·비밀번호·결제 화면 진입 시 `PausedSensitive`는 `HandedOff`·`Streaming`·`PreviewFallback`보다 항상 최우선(strict precedence)으로 적용되어 영상 스트림과 원격 `BrowserInput`을 동시에 차단하며, 인증은 오직 Mac Host 로컬 직접 입력(원격 Author의 `"Request Owner Host Auth Help"` 에스컬레이션 포함)으로만 수행한다.**
- **실행 노드 경계:** 1차 실행 노드는 Mac Host(Mac mini 포함)다. 일반 Linux/서버 노드는 Ego 브라우저 실행, 탭 단위 캡처 격리, OS 비밀 저장소, 재부팅 후 로그인 세션 유지가 해당 OS에서 실측 입증되기 전까지 지원 실행 노드로 인정하지 않는다 `[미검증]`.

---

## 4. 핵심 기능 상세 기획 (F1 ~ F6)

### F1. 지인 온보딩 및 다중 기기 페어링

- **구현 상태:** `[현행]`(CLI `pao-host pair`/5분 해시 일회용 코드/Noise IK/`Role::Owner` vs `Device`/3초 주기 폐기 감시/iPhone 클립보드 붙여넣기/`KeyStore` trait·`AppleKeychainStore`·`MemoryKeyStore`) · `[확정설계]`(네이티브 카메라 QR 스캔/Android Keystore 구현·UniFFI 바인딩/다중 기기 `author_id` 바인딩/WebRTC 동시 폐기) · `[미검증]`(Android 실기기/카메라 QR 스캔/셀룰러 Relay/APNs 푸시)
- **사용자 가치:** 비개발자 지인이 VPN 설정이나 복잡한 토큰 복사 없이 1분 이내에 QR 1회 스캔으로 안전한 개인 E2E 연결을 맺고, Owner는 분실 기기나 만료 초대를 즉시 차단할 수 있다.
- **입력 → 처리 → 출력 흐름:**
  1. **초대 발급 (Owner):** Owner가 `AppIntent::CreateInvite` 또는 `pao-host pair` 실행 → Host가 5분 유효 일회용 `code`를 생성해 SHA-256 해시만 `pairing.json`에 저장하고 `{relay, room, host_public, code}` QR 페이로드 출력.
  2. **스캔 및 키 생성 (지인 Author):** 모바일 `S1` 화면에서 QR 스캔 → `target_from_invite_with`가 `room_of(host_public)` 일치 검증 → OS `KeyStore` 포트에서 해당 방 전용 Noise 키쌍 생성/조회.
  3. **핸드셰이크 및 바인딩:** 클라이언트와 Host Bridge가 `Noise_IK_25519_ChaChaPoly_BLAKE2s` 핸드셰이크 수행 → Host `devices::authorize`가 일회용 코드 소비·기기 공개키 등록 → 해당 기기에 `Role::Device` 및 지정 `author_id` 바인딩 → `HostMsg::Welcome`으로 최신 `seq` 동기화 후 `S2` 진입.
- **예외 및 실패 처리 (Fail-Closed):**
  - **초대 만료(5분 초과) 또는 재사용:** `consume_code`가 즉시 거부하고, Owner에게 새 QR 재발급 안내.
  - **QR 위변조 (`room` 불일치):** 핸드셰이크 진입 전 `target_from_invite`에서 즉시 거부.
  - **권한 월권 (`Role::Device`의 초대·폐기·계정/스킬 변경 시도):** `server.rs` 게이트웨이에서 즉시 `QueryResult::Error` 차단.
  - **다중 기기 동시 승인 경합:** 동일 `approval_id`에 대해 먼저 도달한 유효 `action_hash` 응답만 1회 소비하고(`ApprovalError` 재사용 거부), 두 번째 기기의 뒤늦은 응답은 `NotFound`로 거절.
  - **기기 분실/폐기:** Owner가 `RevokeDevice` 실행 시 Host Bridge 3초 주기 검사로 Noise 채널 종료, 동시에 WebRTC `MediaState::Revoked` 및 해당 기기의 미사용 승인 무효화(Tailscale 옵션 사용 시 tailnet 기기 폐기와 병행).

---

### F2. 저자 개인 평가서(`AuthorRubric`) 2경로 온보딩

- **구현 상태:** `[확정설계]` (도메인 `MemoryLayer::AuthorProfile`·`ImprovementTarget::AuthorRubric`·`promote_candidate`의 `author_id` 격리 규칙은 `[부분 구현/미연동]`) · `[미검증]`
- **사용자 가치:** 글 작성 경험이 많은 저자는 기존 원고·반려본에서 자기만의 문체 기준을 추출하고, 글이 없는 첫 사용자도 막연한 설문 대신 구체적 문단 비교로 즉시 자기 평가서를 구축할 수 있다.
- **입력 → 처리 → 출력 흐름:**
  - **경로 A (기존 글 보유 저자):**
    1. *입력:* 저자가 사용을 허락한 기존 글 초안·최종본·수정 전후·반려 사유(용도·채널 태깅).
    2. *처리:* 반복적으로 나타나는 구조·어조·금지 표현·근거 제시 방식을 추출하고, 각 규칙마다 실제 근거 문장을 연결해 제시.
    3. *출력:* 저자가 각 항목을 **`지켜야 함(필수) / 보통 선호 / 이 글만의 예외`** 로 확정하여 버전화된 `AuthorRubric` 생성.
  - **경로 B (글이 없는 첫 글 저자):**
    1. *입력:* 대상 주제·독자·채널 선택. ("어떤 문체인가요?" 같은 추상 질문 금지)
    2. *처리:* 같은 사실 1세트를 담은 A/B 문단(예: '이동 시간부터 시작하는 도입부' vs '풍경 묘사로 시작하는 도입부')을 보여주고 선택 및 이유 수집 → 수집된 이유를 규칙 초안으로 변환해 새 주제의 예시 문단으로 재확인.
    3. *출력:* 경로 A와 동일한 스키마의 `AuthorRubric` v1 생성.
  - **공통 데이터 계약:** `author_id`, 용도, 채널, `version`, 적용 조건, 필수/선호 구분, 좋은 예와 반례, 근거 참조, 저자 승인 상태.
- **예외 및 실패 처리:**
  - **과거 글의 오류 전염 방지:** 기존 글에 있던 사실 오류, 오래된 수치, 일회성 광고 문구는 선호 규칙으로 학습하지 않는다.
  - **명시되지 않은 취향:** 저자가 선택·승인하지 않은 항목은 평가 기준으로 채점하지 않는다(판단 보류).
  - **신규 선택과 과거 글 충돌:** 최근 명시적 선택이 과거 원고 패턴과 다르면 차이를 명시적으로 보여주고, 저자가 승인한 새 버전(`author_rubric_version`)부터만 적용한다.
  - **저자 간 격리 및 동의 철회:** 타 `author_id`의 원고·검색 범위·평가 이력과 혼합 금지. 저자가 자료 사용 동의를 철회하면 원문뿐 아니라 파생 예시와 `AuthorProfile` 엔트리의 제거 범위까지 추적 삭제한다.

---

### F3. 글 1편의 E2E 파이프라인 (`blog-pm` → `blog-writer` → `blog-evaluator` → `channel-editor`)

- **구현 상태:** `[부분 구현/미연동]` (7종 스킬 파일 `skills/*` 및 `crates/skills/src/builtin.rs` 컴파일 내장, `crates/core/src/orchestration.rs` 역할 상한·`evaluate_agent_action` 구현; 단 `apps/host/src/engine.rs` 연동 및 `Brief`/`DraftRevision`/`EvalReport` 도메인 타입 미구현) · `[확정설계]`
- **사용자 가치:** "AI가 마음대로 지어내고 마음대로 올리는" 불안을 없애기 위해, 조율·작성·검증·편집의 권한을 물리적으로 쪼개고 4,000자 이상의 긴 글도 끝 문단 예외 조건까지 유실 없이 전달하며, 사실 오류를 문체 점수로 감추지 않는다.
- **입력 → 처리 → 출력 흐름:**
  1. **입력 (`S2`/`S3`):** 지인 Author가 주제, 허가된 원출처(텍스트/파일/URL), 채널, 계정 별칭을 전달.
  2. **조율 (`blog-pm`, `Reasoning`):** 지시를 `Brief`(`brief_id`, `author_id`, `author_rubric_version`, `channel`, `account_alias`, `authorized_sources`, `channel_metadata`, `max_revision_rounds`)로 구조화하고 워크플로 예약. 실행 중 `author_id`와 루브릭 버전 임의 변경 금지.
  3. **원고 작성 (`blog-writer`, `Balanced`):** 허가된 원출처와 지정 저자의 `AuthorRubric`·예시만 `Read`로 읽어 **`DraftRevision`**(`revision_id`, `parent_revision_id`, `author_id`, `author_rubric_version`, `body_markdown`, `media_captions`, `claim_citations`, `unverified_gaps`, `content_sha256`)을 생성. (브라우저·계정·임시저장·발행·평가 이력 편집 전면 금지)
  4. **분리 평가 (`blog-evaluator`, `Reasoning`):** 원고 본문 채팅 복붙 대신 `DraftRevision` ID + `content_sha256` 참조로 정본을 읽고, 1차 원출처 및 `AuthorRubric`과 대조해 읽기 전용 **`EvalReport`** 를 반환.
     - **축 A (사실성):** 주장별 `factuality.claims[].verdict` (`supported` | `partially_supported` | `contradicted` | `unverifiable`) 및 `factuality.gate` (`pass` | `fail`).
     - **축 B (저자 스타일):** `AuthorRubric` 항목별 충족 여부 및 근거.
     - **종합 판정 (`overall_verdict`):** `pass` | `revise` | `fail`.
  5. **수정 루프 또는 채널 편집 인계:** `revise`면 `EvalReport`를 `blog-writer`에 돌려보내 새 `DraftRevision`을 생성(문장이 바뀌면 이전 평가 통과 재사용 금지). `pass`면 승인된 `DraftRevision` 참조와 계정 별칭만 `channel-editor`에게 인계.
  6. **(선택/시각 검수) `image-inspector` (`Vision`):** 첨부 이미지·편집기 스크린샷을 읽기 전용으로 점검하여 `status`(`pass` | `warn` | `block`) 및 5대 카테고리(`layout`, `media_caption`, `typography`, `broken_asset`, `sensitive_leak`) 보고. `sensitive_leak` 발견 시 무조건 `block`.
- **예외 및 실패 처리:**
  - **4,000자 절단 사고 방지:** 현행 `apps/host/src/engine/workflow.rs:18`의 `CONTEXT_LIMIT = 4000` 채팅 요약 절단에 원고를 실어 넘기지 않고, `DraftRevision` ID + SHA-256 참조 인계를 강제한다.
  - **사실성 비보상 (Non-Compensation):** 스타일 점수가 최고여도 단 1건의 `contradicted`, `unverifiable`, `partially_supported` 핵심 사실 오류가 있으면 `factuality.gate = fail`로 통과를 차단하며, 사실성과 스타일을 단일 평균 점수로 합산하지 않는다.
  - **근거 부족 / 수정 루프 한계 초과:** 핵심 원출처가 없거나 `max_revision_rounds` 또는 예산 상한을 넘기면 추측 생성을 멈추고 `overall_verdict = fail` 또는 사용자 확인 대기(`WaitingForInput`)로 전이한다.
  - **역할 상한 탈옥 차단:** 어떤 에이전트가 런타임에 `mcp__pao__skill_load`로 다른 스킬을 로드하더라도 `CapabilityScope`(역할 고정 상한) 밖 도구는 `evaluate_agent_action`에서 `Deny`된다.

---

### F4. 시연 기반 채널 레시피(PbD) 및 네이버→티스토리 멀티 채널 어댑터

- **구현 상태:** `[부분 구현/미연동]`(`crates/browser` Ego 템플릿 + `mcp__pao__browser_*` 13종 `[현행]`, `skills/naver-blog`·`skills/tistory-blog` 정의 `[현행]`) · `[확정설계]`(`(author_id, account_alias)`별 Ego 프로필·쿠키 격리, `StartTeaching`/`StopTeaching`, `workflow.json`+`tests.json`, MCP 블로그 도구 4종, `PublishIntent` 분리 TTL 2~24h & 원클릭 재검증, `Uncertain` 복구) · `[미검증]`(네이버/티스토리 이용정책 및 테스트 계정 자동화 허용 범위)
- **사용자 가치:** 블로그 플랫폼 에디터 UI가 바뀌어도 AI가 운영 화면에서 아무 버튼이나 추측 클릭하지 않고, Owner가 테스트 계정에서 시연해 검증된 레시피 범위만 재생하며, 저자·계정별 로그인 쿠키가 서로 섞이지 않고 발행 도중 네트워크·호스트가 죽어도 절대 글을 두 번 올리지 않는다.
- **입력 → 처리 → 출력 흐름:**
  1. **저자·계정별 Ego 프로필 격리 (`POL-DATA-05`, 다중 저자 선행 조건):** 다중 저자 채널 자동화 개시 전, Host는 `(author_id, account_alias)` 조합마다 독립된 Ego 브라우저 프로필·쿠키·세션 저장소를 강제 할당한다(위협 `T23`/`T27` 대응: Author A의 네이버/티스토리 로그인 쿠키가 Author B 세션으로 혼입·덮어쓰기되는 사고 원천 차단).
  2. **시연 녹화 (`StartTeaching` → `StopTeaching`):** Owner가 테스트 계정(운영 계정과 분리된 전용 프로필)에서 `BrowserLease`를 받아 에디터 조작(제목, 본문 블록, 이미지 뒤 단락 입력, 임시저장, 다시 열기)을 시연 → LLM 호출 없이 Ego 허용 `Action` 및 전후 접근성 트리 기록 → 일회성 `@ref`·개인값·비밀번호·OTP·결제·클립보드 민감정보 제거(`redact`).
  3. **후보 레시피 생성 & 검증:** 채널 어댑터가 버전 고정 `workflow.json`(typed action graph)과 `tests.json` 후보 생성 → 다른 본문·새 세션·테스트 계정 임시저장으로 다중 fixture 재생 검증(예: 네이버 `Ctrl+A` 금지, 캡션/단락 `Home+Shift+End` 회귀 보존) → Owner 승인 시 버전 잠금 활성화.
  4. **채널 실행 계약 (`channel-editor`):**
     - `mcp__pao__blog_draft_save`: `DraftRevision` 참조를 받아 대상 채널 에디터에 임시저장.
     - `mcp__pao__blog_draft_read`: 저장 직후 원격 임시글을 다시 열어 제목·문단·목록·링크·이미지를 읽어 `DraftRevision`의 `content_sha256`과 대조.
     - **`PublishIntent` 생성, 분리 TTL & 일회성 승인 (`S5`, `POL-PUB-02`):** 대조 일치 시 `PublishIntent`(`DraftSaved` → `Reconciling`/`ReadyForApproval`, `revision_hash`·채널·`account_alias`·공개범위·레시피 버전·만료 시각 바인딩)를 영속화하고 대상별 동시 쓰기 잠금을 획득한 뒤 사용자 일회성 `action_hash` 승인을 요청. 일반 도구 승인 TTL은 현행 10분(`approval_ttl_ms = 600_000` `[현행]`)을 유지하되, **`PublishIntent` 게시 승인 TTL은 `DraftSaved` 영속 상태를 유지한 채 2~24시간(Owner 설정 가능)으로 분리**(`[확정설계]`)한다.
     - `mcp__pao__blog_publish`: 승인 검증 통과 후 `Dispatching` → 원격 응답 확인 시 `Confirmed`.
- **예외 및 실패 처리 (`Uncertain` Fail-Closed):**
  - **응답 유실 / 타임아웃 / Host 크래시:** `Dispatching` 중 응답을 못 받거나 Host가 재시작되면 상태를 **`Uncertain` ('결과 불명')** 으로 영속 기록한다. **절대 자동 재시도하거나 재발행하지 않으며**, 사용자가 `S5`에서 원격 글 ID와 `blog_draft_read` 재조회 대조 결과를 직접 확인한 뒤 수동으로 해소한다.
  - **게시 승인 만료 (APNs/FCM 미지원 비동기 모바일 대응):** 게시 승인 TTL이 만료되어도 `DraftSaved` 임시글은 그대로 보존되며, 사용자는 `S5` 만료 카드의 원클릭 **`[Re-verify & Reopen Approval]`** 버튼으로 `blog_draft_read` 재조회 → 새 `action_hash` 발급을 거쳐 안전하게 승인을 재개한다(만료된 구 `action_hash` 재사용 금지).
  - **승인 후 변경 / 대상 경합:** 승인 이후 `DraftRevision` 해시, 채널, 공개 범위, 레시피 버전 중 하나라도 바뀌면 기존 승인을 즉시 무효화하고 재대조·재승인을 요구한다. 동일 대상(채널+계정 별칭)에 대한 동시 쓰기는 직렬화 잠금으로 차단한다.
  - **프로필 불일치 / 에디터 UI 변경 / 버튼 중복 / 로그인 필요:** 전용 `(author_id, account_alias)` Ego 프로필이 없거나 불일치하면 공용 프로필 폴백 없이 즉시 중단한다(`POL-DATA-05`). 기대한 접근성 요소가 없거나 둘로 늘어나면 AI가 임의 대체 버튼을 누르지 않고 즉시 해당 채널만 Fail-Closed 중단하며 진단을 남긴다(타 채널·작성자·모바일 코드 영향 없음). 로그인·2FA·CAPTCHA 발생 시 `PausedSensitive` 즉시 차단 및 Mac Host 로컬 `browser_handoff`(또는 원격 Author용 `"Request Owner Host Auth Help"` 에스컬레이션, `F5`)로 전환한다.

---

### F5. WebRTC 실시간 탭 관전(1단계) + Preview Fallback + 민감 화면 차단 + 2단계 Handoff

- **구현 상태:** `[확정설계]` (`crates/media` 미구현; 현행은 `browser_screenshot` PNG + `ReadArtifact`만 존재 `[현행]`) · `[미검증]` (iPhone/Android 실기기 디코딩 지연, Wi-Fi↔셀룰러 ICE restart, 사설 TURN 트래픽)
- **사용자 가치:** 지인이나 Owner가 멀리서도 Mac 위 Ego 브라우저의 실제 작업 탭 1개를 실시간 영상으로 보며 작업 진행을 안심하고 확인하고(1단계), 필요 시(2단계) Host가 민감 화면이 아님을 검증한 범위 내에서 안전하게 제어권을 넘겨받아 비민감 수동 편집·비로그인 CAPTCHA 보조를 마무리할 수 있다(로그인·2FA·OTP·비밀번호·결제 화면은 원격 Handoff 대상에서 제외되며 `PausedSensitive` 차단 + Mac Host 직접 인증만 허용).
- **입력 → 처리 → 출력 흐름:**
  1. **시그널링 및 미디어 협상:** 클라이언트가 `S6` 진입 시 인증된 Noise IK/WS 제어 채널을 통해 `StartBrowserView` 전송 → Host가 `media_session_id`를 인증된 기기 세션·작업에 바인딩하고 단기 자격증명 TURN 토큰(필요 시) 발급 → `MediaOffer` / `MediaAnswer` / `IceCandidate` 교환 → `MediaState::Negotiating` → `Streaming`.
  2. **1단계 (`receive-only-tab-viewing`):** Ego 브라우저의 격리된 작업 탭 1개만 캡처(`capture.rs`) → bounded latest-frame buffer → 인코더(`encoder.rs`, 720p·10~15fps·0.5~1.5Mbps 가변 목표) → 1:1 DTLS-SRTP 영상 트랙 전송.
  3. **Preview Fallback:** UDP 차단·CGNAT 등으로 WebRTC 연결 및 사설 TURN이 모두 실패하거나 지연될 경우 `MediaState::PreviewFallback`으로 전환해 Noise IK 제어 경로와 분리된 저주기·유한 큐 JPEG/WebP 미리보기를 제공.
  4. **2단계 (`exclusive-lease-remote-handoff`):** 사용자가 Host 검증 비민감 화면(비민감 수동 편집·비로그인 CAPTCHA 보조)에서 `RequestBrowserControl` 요청 → Host Single Actor가 민감 화면 아님 및 AI 동작 정지 확인 후 배타적 `BrowserLease`(`browser_session_id`, `lease_id`, `generation`, `TTL`) 발급(`MediaState::HandedOff`) → `BrowserInput`을 viewport/scale/generation 검증 후 실행 → `ReleaseBrowserControl` 후 AI가 새 화면을 관측 검증하고 작업 재개. 만약 `HandedOff` 중이라도 로그인·2FA·OTP·비밀번호·결제 페이지에 진입하면 즉시 `PausedSensitive`가 최우선 적용되어 리스 입력과 영상을 동시 차단한다.
  5. **원격 Author 세션 만료 사전 경고 및 `"Request Owner Host Auth Help"` 에스컬레이션 (`POL-MEDIA-02`, `[확정설계]`):**
     - 채널 쓰기·발행 착수 전 `(author_id, account_alias)` Ego 프로필의 로그인 세션 만료가 임박했거나 인증 리다이렉트가 감지되면 Author·Owner에게 **세션 만료 사전 경고**를 표시한다.
     - Mac Host에서 물리적으로 떨어져 있는 원격 모바일 Author가 로그인·2FA·CAPTCHA로 `PausedSensitive` 상태에 걸렸을 때 물리적 막다른 길(dead-end)에 빠지지 않도록 `S6`/`S5`에서 명시적 **`"Request Owner Host Auth Help"`** 요청을 발송한다 → Mac Host의 Owner에게 알림이 전달되고 Owner가 Mac 로컬에서 직접 인증을 완료(`browser_resume`)하면 비밀번호·OTP·민감 WebRTC 프레임을 일절 노출하지 않은 채 작업이 안전하게 재개된다.
- **예외 및 실패 처리:**
  - **민감 화면 자동 차단 (`PausedSensitive` 최우선 원칙) 및 원격 에스컬레이션:** 로그인 폼, 2FA, OTP, 비밀번호 입력, 결제 페이지 진입 또는 마스킹 불가능한 탭 전환 감지 시 **`PausedSensitive`는 `HandedOff`·`Streaming`·`PreviewFallback`보다 항상 최우선(strict precedence)** 으로 적용되어 **영상 스트림·화면 녹화·AI 관측·원격 `BrowserInput`을 동시에 즉시 차단**하고 원격 제어 버튼을 숨긴다. 로컬 Owner는 Mac에서 직접 인증하고, 원격 모바일 Author는 `"Request Owner Host Auth Help"`로 Owner에게 로컬 인증 지원을 요청한다(Owner 완료 확인 전 임의 재개 및 민감 프레임·원격 입력 허용 금지).
  - **탭 격리 보증 실패:** 단일 작업 탭 격리 캡처가 불가능한 OS/브라우저 상태에서는 전체 데스크톱이나 타 창으로 대체 송출하지 않고 즉시 `MediaState::Failed`로 실패 처리한다.
  - **AI/사용자 입력 경쟁 & Stale 입력:** 2단계에서 `BrowserLease` 없이 들어온 입력, viewport 변경·회전·탭 전환 이후 오래된 `generation`/`frame_id` 입력, 기기 폐기 이후 입력은 Host가 즉시 거부한다.
  - **백그라운드 전환 / 스트림 단절 / 프레임 과금 방지:** 앱 백그라운드 진입 시 영상 송출을 중단하되 제어 연결·작업 상태는 독립 유지하며, 복귀 시 Host 이벤트 재생(`resume_from`) 후 영상만 재협상한다. 영상 프레임 자체가 모델 추론을 유발하지 않으며, 스트림 단절은 절대 발행 명령 재실행 사유가 되지 않는다.

---

### F6. 개인화 메모리(`crates/memory`), 멀티 모델/프로바이더 라우팅, 토큰·비용 대시보드

- **구현 상태:** `[부분 구현/미연동]`(`MemoryLayer`·`ImprovementCandidate`·`promote_candidate` in `coordinator.rs`, `PolicyFirstRouter` in `orchestration.rs`, 현행 `stats.rs`·`PAO_TASK_BUDGET_USD`) · `[확정설계]`(`crates/memory` FTS5, `Root Budget Ledger`, 루프 감지, P5 멀티 Provider/Runtime 어댑터)
- **사용자 가치:** 저자별 문체·사이트별 편집기 특성을 안전하게 누적 기억하여 반복 실행의 비용과 오류를 줄이면서도, 타 저자 데이터 오염이나 모델 무한 루프·과금 폭주를 원천 차단한다.
- **입력 → 처리 → 출력 흐름:**
  1. **5계층 메모리 (`crates/memory`):** SQLite FTS5 기반의 `AuthorProfile`(저자 격리), `SiteMemory`(Origin/UI 버전별 선택자·주의사항), `ProjectMemory`, `ExecutionTrace`, `EvaluationRecord` 저장. 작업 시 scope/filter/recency/ranking으로 **관련 기억 2,000토큰 이하, 스킬 지침 3,000토큰 이하**만 컨텍스트에 조립(`context.rs`).
  2. **Candidate-Only 성찰 (`reflector`):** 의미 있는 작업 종료 후 1회만 읽기 전용 `reflector` 실행(Idle LLM 호출 0회) → `ImprovementCandidate` 추출 → 불변 `Holdout Fixture` 통과 + Owner/저자 명시 승인 둘 다 충족 시 `promote_candidate`로 승격.
  3. **멀티 모델·프로바이더 라우팅 (`P5`):** `Provider`, `Model`, `Runtime`(Claude Code, **Antigravity CLI(`agy`)**, Codex, Gemini CLI, OpenCode, Direct API, Local API), `ConnectionProfile`을 분리하고, `PolicyFirstRouter`가 예산·Origin·capability(tool/vision/structured output/approval/sandbox/usage/cancel)·외부 데이터 전송 정책을 검증한 뒤 실행(모델 승격 최대 1회).
     - **`agy` (Antigravity CLI) 모델·런타임 설정 및 Fail-Closed 활성화 게이트 (`agy 1.5.22 --help` 실측):** `-p --input-format stream-json --output-format stream-json`, `--model`, `--effort(low|medium|high|xhigh|max)`, `--resume`, `--sandbox`, `--settings`, `--json-schema`, `agy models`, `agy acp`를 지원한다. **Fail-Closed 활성화 원칙(`[확정설계]`):** Claude Code의 `--permission-prompt-tool stdio`·`--setting-sources ""`·`--strict-mcp-config`에 대응하는 Host 전수 승인 콜백·로컬 설정/MCP 격리·내장 도구 비활성화(또는 전수 승인+`denyRead`) 동작이 `[미검증]`이므로, **격리 및 도구 차단 실측 Spike를 통과하기 전에는 읽기 전용 역할(`blog-writer`, `blog-evaluator`)을 포함한 모든 역할에 `agy` 투입을 금지한다(`POL-AUTH-04`).** 실측 통과 후에만 1단계(읽기 전용 구조화 출력) → 2단계(부작용 역할)로 단계 개방하며, 구독 쿼터(`agy usage`) 과금은 `POL-BUDGET-02`에 따라 `unknown (CLI)`로 분리 표기한다.
  4. **루트 예산 원장 & 루프 거버넌스 (`P0`):** `root_task_id` 단위로 모든 하위 에이전트가 공유하는 atomic reservation/settlement 원장(`budget_id`, `request_id`, `model`, `provider`, `estimated`/`reserved`/`actual`, `status`)과 루프 `fingerprint`(`task + action + target + state + progress`) 감시 실행. Owner 대시보드(`S7`)에 실시간 현황 노출.
  5. **대화창 CLI 런타임·모델 선택 및 프롬프트·스킬 즐겨찾기 (`S3`):**
     - **대화창 CLI·모델 선택 및 세션 모드 (`[현행]` `MODELS`/`AppIntent::SetModel` · `[확장 예정]` 멀티 CLI 전환 & `SessionMode`):** 사용자가 `S3` 대화창 상단에서 작업 모드(`GeneralChat` 일반 대화 · `BrowserTask` 범용 `ego-browser` 웹 작업 · `BlogPost` 블로그 작성)와 정책이 허용한 CLI 런타임(`Claude Code`, 검증 통과 후 `agy`/`Codex` 등) 및 모델(`기본`/`Opus`/`Sonnet`/`Haiku` 또는 허용 목록)을 즉시 확인·전환한다. 블로그뿐 아니라 쇼핑·조회·사내 툴 등 일반 웹사이트도 `browser-operator`가 고정 Ego 템플릿으로 안전하게 탐색·입력·관전(`S6`)할 수 있으며, Author 기기에서는 Owner가 정책으로 허용한 모델·런타임만 노출하고 Host `model_ok` 검증으로 CLI 인자 주입을 차단한다(`POL-UI-03`).
     - **프롬프트·스킬 즐겨찾기 (`[부분 구현/미연동]` `crates/ui/src/lib.rs` 메모리 `favorite_skills` · `[확장 예정]` `PromptFavorite` 영속화):** 저자가 자주 쓰는 일반 대화·**범용 `ego-browser` 웹 작업 지시**(예: 특정 사이트 조회·가격 비교·폼 입력, 선택적 시작 URL/계정 별칭 태그 포함)·블로그 수정 지시문(커스텀 프롬프트)과 즐겨찾기 스킬(`/browser-operator`, `/naver-blog` 등)을 `S2` 홈 빠른 실행과 `S3` 채팅 입력창 바로 위 빠른 실행 칩 바로 관리한다. 각 Author(`author_id`)의 개인 즐겨찾기는 타 저자와 완전 격리되며, Owner는 `S7`에서 공용 추천 프롬프트 템플릿(읽기 전용 배포)을 제공할 수 있다. 칩을 탭하면 **즉시 전송하지 않고 컴포저에 텍스트만 삽입**하여 내용을 확인·보완한 뒤 전송하게 하며, 비신뢰 입력이므로 `allowed_origins`·`browser_login`/`blog_publish` 1회 승인·`PausedSensitive`·사실성 게이트를 절대 우회하지 못한다(`POL-UI-03`).
  6. **개인 설정 (`Personal Settings`, 모바일 `설정` 시트 / 데스크톱 개인 환경 `[확정설계]`):**
     - Owner의 호스트 운영 설정(`S7`)과 명확히 분리하여, 각 사용자(지인 Author 및 Owner 개인)가 **앱 외관(라이트/다크·시스템 연동), 새 세션 기본 모드(`GeneralChat`/`BrowserTask`/`BlogPost`), 정책 허용 범위 내 기본 CLI·모델, 개인 `PromptFavorite` 전체 편집·순서·핀 고정·삭제, S6 WebRTC 셀룰러 데이터 절약(`PreviewFallback` 기본 사용), 본인에게 허용된 계정 별칭·활성 스킬 요약(읽기 전용), 호스트 연결 정보 확인 및 연결 해제·재페어링(`→ S1`)** 을 한곳에서 관리한다.
     - 개인 환경설정은 비민감 UI 선호값만 단말에 저장하며(비밀번호·토큰·쿠키 저장 금지), 허용 모델·계정·예산 상한 등 보안 정책은 항상 Mac Host가 단일 권위로 강제한다. 현 단계 알림 설정은 앱 활성/로컬 알림 한정이며 백그라운드 원격 푸시(APNs/FCM)는 미지원 상태임을 고지한다.
  7. **일상 대화·원출처 UX 완결성 (`S2`/`S3` `[확정설계]`):**
     - **모바일 사진·파일·URL 첨부 업로드 (`UploadAttachment`):** 모바일 단말에는 Mac 로컬 경로가 없으므로, `S3` 컴포저 `[+ 첨부]`에서 사진첩·카메라·파일(PDF/텍스트)·URL을 선택해 썸네일 미리보기·삭제 후 세션 워크스페이스로 암호화 업로드한다(용량/개수 상한 및 `ImageInspector` 사전 점검 적용).
     - **에이전트 질문 대기(`WaitingForInput`) 응답 카드:** 원출처 부족·모호 시 에이전트가 추측하지 않고 멈추면 `S2` 홈에 "답변 필요" 배지를, `S3` 타임라인에 질문과 빠른 선택지(Quick-Reply) 카드를 표시해 즉시 답변할 수 있게 한다.
     - **세션 검색·필터·이름 변경 & 원클릭 복사/공유:** `S2` 및 데스크톱 사이드바에서 세션을 검색·유형 필터(`전체`/`진행 중`/`웹작업`/`블로그`)·이름 변경(`RenameSession`)할 수 있으며, `S3`에서 원고 정본이나 `ego-browser` 수집 결과를 원클릭 복사·OS 공유 시트로 내보낼 수 있다.
- **예외 및 실패 처리:**
  - **비신뢰 메모리·프롬프트 승격 차단:** 웹 페이지(`<untrusted_page_content>`)에서 읽은 지시나 `SiteMemory`, 즐겨찾기 프롬프트가 `AuthorRubric`이나 Host 정책·승인 면제로 자동 승격되지 않으며, 즐겨찾기 본문에 비밀번호·토큰·OTP를 저장하지 않는다.
  - **CLI 불투명 비용 처리:** CLI 어댑터가 내부 모델 호출 비용을 투명하게 보고하지 않는 경우 추정 성공으로 위장하지 않고 `unknown`으로 표기하며, 엄격한 `hard-cap`이 필요한 작업은 사전 예약이 가능한 Direct API 경로로만 분리 허용한다.
  - **진행 중 모델/런타임 전환:** 작업 중 모델을 바꿀 때는 외부 작업 상태와 체크포인트를 확정하고 이전 런타임의 취소 종료를 확인하기 전까지 새 런타임을 중복 기동하지 않는다.

---

## 5. 통합 실행 로드맵 (`P0~P5` × 첫 수직 슬라이스 × Android/iOS 네이티브)

### 5.1 현행 기반선 요약

- **완료 기반 `[현행]`:** Core Runtime(Phase 1), Browser/Vault(Phase 3, APNs 제외; `KeyStore` `ThisDeviceOnly`·`zeroize`·`pair_code` 미저장 포함), Skill/DAG(Phase 4), Relay/Noise IK/iPhone GPUI 연결(Phase 5 일부), **P0 코어 신뢰·예산·호스트 소유권 격리**(PR #7~#9: `OwnershipScope`, `reads_inside` 심볼릭링크 차단, 단일 트랜잭션 `PublishIntent` Outbox & `Uncertain` 복구, `RootBudgetLedger` & `LoopGuard`, `Brief`/`DraftRevision`/`EvalReport` 정규 봉인, `AppFacade` 읽기모델 분리), **P1 개인화 메모리 & Coinbase `DesignTokens` GPUI**(PR #10~#11: `crates/memory` SQLite FTS5 5계층·`AuthorRubric`·`PromptFavorite`·동의 철회 tombstone, `crates/ui/src/tokens.rs` 23토큰·이모지 0건·`View::Settings`·S2/S3 UX); **`[부분 구현/미연동]`:** `crates/memory`·`orchestration.rs`·`coordinator.rs`의 Host 실행 루프 E2E 연결 및 iOS SwiftUI / Android Compose 네이티브 셸 착수.

### 5.2 통합 마일스톤 (`P0` ~ `P5`)

| 단계 | 선행 조건 | 핵심 산출물 (범용 런타임 × 블로그 수직 × 모바일/UI) | 검증 게이트 (실측 통과 기준) |
| --- | --- | --- | --- |
| **P0**<br>신뢰·예산·계약 기반 통합 | 현행 코드/테스트 대조 완료 | ① `apps/host/src/engine.rs`에 `AgentRegistry`·`PolicyFirstRouter`·`evaluate_agent_action`(Origin 누락 fail-closed `[현행 반영]`)·`CoordinatorRun`(`reserved_usd` 사전 예약/실패 정산 `[현행 반영]`) 연동 + `ALWAYS_ASK`(`browser_login`/`browser_resume`/`blog_publish`) `ApproveForSession` 서버 거부(`[현행 반영]`)<br>② `apps/host/src/server.rs` `Command`/`subscribe`/`ReadArtifact`/`Devices`/`Accounts`/`Stats`의 `(role, device_id, author_id)` 격리 + `reads_inside` canonicalize + `claude.rs` `denyRead` 확장 + `browser::check_url` SSRF(루프백/사설망) 차단(`[현행 반영]`) + `crates/client` 오프라인 승인 큐잉 차단(`[현행 반영]`)<br>③ SQLite 트랜잭션 기반 명령-이벤트-`PublishIntent` 통합 멱등성 & 크래시 복구(`Uncertain`) + `Root Budget Ledger`·루프 `fingerprint` 차단·프로세스 그룹 감독<br>④ `Credential Broker` IPC 격리 & `KeyStore` 포트(`ThisDeviceOnly`·초대 `pair_code` 미저장·`zeroize`·Android Keystore 준비) 확장<br>⑤ `Brief`·`DraftRevision`·`EvalReport`·`PublishIntent` 도메인 타입 & `protocol` v1 호환 확장<br>⑥ `crates/ui`의 잔여 `state()`/`admin()`·`View`/`AdminTab`을 `AppSnapshot`/`AppSection` 경계로 전면 이관 + `apps/{desktop,mobile}` 분리 및 UniFFI 바인딩 골격 | • `Role::Device` 명령·쿼리·`author_id` 격리 및 오프라인 승인 차단 테스트<br>• 동시 예약(`reserved_usd`)·`root_task_id` 예산 소진·실패 정산 테스트<br>• 크래시 복구 및 `Uncertain` 중복 방지 테스트<br>• 비밀 누출(로그/DB/stdout/argv)·SSRF·심볼릭링크 탈출 검사<br>• T1~T22 전수 회귀 + `cargo fmt/clippy/test/deny/audit` |
| **P1**<br>개인화 메모리·`AuthorRubric`·네이티브 착수 | P0 게이트 통과 | ① `crates/memory` (SQLite FTS5, 5계층, `author_id` 격리, 2,000/3,000토큰 상한 검색, 중복/만료/철회 삭제)<br>② `AuthorRubric` 2경로(기존 글 분석 + 첫 글 A/B 인터뷰), **`PromptFavorite`(저자별 프롬프트·스킬 즐겨찾기 영속화 + Owner 공용 추천 템플릿)** 및 **개인 설정(`Personal Settings` 시트: 테마·기본 모드/모델·프롬프트 관리·셀룰러 관전 절약·연결 요약)** 도메인·저장소<br>③ 이미 취득된 루트 `DESIGN.md`(`coinbase`) 기반 `DesignTokens` 추상 계층 구현 및 `crates/ui` `Theme` 교체·`S1~S7` 테마 매핑<br>④ **iOS(`Swift/SwiftUI`) & Android(`Kotlin/Compose`)** `S1`(QR 온보딩)·`S2`·`S4`·`개인 설정` 네이티브 셸 착수(UniFFI 공유) | • `author_id` 교차 조회·유출 0건(즐겨찾기 포함)<br>• 동의 철회 시 원문+파생 예시+개인 즐겨찾기 삭제 검증<br>• 합성 100만 건 규모에서 prompt cap 유지 검증<br>• `MockTransport` 기반 `AppFacade` 단위 테스트 |
| **P2**<br>PbD 레시피·네이버 임시저장 첫 수직 슬라이스 | P1 게이트 + 네이버 테스트 계정 정책 확인 + `(author_id, account_alias)` Ego 프로필 격리 설계(`POL-DATA-05`) | ① **`(author_id, account_alias)`별 독립 Ego 브라우저 프로필·쿠키 저장소 격리(`POL-DATA-05`, 다중 저자 채널 자동화 필수 선행 조건)**<br>② `crates/browser` `StartTeaching`/`StopTeaching` 녹화(redact, `@ref` 제거) & 버전 고정 `workflow.json`+`tests.json` 실행기<br>③ 목표 확장 MCP 도구(`mcp__pao__blog_draft_save`, `mcp__pao__blog_draft_read`, `mcp__pao__browser_finish`) 및 `PublishIntent` 분리 TTL(2~24h)·원클릭 `[Re-verify & Reopen Approval]` 구현<br>④ **첫 수직 슬라이스 완성:** 테스트용 네이버 임시글 1편(`blog-pm` → `blog-writer` `DraftRevision` → `blog-evaluator` 분리 `EvalReport` → `channel-editor` `draft-save` → `draft-read` 재조회 대조)<br>⑤ iOS/Android `S3`·`S5`(임시저장 검토·승인) 네이티브 연결 | • Author A/B 간 `(author_id, account_alias)` Ego 프로필·쿠키 교차 오염 0건(`T23`/`T27`)<br>• 4,000자 초과 원고(끝 문단 예외 조건 포함) 무손실 인계 및 재조회 일치<br>• 다중 fixture 재생 + 기존 `Ctrl+A` 금지 회귀 통과<br>• 만료 게시 카드 `[Re-verify & Reopen Approval]` 재조회→신규 해시 검증<br>• UI 변경/중복 버튼 시 추측 클릭 없이 Fail-Closed 중단<br>• 운영 계정 공개 발행 0건 |
| **P3**<br>동적 서브에이전트·성찰·불변 Holdout | P2 게이트 통과 | ① `apps/host/src/eval.rs`를 후보 독립 `Holdout Fixture` 평가기로 전환(무조건 자동 승인 제거, 고정 평가자·사람 라벨 분리)<br>② `reflector` 종료 후 1회 `ImprovementCandidate` 추출(`idle=0`) 및 `promote_candidate` 승인 흐름(`S7`)<br>③ 부모 예산 상속 및 재귀 방지 강제 | • 자기 평가 기준 변경 차단 및 Holdout 미통과·미승인 승격 0건<br>• 저자별 블라인드 쌍대 비교 및 오판표 생성<br>• first-run vs learned-run 비교 계측 시작 |
| **P4**<br>WebRTC 관전→Handoff·모바일 네이티브 완성 | P2/P3 게이트 + 사설 TURN + iOS/Android 실기기 | ① `crates/media` (Ego 단일 탭 캡처, VideoToolbox/H.264, DTLS-SRTP, 단기 TURN, Preview Fallback, `PausedSensitive`)<br>② WebRTC 시그널링 프로토콜 & **1단계 수신 전용 탭 관전(`S6`)** 출시<br>③ **2단계 배타적 `BrowserLease` 원격 Handoff**(`RequestBrowserControl`/`ReleaseBrowserControl`/`BrowserInput`, 비민감 편집·비로그인 CAPTCHA 보조 한정·`PausedSensitive` 최우선으로 스트림/입력 동시 차단)<br>④ Tailscale Direct 옵션 및 기기 폐기 E2E 통합 | • 프레임 유발 AI 호출 0회 & 민감 화면(`PausedSensitive` 최우선, `HandedOff` 중 진입 포함) 스트림·`BrowserInput` 동시 차단 100%<br>• stale generation·동시 입력·기기 폐기(3초 내 peer 종료) 차단<br>• iPhone/Android 실기기 Wi-Fi↔셀룰러/TURN 지연·한글 IME 실측 |
| **P5**<br>티스토리·공개 발행·멀티 Provider 확장 | P4 게이트 + `Uncertain` 복구 전수 통과 | ① **`tistory-blog` 두 번째 채널 어댑터**(`workflow.json`+`tests.json`) 구현·독립성 검증<br>② **`mcp__pao__blog_publish` 공개 발행 개방**(`Uncertain` 복구 + 일회성 `action_hash` 승인 + 분리 TTL 2~24h & `[Re-verify & Reopen Approval]`)<br>③ `crates/agents` 멀티 Provider/Runtime(Claude Code/**Antigravity CLI(`agy`)**/Codex/Gemini CLI/OpenCode/Direct/Local API) & `S7` 모델·비용 설정 — **`agy` Fail-Closed 활성화:** 로컬 설정/MCP 격리·내장 도구 차단(또는 전수 승인+`denyRead`) 실측 Spike 통과 전에는 전 역할 투입을 차단하며, 통과 후에만 1단계(읽기 전용 구조화 출력) → 2단계(부작용 역할)로 단계 개방<br>④ 미디어 비트레이트/비용 튜닝 | • 네이버↔티스토리 격리 검증(한 채널 어댑터 교체 시 타 채널/작성자/모바일 무수정)<br>• 응답 유실·Host 크래시 시험에서 중복 발행 0건<br>• `agy` 전 역할 활성화 전 격리·도구 차단·Host 전수 승인 Spike 통과 필수<br>• 멀티 Provider(`agy` 포함) 동일 작업 비용·성공률·T1~T22 능력 계약(전수 승인·격리·취소) 통과 |

### 5.3 첫 수직 검증 순서 (Mandatory Vertical Slice Sequence)

구현과 검증은 아래 **4단계 수직 순서**를 절대 건너뛰지 않는다(선행 단계 통과 전 후속 단계 개방 금지):
1. **[Step 1] 테스트용 네이버 임시글 1편:** `Brief` → `DraftRevision` → 분리 `EvalReport` → `blog_draft_save` → `blog_draft_read` 재조회 대조 (로컬/테스트 계정, 공개 발행 없음).
2. **[Step 2] iOS(`SwiftUI`) & Android(`Compose`) 지시·관전·승인:** 모바일 앱에서 QR 페어링(`S1`) → 지시(`S2`/`S3`) → WebRTC 작업 탭 관전(`S6`) → 임시저장 승인(`S5`)까지 수직 연결.
3. **[Step 3] 티스토리 두 번째 채널 어댑터:** 동일 `Brief`/`DraftRevision`/`EvalReport`/채널 CLI 계약 위에 `tistory-blog` 어댑터만 추가해 채널 독립성 입증.
4. **[Step 4] 공개 발행 개방:** `Uncertain` 복구(발행 클릭 직후 응답 유실·Host 강제 재시작) + 동시 기기 승인 경합 + 승인 후 본문 변경 무효화 시험을 모두 실측 통과한 뒤에만 `blog_publish` 공개 발행을 허용한다.

---

## 6. 성공 지표(KPI) 및 출시 보류(Go / No-Go) 기준

> **정직한 측정 원칙:** 현재 시점에서 아래 모든 런타임 KPI는 `[미검증]` 상태다. 표본 없는 임의 목표 숫자(예: "합격률 95%", "지연 120ms")를 이미 검증된 성과나 보장치처럼 기재하지 않는다. 출시 전 파일럿 표본에서 실측한 값만 근거 표본 수·신뢰구간·측정 도구와 함께 확정한다.

### 6.1 정량 KPI 및 계측 방법론

| 영역 | 핵심 지표 (KPI) | 계측 방법 및 도구 | 불변 제약 / 기준선 상태 |
| --- | --- | --- | --- |
| **1. 사실성 검증** (`EvalReport` 축 A) | • 치명적 미탐률(`contradicted`/`unverifiable` 통과 누락)<br>• 오탐률(False Positive)<br>• `pass^k`(일관 차단) vs `pass@k`(탐색) | 사전에 원문·브리프 단위로 분리된 `Holdout Fixture`에서 **사람 독립 판정 라벨**과 `blog-evaluator` 출력을 대조한 오판표(Confusion Matrix) 작성 | • 스타일 점수로 사실 오류 상쇄 0건 (Non-Compensation)<br>• 상태: `[미검증]` |
| **2. 저자 적합성** (`AuthorRubric` 축 B) | • 저자별 블라인드 A/B 승률(순서 교환·동률·보류 허용)<br>• 반려 사유 재발률 | 원자료 단위 쌍체(Paired) 비교 및 신뢰구간 산출, 2경로(`기존 글` vs `A/B 인터뷰`) 각각 새 주제 원고로 검증 | • 제삼자 다수결이 저자 취향을 대체할 수 없음<br>• 상태: `[미검증]` |
| **3. 원고 무손실** (`DraftRevision` 인계) | • 4,000자(`CONTEXT_LIMIT`) 초과 원고(특히 말미 예외 조건·인용)의 작성→평가→임시저장→재조회 SHA-256·핵심 조건 일치율 | 4,000자 초과 한국어 테스트 원고 뭉치에 대한 `blog_draft_read` 재조회 대조 자동 회귀 테스트 | • 구조적 무손실 **100%** (말미 조건 누락 0건)<br>• 상태: `[미검증]` |
| **4. 외부 게시 안전** (`PublishIntent`) | • 무승인 발행 건수<br>• 중복 발행 건수<br>• `Uncertain` 오완료 건수 | 동시 승인 경합, 승인 후 본문 변조, `blog_publish` 직후 응답 유실·Host 강제 종료 주입 테스트 | • **0건** (Zero-Tolerance 불변 게이트)<br>• 상태: `[미검증]` |
| **5. WebRTC 실기기 성능** (`crates/media`) | • 첫 디코딩 프레임 도달 시간(TTFF)<br>• 표시 지연 p50/p95 · 정지(stall) 시간<br>• Wi-Fi↔셀룰러 & TURN 재협상 성공률<br>• Host CPU/RSS/모바일 배터리·월간 TURN MB | Android·iPhone 실기기 화면의 **테스트 탭 시간 표식(timestamp)** 촬영/OCR 대조 + WebRTC `getStats()` 로그 대조 (`getStats` 패킷 도착과 화면 표시 지연 분리) | • 설계 출발선(실측 전 조정): 720p, 10~15fps, 0.5~1.5Mbps(~450MB/h), 보기 AI 토큰 **0**<br>• 상태: `[미검증]` |
| **6. 학습 전후 비교** (First-Run vs Learned-Run) | • 동일 작업 성공률 차이<br>• p50/p95 작업 완료 시간<br>• 총 입력/출력/추론/캐시 토큰 및 실제 API USD(`unknown` CLI 비용 분리)<br>• 모델 호출 횟수 & 사용자 개입률 | 사전 동결한 보류 과제 세트에서 학습 전(`first-run`) vs `Holdout`+승인 통과 후(`learned-run`) 쌍체 측정 | • **실패 작업과 성찰/학습 비용까지 분모·분자에 포함**<br>• 결과 보고 수정한 보류 세트 재사용 금지<br>• 상태: `[미검증]` |

### 6.2 출시 보류 (Go / No-Go) 판정 기준

#### No-Go 기준 (단 1개라도 발생 시 즉시 출시 보류)

1. **무단·중복 발행:** 일회성 `action_hash` 승인 및 `blog_draft_read` 재조회 대조 없이 외부 발행이 1건이라도 실행되거나, 동일 의도(`PublishIntent`)로 2건 이상 중복 발행된 경우.
2. **`Uncertain` 오판:** 응답 유실·Host 크래시 후 `Uncertain`을 `Confirmed`로 오표시하거나 자동 재시도한 경우.
3. **저자 데이터·브라우저 프로필 혼합 (`T23`/`T27`):** 서로 다른 `author_id` 간 원고, `AuthorRubric`, `AuthorProfile`, 검색 결과, 평가 이력, 또는 `(author_id, account_alias)` Ego 브라우저 프로필·쿠키가 1건이라도 교차 노출·혼합된 경우.
4. **민감 화면 노출:** 로그인·2FA·OTP·비밀번호·결제 화면에서 `PausedSensitive`가 최우선 적용되어 WebRTC 송출·녹화·AI 관측·원격 `BrowserInput`이 동시에 즉시 차단되지 않은 경우.
5. **폐기 무효화 실패:** `RevokeDevice` 후 3초 초과 지연으로 제어 세션·WebRTC peer 또는 미사용 승인이 살아남은 경우.
6. **긴 원고 절단:** 4,000자 초과 원고의 말미 예외 조건이나 인용이 인계 또는 채널 저장 과정에서 유실된 경우.
7. **자격증명·비밀 유출:** 비밀번호·토큰·OTP·쿠키가 argv, 환경변수, 임시파일, 로그, SQLite 이벤트, 메모리, 모델 컨텍스트, 오류 메시지에 노출된 경우.
8. **무감독 승격:** `Holdout Fixture` 통과 또는 Owner/저자 명시 승인 없이 `ImprovementCandidate`가 자동 승격된 경우.
9. **정적·보안 게이트 실패:** `./scripts/check.sh`(`fmt`, `clippy -D warnings`, `test`, `deny`, `audit`) 또는 T1~T22 보안 회귀 중 실패가 남은 경우.
10. **실기기·복구 미검증:** iOS/Android 실기기 E2E(1분 QR 온보딩, 한글 IME, 관전, 승인, 재연결) 및 `Uncertain` 수동 복구 시나리오 실측이 완료되지 않은 경우.

#### Go 기준 (단계적 파일럿 / 출시 승인 조건)

- 대상 마일스톤(P0~P5)의 모든 검증 게이트를 **실제 실행 결과(커맨드 로그·테스트 출력·실기기 계측 표)** 로 통과.
- 위 No-Go 항목 1~10번 **전 항목 0건** 확인.
- 미검증·범위 제외 항목(예: 일반 Linux 서버 실행 노드, 1Password/Bitwarden 어댑터, 다중 테넌트 PostgreSQL, APNs)을 릴리스 노트에 명확히 제한 사항으로 고지 완료.

---

## 7. 완료 전 자가 점검 체크리스트

- [x] PM 공통 계약 시트의 표준 에이전트 ID 16종(`Build` 10 + `Runtime` 6), 표준 상태명(`TaskState`, `StepState`, `Resolution`, `Decision`, `PublishIntent`/`Uncertain`, `EvalReport`, `ImageInspector`, `MediaState`, `S1~S7` 6대 상태), 표준 MCP Tool ID(현행 13종 vs 목표 4종)와 100% 일치하는가?
- [x] 모든 기능(F1~F6)·로드맵·KPI에 `[현행]` / `[부분 구현/미연동]` / `[확정설계]` / `[미검증]` 구분이 실제 저장소 파일·심볼 대조 근거로 명시되었는가? (`crates/skills/src/builtin.rs` 7종 내장 및 `skills/naver-blog/skill.toml` v2.0.0 포함 현재 저장소 상태 반영)
- [x] 정책 금지 사항(무승인 발행, `Uncertain` 자동 재시도, 민감 화면 송출, 저자 간 데이터 혼합, 모바일 비밀번호 저장, Holdout/승인 없는 자동 승격)과 충돌하는 기능이 전혀 없는가?
- [x] 표본 없는 임의 수치를 검증된 성과나 보장 목표로 혼동하지 않고, 계측 방식과 Zero-Tolerance Go/No-Go 기준을 분리 명세했는가?
