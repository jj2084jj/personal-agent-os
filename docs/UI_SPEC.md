# UI_SPEC — Personal Agent OS (PAO) 디자인 저결합 화면설계서

> **문서 지위:** PAO v2.1 범용 런타임 및 개인화 블로그 자동화 플랫폼의 통합 화면설계서(UI Specification).  
> **핵심 전제:** 비주얼 디자인은 `design-guide` 스킬(`project.config.json#design` → `getdesign.md` MCP → 루트 `DESIGN.md`)을 통해 독립적으로 주입·교체된다. 본 문서는 **디자인 시스템이 통째로 교체되어도 흔들리지 않는 정보구조(IA), `AppFacade`(`AppIntent`/`AppSnapshot`) 계약, S1~S7 화면 6대 상태 전이, 보안·접근성 불변 규칙**을 명세한다.  
> **현재 비주얼 디자인 상태:** **확정 (`coinbase` — 루트 `DESIGN.md` 연결 완료)** — `project.config.json`의 `design.style = "coinbase"` (`sourceUrl = "https://getdesign.md/coinbase/design-md"`) 및 루트 `DESIGN.md`(570줄)가 연결되어 있다. 구체 비주얼 값은 오직 제5장의 `DesignTokens` 매핑 표와 플랫폼 테마 계층에만 바인딩하며, IA·`AppFacade`·S1~S7 6대 상태 전이는 디자인 시스템과 완전히 분리한다.

---

## 0. 구현 상태 표기 규칙 및 코드 대조 기준선

본 문서의 모든 심볼·화면·계약은 실제 저장소 코드를 기준으로 아래 3개 태그로 엄격히 구분한다.

| 상태 태그 | 의미 |
| --- | --- |
| **`[현행 구현]`** | 현재 저장소에 실제 심볼·로직이 구현되어 동작하는 계약 또는 동작 |
| **`[부분 구현]`** | 타입·단위 테스트 또는 일부 연동이 코드에 존재하나 전체 `AppSnapshot` 단일 경계·Host 엔진 완전 연동 전인 계약 (`[부분 구현/미연동]` 포함) |
| **`[확장 예정/목표]`** | 향후 P0~P5 마일스톤에서 추가·전환할 목표 계약, 화면, 플랫폼 기능 |

### 실제 코드 대조 기준선 (정적 확인 완료)

- **디자인 소스 설정:** `project.config.json` (`design.provider = "getdesign.md"`, `mcpServerName = "getdesign"`, `mcpUrl = "https://getdesign.md/api/mcp"`, `guidePath = "DESIGN.md"`, `style = "coinbase"`, `sourceUrl = "https://getdesign.md/coinbase/design-md"`) — 루트 `DESIGN.md` (`Coinbase-design-analysis`, `version: alpha`) 존재.
- **명시적 퍼사드 (`[현행 구현]`):** `crates/client/src/facade.rs` (`CommandTransport`, `AppSection`, `AppIntent`, `AdminResource`, `DispatchAck`, `FacadeError`, `SessionSummaryVm`, `ActiveSessionVm`, `AdminSnapshotVm`, `UserPreferencesVm`, `PromptFavoriteVm`, `AppSnapshot`, `AppFacade`). `crates/ui/src/lib.rs`의 `ChatApp`(Desktop·iOS 공용)은 `self.facade.state()`/`admin()` 직접 참조를 제거하고 `AppSnapshot::active_session`·`admin_panel()`·`user_preferences()`·`favorite_prompts()` 읽기모델과 `dispatch(AppIntent::...)` 경계만 소비한다.
- **클라이언트 전송·상태 (`[현행 구현]`):** `crates/client/src/lib.rs` (`ClientEvent`, `Target::Direct|Relay`, `Connection`, `connect_with`, `device_keypair_with`, `target_from_invite_with`, `Item`, `Session`, `WorkflowView`, `Admin`, `State`). 오프라인 명령 `cmd_id` 재전송, 지수 백오프(500ms→10s), `last_seq` 중복 제거, `KeyStore` 포트 기반 기기 키 보관(`pair_code` 미저장) 구현.
- **와이어 프로토콜 v1 (`[현행 구현]`):** `crates/protocol/src/lib.rs` (`PROTOCOL_VERSION = 1`, `MIN_PROTOCOL_VERSION = 1`, `ClientMsg`, `Query`, `QueryResult`, `HostMsg`, `Command`, `WorkflowSpec`, `StepSpec`, `StepState`, `ApprovalResponse`, `AgentKind`, `Outcome`, `ErrorCode`, `Event`, `EventBody` 18종, `TaskState` 12종, `ApprovalRequest`, `Risk`, `Resolution` 5종).
- **현행 공유 UI (`[현행 구현]`):** `crates/ui/src/tokens.rs` (`DesignTokens::coinbase_light/dark` 23 시맨틱 토큰, UI 이모지 0건 검증), `crates/ui/src/lib.rs` (`ChatApp`, `View::Chat|Artifacts|Admin|Settings`, `SessionMode`, 세션 검색·필터·별칭 변경, `PromptFavoriteVm` 삽입 전용 바, 메시지/아티팩트 복사·토스트, `onboarding()`, `qr()`, `sized_img()`), `crates/ui/src/input.rs` (`TextInput` 한글 IME `marked_range` 조합 보호, `single_line`, `masked`), `apps/desktop/src/main.rs` (macOS GPUI + `PAO_SNAPSHOT_THEME`), `apps/mobile/src/main.rs` (현행 iOS GPUI + 클립보드 붙여넣기 온보딩).
- **권한 분리 (`[현행 구현]`):** `apps/host/src/{server,engine}.rs` (`Gateway`, `OwnershipScope::Owner | Device { device_id, author_id }`). `Role::Device`는 관리 쿼리 6종뿐 아니라 전역 `EmergencyStop`, 민감 도구(`Bash`/`Write`/`Edit`/`browser_login`) 승인, 타 기기 세션·아티팩트·이벤트·통계 조회가 Host에서 전면 차단된다.

---

## 1. UI 저결합 아키텍처 원칙 (Design-Decoupled UI Architecture)

### 1.1 단방향 데이터 흐름 및 제어/미디어 평면 분리

모든 UI 렌더러는 프로토콜 메시지 조립, 정책 판정(`pao_core::evaluate`), 승인 해시 계산(`pao_core::action_hash`), 상태 전이 검증(`pao_core::can_transition`), SQLite·네트워크 직접 접근을 수행하지 않는다. UI는 오직 **`AppSnapshot`을 렌더링하고 `AppIntent`를 발행**한다 (ADR-025).

```text
┌─────────────────────────────────────────────────────────────────────────────┐
│                   Presentation Layer (교체 가능한 UI 계층)                    │
│  ┌─────────────────────┐  ┌──────────────────────┐  ┌────────────────────┐  │
│  │ iOS App (SwiftUI)   │  │ Android App (Compose)│  │ Desktop (GPUI)     │  │
│  │ [확장 예정/목표]      │  │ [확장 예정/목표]       │  │ [현행·부분 이관]  │  │
│  └──────────┬──────────┘  └──────────┬───────────┘  └─────────┬──────────┘  │
│             │  DesignTokens 테마 계층 (DESIGN.md 1:1 매핑)      │             │
│             └────────────────────────┼────────────────────────┘             │
│                      AppIntent ▼     │     ▲ AppSnapshot (불변 ViewModel)    │
└──────────────────────────────────────┼──────────────────────────────────────┘
                                       │ (모바일: UniFFI 바인딩 [확장 예정/목표])
┌──────────────────────────────────────▼──────────────────────────────────────┐
│               Shared Client Core (crates/client — Rust 1벌)                  │
│  AppFacade::dispatch(AppIntent) -> Result<DispatchAck, FacadeError>         │
│  AppFacade::on_event(&ClientEvent) / AppFacade::snapshot() -> AppSnapshot   │
│  KeyStore 포트 [확장 예정] (Apple Keychain / Android Keystore)               │
│  CommandTransport (Connection: PAO Noise IK Relay 기본 / Tailscale Direct)   │
└──────────────┬───────────────────────────────────────────────▲──────────────┘
               │ Control Plane (인증된 WS / Noise IK)           │ Media Plane (분리)
               ▼                                               │ WebRTC DTLS-SRTP
┌──────────────────────────────────────┐       ┌───────────────┴──────────────┐
│  Mac Host Single Actor (apps/host)   │──────▶│ Media Pipeline (crates/media)│
│  상태·승인·예산·리스·권한의 단일 권위   │ 제어  │ [확장 예정/목표]              │
│  (engine.rs, server.rs, bridge.rs)   │ 시그널│ Ego 단일 탭 캡처 + 사설 TURN │
└──────────────────────────────────────┘       │ + Noise Preview Fallback     │
                                               └──────────────────────────────┘
```

### 1.2 저결합 경계 불변식

1. **프레젠테이션 경계:** 구체 비주얼 값(색상, 폰트, 간격, 반경, 그림자)은 오직 각 플랫폼의 `DesignTokens` 테마 레이어에만 매핑한다. 도메인 모델, `AppFacade`, 정보구조(IA), S1~S7 6대 상태 전이에 색상 코드나 픽셀 값을 하드코딩하지 않는다.
2. **단일 원천(Strict DRY):** iOS(SwiftUI)와 Android(Jetpack Compose)는 UI 코드를 공유하지 않되, 비즈니스 상태·프로토콜·Noise IK·`AppFacade`는 Rust `crates/client` 1벌을 UniFFI로 공유한다(ADR-026).
3. **Host 단일 권위(Fail-Closed):** UI에서 버튼을 숨기거나 비활성화하는 것은 사용성 보조일 뿐 보안 경계가 아니다. 모든 권한(`Role::Owner` vs `Role::Device`, `author_id` 격리, `action_hash`·`expires_at` 검증, `BrowserLease` `generation` 검사)은 Mac Host Single Actor가 최종 집행한다.
4. **제어·미디어 평면 분리:** WebRTC 영상 트랙(`crates/media`)은 작업 상태나 승인 권한을 소유하지 않으며, 수신 프레임이 AI 모델 호출이나 명령 재전송을 절대 유발하지 않는다.

### 1.3 플랫폼별 역할 분리

| 플랫폼 | UI 프레임워크 | 구현 상태 | 핵심 역할 범위 | 금지·제약 사항 |
| --- | --- | --- | --- | --- |
| **iOS** | Swift / SwiftUI | `[확장 예정/목표]` (현행 `apps/mobile` + `ios/`는 GPUI) | 지인 Author / Owner 원격 지시, `DraftRevision`·`EvalReport` 검토, `AuthorRubric` 온보딩·관리, 승인 대기함·최종 게시 승인, WebRTC 1단계 수신 전용 탭 관전 | 에이전트 런타임, 브라우저 자동화, 계정 비밀번호 평문 저장 금지. 장기 Noise 키는 Apple Keychain(`KeyStore` 포트)에 격리 |
| **Android** | Kotlin / Jetpack Compose | `[확장 예정/목표]` (`android/` 디렉터리 미생성) | iOS와 동일한 지시·검토·루브릭·승인·수신 전용 관전 기능 제공 (`crates/client` UniFFI 공유) | iOS와 동일. 장기 Noise 키는 Android Keystore(`KeyStore` 포트)에 격리. Apple Keychain 호출 경로 유입 금지 |
| **Desktop (macOS)** | Rust / GPUI | `[현행 구현]` (`AppFacade` 잔여 이관 `[부분 구현]`) | 지시·검토·승인·관전 + **Host 운영·관리(Owner 전용)**: 기기 초대 QR·폐기, 계정 금고(`vault.enc`), 스킬/채널 레시피 설치·버전·롤백, PbD 시연 및 직접 로그인, 멀티 모델·Provider·예산 한도, 감사 로그 | `crates/ui/src/lib.rs`는 이미 `AppFacade::dispatch`/`on_event`/`snapshot`을 사용 중이며, 잔여 `self.facade.state()`/`admin()` 직접 참조와 로컬 `View`/`AdminTab`만 단일 `AppSnapshot`/`AppSection` 경계로 점진 이관. 임의 디자인 값을 뷰 코드에 분산 금지 |

---

## 2. 전체 정보구조(IA) 및 내비게이션 맵

### 2.1 플랫폼별 셸 구조

#### 모바일 셸 (iOS SwiftUI / Android Jetpack Compose — 컴팩트 뷰포트)

```text
┌─────────────────────────────────────────────┐
│ [상단 안전영역 Safe Area Top]                 │
│ [전역 상태 바] 연결 상태(Relay/Direct)·역할 [설정]│  ← 우측 [설정] 개인 설정 시트
│ [긴급 배너 슬롯] Uncertain 결과 불명 / 오프라인 │  ← 존재 시 최상단 고정
├─────────────────────────────────────────────┤
│                                             │
│            활성 탭 본문 (min_w_0)             │
│   S2 홈·진행 │ S3 대화·원고 │ S4 평가서 │ S5 승인│
│                                             │
├─────────────────────────────────────────────┤
│ [하단 탭 바] (고정 4탭)                       │
│  [홈]      [대화/원고]   [평가서]   [승인(N)]  │
│ [하단 안전영역 Safe Area Bottom / IME 패딩]   │
└─────────────────────────────────────────────┘

※ 모달 / 풀스크린 시트 레이어 (컨텍스트 진입):
  - S1 온보딩 & QR 페어링: 미페어링 초기 진입 또는 "호스트 재연결" 시 풀스크린
  - S5 최종 게시 승인 모달: 승인함 또는 대화 카드에서 열기 (배경 탭으로 오승인 방지)
  - S6 실시간 브라우저 관전: S2/S3의 "작업 화면 보기" 버튼으로 풀스크린/시트 진입
  - 개인 설정 시트(설정): 상단 우측 [설정] 탭 시 진입 — 테마·기본 모드/모델·저장 프롬프트 전체 관리·S6 셀룰러 데이터 절약·허용 계정 요약·연결 해제/재페어링(→ S1)
```

#### 데스크톱 셸 (macOS GPUI — 와이드 뷰포트 ≥ 720px)

```text
┌──────────────┬───────────────────────────────────────┬──────────────────────────┐
│ 좌측 사이드바 │ 중앙 메인 워크스페이스 (min_w_0)         │ 우측 컨텍스트 인스펙터     │
│              │                                       │ (접기/펼치기 가능)        │
│ [연결/역할]   │ [상단 헤더] 활성 세션 · 진행 단계 바    │                          │
│              │            모델 선택 · 관전 열기 · 중단  │ 탭 전환:                  │
│ [섹션 메뉴]   │───────────────────────────────────────│  1. 근거 출처 & EvalReport│
│ • 홈/진행(S2) │                                       │  2. 승인 대기함 (S5)      │
│ • 대화/원고(S3)│  선택된 섹션 본문                      │  3. 결과물(Artifacts)     │
│ • 평가서(S4)  │  (S2 대시보드 / S3 대화+DraftRevision  │  4. 브라우저 관전 (S6)    │
│ • 승인함(S5)  │   / S4 루브릭 / S7 Owner 관리)        │                          │
│ • 관리(S7)*   │                                       │ [하단 고정]               │
│              │───────────────────────────────────────│  Root 예산 요약 / 긴급정지 │
│ [세션 목록]   │ [컴포저 (S3 전용, 최대 6줄, IME 보호)] │                          │
│  + 새 세션    │                                       │                          │
│  [내 설정]  │                                       │                          │
└──────────────┴───────────────────────────────────────┴──────────────────────────┘
* S7 관리는 Owner 토큰(macOS 로컬) 전용 콘솔이며, Device 역할에는 S7 전체 쓰기·타인 정보를 숨기고 본인 범위 읽기 요약(계정 별칭·허용 모델·스킬 목록)만 제한 노출한다.
```

### 2.2 `AppSection` · 현행 UI · S1~S7 매핑

| 화면 ID | 화면명 | 현행 `AppSection` (`facade.rs`) | 현행 `crates/ui` 내부 매핑 | 목표 `AppSection` `[확장 예정/목표]` | 진입 경로 |
| --- | --- | --- | --- | --- | --- |
| **S1** | 지인 온보딩 & QR 페어링 | 없음 (미연결 분기) | `ChatApp::onboarding()` (`!self.facade.has_transport()`) | `Onboarding` (또는 미페어링 셸 상태) | 최초 실행, 기기 폐기 후 재연결 |
| **S2** | 홈 · 세션 & 작업 진행 대시보드 | `Workflows` `[부분 매핑]` | `AdminTab::Workflows` + 사이드바 세션 목록 | `Home` | 모바일 탭 1 / 데스크톱 사이드바 1 |
| **S3** | 대화 & 원고 검토 | `Chat`, `Artifacts` `[현행 구현]` | `View::Chat`, `View::Artifacts` | `Chat` (원고·근거·아티팩트 통합) | 모바일 탭 2 / 데스크톱 사이드바 2 |
| **S4** | 저자 개인 평가서(`AuthorRubric`) | 없음 `[확장 예정/목표]` | 없음 | `Rubrics` | 모바일 탭 3 / 데스크톱 사이드바 3 |
| **S5** | 승인 대기함 & 최종 게시 승인 | `Chat` 내부 인라인 카드 `[현행 구현]` | `Item::Approval` 카드 + `pending_approvals()` | `Approvals` (+ 게시 승인 모달) | 모바일 탭 4 / 우측 인스펙터 / 알림 배지 |
| **S6** | 실시간 브라우저 관전 | 없음 `[확장 예정/목표]` | `mcp__pao__browser_screenshot` 정적 이미지 `[현행]` | `BrowserView` (모달/인스펙터 패널) | S2/S3 "실시간 화면 보기" 액션 |
| **S7** | 운영자(Owner) 관리 화면 | `Admin` `[현행 구현]` | `View::Admin` + `AdminTab` 6종 | `Admin` (확장 탭 포함) | 데스크톱 사이드바(Owner 전용) |

### 2.3 역할별(Owner vs Author/Device) 접근 제어 및 데이터 격리 매트릭스

Host 게이트웨이(`apps/host/src/server.rs`)의 `Role::Owner` / `Role::Device` 분리에 더해, 지인 배포 시 `author_id` 격리 규칙을 UI와 Host 양쪽에서 일관 적용한다.

| 기능 영역 | Owner (Mac Host 로컬 토큰) | Author / Device (모바일 Noise IK 기기 토큰) | 비고 (보안 불변식) |
| --- | --- | --- | --- |
| **S1 온보딩·페어링** | Mac에서 초대 QR 생성(`CreateInvite`) | QR 스캔/붙여넣기(기본 PAO Relay) · Tailscale 고급 토글(기기 키 기반 Noise IK 또는 `wss://` + 활성 VPN 인터페이스 검증 필수, Owner 토큰·원격 평문 `ws://` 금지) | 1회용 `pair_code` 5분 만료·핸드셰이크 후 즉시 파기; 루프백(`127.0.0.1`/`localhost`/`[::1]`) 외 모든 원격 경로에서 평문 `ws://` 전면 금지 (`wss://` 또는 Noise IK 종단간 암호화 강제, `POL-SEC-03`) |
| **S2/S3 세션·원고·평가** | 전체 세션 관리 및 본인 작업 수행 | **본인 `author_id` 세션·원고·근거·평가 이력만** 조회/지시 | 타 저자 원고·검색 범위·`AuthorProfile` 노출 전면 금지 |
| **S4 `AuthorRubric`** | 본인 루브릭 관리 + 정책 감사 | **본인 `author_id` 루브릭 및 `AuthorProfile` 후보만** 생성·수정·승인·동의 철회 | `SiteMemory`/`ProjectMemory` 등 공용 `MemoryEntry` 후보는 S4 노출·승인 금지(S7 Owner 전용); 철회 시 원문+파생 예시 제거 범위 추적 |
| **S5 도구/게시 승인** | 전체 승인 응답 + Owner 전용 작업 승인 | 본인 세션의 허용 범위 승인(`blog_publish`·`browser_resume` 1회성 포함); Host Owner 전용 도구(`Bash`/`Write`/`Edit`/`MultiEdit`/`NotebookEdit`/`browser_login`)는 Author 단말에서 `'Host Owner 승인 대기'` 잠금 표시 | `browser_login`·`browser_resume`·`blog_publish`는 `ApproveForSession` 금지 (클라이언트+Host 이중 차단) |
| **S6 브라우저 관전** | 작업 탭 관전 + Mac 직접 로그인/PbD 시연 | **본인 작업 탭 1개만** 1단계 수신 전용 관전 | 전체 화면 송출·타 저자 탭 접근·민감 화면 송출 금지 |
| **S7 기기/금고/스킬/모델·예산** | **전체 읽기·쓰기** (`CreateInvite`, `RevokeDevice`, `SaveAccount`, `DeleteAccount`, `InstallSkill`, `SetSkillEnabled`, 모델·예산·레시피 승격/롤백, 공용 `SkillPrompt`/`ChannelRecipe`/`SiteMemory`/`ProjectMemory`/`ExecutionTrace`/`EvaluationRecord` 후보 승격, 정확한 USD·토큰·`unknown (CLI)` 원장) | **쓰기·타인/호스트 전역 정보 전면 숨김 + Host 거부** (읽기 전용 요약: 본인 허용 계정 별칭·활성 스킬 요약·정책 허용 모델 선택; `S2`/`S3`에는 친화적 쿼터 바 `오늘 작성 가능 N/M편` · `여유/주의/한도 도달`로 추상화 표시) | 현행 `apps/host/src/server.rs:183-193`은 Query 6종만 Owner 차단(`[부분 구현]`); `Command`·`Devices`/`Accounts`/`Stats`/`ReadArtifact` 격리 및 `POL-EVAL-04` `is_owner` 검증은 P0 필수 과제 |
| **긴급 정지 (`EmergencyStop`)** | 호스트 전역 모든 활성 작업 즉시 중단 | 본인 활성 작업 취소(`CancelActiveTask`); 전역 정지는 Owner 권한 정책 준수 | 취소 직후 외부 발행 상태는 `Uncertain` 점검 |

---

## 3. 핵심 화면 상세 설계 (S1 ~ S7)

> **공통 표기 규칙:** 모든 와이어프레임은 비주얼 디자인에 종속되지 않는 블록 계층(ASCII)만 정의한다. 구체 색감·여백·글꼴은 제5장의 `DesignTokens` 슬롯을 참조한다.

---

### S1. 지인 온보딩 & QR 페어링

#### (a) 화면 목적 및 접근 주체
- **목적:** 비개발자 지인(iOS/Android)이 추가 네트워크 설정 없이 **PAO E2E Relay(Noise IK) + QR 1회 스캔**으로 1분 내에 Mac Host와 안전하게 페어링하도록 안내한다. 운영자·파워유저를 위한 **Tailscale 사설망 Direct 접속**은 접힘 상태의 고급 옵션으로 제공한다.
- **접근 주체:** 미페어링 상태의 신규 Author / Device 모바일 기기, 또는 기기 폐기 후 재페어링하는 사용자.

#### (b) 와이어프레임 구조 (비주얼 비종속 블록 레이아웃)

```text
┌────────────────────────────────────────────────────────┐
│ [Safe Area Top]                                        │
│ ┌────────────────────────────────────────────────────┐ │
│ │ 헤더: Personal Agent OS 연결                         │ │
│ │ 보조 설명: "이 앱은 명령과 승인만 전송하며,             │ │
│ │           계정 비밀번호는 Mac Host 금고에만 보관됩니다" │ │
│ └────────────────────────────────────────────────────┘ │
│                                                        │
│ ┌────────────────────────────────────────────────────┐ │
│ │ [기본 영역: PAO E2E Relay — 지인 기본 경로]           │ │
│ │                                                    │ │
│ │  ┌──────────────────────────────────────────────┐  │ │
│ │  │      [카메라 QR 스캔 뷰파인더 슬롯]            │  │ │
│ │  │   (권한 미허용 시 권한 요청 안내 + 버튼 표시)   │  │ │
│ │  └──────────────────────────────────────────────┘  │ │
│ │                                                    │ │
│ │  기기 이름 입력 (SingleLine, 기본값: OS 기기명)       │ │
│ │  [ Primary CTA: QR 코드 스캔하기 ]                  │ │
│ │  [ Secondary CTA: 클립보드 초대 JSON 붙여넣기 ]     │ │
│ └────────────────────────────────────────────────────┘ │
│                                                        │
│ ┌────────────────────────────────────────────────────┐ │
│ │ ▸ 고급 접속 옵션: Tailscale 사설망 직접 연결 (접힘)   │ │
│ │   (펼침 시 표시)                                     │ │
│ │   • Host 주소 (원격은 wss:// 또는 Noise IK 종단간 암호화 강제;│
│ │     평문 ws://는 오직 루프백 127.0.0.1/localhost/[::1]만 허용,│
│ │     Tailnet 접속 시 활성 VPN 인터페이스 + Host 공개키 핀닝 필수)│
│ │     예: wss://mac-host.tailnet.ts.net:7878/ws        │ │
│ │   • Host 공개키 핀닝 + 1회용 페어링 코드/QR 스캔     │ │
│ │     (최초 페어링 시; 기페어링 기기는 KeyStore 장기    │ │
│ │      기기 키로 Noise IK / 서명 챌린지 자동 인증)     │ │
│ │   • 보안 고지: "Owner 토큰(~/.pao/token) 입력 금지.  │ │
│ │     Tailscale은 네트워크 경로일 뿐이며, 기기 키·Role·│ │
│ │     author_id·발행 권한은 Host가 독립 재검증합니다"  │ │
│ │   • [ 기기 키로 사설망 페어링/연결 ]                  │ │
│ └────────────────────────────────────────────────────┘ │
│                                                        │
│ [오류/상태 배너 슬롯: Status.Danger / Status.Info]      │
│ [Safe Area Bottom / IME 패딩]                          │
└────────────────────────────────────────────────────────┘
```

#### (c) 바인딩 데이터
- **`[현행 AppSnapshot]` / `[현행 client]`:**
  - `AppSnapshot.connected`, `AppSnapshot.status`, `AppSnapshot.last_error` (`crates/client/src/facade.rs:156-165`)
  - 현행 `crates/ui/src/lib.rs`: `!self.facade.has_transport()`, `ChatApp.onboarding_error` (온보딩 연결 수립은 `ChatApp::connect_from_clipboard()` 경유 후 `self.facade.attach_transport(conn)` 호출 — 온보딩 Intent만 미이관)
  - 현행 `crates/client/src/lib.rs`: `target_from_invite(json, device_name)` → `Target::Relay`, `device_keypair(room)`
- **`[확장 예정 AppSnapshot]`:**
  - `onboarding.mode: OnboardingMode` (`RelayQr` 기본 | `RelayPaste` | `TailscaleDirect`)
  - `onboarding.camera_permission: PermissionState` (`NotDetermined | Granted | Denied`)
  - `onboarding.device_name: String`
  - `onboarding.pairing_state: PairingState` (`Idle | Scanning | Handshaking | Paired | Failed { code, message }`)
  - `onboarding.keystore_backend: KeyStoreKind` (`AppleKeychain | AndroidKeystore`)
  - `onboarding.invite_expires_hint: Option<i64>` (초대 JSON 파싱 검증 결과)
  - `onboarding.direct_transport_policy: DirectTransportCheck` (루프백 `127.0.0.1`/`localhost`/`[::1]` 또는 활성 검증 Tailnet `100.64.0.0/10`·`*.ts.net` 여부 및 `wss://` 강제 검증 결과)

#### (d) 사용자 액션
- **`[현행 AppIntent]`:** 없음 (현행 `crates/client/src/facade.rs`는 `AppFacade::attach_transport(transport)` 메서드만 제공하며 온보딩 Intent 미정의; 현행 UI는 `ChatApp::connect_from_clipboard()`로 `Connection` 생성 후 `self.facade.attach_transport(conn)` 호출).
- **`[확장 예정 AppIntent]`:**
  - `StartQrScan` / `SubmitInviteJson { json: String, device_name: String }` (Noise IK 핸드셰이크 시작, `room_of(&host_public) == inv.room` 검증 후 `KeyStore` 포트에 장기 키 저장 및 `pair_code` 성공 즉시 파기)
  - `ToggleAdvancedTailscale(bool)`
  - `SubmitDirectPairing { endpoint_url: String, host_public_key: String, pair_code: Option<String>, device_name: String }` (Tailscale 사설망 Direct 접속 — **Owner 토큰(`~/.pao/token`) 입력 금지**; PAO Relay와 동일하게 `KeyStore` 장기 기기 키 기반 **Noise IK 종단간 암호화** 또는 **`wss://` + 활성 VPN 인터페이스 검증 + 기기 키 서명 챌린지**만 허용하며, 최초 페어링 시 1회용 `pair_code`/QR을 포함하고 성공 즉시 파기한다(`POL-SEC-03` 준수). **전송 프로토콜 불변식:** 평문 `ws://`는 오직 루프백(`127.0.0.1`, `localhost`, `[::1]`)에만 허용하며, Tailnet(`100.64.0.0/10`, `*.ts.net`)을 포함한 모든 원격 주소의 평문 `ws://`는 CGNAT/DNS 스푸핑 방지를 위해 즉시 거부(`FacadeError::InsecureTransportRejected`)한다.)
  - `CancelPairing` / `RetryPairing`

#### (e) 6대 상태 전이표

| 상태 | 진입 조건 | 화면 표시 및 인터랙션 | 허용 전이 |
| --- | --- | --- | --- |
| **초기 (Initial)** | 저장된 기기 페어링 정보 없음 (`KeyStore` 미등록) | PAO Relay QR 스캔(기본) + 클립보드 붙여넣기 버튼 노출. Tailscale 옵션 접힘(펼쳐도 Owner 토큰 입력란 없음). 비밀번호 미저장 보안 안내 표기 | `StartQrScan` / `SubmitInviteJson` / `SubmitDirectPairing` → 로딩 |
| **로딩 (Loading)** | QR 인식, 초대 제출, 또는 Tailscale 사설망 페어링 요청 후 Noise IK 핸드셰이크·기기 키 서명 챌린지·`Hello` 협상 중 (타임아웃 10초, `client/src/lib.rs:172`) | 스캔 뷰파인더 일시 정지, 진행 스피너 + "Host와 기기 키 종단간 암호화 인증을 검증하는 중..." 표시. 중복 제출 비활성화, 취소 버튼만 활성 | `HostMsg::Welcome` 수신 → 정상(S2 이동) / 타임아웃·거부 → 오류 |
| **정상 (Ready)** | Noise IK 핸드셰이크(또는 기기 키 서명 챌린지) 완료, `pair_code` 파기 및 `HostMsg::Welcome` 수신 | "종단간 암호화 페어링 완료" 짧은 확인 배너 후 자동으로 **S2(홈)** 또는 **S4(최초 AuthorRubric 온보딩)**로 전환 | 자동 전환 → S2 / S4 |
| **빈 상태 (Empty)** | 카메라 권한 거부 또는 클립보드가 비어 있음 | 카메라 영역에 "카메라 권한이 없어도 Owner에게 받은 초대 코드를 붙여넣어 연결할 수 있습니다" 빈 상태 안내 + 설정 이동 / 붙여넣기 CTA 제공 | 권한 허용 또는 붙여넣기 → 로딩 |
| **오류 (Error)** | 잘못된 초대 JSON, `room`/`host_public_key` 불일치, 5분 만료된 1회용 `pair_code`, `FacadeError::InsecureTransportRejected`(루프백 외 평문 `ws://` 시도 또는 비활성 VPN 인터페이스), `ErrorCode::Unauthorized` / `UnsupportedProtocol`, 폐기된 기기 키 | 구체 원인(예: "초대 코드가 만료되었습니다. Mac Host에서 새 QR을 생성해 주세요", "원격 주소는 wss:// 또는 Noise IK 보안 연결만 허용됩니다")을 `Status.Danger` 배너로 표시. 키·페어링 코드는 오류 메시지에 절대 미노출 | 재스캔 / 주소·초대 수정 후 재시도 → 초기 또는 로딩 |
| **오프라인·재연결 (Offline/Reconnecting)** | 네트워크 단절 상태에서 페어링 시도 또는 Relay/Tailscale 도달 불가 | "네트워크 연결을 확인해 주세요(Relay/사설망 응답 없음)" `Status.Warn` 배너 표시. 오프라인 상태에서는 무의미한 초대 소진을 막기 위해 연결 확인 후 재시도 버튼 제공 | 네트워크 복구 후 재시도 → 로딩 |

---

### S2. 홈 · 세션 & 작업 진행 대시보드

#### (a) 화면 목적 및 접근 주체
- **목적:** 저자가 지시한 **글 1편의 전체 진행 단계(브리프→작성→평가→임시저장→승인대기→확정/결과 불명)**와 활성 세션·미처리 승인·예산 상태를 한눈에 파악하고 즉시 다음 행동으로 이동한다.
- **접근 주체:** Owner(전체 운영 세션 및 본인 작업) / Author(본인 `author_id`로 격리된 세션·글 작업만 표시).

#### (b) 와이어프레임 구조

```text
┌────────────────────────────────────────────────────────┐
│ [긴급 알림 슬롯 — 조건부 최상단 고정]                     │
│  • [Status.Uncertain] "발행 결과 확인 필요 (N건)" → S5  │
│  • [Status.Info] "에이전트 답변 필요 (K건 · WaitingForInput)" → S3 │
│  • [Status.Warn] "승인 대기 중 (M건)" → S5              │
│  • [Status.Warn] "채널 로그인 세션 만료 임박 — 갱신 권장"│
│  • [Owner 전용] "지인 A의 Mac 인증 지원 요청 (1건)" → S5│
├────────────────────────────────────────────────────────┤
│ [상단 요약 카드: 현재 진행 중인 글 파이프라인]             │
│  제목/브리프 요약 · 대상 채널(예: 네이버 블로그) · 계정별칭 │
│  [진행 단계 바]                                         │
│   (1)브리프 ── (2)작성 ── (3)평가 ── (4)임시저장 ── (5)승인 │
│    [완료]      [완료]     [진행중]    [대기]       [대기] │
│  현재 담당 에이전트: blog-evaluator (읽기 전용)           │
│  [ S3 원고·대화 열기 ]   [ S6 브라우저 관전(활성 시) ]   │
├────────────────────────────────────────────────────────┤
│ [Author 모바일 친화 쿼터 바 (Device/Author 뷰 전용)]     │
│  오늘 작성 가능 3/5편  [██████░░░░]  상태: [ 여유 ]      │
│  ※ 상태 단계: 여유 · 주의 · 한도 도달 (원시 USD/토큰은   │
│    Owner S7 원장에서만 상세 노출; POL-BUDGET-05 연동)   │
├────────────────────────────────────────────────────────┤
│ [빠른 실행 & 즐겨찾기 프롬프트 (POL-UI-03)]           │
│  [ + 새 대화 · 웹 작업 ]  [ + 새 블로그 글 ]  [ 평가서 ]│
│  [웹] [쿠팡 최저가 확인] [웹: 사내 대시보드 캡처]        │
│    [블로그: 맛집 리뷰 초안]   [+ 즐겨찾기 관리]              │
│  ※ 탭 시 S3 채팅 입력창에 삽입(자동 전송 금지)          │
├────────────────────────────────────────────────────────┤
│ [세션 & 워크플로 목록 (min_w_0, 스크롤)]                 │
│  [ 검색: 세션·주제 검색 (search-input-pill) ]            │
│  필터: [ 전체 ] [ 진행 중 ] [ 웹작업 ] [ 블로그 ]        │
│  ┌──────────────────────────────────────────────────┐  │
│  │ 세션 카드: 브리프/세션 제목 [이름 변경] · 모델명    │  │
│  │ 상태 배지(TaskState / WaitingForInput) · 승인(N)  │  │
│  │ (Owner: 비용 $/unknown | Author: 쿼터 상태 배지)   │  │
│  └──────────────────────────────────────────────────┘  │
│  ┌──────────────────────────────────────────────────┐  │
│  │ 워크플로 카드: WorkflowView.name · 단계 진척(a/b)   │  │
│  │ StepState 배지 · [취소]                           │  │
│  └──────────────────────────────────────────────────┘  │
└────────────────────────────────────────────────────────┘
```

#### (c) 바인딩 데이터
- **`[현행 AppSnapshot]`:**
  - `connected: bool`, `status: String`, `last_error: Option<String>`
  - `sessions: Vec<SessionSummaryVm>` (`id`, `agent`, `model`, `workspace`, `busy`, `pending_approvals`, `cost_usd`, `artifact_count`)
  - `pending_approvals: Vec<ApprovalCardVm>`
  - `workflows: Vec<WorkflowView>` (`id`, `name`, `steps: Vec<(String, StepState)>`, `finished`)
- **`[확장 예정 AppSnapshot]`:**
  - `actor_context: ActorContextVm` (`role: Owner | Device`, `author_id: Option<String>`, `author_name: Option<String>`, `transport_kind: RelayNoiseIk | TailscaleDirect | LocalDirect`)
  - `blog_pipelines: Vec<BlogPipelineSummaryVm>` (`brief_id`, `session_id`, `title`, `channel`, `account_alias`, `rubric_version`, `stage: Brief | Drafting | Evaluating | DraftSaved | ReadyForApproval | Dispatching | Confirmed | Uncertain`, `active_agent_id`, `latest_revision_id`, `factuality_gate`, `has_active_media_stream`)
  - `uncertain_publishes: Vec<UncertainPublishBannerVm>` (`publish_intent_id`, `channel`, `account_alias`, `revision_hash`)
  - `budget_summary: Option<BudgetSummaryVm>` (`spent_usd`, `daily_limit_usd`, `monthly_limit_usd`, `has_unknown_cli_cost: bool` — Owner Desktop 전용 상세 수치)
  - `author_quota: Option<AuthorQuotaVm>` (`remaining_posts_today: u32`, `daily_post_limit: u32`, `tier: Comfortable | Warning | Exhausted` [`여유 | 주의 | 한도 도달`], `reset_hint: String` — Author 모바일 `S2`/`S3` 추상화 쿼터 바 전용)
  - `session_expiry_warnings: Vec<SessionExpiryWarningVm>` (`channel`, `account_alias`, `expires_hint`, `requires_owner_auth: bool`)

#### (d) 사용자 액션
- **`[현행 AppIntent]`:**
  - `SelectSession(SessionId)` (선택 후 S3 전환)
  - `CreateSession { agent, model, workspace }`
  - `CloseSession(SessionId)` (종료 시 브라우저 작업 공간 자동 정리 — ADR-022)
  - `RunWorkflow(WorkflowSpec)` / `CancelWorkflow(WorkflowId)`
  - `SelectSection(AppSection)`
  - `EmergencyStop` (Owner 전역 중단; 확인 다이얼로그 필수)
- **`[확장 예정 AppIntent]`:**
  - `StartBlogBrief { author_id, channel, account_alias, rubric_version, initial_prompt }`
  - `OpenApprovalInbox` (S5 이동) / `OpenUncertainRecovery(PublishIntentId)` (S5 복구 모달)
  - `StartBrowserView { session_id }` (S6 진입)
  - `RefreshDashboard`

#### (e) 6대 상태 전이표

| 상태 | 진입 조건 | 화면 표시 및 인터랙션 | 허용 전이 |
| --- | --- | --- | --- |
| **초기 (Initial)** | 앱 기동 직후 `HostMsg::Welcome` 수신 및 이벤트 백로그 재생(`resume_from`) 대기 | 상단 상태 바 "호스트 상태 동기화 중...", 파이프라인·세션 카드 스켈레톤 자리표시자 표시 | 백로그 재생 완료 → 정상 또는 빈 상태 |
| **로딩 (Loading)** | 새 세션 생성(`CreateSession`) 또는 브리프/워크플로 시작 응답 대기 | 생성 중인 카드에 진행 표시기, 중복 생성 버튼 일시 잠금 (`pending_create` 추적) | `SessionCreated` / `WorkflowStarted` 수신 → 정상(S3 전환 가능) / 실패 → 오류 |
| **정상 (Ready)** | 1개 이상 세션 또는 블로그 파이프라인 존재 | 글 진행 단계 바(브리프→작성→평가→임시저장→승인대기), 승인 대기 배지, `Uncertain` 최우선 배너, 세션 만료 사전 경고, 세션·워크플로 목록 정상 표시. **역할별 비용 표시 분리:** Author 모바일에서는 친화적 쿼터 바(`오늘 작성 가능 3/5편` · `여유/주의/한도 도달`)만 노출하고, Owner Desktop에서는 정확한 USD 및 CLI 불투명 비용(`$0.00`이 아닌 `unknown (CLI)`)을 명시 | 카드 탭 → S3 / 승인 배지 → S5 / 관전 버튼 → S6 / 새 글 → 로딩 |
| **빈 상태 (Empty)** | 연결되었으나 해당 `author_id`의 진행·과거 세션이 0건 | "아직 작성 중인 글이 없습니다" 안내 + AuthorRubric 미생성 시 "먼저 내 글쓰기 평가서 만들기(S4)" 권장 카드 + "첫 글 지시하기" CTA | CTA 탭 → S4 또는 새 세션 생성(로딩) |
| **오류 (Error)** | `CommandResult(Outcome::Err)`, `TaskState::Failed { reason }`, `TaskState::Interrupted`, 예산 초과 | 상단 인라인 오류 배너(`last_error`) + 중단된 세션에 `Interrupted` 배지("Host 재시작으로 중단됨 — 자동 재개되지 않음") 표시. 재시작 전 상태 확인 안내 | 세션 열기(S3) / 오류 닫기 / 새 작업 시작 |
| **오프라인·재연결 (Offline/Reconnecting)** | `ClientEvent::Disconnected(why)` (`connected == false`) | 최상단 `Status.Warn` 재연결 배너(`status`, 지수 백오프 진행 표시). 마지막 `AppSnapshot`을 읽기 전용 캐시로 유지하며 신규 발행/승인 버튼은 오프라인 전송 주의 또는 비활성화. 대기 명령(`cmd_id`)은 재연결 시 중복 없이 1회 전달됨을 표시 | `ClientEvent::Connected` + `resume_from(last_seq)` 동기화 → 정상 |

---

### S3. 대화 & 원고 검토

#### (a) 화면 목적 및 접근 주체
- **목적:** 저자(또는 Owner)가 에이전트와 직접 대화하며 **일반 질문·범용 `ego-browser` 웹 작업(`browser-operator`)·블로그 브리프 구체화**를 수행하고, 블로그 세션에서는 **4,000자 절단 없는 원고 정본(`DraftRevision`)**, **문장별 1차 원출처 근거(`claim_citations`)**, **사실성과 저자 취향이 엄격히 분리된 `EvalReport`**, **이미지 검수(`ImageInspector`) 결과**를 한 흐름에서 검토한다.
- **접근 주체:** Owner / Author (해당 `author_id` 소유 세션만 열람·지시).

#### (b) 와이어프레임 구조

**① 컴팩트 모바일 레이아웃 — 모드 A: 일반 대화 & 범용 `ego-browser` 웹 작업 (`SessionMode::GeneralChat | BrowserTask` 기본)**

> 일반 대화 및 블로그 외 `ego-browser` 웹 탐색/입력 세션에서는 **대화 타임라인과 채팅 입력창(Composer)을 상시 전면 표시**한다. 블로그 세션(`SessionMode::BlogPost`)에서는 상단 `[대화 | 원고·평가]` 1탭 전환으로 아래 **모드 B(원고 읽기 80% 우선)** 와 즉시 오갈 수 있다.

```text
┌────────────────────────────────────────────────────────┐
│ [상단 컴팩트 헤더]                                       │
│  ← 목록 │ 세션 제목 · [CLI/모델 ▾] · [관전 S6] · [중단] │
│  [대화 · 웹작업] [원고·평가(블로그 시)]  [오늘 3/5]│
├────────────────────────────────────────────────────────┤
│ [대화 타임라인 (말풍선 max 85% 폭, min_w_0, 스크롤)]     │
│                                                        │
│   ┌──────────────────────────────────────────┐         │
│   │ 쿠팡에서 Sony WH-1000XM5 최저가 찾아줘    │ [프롬프트 저장]│
│   └──────────────────────────────────────────┘         │
│  ┌─────────────────────────────────────────────┐       │
│  │ browser-operator · ego-tab #1 탐색 중       │       │
│  │ • https://www.coupang.com/np/search...      │       │
│  │ • [ S6 실시간 브라우저 화면 보기 ]           │       │
│  └─────────────────────────────────────────────┘       │
│  ┌─────────────────────────────────────────────┐       │
│  │ [답변 필요 · WaitingForInput] blog-pm 질문   │       │
│  │ "네이버와 티스토리 중 어느 채널로 작성할까요?"│       │
│  │ [ 네이버 블로그 ]  [ 티스토리 ]  [ 직접 입력 ]│       │
│  └─────────────────────────────────────────────┘       │
│  ┌─────────────────────────────────────────────┐       │
│  │ [주의] 승인 요청 (S5 연동) · browser_login (1회)  │       │
│  └─────────────────────────────────────────────┘       │
│                                                        │
├────────────────────────────────────────────────────────┤
│ [채팅 입력창 (Composer) — 상시 노출, Safe Area 준수]     │
│  [웹] [최저가 검색] [웹: 대시보드 캡처] [/browser] [+저장]│  ← 탭 시 입력창 삽입
│  ┌──────────────────────────────────────────────────┐  │
│  │ [웹: ego-browser ▾] [Claude · Sonnet ▾]          │  │  ← 모드·런타임·모델
│  │ [첨부 미리보기: receipt.jpg (x) · url-1 (x)]     │  │  ← 사진첩/카메라/PDF/URL
│  │ 메시지나 웹 작업 지시를 입력하세요...              │  │  ← 멀티라인(최대 6줄)
│  │ (/ 입력 시 스킬·저장 프롬프트 자동완성)            │  │    IME 조합 Enter 차단
│  │ ──────────────────────────────────────────────── │  │
│  │ [ + 첨부 ] [ 즐겨찾기 ]         [ ↑ 전송 / ■ ] │  │  ← 실행 중 ■ 중단
│  └──────────────────────────────────────────────────┘  │
└────────────────────────────────────────────────────────┘
```

**② 컴팩트 모바일 레이아웃 — 모드 B: 블로그 원고 검토 (`SessionMode::BlogPost` · 읽기 우선 Reading-First)**

> 블로그 원고 검토 탭에서는 **세로 뷰포트의 약 80%를 `DraftRevision` 원고 읽기 영역에 할당**한다. `EvalReport`(축 A·B 분리)는 상단 **1줄 요약 필(pill)** 로 접어 두고(탭 시 상세 바텀 시트 열림), 하단 `[수정 요청하기]`를 탭하면 위 ①과 동일한 IME 보호 컴포저가 펼쳐진다. Author 모바일에서는 원시 USD/토큰 대신 친화적 쿼터 배지(`오늘 작성 가능 3/5편 · 여유`)를 표시한다.

```text
┌────────────────────────────────────────────────────────┐
│ [상단 컴팩트 헤더]                                       │
│  ← 목록 │ 브리프 제목 · [rev_003 ▾] · [관전 S6] · [중단]│
│  [Author 쿼터 칩: 오늘 3/5편 · 여유] [대화 보기 토글]   │
├────────────────────────────────────────────────────────┤
│ [1줄 EvalReport 요약 필 (축 A/B 분리 유지, 합산 금지)]   │
│  ┌──────────────────────────────────────────────────┐  │
│  │ [통과] 사실성 통과 (12/12) · 문체 4/5 (Rubric v3)   ▾ │  │
│  └──────────────────────────────────────────────────┘  │
│  ※ 사실 오류 ≥ 1건 시: [ [주의] 사실성 미충족 1건 · 상세 ▾ ] │
│  ※ 탭 시 → [EvalReport 상세 바텀 시트] 오픈:            │
│     • 축 A 사실성 게이트 (지지/부분/반박/확인불가)       │
│     • 축 B 저자 스타일 적합도 (필수/선호 근거, 합산금지) │
├────────────────────────────────────────────────────────┤
│                                                        │
│ [DraftRevision 원고 정본 뷰어 — 세로 뷰포트 ~80% 기본]  │
│  [이전 버전과 차이 비교 토글]                            │
│  ────────────────────────────────────────────────────  │
│  본문 마크다운 (전체 정본, 4,000자 절단 없음, min_w_0)  │
│  • 문장 1 ... [근거 2건 ▾]  ← 펼치면 원문 구절·기준일   │
│  • 문장 2 ... [확인 불가 [주의]] ← unverified_gaps 연결      │
│  • 첨부 이미지 (aspect_ratio 유지)                      │
│    └ ImageInspector 배지: [pass|warn|block]            │
│      (sensitive_leak 시 block + 이미지 가림 오버레이)   │
│                                                        │
├────────────────────────────────────────────────────────┤
│ [하단 접힘 액션 바 (Safe Area Bottom 준수)]             │
│  [ 수정 요청 ] [ 복사/공유 ] [ 임시저장(사실성 pass 시) ]│
│  ※ [수정 요청하기] 탭 시 IME 보호 멀티라인 컴포저        │
│    바텀 시트/드로어 확장 (최대 6줄, 조합 중 Enter 차단)  │
└────────────────────────────────────────────────────────┘
```

**③ 와이드 데스크톱 레이아웃 (macOS GPUI ≥ 720px — 분할 패인 + 우측 컨텍스트 인스펙터)**

```text
┌────────────────────────────────────────────────────────┐
│ [상단 헤더]                                             │
│  ← 목록 │ 브리프/세션 제목 · [CLI 런타임 ▾] · [모델 ▾]  │
│         │ [관전 S6] · [중단]                            │
│  [분할 패인(데스크톱)]:                                  │
│   (대화 타임라인) │ (원고 정본 & 근거) │ (평가서 EvalReport)│
├────────────────────────────────────────────────────────┤
│ [영역 A: EvalReport 분리 판정 배지 바 (항상 분리 표기)]   │
│  ┌──────────────────────┐  ┌────────────────────────┐  │
│  │ 축 A 사실성 게이트     │  │ 축 B 저자 스타일 적합도 │  │
│  │ [pass | fail]        │  │ Rubric vN 기준          │  │
│  │ 지지:X 부분:Y 반박:Z  │  │ 필수충족:A/B 선호:C/D   │  │
│  │ 확인불가:W            │  │ (사실성 점수 합산 금지)  │  │
│  └──────────────────────┘  └────────────────────────┘  │
│  ※ 사실 오류(반박/확인불가/부분지지) ≥ 1건 시:            │
│    "사실성 미충족 — 취향 점수와 무관하게 수정 필요" 잠금 배너│
├────────────────────────────────────────────────────────┤
│ [영역 B: DraftRevision 원고 정본 뷰어 (min_w_0)]         │
│  리비전 선택: [ rev_003 (최신) ▾ ]  SHA-256: 9a4f..c2   │
│  [이전 버전과 차이 비교 토글]                            │
│  ────────────────────────────────────────────────────  │
│  본문 마크다운 (전체 정본, 4,000자 절단 없음)             │
│  • 문장 1 ... [근거 2건 ▾]  ← 펼치면 원문 구절·기준일·URL│
│  • 문장 2 ... [확인 불가 [주의]] ← unverified_gaps 연결       │
│  • 첨부 이미지 (aspect_ratio 유지)                      │
│    └ ImageInspector 배지: [pass|warn|block]            │
│      (sensitive_leak 시 block + 이미지 가림 오버레이)    │
│  [임시저장 요청(사실성 pass 시 활성)] [재작성 지시]       │
├────────────────────────────────────────────────────────┤
│ [영역 C: 대화 타임라인 (말풍선 max 85% 폭, min_w_0)]     │
│  User / Assistant / Streaming Delta / Tool 카드 /      │
│  Approval 인라인 카드(→ S5 상세) / Notice(정책 차단 등)  │
├────────────────────────────────────────────────────────┤
│ [하단 컴포저] (내용 높이 자동 성장, 최대 6줄 스크롤)      │
│  즐겨찾기 프롬프트 · 스킬 칩 바 (클릭 시 입력창 삽입)  │
│   [과장 빼고 사실만] [도입부 요약 표] [/naver-blog] [+저장]│
│  [ 텍스트 입력창 (한글 IME 조합 중 Enter 전송 금지) ]    │
│  [ 전송 ] / 실행 중 시 [ 작업 취소 ]                     │
└────────────────────────────────────────────────────────┘
```

#### (c) 바인딩 데이터
- **`[현행 AppSnapshot]`:**
  - `active_session: Option<ActiveSessionVm>` (`summary`, `items: Vec<Item>`, `streaming: String`, `task: Option<(TaskId, TaskState)>`, `artifacts: Vec<PathBuf>`)
  - `admin().artifact: Option<ArtifactContent>` (`path`, `size`, `text`, `image_base64`, `truncated`) — 현행 `ReadArtifact` 결과(텍스트 256KB, 이미지 700KB 제한)
- **`[확장 예정 AppSnapshot]`:**
  - `active_draft: Option<DraftRevisionVm>` (`revision_id`, `parent_revision_id`, `author_id`, `author_rubric_version`, `body_markdown`, `media_captions`, `claim_citations: Vec<ClaimCitationVm>`, `unverified_gaps: Vec<String>`, `content_sha256`)
  - `draft_revisions: Vec<DraftRevisionMetaVm>` (버전 전환 목록 + diff 대상)
  - `active_eval_report: Option<EvalReportVm>` (`revision_id`, `factuality_gate: Pass | Fail`, `claims: Vec<FactClaimVerdictVm>` [`supported | partially_supported | contradicted | unverifiable`, 원문 인용구·기준일], `style_report: StyleEvalVm` [`rubric_version`, 필수/선호 항목별 근거], `overall_verdict: Pass | Revise | Fail`)
  - `image_inspections: Vec<ImageInspectionVm>` (`asset_ref`, `status: Pass | Warn | Block`, `category: Layout | MediaCaption | Typography | BrokenAsset | SensitiveLeak`, `summary`)
  - `session_mode: SessionMode` (`GeneralChat` | `BrowserTask` | `BlogPost`)
  - `allowed_models: Vec<ModelOptionVm>` (정책 범위 내 선택 가능 모델), `allowed_runtimes: Vec<RuntimeOptionVm>` (정책·Spike 검증 통과 CLI 런타임 목록)
  - `favorite_prompts: Vec<PromptFavoriteVm>` (`id`, `author_id`, `scope: Personal | OwnerShared`, `task_mode: GeneralChat | BrowserTask | BlogPost`, `label`, `body`, `default_url: Option<String>`, `kind: Prompt | SkillSlash`, `pinned: bool`, `order` — `author_id` 격리, `POL-UI-03`)
  - `author_quota: Option<AuthorQuotaVm>` (Author 모바일 헤더/액션 바용 친화적 쿼터 상태: `오늘 작성 가능 N/M편` · `여유/주의/한도 도달`)

#### (d) 사용자 액션
- **`[현행 AppIntent]`:**
  - `SendMessage { text: String }` (앞뒤 공백 제거 후 빈 문자열 시 `FacadeError::EmptyMessage`)
  - `SetModel { model: Option<String> }`
  - `CancelActiveTask` (실행 중 작업 없음 시 `FacadeError::NoRunningTask`)
  - `ReadArtifact { session_id, path }` / `DeleteArtifact { session_id, path }` (결과물 삭제 시 확인 다이얼로그 필수)
  - `RespondApproval { approval_id, action_hash, response }` (단, 외부 발행·민감 승인은 S5 모달 경유 강제)
- **`[확장 예정 AppIntent]`:**
  - `UploadAttachment { session_id, kind: Image | Pdf | Text | Url, payload_ref }` / `RemoveAttachment { attachment_id }` (모바일 사진첩·카메라·파일·URL 첨부, 전송 전 썸네일 미리보기·용량/개수 상한 검증)
  - `ReplyWaitingInput { task_id, question_id, answer }` (`WaitingForInput` / `DecisionGate` 질문 카드 빠른 선택지 또는 직접 답변)
  - `CopyOrShareContent { kind: DraftMarkdown | MessageText, id }` (원고 정본·채팅 응답 원클릭 복사 및 OS 공유 시트)
  - `RenameSession { session_id, title }` / `FilterSessions { query, mode_filter }` (S2/사이드바 세션 검색·유형 필터·이름 변경)
  - `SelectDraftRevision { session_id, revision_id }`
  - `ToggleRevisionDiff { base_revision_id, target_revision_id }`
  - `ToggleCitationExpand { claim_id }`
  - `RequestDraftRevisionEdit { revision_id, feedback_text }` (`blog-writer`에게 새 `DraftRevision` 생성 요청 — 기존 통과 `EvalReport` 자동 무효화)
  - `RequestChannelDraftSave { revision_id, content_sha256, channel, account_alias }` (축 A `factuality.gate == pass`일 때만 활성)
  - `OpenPublishApprovalModal { publish_intent_id }` (S5로 이동)
  - `StartBrowserView { session_id }` (S6로 이동)
  - `SetSessionMode { session_id, mode: SessionMode }` / `SetRuntimeProfile { runtime_id, model }` (정책·Spike 검증 통과 CLI 런타임/모델 전환; 실행 중 중복 기동 금지)
  - `SavePromptFavorite { id, label, body, task_mode, default_url, pinned }` / `DeletePromptFavorite { id }` / `ToggleSkillFavorite { skill_id }` / `InsertFavoriteToComposer { id }` (클릭 시 컴포저 삽입만 수행, 자동 전송 금지, `POL-UI-03`)

#### (e) 6대 상태 전이표

| 상태 | 진입 조건 | 화면 표시 및 인터랙션 | 허용 전이 |
| --- | --- | --- | --- |
| **초기 (Initial)** | 세션 진입 직후 `DraftRevision`·`EvalReport`·아티팩트 메타데이터 로딩 중 | 대화 헤더와 스켈레톤 버블 표시. 컴포저는 세션 확정 전 비활성화 | 데이터 수신 → 정상 또는 빈 상태 |
| **로딩 (Loading)** | `TaskState::Queued | Planning | Running | Retrying | Recovering` 또는 `streaming` 수신 중 | 스트리밍 델타 실시간 표시, 실행 중 도구 카드(`ToolStarted`), 단계 배지, 하단 "작업 취소" 버튼 활성. 원고 재평가 중에는 기존 `EvalReport`에 "새 수정본 평가 중 (이전 판정 재사용 불가)" 표기 | `AgentMessage` + `TaskState::Completed` → 정상 / `WaitingForApproval` → S5 유도 / 취소·실패 → 오류 |
| **정상 (Ready)** | 세션 활성 + 메시지/원고/평가서 로드 완료 | **모바일(iOS/Android):** 세로 뷰포트 ~80% 원고 정본 읽기 우선 + 상단 1줄 `EvalReport` 요약 필(축 A/B 분리 유지, 탭 시 상세 바텀 시트) + 하단 `[수정 요청하기]` 접힘 액션 바 + Author 친화 쿼터 칩. **데스크톱(GPUI):** 대화·원고·분리 `EvalReport` 분할 패인. `ImageInspector` `sensitive_leak` 시 해당 이미지 자동 가림 + `block` 배지 | 메시지 전송 / 리비전 전환 / EvalReport 시트 열기 / 임시저장 요청 / S5 승인 / S6 관전 |
| **빈 상태 (Empty)** | 새 세션 생성 직후 메시지·원고가 아직 없음 | "어떤 주제로 글을 쓸까요? 대상 독자·핵심 자료·원하는 채널을 알려주세요" 가이드 프롬프트 및 브리프 템플릿 칩 표시 | 첫 메시지 전송 → 로딩 |
| **오류 (Error)** | `TaskState::Failed`, `TaskState::Interrupted`, `PolicyDecision(allowed=false)`, `FacadeError::EmptyMessage|NoActiveSession`, `EvalReport.overall_verdict == fail` | 실패·정책 차단·중단 사유를 `Item::Notice` 및 오류 배너로 명시. `EvalReport.factuality.gate == fail` 또는 `ImageInspector == block`이면 "임시저장/발행 진행" 버튼 잠금(비보상 규칙). 아티팩트 256KB/700KB 초과 시 절단 안내 | 수정 지시 전송 → 로딩 / 작업 취소 |
| **오프라인·재연결 (Offline/Reconnecting)** | `connected == false` | 대화·원고 정본(캐시) 열람 유지, 상단 오프라인 배너 표시. 작성 중인 컴포저 초안은 로컬 보존하며, 전송 시 `cmd_id` 오프라인 대기 큐 상태 표시(또는 발행 요청 버튼 잠금) | 재연결 후 `resume_from(last_seq)` 동기화 → 정상 |

---

### S4. 저자 개인 평가서(`AuthorRubric`) 온보딩 및 관리

#### (a) 화면 목적 및 접근 주체
- **목적:** 저자별로 고유한 문체·구조·금지어·좋은 예·반례를 버전화된 **`AuthorRubric`**으로 생성·수정·승인·철회한다. 기존 글이 있는 저자(경로 1)와 글이 없는 저자(경로 2: **기본 3문항 30초 경량 A/B 선택기** + 무마찰 빠른 시작 **`"기본 기준으로 첫 글 바로 써보기"`**) 모두를 지원하며, 저자 간 데이터 혼합과 미명시 취향의 임의 추정을 차단한다.
- **접근 주체:** Author(본인 `author_id` 평가서 전용 생성·수정·버전 승인·철회) / Owner(본인 평가서 관리; 타 저자 평가서 교차 열람·병합 금지).

#### (b) 와이어프레임 구조

```text
┌────────────────────────────────────────────────────────┐
│ [상단 헤더] 내 글쓰기 평가서 (AuthorRubric)              │
│  현재 적용 버전: v3 (승인됨) · 용도: 정보성 · 채널: 네이버 │
│  [ + 새 평가서 / 온보딩 시작 ]   [ 버전 이력 (v1~v3) ]   │
├────────────────────────────────────────────────────────┤
│ [영역 A: 무마찰 온보딩 마법사 (최초 생성 또는 보완 시)]   │
│  ┌──────────────────────────────────────────────────┐  │
│  │ 빠른 시작: [ 기본 기준으로 첫 글 바로 써보기 ]  │  │
│  │   중립·명확 기준(사실성 엄격 유지)으로 첫 글을    │  │
│  │   먼저 작성하고, 수정 피드백을 학습해 v1 후보를   │  │
│  │   승인 요청합니다 (무승인 자동 승격 금지).        │  │
│  └──────────────────────────────────────────────────┘  │
│  ┌──────────────────────┐  ┌────────────────────────┐  │
│  │ 경로 1: 기존 글 분석  │  │ 경로 2: 3문항 30초 A/B │  │
│  │ • 동의받은 원문·수정  │  │   경량 선택기 (기본)    │  │
│  │   전후·반려본 업로드  │  │ • 같은 사실의 A/B 문단  │  │
│  │ • 특징별 근거 문장    │  │   3쌍만 빠르게 선택     │  │
│  │   확인 후 분류:       │  │   (도입·어조·마무리)    │  │
│  │   [필수|선호|예외]    │  │ • [A 선호] [B 선호]     │  │
│  │                      │  │   [둘 다 싫음] [건너뛰기]│  │
│  │                      │  │ • (선택) 상세 이유 추가  │  │
│  └──────────────────────┘  └────────────────────────┘  │
├────────────────────────────────────────────────────────┤
│ [영역 B: 현재 AuthorRubric 규칙 목록 (사실성 규칙 분리)] │
│  안내: "공통 사실성·안전 규칙은 모든 저자에게 고정 적용   │
│        되며, 여기서는 개인 문체·구조 취향만 관리합니다."  │
│  • [필수] 첫 문단에 핵심 결론과 이용 조건 명시 (근거 보기)│
│  • [선호] 과장 형용사 지양, 구어체 유지                  │
│  • [반례] 근거 없는 홍보 문구 금지                       │
│  [ 규칙 편집 ]  [ 충돌 검토(과거 글 vs 최근 선택) ]      │
├────────────────────────────────────────────────────────┤
│ [영역 C: 개인 성찰 개선 후보 (Candidate-Only Reflection)] │
│  (reflector가 추출하고 Holdout 통과한 본인 AuthorRubric   │
│   또는 MemoryEntry[AuthorProfile] 후보만 표시 —          │
│   SiteMemory/ProjectMemory 등 공용 후보는 S7 Owner 전용) │
│  • 후보 #12: 변경 Diff · 근거 트레이스 · [승인] [거절]   │
├────────────────────────────────────────────────────────┤
│ [영역 D: 데이터 동의 및 철회/삭제 (min_w_0)]             │
│  저장된 원문 N건 · 파생 예시 M건 · AuthorProfile 격리됨   │
│  [ 특정 원문 제거 ]   [ 전체 동의 철회 및 파생 데이터 삭제]│
└────────────────────────────────────────────────────────┘
```

#### (c) 바인딩 데이터
- **`[현행 AppSnapshot]`:** 없음 (현재 `crates/client/src/facade.rs`에 `AuthorRubric` 타입 미존재).
- **`[확장 예정 AppSnapshot]`:**
  - `rubrics: Vec<AuthorRubricSummaryVm>` (`rubric_id`, `author_id`, `purpose`, `channel`, `version`, `status: Draft | Active | Archived`, `updated_at`)
  - `active_rubric: Option<AuthorRubricDetailVm>` (`rules: Vec<RubricRuleVm>` [`priority: Required | Preferred | Exception`, `condition`, `good_examples`, `counter_examples`, `source_ref`], `conflicts_with_past: Vec<RubricConflictVm>`)
  - `rubric_onboarding: Option<RubricOnboardingVm>` (`path: ExistingDocs | QuickAb3Picker | StartWithBaseline`, `step`, `total_steps: u8` [경로 2 기본 `3`], `extracted_traits`, `current_pair: Option<AbParagraphPairVm>`)
  - `rubric_candidates: Vec<ImprovementCandidateVm>` (`candidate_id`, `author_id: String`, `target: ImprovementTarget`, `memory_layer: MemoryLayer`, `status: CandidateStatus`, `diff_summary`, `holdout_summary`) — **S4 표시 범위 불변식:** 오직 `target == AuthorRubric && candidate.author_id == current_author_id` 또는 `(target == MemoryEntry && memory_layer == MemoryLayer::AuthorProfile && candidate.author_id == current_author_id)`를 충족하는 본인 개인 후보만 프로젝션한다. 공용 메모리 계층(`SiteMemory`, `ProjectMemory`, `ExecutionTrace`, `EvaluationRecord`) 대상 `MemoryEntry` 및 `SkillPrompt`·`ChannelRecipe` 후보는 S4에서 전면 제외하고 **S7 Owner 관리 화면 전용으로 격리**한다 (`docs/POLICY.md` `POL-EVAL-04` 준수).
  - `rubric_provenance_summary: ProvenanceDeleteScopeVm` (`source_doc_count`, `derived_example_count`, `author_profile_entries`)

#### (d) 사용자 액션
- **`[현행 AppIntent]`:** 없음.
- **`[확장 예정 AppIntent]`:**
  - `StartRubricOnboarding { path: ExistingDocs | QuickAb3Picker | StartWithBaseline, purpose, channel }` (`StartWithBaseline`은 중립 기본 기준으로 첫 글 작성 세션(S3)을 즉시 열고, 첫 글 수정 피드백으로부터 `AuthorRubric` v1 승인 후보를 제안)
  - `UploadRubricSamples { files: Vec<SampleDocRef>, consent_confirmed: bool }` (동의 체크 필수)
  - `ClassifyExtractedTrait { trait_id, level: Required | Preferred | OneOffException }`
  - `SubmitAbComparison { pair_id, choice: PreferA | PreferB | RejectBoth | Hold, reason: Option<String> }` (3문항 경량 모드에서는 이유 입력 선택)
  - `ApproveRubricVersion { rubric_id, base_version, edits }` (저자 명시 승인으로만 새 버전 활성화)
  - `RollbackRubricVersion { rubric_id, target_version }`
  - `ResolveImprovementCandidate { candidate_id, approve: bool, reason: Option<String> }` (`HoldoutEvaluated { passed: true }` AND `((target == AuthorRubric) || (target == MemoryEntry && memory_layer == MemoryLayer::AuthorProfile))` AND `candidate.author_id == current_author_id`인 개인 후보만 S4에서 승인 버튼 활성. Host의 `promote_candidate`(`crates/core/src/coordinator.rs`) 확장 시 **호출자 역할 검증(`is_owner` vs `caller_author_id`)**을 필수로 포함하여, 공용 `MemoryEntry`(`SiteMemory`/`ProjectMemory`/`ExecutionTrace`/`EvaluationRecord`)·`SkillPrompt`·`ChannelRecipe` 승격은 `is_owner == true` 전용으로 강제하고 개인 `AuthorRubric`/`AuthorProfile`은 `is_owner || caller_author_id == candidate.author_id`만 허용한다. 위반 시 `UnauthorizedOwnerOnly`/`AuthorScopeViolation`으로 Fail-Closed 거부)
  - `RevokeRubricConsent { rubric_id, target_doc_ids: Option<Vec<String>>, delete_all: bool }` (원문 + 파생 예시 삭제 범위 명시 확인 후 실행)

#### (e) 6대 상태 전이표

| 상태 | 진입 조건 | 화면 표시 및 인터랙션 | 허용 전이 |
| --- | --- | --- | --- |
| **초기 (Initial)** | S4 탭 진입 후 본인 `author_id` 평가서 목록 조회 중 | 스켈레톤 카드 및 "내 평가서 불러오는 중..." 표시 | 조회 완료 → 정상 또는 빈 상태 |
| **로딩 (Loading)** | 업로드 원문 분석, 3문항 A/B 문단 쌍 생성, 새 버전 저장 또는 동의 철회 삭제 실행 중 | 분석/저장 진행 바 표시. 과거 사실 오류·일회성 광고 문구 제외 필터링 안내. 중복 저장 방지 | 완료 → 정상(검토 단계) / 실패 → 오류 |
| **정상 (Ready)** | 1개 이상 `AuthorRubric` 존재 | 활성 버전 규칙(필수/선호/반례), 버전 이력, 과거 글과 최근 선택 충돌 Diff, 첫 글 피드백/Holdout 통과 본인 개인(`AuthorRubric` / `MemoryEntry[AuthorProfile]`) `ImprovementCandidate` 승인 카드, 데이터 철회 범위 정상 표시 | 편집·버전 승인 / 후보 승인·거절 / 온보딩 추가 / 동의 철회 |
| **빈 상태 (Empty)** | 해당 `author_id`의 평가서가 0건 (신규 지인 저자) | 3가지 무마찰 진입 카드 노출: **① `"기본 기준으로 첫 글 바로 써보기"`** (첫 글 피드백 후 v1 후보 제안), **② `"30초 3문항 A/B 문단 고르기"`** (경로 2 기본), **③ `"내 기존 글로 만들기"`** (경로 1). "미명시 취향은 억지로 추정하지 않으며, 저자 승인 없이 자동 저장되지 않습니다" 안내 | 경로 선택 → 로딩 또는 S3 첫 글 작성 |
| **오류 (Error)** | 파일 형식/크기 초과, `AuthorScopeViolation`, `UnauthorizedOwnerOnly`(공용 `SiteMemory`/`ProjectMemory` 후보 승인 시도), Holdout 미통과 후보 승격 시도, 삭제 실패 | 원인 메시지(`Status.Danger`) 표시. 동의 철회 부분 실패 시 미삭제 파생 예시 목록을 숨기지 않고 재시도 버튼 제공 | 재시도 / 이전 단계 복귀 |
| **오프라인·재연결 (Offline/Reconnecting)** | `connected == false` | 현재 적용 중인 `AuthorRubric` 읽기 전용 조회 가능. 온보딩 분석·버전 확정·삭제 액션은 오프라인 시 비활성화(로컬 초안만 임시 유지) | 재연결 → 정상 |

---

### S5. 승인 대기함 & 외부 게시 최종 승인 모달

#### (a) 화면 목적 및 접근 주체
- **목적:** Host 정책 엔진이 `Decision::Ask`로 보류한 도구 실행을 검토·응답하고, 특히 외부 부작용인 **블로그 공개 발행(`mcp__pao__blog_publish`)**에 대해 **비개발자 친화 한국어 요약 + 점진적 공개(Progressive Disclosure) → 채널 `draft-read` 재조회 대조 → 분리 TTL(2~24h) 및 만료 시 원클릭 재검증(`[Re-verify & Reopen Approval]`) → 2단계 `Uncertain` 복구 마법사**와 **원격 저자 인증 지원 요청(`Request Owner Host Auth Help`)**을 안전하게 처리한다.
- **접근 주체:** Owner / Author (본인 세션·할당 계정 범위 승인; 정책상 Owner 전용 승인은 Author 기기에서 읽기 전용 안내만 표시하고 Host가 거부).

#### (b) 와이어프레임 구조

```text
[뷰 1: 승인 대기함 목록]
┌────────────────────────────────────────────────────────┐
│ [최우선 고정 배너 1: 2단계 Uncertain 결과 불명 복구 마법사]│
│  [주의] Status.Uncertain: "발행 결과를 확인할 수 없습니다"    │
│  채널·계정·원고 요약 표시 (※ 재발행 버튼 영구 잠금)      │
│  ── Step 1 ──────────────────────────────────────────  │
│  [ 1단계: 내 블로그에서 올라갔는지 확인하기 ]            │
│   (자동 blog_draft_read + 브라우저 스크린샷 증적 수집)   │
│   → 수집 결과: 최신 글 목록 스크린샷 · 원격 글 ID 표시   │
│  ── Step 2 (Step 1 확인 후 활성) ────────────────────  │
│  [ 이미 올라가 있어요 (완료) ]                           │
│  [ 안 올라갔어요 (임시저장으로 복귀) ]                    │
├────────────────────────────────────────────────────────┤
│ [조건부 배너 2: Host 인증 지원 요청 (POL-MEDIA-02)]      │
│  • (Owner Mac 뷰) "지인 A님이 네이버 로그인/2FA/CAPTCHA │
│    도움을 요청했습니다 (비밀·영상 미노출)"               │
│    [ Mac에서 인증 완료 후 재개 ]                         │
│  • (Author 모바일 뷰) "Owner에게 Mac 인증 도움을         │
│    요청했습니다 — 완료되면 자동으로 이어집니다"          │
├────────────────────────────────────────────────────────┤
│ [대기 중인 승인 카드 목록 (pending_approvals)]           │
│  ┌──────────────────────────────────────────────────┐  │
│  │ [Risk 배지] 쉬운 한국어 액션 요약 (최상단 강조)    │  │
│  │ 예: "네이버 블로그('내 맛집블로그')에 전체 공개로  │  │
│  │      발행할까요?"                                 │  │
│  │ 남은 시간: 게시 승인 11시간 42분 (일반 도구 10분)  │  │
│  │ ▸ 기술 상세 보기 ▾ (Author 기본 접힘 / Owner 펼침) │  │
│  │   └ tool_name · action_hash · recipe_version ·   │  │
│  │     revision_id · content_sha256 · raw JSON      │  │
│  │ • 일반 도구: [1회 승인] [세션 동안 승인*] [거절]    │  │
│  │ • browser_login / browser_resume: [1회 승인] [거절]│  │
│  │ • Owner 전용(Bash/Write/Edit/browser_login):       │  │
│  │   Author 단말은 ['Host Owner 승인 대기' 잠금 표시]  │  │
│  │ • blog_publish: [최종 본문 대조 후 승인 열기 →]    │  │
│  └──────────────────────────────────────────────────┘  │
│  ┌──────────────────────────────────────────────────┐  │
│  │ [만료된 게시 승인 카드 — DraftSaved 안전 보관 중]  │  │
│  │ "승인 유효 시간이 지났지만 임시저장 글은 그대로    │  │
│  │  보관되어 있습니다."                               │  │
│  │ [ 다시 확인하고 승인 열기 (Re-verify & Reopen) ]  │  │
│  │  (blog_draft_read 재조회 → 새 action_hash 발급)   │  │
│  └──────────────────────────────────────────────────┘  │
└────────────────────────────────────────────────────────┘

[뷰 2: 외부 게시 최종 승인 모달 (PublishIntent — ReadyForApproval 전용)]
┌────────────────────────────────────────────────────────┐
│ [모달 헤더] 최종 발행 확인 (1회성)   유효: 11시간 42분   │
├────────────────────────────────────────────────────────┤
│ [비개발자 친화 요약 카드 (최상단 고정)]                  │
│  "네이버 블로그('내 맛집블로그')에 전체 공개로           │
│   발행할까요?"                                          │
│  • 대상 채널: 네이버 블로그  • 계정: 내 맛집블로그       │
│  • 공개 범위: 전체 공개 (또는 이웃 공개/비공개)          │
│  • 카테고리: 맛집 리뷰       • 태그: #성수동 #파스타     │
│                                                        │
│  ▸ 기술 상세 보기 ▾ (Author 모바일 기본 접힘 /          │
│                      Owner 데스크톱 기본 펼침)          │
│    • tool: mcp__pao__blog_publish · recipe v2.1        │
│    • revision: rev_003 (SHA-256: 9a4f..c2)             │
│    • action_hash: 7c1e..90 · raw JSON payload          │
├────────────────────────────────────────────────────────┤
│ [채널 draft-read 재조회 대조 결과 (필수 통과 항목)]       │
│  [통과] 채널에서 다시 읽은 제목·문단·목록·링크가 원고와 일치   │
│  ┌──────────────────────────────────────────────────┐  │
│  │ (스크롤 가능) 채널에서 draft-read로 재조회한        │  │
│  │ 실제 최종 본문 미리보기 (원고와 차이 있으면 강조)   │  │
│  └──────────────────────────────────────────────────┘  │
├────────────────────────────────────────────────────────┤
│ [하단 액션 바 — 배경 탭 닫기/오승인 방지]                │
│  • ApproveForSession 절대 미제공                       │
│  • 재조회 불일치/만료 시 승인 버튼 비활성화              │
│  [ 거절 (사유 입력 가능) ]   [ 1회성 최종 발행 승인 ]    │
└────────────────────────────────────────────────────────┘
```

#### (c) 바인딩 데이터
- **`[현행 AppSnapshot]`:**
  - `pending_approvals: Vec<ApprovalCardVm>` (`session_id`, `request: ApprovalRequest { approval_id, task_id, tool, input, risk, action_hash, expires_at }`)
  - `connected: bool`, `last_error: Option<String>`
- **`[확장 예정 AppSnapshot]`:**
  - `pending_publish_intents: Vec<PublishApprovalVm>` (`publish_intent_id`, `approval_id`, `action_hash`, `state: DraftSaved | Reconciling | ReadyForApproval | Dispatching | Confirmed | Uncertain`, `plain_summary_ko: String`, `channel`, `account_alias`, `visibility`, `category: Option<String>`, `tags: Vec<String>`, `revision_id`, `content_sha256`, `recipe_version`, `ttl_secs: u64` [게시 승인 분리 TTL 2~24h vs 일반 도구 600s], `expires_at`, `is_expired: bool`, `can_reverify_reopen: bool`, `draft_read_verified: bool`, `draft_read_preview: Option<ReReadDraftVm>`, `mismatch_diffs: Vec<String>`, `remote_post_id: Option<String>`, `tech_details_default_expanded: bool` [Owner Desktop `true` / Author Mobile `false`])
  - `uncertain_publishes: Vec<UncertainPublishVm>` (`publish_intent_id`, `reason`, `wizard_step: Step1CheckBlog | Step2ConfirmChoice`, `last_checked_at`, `reconcile_result: Option<ReconcileEvidenceVm>` [`draft_read_summary`, `screenshot_artifact_ref`, `remote_post_id`])
  - `host_auth_help_requests: Vec<HostAuthHelpVm>` (`help_request_id`, `session_id`, `author_id`, `channel`, `account_alias`, `reason: Login | TwoFactor | Captcha | SessionExpired`, `status: PendingOwner | OwnerInProgress | Resolved`, `requested_at`)
  - `clock_offset_ms: i64` (Host 기준 만료 카운트다운 표시 보정)

#### (d) 사용자 액션
- **`[현행 AppIntent]`:**
  - `RespondApproval { approval_id, action_hash, response: ApprovalResponse }` (`ApproveOnce`, `ApproveForSession`[허용 도구 한정], `Reject { reason }`)
- **`[확장 예정 AppIntent]`:**
  - `OpenPublishApproval(PublishIntentId)` (최신 `draft-read` 대조 결과 확인)
  - `ReverifyAndReopenPublishApproval { publish_intent_id }` (만료된 게시 승인 카드에서 원클릭으로 `blog_draft_read` 재조회 → 새 `approval_id`·`action_hash` 발급 후 승인 모달 재오픈)
  - `ApprovePublishOnce { publish_intent_id, approval_id, action_hash, revision_hash }` (반드시 `ApproveOnce`만 전송; `ApproveForSession` 불가; `"기술 상세 보기"` 접힘 여부와 무관하게 암호화 해시 바인딩 유지)
  - `RejectPublish { publish_intent_id, approval_id, reason: Option<String> }`
  - `ReconcileUncertainPublish { publish_intent_id }` (2단계 복구 마법사 **Step 1**: 자동 `blog_draft_read` + `browser_screenshot` 증적 수집 — 발행 명령 재전송 금지)
  - `ConfirmUncertainResolution { publish_intent_id, outcome: ConfirmedPublished { remote_post_id } | ReturnToDraftSaved }` (2단계 복구 마법사 **Step 2**: `[이미 올라가 있어요 (완료)]` → `Confirmed` 또는 `[안 올라갔어요 (임시저장으로 복귀)]` → `DraftSaved`)
  - `CompleteOwnerHostAuthHelp { help_request_id }` (Owner 전용: Mac 로컬에서 로그인/2FA/CAPTCHA 완료 후 `browser_resume` 안전 재개)

#### (e) 6대 상태 전이표

| 상태 | 진입 조건 | 화면 표시 및 인터랙션 | 허용 전이 |
| --- | --- | --- | --- |
| **초기 (Initial)** | S5 진입 직후 `pending_approvals` 및 `PublishIntent` 동기화 중 | 카드 스켈레톤 표시. 만료 시각 계산 전 승인 버튼 잠금 | 동기화 완료 → 정상 또는 빈 상태 |
| **로딩 (Loading)** | `RespondApproval` 전송 후 `ApprovalResolved` 대기, `ReverifyAndReopenPublishApproval` 재조회 중, `Dispatching` 진행 중, 또는 `Uncertain` Step 1 증적 수집(`ReconcileUncertainPublish`) 중 | 해당 카드/모달 버튼 즉시 잠금(더블 클릭·중복 승인 방지) + 진행 표시기. 발행 중에는 "외부 채널 응답 대기 중 — 앱을 닫아도 Host가 의도를 추적합니다" 안내 | `ApprovalResolved` / `Confirmed` → 정상(또는 빈 상태) / 재조회 통과 → 모달 열림 / 응답 유실·중단 → **오류(`Uncertain`)** |
| **정상 (Ready)** | 1건 이상 유효 승인 대기, `ReadyForApproval` 게시 의도, 또는 Host 인증 지원 요청 존재 | 비개발자 친화 한국어 요약 최상단 표기 + `"기술 상세 보기 ▾"` 아코디언(Author 기본 접힘 / Owner Desktop 기본 펼침), 분리 TTL 카운트다운(게시 2~24h / 일반 도구 10분), `draft-read` 재조회 본문 대조 결과 표시. `browser_login`·`browser_resume`·`blog_publish`는 1회 승인만 노출하며, Owner 전용 도구(`Bash`/`Write`/`Edit`/`MultiEdit`/`NotebookEdit`/`browser_login`)는 Author 단말에서 `'Host Owner 승인 대기'` 잠금 상태로 표시 | 승인/거절 → 로딩 / Owner 인증 완료 → 재개 |
| **빈 상태 (Empty)** | 대기 중인 승인, 만료 게시 카드, 인증 지원 요청 및 미해결 `Uncertain` 건이 0건 | "현재 확인이 필요한 승인 요청이 없습니다" 표시 + 최근 처리 이력 요약(S3/S7 감사 로그 링크) | S2 홈 / S3 대화 이동 |
| **오류 (Error)** | `Resolution::Expired`, `ErrorCode::ApprovalMismatch` (원고·대상·레시피 변경), 두 기기 동시 승인 경합(선처리 완료), **`Uncertain`(결과 불명)**, `draft-read` 불일치 | • **만료된 게시 승인 카드:** `DraftSaved` 보존 안내 + 원클릭 **`[다시 확인하고 승인 열기 (Re-verify & Reopen)]`** 버튼 제공(기존 만료 `action_hash`는 차단, `blog_draft_read` 재대조 후 새 해시 발급)<br>• **해시 불일치/변경:** 승인 즉시 차단 + 재조회 안내<br>• **`Uncertain` 2단계 마법사:** `Status.Uncertain` 고정 배너 + **재발행 버튼 영구 잠금** + Step 1 `"내 블로그에서 올라갔는지 확인하기"`(`draft-read`+스크린샷) → Step 2 `[이미 올라가 있어요 (완료)]` vs `[안 올라갔어요 (임시저장으로 복귀)]` | `ReverifyAndReopenPublishApproval` → 로딩 / `ReconcileUncertainPublish` → Step 2 / S3 이동 |
| **오프라인·재연결 (Offline/Reconnecting)** | `connected == false` | **모든 외부 게시 승인(`blog_publish`) 및 민감 승인(`browser_login`) 버튼 즉시 비활성화** ("오프라인 상태에서는 발행을 승인할 수 없습니다"). 재연결 시 `last_seq`로 최신 승인 유효성·`Uncertain` 여부를 먼저 재확인 | 재연결 + 최신 상태 검증 → 정상 또는 오류(`Expired`/`Uncertain`) |

---

### S6. 실시간 브라우저 관전 (WebRTC Phase 1 & Phase 2 예약)

#### (a) 화면 목적 및 접근 주체
- **목적:** Mac Host의 격리된 Ego 브라우저 **작업 탭 1개**에서 진행되는 편집·임시저장 과정을 모바일/데스크톱에서 실시간으로 관전한다(1단계 `receive-only-tab-viewing`). 로그인·OTP·결제 등 민감 화면에서는 송출을 즉시 차단·가림 처리하고, 2단계(`exclusive-lease-remote-handoff`)를 위한 배타적 `BrowserLease` 제어 슬롯을 구조적으로 예약한다.
- **접근 주체:** Owner / Author (본인 활성 세션에 바인딩된 격리 작업 탭 1개만 관전 가능; 타 저자 탭 및 전체 데스크톱 화면 송출 전면 금지).

#### (b) 와이어프레임 구조

```text
┌────────────────────────────────────────────────────────┐
│ [상단 텔레메트리 바 (min_w_0)]                          │
│  [닫기]  MediaState 배지(Streaming|PreviewFallback|...) │
│          경로: ICE Direct / Private TURN / Noise Preview│
│          720p · 12fps · 지연 180ms · 누적 14.2MB        │
│  [조건부 배너: 세션 만료 사전 경고 — 로그인 갱신 권장]   │
├────────────────────────────────────────────────────────┤
│ [중앙 비디오 / 프리뷰 캔버스 (원본 aspect_ratio 유지)]   │
│  ┌──────────────────────────────────────────────────┐  │
│  │                                                  │  │
│  │      Ego 격리 작업 탭 1개 수신 전용 영상 뷰        │  │
│  │      (전체 데스크톱 캡처 금지, 프레임→AI 호출 0)   │  │
│  │                                                  │  │
│  │  [조건부 강제 오버레이 — PausedSensitive]          │  │
│  │   [잠금] 민감한 인증 화면 보호 중                      │  │
│  │   로그인·2FA·OTP·CAPTCHA·결제 화면은 송출·녹화·   │  │
│  │   AI 관측이 자동 중단됩니다.                       │  │
│  │   • (Owner Mac 뷰): Mac Host에서 직접 인증 완료 후 │  │
│  │     [ 인증 완료 · 작업 재개 ]                      │  │
│  │   • (원격 Author 모바일 뷰 — 물리적 막다른 길 해소):│  │
│  │     [ Owner에게 Mac 인증 도움 요청하기 ]           │  │
│  │     ("Request Owner Host Auth Help" 발송 →        │  │
│  │      비밀번호·민감 화면 노출 없이 Owner 로컬 인증) │  │
│  │   (브라우저 원격 제어 버튼 전면 숨김)              │  │
│  └──────────────────────────────────────────────────┘  │
├────────────────────────────────────────────────────────┤
│ [하단 컨트롤 바]                                        │
│  • [현재 단계 요약] channel-editor · 임시저장 진행 중    │
│  • [Phase 1] [일시정지/재개] [Preview 모드 전환] [종료] │
│  • [Phase 2 예약 슬롯 — Feature-Flag 비활성]            │
│    ┌────────────────────────────────────────────────┐  │
│    │ Lease 상태: [AI 제어 중 | 사용자 제어 중]       │  │
│    │ [제어권 인계 요청] / [제어 반납] (generation #N) │  │
│    └────────────────────────────────────────────────┘  │
└────────────────────────────────────────────────────────┘
```

#### (c) 바인딩 데이터
- **`[현행 AppSnapshot]`:** 없음 (현행 `crates/client`는 WebRTC 미구현; 정적 스크린샷 `mcp__pao__browser_screenshot` + `ReadArtifact`만 지원).
- **`[확장 예정 AppSnapshot]`:**
  - `media_view: Option<MediaViewVm>` (`media_session_id`, `browser_session_id`, `session_id`, `state: MediaState` [`Idle | Negotiating | Streaming | PreviewFallback | PausedSensitive | HandedOff | Revoked | Failed`], `transport_path: DirectIce | PrivateTurn | NoisePreview`, `is_receive_only: bool`, `stats: MediaStatsVm` [`width`, `height`, `fps`, `rtt_ms`, `bitrate_kbps`, `bytes_received`], `preview_frame_ref: Option<PreviewFrameVm>`, `sensitive_reason: Option<SensitiveBlockReason>`)
  - `browser_lease: Option<BrowserLeaseVm>` (`[Phase 2 예약]`: `lease_id`, `holder: None | Ai | User(device_id)`, `generation: u64`, `viewport_version: u64`, `ttl_remaining_ms: u64`, `phase2_enabled: bool`)

#### (d) 사용자 액션
- **`[현행 AppIntent]`:** 없음 (정적 스크린샷 조회는 `ReadArtifact { session_id, path }`).
- **`[확장 예정 AppIntent]`:**
  - `StartBrowserView { session_id }` (제어 채널 경유 인증된 시그널링 시작 — `MediaOffer`/`MediaAnswer`/`IceCandidate` 교환)
  - `StopBrowserView { media_session_id }` (명시적 종료 또는 앱 백그라운드 진입 시 자동 발행)
  - `SwitchToPreviewFallback { media_session_id }` (저대역폭/셀룰러 절약용 Noise 암호화 저주기 프리뷰 전환)
  - `RequestOwnerHostAuthHelp { session_id, browser_session_id, reason }` (원격 Author가 `PausedSensitive` 로그인·2FA·CAPTCHA 도달 시 Mac Host의 Owner에게 로컬 인증 지원을 요청 — 자격증명·민감 프레임 미노출)
  - `CompleteOwnerHostAuthHelp { help_request_id }` (Owner 전용: Mac에서 로컬 인증 완료 후 `browser_resume` 안전 재개)
  - `[Phase 2 예약]` `RequestBrowserControl { browser_session_id }` (`BrowserLease` 요청 — AI 정지 확인 후 발급)
  - `[Phase 2 예약]` `ReleaseBrowserControl { browser_session_id, lease_id }`
  - `[Phase 2 예약]` `SendBrowserInput { browser_session_id, lease_id, generation, viewport_version, frame_id, action_id, input }` (`PausedSensitive` 상태 또는 stale `generation` 시 Host 거부)

#### (e) 6대 상태 전이표

| 상태 | 진입 조건 | 화면 표시 및 인터랙션 | 허용 전이 |
| --- | --- | --- | --- |
| **초기 (Initial)** | `MediaState::Idle` (관전 시작 전) | 연결 대상 세션·단일 작업 탭 격리 안내 + 데이터 사용량 고지(예: 1Mbps 1시간 ≈ 450MB payload) + "관전 시작" 버튼 | `StartBrowserView` → 로딩 |
| **로딩 (Loading)** | `MediaState::Negotiating` (Noise 제어 채널 SDP/ICE 협상, 단기 TURN 자격증명 발급 중) | "격리된 작업 탭에 안전하게 연결 중 (DTLS-SRTP)..." 스피너 + 취소 버튼. 제한 시간 초과 시 자동으로 `PreviewFallback` 강등 시도 | ICE 연결 + 첫 디코딩 프레임 → 정상 / WebRTC 실패 → `PreviewFallback`(정상 강등) / 권한 거부 → 오류 |
| **정상 (Ready)** | `MediaState::Streaming` 또는 `MediaState::PreviewFallback` 또는 `MediaState::HandedOff` (Phase 2) | 실시간 작업 탭 영상(또는 저주기 암호화 프리뷰 배지) + 지연/FPS/전송량 표시. Phase 1은 수신 전용(화면 터치 시 제어 불가 툴팁). 앱 백그라운드 전환 시 영상만 자동 중단(작업·제어 채널 유지) | `PausedSensitive` 감지 → 민감 가림(오류/차단 계층) / `StopBrowserView` → 초기 / 단절 → 오프라인·재연결 |
| **빈 상태 (Empty)** | 연결된 세션에 열려 있는 Ego 브라우저 작업 탭이 없음 | "현재 실행 중인 브라우저 작업 탭이 없습니다. 편집 단계가 시작되면 여기에서 실시간으로 볼 수 있습니다." 안내 | S3 대화로 돌아가기 |
| **오류 (Error)** | `MediaState::PausedSensitive` (민감 화면 차단), `MediaState::Revoked` (기기 폐기·세션 종료), `MediaState::Failed` (탭 격리 불가, 사설 후보 없음 — 공개 Relay 몰래 전환 금지), `LeaseRejected` | • **`PausedSensitive`**: 즉시 영상 버퍼 폐기 + 잠금 가림 오버레이 표시 + 원격 제어 슬롯 숨김. 원격 Author에게는 **`[Owner에게 Mac 인증 도움 요청하기]`**(`RequestOwnerHostAuthHelp`) 버튼과 대기 상태 표시; Owner Mac에는 로컬 완료 버튼 표시(자격증명·민감 프레임 미노출)<br>• **`Revoked`**: 즉시 peer 종료 및 관전 화면 닫기 + 재페어링(S1) 유도<br>• **`Failed`**: 실패 원인 표시(전체 데스크톱 대체 송출 절대 금지) + Preview Fallback 또는 재시도 제공 | Owner Mac 로컬 인증 완료(`CompleteOwnerHostAuthHelp`) → 정상 / 재시도 → 로딩 / `Revoked` → S1 |
| **오프라인·재연결 (Offline/Reconnecting)** | Wi-Fi↔셀룰러 전환, VPN 해제, 제어/ICE 단절 | 영상 정지 + "네트워크 변경 감지 — bounded ICE 재협상 중" 배너 표시. 기존 작업·발행 명령은 절대 재실행하지 않으며, 제어 채널 복구 시 Host 이벤트로 작업 상태 먼저 복원 후 영상만 재협상 | ICE 복구 → 정상 / ICE 불가 → `PreviewFallback` 또는 종료 |

---

### 공용 시트: 개인 설정 (`Personal Settings Sheet` — 모바일 `설정` / 데스크톱 `[내 설정]`)

> **역할 분리 원칙:** Host 운영 설정(기기 초대·폐기, 계정 금고 쓰기, 스킬/레시피 승격, 멀티 모델/예산 정책)은 **S7 Owner 전용 콘솔**에 두고, 일상적인 **개인 환경설정과 본인 범위 읽기 요약**은 모든 사용자(Author·Owner)가 `S2~S5` 상단 우측 **`[설정]`** 또는 데스크톱 좌측 하단 **`[내 설정]`** 에서 1탭으로 열어 관리한다.

```text
┌────────────────────────────────────────────────────────┐
│ [헤더] 내 설정 (Personal Settings)               [닫기] │
├────────────────────────────────────────────────────────┤
│ 1. 화면 · 알림                                         │
│    • 테마: [ 시스템 | 라이트 | 다크 ]                    │
│    • 승인 요청 · 완료 알림 (앱 활성/로컬 알림 한정;      │
│      백그라운드 원격 푸시 APNs/FCM은 현 단계 미지원 고지) │
├────────────────────────────────────────────────────────┤
│ 2. 기본 실행 설정 (정책 허용 범위 내)                    │
│    • 새 세션 기본 모드: [웹: ego-browser | 일반 | 블로그 블로그]│
│    • 기본 CLI · 모델:  [ Claude · Sonnet ▾ ]            │
├────────────────────────────────────────────────────────┤
│ 3. 내 저장 프롬프트 · 즐겨찾기 (PromptFavorite 전체 관리)│
│    • 웹 쿠팡 최저가 확인           [핀] [편집] [삭제] │
│    • 웹 사내 대시보드 캡처         [핀] [편집] [삭제] │
│    • 블로그 맛집 리뷰 초안             [핀] [편집] [삭제] │
│    • [ + 새 프롬프트 추가 ] (비밀·토큰 저장 금지, POL-UI-03)│
├────────────────────────────────────────────────────────┤
│ 4. 브라우저 관전(S6) 데이터 절약                        │
│    • [v] 셀룰러 연결 시 PreviewFallback(저대역폭) 기본  │
├────────────────────────────────────────────────────────┤
│ 5. 내 허용 계정 · 연결 정보 (읽기 전용 · S1 재연결)      │
│    • 내 저자 ID: author-a · 허용 계정: author-a-naver   │
│    • 연결 경로: PAO E2E Relay (Noise IK · 연결됨)       │
│    • [ 호스트 연결 해제 / 다른 호스트 재페어링 (→ S1) ]  │
└────────────────────────────────────────────────────────┘
```

- **바인딩 데이터 (`[확장 예정 AppSnapshot]`):** `user_preferences: UserPreferencesVm` (`theme: System | Light | Dark`, `default_session_mode: SessionMode`, `default_runtime_id`, `default_model`, `cellular_preview_fallback: bool`, `notifications_enabled: bool`), `favorite_prompts: Vec<PromptFavoriteVm>`, `allowed_accounts_readonly: Vec<AccountSummaryVm>` (비밀 미포함), `actor_context`.
- **사용자 액션 (`[확장 예정 AppIntent]`):** `UpdateUserPreferences(UserPreferencesPatch)`, `SavePromptFavorite` / `DeletePromptFavorite` / `ReorderPromptFavorites`, `DisconnectHost` (로컬 세션 종료 후 S1 이동; 단 Host의 기기 폐기 `RevokeDevice`는 Owner S7 전용).
- **오프라인 · 오류 동작:** 오프라인 상태에서도 단말 로컬 설정(테마, 셀룰러 `PreviewFallback` 기본 사용)은 변경 가능하나, Host 동기화가 필요한 `PromptFavorite` 추가·편집·삭제는 잠금 처리하고 안내 배너를 표시한다. 저장·동기화 실패 시 `Status.Danger` 인라인 배너로 재시도 경로를 제공한다.

---

### S7. 운영자(Owner) 관리 화면

#### (a) 화면 목적 및 접근 주체
- **목적:** Mac Host 운영자가 기기 페어링·폐기, 계정 금고(`vault.enc`) 메타데이터, 스킬·채널 레시피 버전/롤백·Holdout 성찰 후보 승격, 멀티 모델·Provider·루트 예산 한도, 감사 로그를 단일 관리 콘솔에서 통제한다.
- **접근 주체:** **Owner 전용 콘솔** (macOS Desktop GPUI 로컬 토큰). Author/Device 모바일 기기에서는 모든 쓰기·타인 정보·전역 관리 탭을 숨기고 본인 범위 읽기 전용 요약(허용 계정 별칭·활성 스킬·정책 허용 모델 선택)만 제한 노출하며, Host(`apps/host/src/server.rs`)에서도 `Role::Owner`가 아닌 쓰기·전역 조회 요청을 전면 거부한다(P0 완료 기준).

#### (b) 와이어프레임 구조 (데스크톱 GPUI 기준)

```text
┌─────────────────────────────────────────────────────────────────────────┐
│ [상단 관리 탭 바 — Owner 전용 배지 표시]                                  │
│ [기기·QR] [계정 금고] [스킬·레시피] [모델·예산*] [워크플로] [통계·감사로그]│
├─────────────────────────────────────────────────────────────────────────┤
│ (선택된 탭 본문, min_w_0)                                                │
│                                                                         │
│ 1. [기기·QR] (현행 AdminTab::Devices)                                    │
│    • [ + 기기 추가 (1회용 QR 생성, 5분 만료) ]  [ 초대 JSON 복사 ]        │
│    • QR 이미지(고대비 고정 패딩) + PAO Relay URL + Tailscale 사설망 안내   │
│    • 페어링 기기 목록: 기기명 · 연결 저자(author_id*) · 페어링 시각 · [폐기]│
│      (폐기 확인 모달: 제어 연결 + WebRTC peer + 미사용 승인 동시 무효화)   │
│                                                                         │
│ 2. [계정 금고] (현행 AdminTab::Accounts)                                 │
│    • [ + 계정 추가 ]  안내: "비밀번호는 vault.enc(XChaCha20-Poly1305) 저장"│
│    • 계정 폼: ID · 서비스 · 별칭 · 용도 · allowed_origins · 아이디 ·      │
│      비밀번호(Masked, 비우면 기존 유지)                                   │
│    • 계정 목록: 메타데이터 + 허용 저자 매핑* + [수정] [삭제] (비밀 미노출) │
│                                                                         │
│ 3. [스킬·레시피] (현행 AdminTab::Skills + v2.1 PbD/Reflection 확장*)      │
│    • 로컬 경로 설치 입력 + [설치] · 목록(버전·SHA-256 잠금·allowed_tools) │
│    • [활성/비활성 토글] · 채널 레시피 버전 이력/롤백* · [PbD 시연 시작*]   │
│    • Holdout 통과 공용 ImprovementCandidate 큐* (Owner 전용):            │
│      SkillPrompt · ChannelRecipe · 공용 MemoryEntry(SiteMemory/          │
│      ProjectMemory/ExecutionTrace/EvaluationRecord) Diff·[승격] [거절]   │
│                                                                         │
│ 4. [모델·예산*] (확장 전용 + 현행 AdminTab::Stats 연동)                   │
│    • Provider/Runtime 목록(Claude Code/Antigravity CLI(`agy`)/Codex/      │
│      Gemini CLI/OpenCode/Direct/Local API)                               │
│      연결 테스트 · 설치 버전 · 인증 상태 · 가용 모델(`agy models` 등) ·   │
│      reasoning effort(`low~max`) · 외부 데이터 전송 정책                  │
│    • 역할/작업별 기본 모델(Main/Memory/Browser/Coding/Eval ↔ ModelTier)  │
│    • Root 예산 원장(Owner 상세): 정확한 USD · 토큰(입력/출력/추론/캐시) · │
│      예약/정산 현황 · CLI `unknown (CLI)` 분리 표기 · 저자별 일/월 쿼터   │
│      및 `PublishIntent` 승인 TTL(2~24h) 정책 설정                        │
│      (※ Author 모바일 S2/S3에는 친화적 쿼터 바 `오늘 N/M편`으로 추상화)   │
│                                                                         │
│ 5. [워크플로] (현행 AdminTab::Workflows)                                 │
│    • 실행 중/완료 WorkflowView 목록 · 단계별 StepState · [취소]           │
│                                                                         │
│ 6. [통계·감사로그] (현행 AdminTab::Stats + AdminTab::Audit)              │
│    • StatsInfo KPI 카드 (작업/성공/실패/중단/승인/정책차단/비용/평균지연)  │
│    • 최근 500건 Event 로그 (유형 필터 · 비밀 스크럽 보장 · 원문 JSON 펼침) │
└─────────────────────────────────────────────────────────────────────────┘
* 표시는 [확장 예정/목표] 영역.
```

#### (c) 바인딩 데이터
- **`[현행 AppSnapshot]` / `[현행 AppFacade::admin() & state()]`:**
  - `workflows: Vec<WorkflowView>` (`AppSnapshot.workflows`)
  - `admin().devices: Option<Vec<DeviceInfo>>` (`id`, `name`, `paired_at`)
  - `admin().invite: Option<String>` (1회용 QR JSON)
  - `admin().accounts: Option<Vec<AccountInfo>>` (`id`, `service`, `alias`, `purpose`, `allowed_origins`)
  - `admin().skills: Option<Vec<SkillInfo>>` (`id`, `version`, `builtin`, `description`, `allowed_tools`)
  - `admin().stats: Option<StatsInfo>` (`tasks`, `completed`, `failed`, `cancelled`, `interrupted`, `tool_calls`, `approvals_asked`, `approvals_rejected`, `policy_denials`, `cost_usd`, `mean_latency_ms`)
  - `admin().error: Option<String>`
  - `state().audit: VecDeque<Event>` (최대 500건, `AUDIT_KEEP = 500`)
- **`[확장 예정 AppSnapshot]`:**
  - 현행 `admin()`/`state()` 별도 접근을 `AppSnapshot.admin_panel: Option<AdminSnapshotVm>`으로 통합 프로젝션
  - `devices` 확장: `author_id`, `active_media_stream: bool`, `transport_kind`
  - `recipes: Vec<ChannelRecipeVm>` (`channel`, `active_version`, `versions`, `last_replay_passed`, `teaching_active`)
  - `improvement_candidates: Vec<ImprovementCandidateVm>` (`candidate_id`, `target: ImprovementTarget`, `memory_layer: MemoryLayer`, `author_id: Option<String>`, `status: CandidateStatus`, `holdout_passed`, `owner_approved`) — 공용 `MemoryEntry`(`SiteMemory`/`ProjectMemory`/`ExecutionTrace`/`EvaluationRecord`) 및 `SkillPrompt`·`ChannelRecipe` 승격 큐를 **S7 Owner 전용으로 격리** (`POL-EVAL-04` 준수)
  - `providers: Vec<ProviderProfileVm>` (`provider`, `runtime: Cli(Claude | Agy | Codex | Gemini | OpenCode) | DirectApi | LocalApi`, `installed_version`, `auth_ok`, `verified_models`, `supported_efforts`, `host_approval_verified: bool`, `data_egress_policy`)
  - `model_routing: ModelRoutingConfigVm` (티어/작업별 기본 런타임·모델·effort, 라우팅 전략, fallback 제한)
  - `budget_ledger: BudgetLedgerSnapshotVm` (일/월 USD 한도, `root_task_id`별 예약/정산 내역, CLI `unknown` 항목 분리, 루프 감지 이벤트)

#### (d) 사용자 액션
- **`[현행 AppIntent]`:**
  - `RefreshAdmin(AdminResource::Devices | Skills | Accounts | Stats)`
  - `CreateInvite`
  - `RevokeDevice(String)`
  - `SaveAccount { account: AccountInfo, username: String, password: Option<String> }`
  - `DeleteAccount(String)`
  - `InstallSkill(PathBuf)`
  - `SetSkillEnabled { id: String, enabled: bool }`
  - `CancelWorkflow(WorkflowId)`
- **`[확장 예정 AppIntent]`:**
  - `AssignDeviceAuthor { device_id, author_id }`
  - `StartTeaching { channel, test_account_alias }` / `StopTeaching { teaching_session_id }` (운영 계정 금지, 테스트 계정만 허용)
  - `PromoteCandidate { candidate_id }` / `RejectCandidate { candidate_id, reason }` / `RollbackRecipeVersion { channel, version }` (공용 `MemoryEntry[SiteMemory|ProjectMemory|ExecutionTrace|EvaluationRecord]`·`SkillPrompt`·`ChannelRecipe`는 `Role::Owner` 전용 — `promote_candidate` 호출자 `is_owner` 검증 + Holdout 통과 이중 게이트)
  - `UpsertProviderProfile(ProviderProfileDraft)` / `TestProviderConnection(ProviderId)` / `UpdateModelRouting(ModelRoutingConfigVm)`
  - `UpdateBudgetPolicy { daily_usd_limit, monthly_usd_limit, require_direct_api_for_hard_cap }`
  - `FilterAuditLog { event_type, session_id, query }`

#### (e) 6대 상태 전이표

| 상태 | 진입 조건 | 화면 표시 및 인터랙션 | 허용 전이 |
| --- | --- | --- | --- |
| **초기 (Initial)** | S7 진입 시 `admin().devices/skills/accounts/stats`가 `None` | 탭 진입과 동시에 `RefreshAdmin(...)` 자동 발행, 테이블 스켈레톤 표시 | `QueryResult` 수신 → 정상 또는 빈 상태 |
| **로딩 (Loading)** | 초대 생성, 기기 폐기, 계정 저장, 스킬 설치, Provider 연결 테스트, 후보 승격 실행 중 | 해당 버튼·행에 진행 표시기, 중복 제출 잠금. 계정 저장 시 비밀번호 입력 필드는 전송 직후 메모리/입력창에서 즉시 비움 | `QueryResult::Done` / 갱신 응답 → 정상 / `QueryResult::Error` → 오류 |
| **정상 (Ready)** | 관리 리소스 로드 완료 (Owner 토큰 확인) | 기기·QR, 계정 메타데이터(비밀 미표시), 스킬·레시피, 멀티 모델·예산, 워크플로, 통계·감사 로그 정상 렌더링 | 각 탭 CRUD / 새로고침 / 롤백 / 폐기 |
| **빈 상태 (Empty)** | 페어링된 기기 0대, 등록 계정 0건, 설치된 사용자 스킬 0건, 감사 이벤트 0건 | 각 탭별 명확한 첫 행동 가이드(예: "기기 추가 버튼으로 지인용 QR 초대를 만드세요", "블로그 테스트 계정을 금고에 등록하세요") 제공 | 첫 항목 생성 → 로딩 |
| **오류 (Error)** | `Role::Device`의 Owner 전용 액션 시도(`UnauthorizedOwnerOnly`), Relay 미설정 상태에서 `CreateInvite`, SHA-256 변조 스킬 로드 거부, Keychain 접근 실패, Holdout 미통과 후보 승격 시도 | `admin().error` / `FacadeError`를 `Status.Danger` 배너로 표시. Keychain 실패 시 새 키 덮어쓰기 없음을 명시(ADR-020). 비밀번호·토큰은 오류 로그에 절대 미표시 | 입력 수정 후 재시도 / 새로고침 |
| **오프라인·재연결 (Offline/Reconnecting)** | `connected == false` (로컬 Host 중단 등) | 마지막 캐시된 관리 데이터 읽기 전용 표시 + 모든 쓰기/폐기/설치/저장 버튼 비활성화. "Mac Host 데몬(`pao-host serve`) 연결 대기 중" 배너 표시 | Host 재연결 → 자동 `RefreshAdmin` → 정상 |

---

## 4. `AppFacade` 확장 계약 명세 (`crates/client/src/facade.rs`)

### 4.1 현행 계약 (`[현행 구현]` — 실제 코드 심볼 100% 대조)

`crates/client/src/facade.rs`에 이미 구현되어 단위 테스트로 검증된 심볼 목록이다.

| 심볼 분류 | 실제 심볼명 및 시그니처 (`crates/client/src/facade.rs`) | 비고 |
| --- | --- | --- |
| **포트** | `CommandTransport { fn send_command(&self, cmd: Command) -> CommandId; fn send_query(&self, query: Query) -> Uuid; }` | `Connection`에 구현됨, `MockTransport` 테스트 지원 |
| **진입점** | `AppFacade<T = Connection>`: `new(Option<T>)`, `attach_transport(T)`, `on_event(&ClientEvent)`, `dispatch(AppIntent) -> Result<DispatchAck, FacadeError>`, `snapshot() -> AppSnapshot`, `admin() -> &Admin`, `state() -> &State` (보조 메서드: `has_transport`, `selected_session`, `active_session`, `is_pending_create`, `set_last_error`, `set_admin_error`, `clear_admin_artifact`, `clear_admin_invite`) | `crates/ui/src/lib.rs`가 `AppFacade::dispatch`/`on_event`/`snapshot`을 이미 사용 중; `self.facade.state()`/`admin()` 직접 참조와 로컬 `View`/`AdminTab`만 잔여 이관 대상 `[부분 구현]` |
| **내비게이션** | `AppSection`: `Chat`, `Artifacts`, `Workflows`, `Admin` | 4종 |
| **사용자 의도 (`AppIntent`, 20종)** | `SelectSection(AppSection)`, `SelectSession(SessionId)`, `CreateSession { agent, model, workspace }`, `CloseSession(SessionId)`, `SendMessage { text }`, `SetModel { model }`, `RespondApproval { approval_id, action_hash, response }`, `CancelActiveTask`, `EmergencyStop`, `RunWorkflow(WorkflowSpec)`, `CancelWorkflow(WorkflowId)`, `RefreshAdmin(AdminResource)`, `ReadArtifact { session_id, path }`, `DeleteArtifact { session_id, path }`, `CreateInvite`, `RevokeDevice(String)`, `SaveAccount { account, username, password }`, `DeleteAccount(String)`, `InstallSkill(PathBuf)`, `SetSkillEnabled { id, enabled }` | `SendMessage`는 trim 후 빈 문자열 거부; `CancelActiveTask`는 `busy()` 태스크 필요; `RespondApproval`은 오프라인 큐잉 차단(`facade_forbids_offline_approval_queueing`) |
| **관리 리소스** | `AdminResource`: `Devices`, `Skills`, `Accounts`, `Stats` | `RefreshAdmin` 인자 |
| **디스패치 응답** | `DispatchAck`: `LocalStateChanged`, `CommandSent(CommandId)`, `QuerySent(Uuid)` | 로컬 상태 vs Host 명령/쿼리 구분 |
| **오류 (`FacadeError`, 4종)** | `Disconnected`, `NoActiveSession`, `EmptyMessage`, `NoRunningTask` | 프로토콜 내부 타입 비노출 |
| **뷰 스냅샷** | `AppSnapshot`: `connected`, `status`, `last_error`, `section`, `sessions: Vec<SessionSummaryVm>`, `active_session: Option<ActiveSessionVm>`, `pending_approvals: Vec<ApprovalCardVm>`, `workflows: Vec<WorkflowView>` | `SessionSummaryVm`(8필드), `ActiveSessionVm`(5필드), `ApprovalCardVm`(2필드) |

### 4.2 향후 확장 계약 (`[확장 예정/목표]` — P0~P5 마일스톤 매핑)

신규 기능은 모두 `crates/protocol`(v1 하위 호환: 필드 추가 시 `#[serde(default)]`, 기존 변형 유지)과 `crates/client/src/facade.rs`에 먼저 계약으로 추가한 뒤 iOS/Android/Desktop UI에서 소비한다.

#### (1) `AppSection` 확장안 `[확장 예정/목표]`

| 변형 | 대응 화면 | 도입 마일스톤 |
| --- | --- | --- |
| `Home` | S2 홈 · 세션 & 글 진행 대시보드 | P1 (블로그 수직 슬라이스) |
| `Chat` *(현행 유지)* | S3 대화 & 원고(`DraftRevision`/`EvalReport`) 검토 | 현행 + P1 확장 |
| `Rubrics` | S4 저자 개인 평가서(`AuthorRubric`) | P1 |
| `Approvals` | S5 승인 대기함 & 외부 게시 승인 모달 | P0/P2 |
| `BrowserView` | S6 실시간 브라우저 관전 (모달/인스펙터 연동) | P4 |
| `Artifacts` / `Workflows` / `Admin` *(현행 유지)* | S3 보조 / S2·S7 보조 / S7 Owner 관리 | 현행 + P0~P5 확장 |

#### (2) `AppIntent` 확장안 `[확장 예정/목표]`

| 대상 화면 | 확장 `AppIntent` 변형 | 설명 및 가드레일 | 도입 마일스톤 |
| --- | --- | --- | --- |
| **S1** | `SubmitInviteJson { json, device_name }`, `SubmitDirectPairing { endpoint_url, host_public_key, pair_code, device_name }`, `CancelPairing` | Owner 토큰 입력 금지; PAO Relay·Tailscale Direct 모두 `KeyStore` 포트(Apple Keychain / Android Keystore) 기기 키 기반 Noise IK 또는 per-device/per-author 서명 챌린지(1회용 `pair_code`/QR 포함, 성공 후 파기) 사용. `ws://` 평문은 루프백(`127.0.0.1`/`localhost`/`[::1]`) 또는 활성 검증 Tailnet(`100.64.0.0/10`, `*.ts.net`)만 허용, 그 외 `wss://` 강제 (`POL-SEC-03`) | P0 / 모바일 전환 |
| **S2/S3/설정** | `StartBlogBrief { author_id, channel, account_alias, rubric_version, initial_prompt }`, `StartGeneralSession { mode, initial_prompt }`, `SetSessionMode { session_id, mode }`, `SelectDraftRevision { session_id, revision_id }`, `RequestDraftRevisionEdit { revision_id, feedback_text }`, `RequestChannelDraftSave { revision_id, content_sha256, channel, account_alias }`, `SetRuntimeProfile { runtime_id, model }`, `SavePromptFavorite { id, label, body, task_mode, default_url, pinned }`, `DeletePromptFavorite { id }`, `ToggleSkillFavorite { skill_id }`, `UpdateUserPreferences(UserPreferencesPatch)`, `DisconnectHost` | 4,000자 요약 인계 금지(`revision_id`+SHA-256 참조); `factuality.gate == pass` 조건 검증; 즐겨찾기·개인 설정은 `author_id` 격리·컴포저 삽입 전용(자동 전송 금지)·비밀 저장 금지(`POL-UI-03`) | P1 / P2 / P5 |
| **S4** | `StartRubricOnboarding { path: ExistingDocs \| QuickAb3Picker \| StartWithBaseline, purpose, channel }`, `UploadRubricSamples { files, consent_confirmed }`, `ClassifyExtractedTrait { trait_id, level }`, `SubmitAbComparison { pair_id, choice, reason }`, `ApproveRubricVersion { rubric_id, base_version, edits }`, `RollbackRubricVersion { rubric_id, target_version }`, `ResolveImprovementCandidate { candidate_id, approve, reason }`, `RevokeRubricConsent { rubric_id, target_doc_ids, delete_all }` | `author_id` 엄격 격리, 3문항 30초 경량 A/B 기본 + `"기본 기준으로 첫 글 바로 써보기"`, 동의 철회 시 원문+파생 예시 제거 범위 추적. `ResolveImprovementCandidate`는 오직 `target == AuthorRubric` 또는 `(target == MemoryEntry && memory_layer == AuthorProfile && candidate.author_id == current_author_id)`인 본인 개인 후보만 허용(`SiteMemory`/`ProjectMemory` 공용 후보는 S7 Owner 전용) + `promote_candidate` 호출자 역할(`is_owner` vs `author_id`) 검증 필수 (`POL-EVAL-04`) | P1 |
| **S5** | `OpenPublishApproval(PublishIntentId)`, `ReverifyAndReopenPublishApproval { publish_intent_id }`, `ApprovePublishOnce { publish_intent_id, approval_id, action_hash, revision_hash }`, `RejectPublish { publish_intent_id, approval_id, reason }`, `ReconcileUncertainPublish { publish_intent_id }`, `ConfirmUncertainResolution { publish_intent_id, outcome }`, `CompleteOwnerHostAuthHelp { help_request_id }` | 비개발자 한국어 요약 + `"기술 상세 보기"` 점진적 공개, `draft-read` 재조회 대조 필수, `PublishIntent` 분리 TTL(2~24h) 및 만료 시 원클릭 재검증, `Uncertain` 2단계 복구 마법사(재발행 금지) | P0 / P2 |
| **S6** | `StartBrowserView { session_id }`, `StopBrowserView { media_session_id }`, `SwitchToPreviewFallback { media_session_id }`, `RequestOwnerHostAuthHelp { session_id, browser_session_id, reason }`, `CompleteOwnerHostAuthHelp { help_request_id }`, *(Phase 2)* `RequestBrowserControl { browser_session_id }`, `ReleaseBrowserControl { browser_session_id, lease_id }`, `SendBrowserInput { ... }` | 제어 평면 인증 시그널링, `PausedSensitive` 시 즉시 차단 + 원격 Author 인증 에스컬레이션(비밀·프레임 미노출), Phase 2 `BrowserLease` `generation` 바인딩 | P4 |
| **S7** | `StartTeaching { channel, test_account_alias }`, `StopTeaching { teaching_session_id }`, `PromoteCandidate { candidate_id }`, `RejectCandidate { candidate_id, reason }`, `RollbackRecipeVersion { channel, version }`, `UpsertProviderProfile(...)`, `TestProviderConnection(ProviderId)`, `UpdateModelRouting(...)`, `UpdateBudgetPolicy { ... }`, `AssignDeviceAuthor { device_id, author_id }` | 모두 `Role::Owner` 전용; `PromoteCandidate`는 공용 대상(`SkillPrompt`, `ChannelRecipe`, `MemoryEntry[SiteMemory\|ProjectMemory\|ExecutionTrace\|EvaluationRecord]`)을 S7 전용으로 격리하고 `promote_candidate` 호출자 `is_owner` 검증 + Holdout 통과 이중 게이트 강제 | P0 / P2 / P3 / P5 |

#### (3) `AppSnapshot` 및 `FacadeError` 확장안 `[확장 예정/목표]`

- **`AppSnapshot` 추가 필드 계획:**
  - `actor_context: ActorContextVm` (Owner/Device 역할, `author_id`, 연결 경로)
  - `offline_queue_len: usize` (재연결 대기 중인 `cmd_id` 수)
  - `blog_pipelines: Vec<BlogPipelineSummaryVm>` (S2 단계 바), `author_quota: Option<AuthorQuotaVm>` (S2/S3 Author 모바일 친화 쿼터 바), `session_expiry_warnings: Vec<SessionExpiryWarningVm>` (S2/S5/S6 세션 만료 사전 경고)
  - `active_draft: Option<DraftRevisionVm>`, `draft_revisions: Vec<DraftRevisionMetaVm>`, `active_eval_report: Option<EvalReportVm>`, `image_inspections: Vec<ImageInspectionVm>`, `session_mode: SessionMode`, `allowed_runtimes: Vec<RuntimeOptionVm>`, `favorite_prompts: Vec<PromptFavoriteVm>`, `user_preferences: UserPreferencesVm`, `allowed_accounts_readonly: Vec<AccountSummaryVm>` (S3 / 개인 설정)
  - `rubrics: Vec<AuthorRubricSummaryVm>`, `active_rubric: Option<AuthorRubricDetailVm>`, `rubric_onboarding: Option<RubricOnboardingVm>` (S4)
  - `pending_publish_intents: Vec<PublishApprovalVm>`, `uncertain_publishes: Vec<UncertainPublishVm>`, `host_auth_help_requests: Vec<HostAuthHelpVm>` (S5/S6)
  - `media_view: Option<MediaViewVm>`, `browser_lease: Option<BrowserLeaseVm>` (S6)
  - `admin_panel: Option<AdminSnapshotVm>` (S7 — 기존 `AppFacade::admin()`/`state()` 우회 호출을 단계적으로 제거하여 단일 스냅샷 원칙 완성)
  - `pending_candidates: Vec<ImprovementCandidateVm>`, `budget_ledger: Option<BudgetLedgerSnapshotVm>`, `providers: Vec<ProviderProfileVm>` (S4/S7)
- **`FacadeError` 추가 변형 계획:**
  - `UnauthorizedOwnerOnly` (Device 기기에서 Owner 전용 Intent 발행 시)
  - `AuthorScopeViolation` (타 저자 리소스 접근 시)
  - `DraftReadRequired` (`draft-read` 재조회 미완료 상태에서 발행 승인 시도 시)
  - `StaleRevisionHash` (원고 수정본 또는 대상·레시피 변경 후 구 해시로 승인 시도 시)
  - `UncertainPublishLocked` (`Uncertain` 상태에서 중복 발행 재시도 시)
  - `SensitiveScreenBlocked` (`PausedSensitive` 중 관전·입력 시도 시)
  - `LeaseRejected` (stale `generation` 또는 동시 제어 충돌 시)
  - `BudgetExceeded` (루트 예산 초과 시)
  - `InvalidInvite` (초대 JSON 파싱 또는 `room`/`host_public_key` 검증 실패 시)
  - `OfflineApprovalForbidden` (`connected == false` 오프라인 상태에서 `RespondApproval` 또는 게시 승인 발행 시도 시 큐잉·재연결 자동 재전송 차단)
  - `InsecureTransportRejected` (루프백 `127.0.0.1`/`localhost`/`[::1]` 외 원격 주소에서 평문 `ws://` 접속 시도 또는 비활성 VPN 인터페이스 시 차단, `wss://` 또는 Noise IK 강제)
- **UniFFI 모바일 바인딩 원칙 (`[확장 예정/목표]`):**
  - `crates/client`는 순수 값 타입(`AppIntent`, `AppSnapshot`, `FacadeError`)과 플랫폼 주입 포트(`KeyStore`)를 UniFFI로 노출한다.
  - SwiftUI(`ObservableObject`/`@Observable`)와 Compose(`StateFlow<AppSnapshot>`)는 `AppFacade::snapshot()`의 불변 스냅샷을 그대로 구독하고, UI 이벤트만 `dispatch(AppIntent)`로 전달한다.

---

## 5. 디자인 교체용 `DesignTokens` 추상 계약 · `DESIGN.md` 매핑 · 플랫폼 불변 규칙

### 5.1 디자인 가이드 소스 현황 (`project.config.json` & `design-guide` 스킬 기준)

| 항목 | 현재 값 (실측 확인) | 비고 |
| --- | --- | --- |
| 설정 파일 | `project.config.json` (`design` 블록) | 단일 원천 |
| 디자인 제공자 | `provider = "getdesign.md"` | `https://getdesign.md/` |
| MCP 서버 | `mcpServerName = "getdesign"`, `mcpUrl = "https://getdesign.md/api/mcp"` | `.mcp.json` / `.agents/plugins/getdesign/mcp_config.json` 및 전역 CLI 연동 |
| 가이드 경로 | `guidePath = "DESIGN.md"` | **존재 (`Coinbase-design-analysis`, `version: alpha`, 570줄)** |
| 확정 스타일 | `style = "coinbase"` | 출처: `https://getdesign.md/coinbase/design-md` |
| 현행 UI 테마 | `crates/ui/src/tokens.rs` (`DesignTokens::coinbase_light/dark` 23 시맨틱 토큰) | `[현행 구현]` GPUI 테마 계층 적용 완료(상태색 버튼 배경 채움 금지·정적 흰색 QR 보존·UI 이모지 0건 검증); SwiftUI/Compose 테마는 네이티브 전환 시 매핑 `[확장 예정/목표]` |

> **디자인 확정·교체 절차 (`design-guide` 스킬 준수):**
> 1. `designer` 또는 메인 세션(쓰기 권한 보유 역할)이 `getdesign` MCP 또는 공식 URL로 루트 `DESIGN.md`를 생성·갱신하며 `project.config.json#design.style`을 기록한다. (`ui-spec-writer`는 `DESIGN.md`와 `project.config.json`을 읽기 전용으로만 참조한다.)
> 2. 현재 확정된 `DESIGN.md`(Coinbase)는 아래 제5.2절의 `DesignTokens` 슬롯에 1:1로 매핑되며, 실제 UI 구현 시 SwiftUI(`Color`/`Font` Theme), Jetpack Compose(`CompositionLocal` Theme), GPUI(`DesignTokens` 구조체) 테마 레이어에만 바인딩한다.
> 3. **도메인 모델, `AppFacade`, IA, S1~S7 6대 상태 전이 로직은 향후 다른 `DESIGN.md`로 교체하더라도 단 한 줄도 수정하지 않는다.**

### 5.2 시맨틱 `DesignTokens` 계약 ↔ `DESIGN.md` (`coinbase`) 1:1 매핑

모든 화면(S1~S7)은 아래 **시맨틱 토큰 키**만 참조한다. 우측 열의 구체 값은 루트 `DESIGN.md` (`Coinbase-design-analysis`) 원문에서 1:1로 매핑했으며, `DESIGN.md`의 `Known Gaps`(Hover, Motion, Overlay)는 임의 값을 지어내지 않고 미정의 상태를 명시한다.

| 카테고리 | 시맨틱 토큰 키 | 의미 및 사용처 (S1~S7 매핑) | 현행 GPUI `Theme` 대응 (`crates/ui/src/lib.rs`) | `DESIGN.md` (`coinbase`) 매핑 값 |
| --- | --- | --- | --- | --- |
| **Surface** | `surface.canvas` | 앱 기본 배경 (라이트/다크 쌍) | `Theme.bg` | Light `{colors.canvas}` (`#ffffff`) / Dark `{colors.surface-dark}` (`#0a0b0d`) |
| **Surface** | `surface.panel` | 사이드바, 카드, 입력 영역 배경 | `Theme.panel` | Light `{colors.surface-soft}` (`#f7f7f7`) / Dark `{colors.surface-dark-elevated}` (`#16181c`) |
| **Surface** | `surface.elevated` | 승인 모달(S5), 팝오버, 드롭다운 상승 표면 | 없음 `[확장 예정]` | Light `{colors.surface-card}` (`#ffffff` + `1px {colors.hairline}`) / Dark `{colors.surface-dark-elevated}` (`#16181c`) |
| **Surface** | `surface.overlay` | 모달 백드롭, 오프라인/로딩 딤 레이어 | 없음 `[확장 예정]` | `DESIGN.md` 미명시 — `{colors.surface-dark}` (`#0a0b0d`) 기반 플랫폼 반투명 백드롭 |
| **Surface** | `surface.user_bubble` | 사용자 메시지 말풍선(S3) | `Theme.user_bubble` | Light `{colors.surface-strong}` (`#eef0f3`) / Dark `{colors.surface-dark-elevated}` (`#16181c`) *(단일 CTA 강조 원칙상 `primary` 배경 미사용)* |
| **Surface** | `surface.code` | 코드 블록, `action_hash`, `revision_hash`, 감사 JSON | `Theme.code_bg` | Light `{colors.surface-strong}` (`#eef0f3`) / Dark `{colors.surface-dark-elevated}` (`#16181c`) |
| **Surface** | `surface.sensitive_mask` | S6 민감 화면 차단(`PausedSensitive`) 및 `sensitive_leak` 이미지 가림 불투명 표면 | 없음 `[확장 예정]` | 불투명 `{colors.surface-dark}` (`#0a0b0d`) + `{colors.on-dark}` (`#ffffff`) |
| **Text** | `text.primary` | 본문, 원고 정본, 기본 레이블 | `Theme.text` | Light `{colors.ink}` (`#0a0b0d`) / Dark `{colors.on-dark}` (`#ffffff`) |
| **Text** | `text.secondary` | 보조 설명, 타임스탬프, 근거 출처 메타 | `Theme.muted` | Light `{colors.body}` (`#5b616e`), 보조 메타 `{colors.muted}` (`#7c828a`) / Dark `{colors.on-dark-soft}` (`#a8acb3`) |
| **Text** | `text.disabled` | 비활성 CTA(사실성 fail 시 발행 버튼, 오프라인 쓰기 버튼) | 없음 `[확장 예정]` | Light `{colors.muted-soft}` (`#a8acb3`) / Dark `{colors.on-dark-soft}` (`#a8acb3`) |
| **Text** | `text.inverse` | 강조 버튼·강조 배지 위 반전 텍스트 | 없음 `[확장 예정]` | `{colors.on-primary}` (`#ffffff`) / `{colors.on-dark}` (`#ffffff`) |
| **Accent** | `accent.primary` | 핵심 CTA(QR 스캔, 메시지 전송, 1회성 승인 확인) | `Theme.accent` | `{colors.primary}` (`#0052ff`, Coinbase Blue — 핵심 CTA·브랜드 링크 전용) |
| **Accent** | `accent.secondary` | 보조 액션(이전 버전 비교, 근거 펼치기, Preview 전환) | 없음 `[확장 예정]` | Light `{colors.surface-strong}` (`#eef0f3`) / Dark `{colors.surface-dark-elevated}` (`#16181c`) (`button-secondary-light`/`dark`) |
| **Accent** | `accent.hover` / `accent.pressed` | 포인터 호버 및 터치 프레스 상태 | 없음 `[확장 예정]` | Pressed `{colors.primary-active}` (`#003ecc`), Disabled `{colors.primary-disabled}` (`#a8b8cc`) *(Hover는 `DESIGN.md` 미명시)* |
| **Status** | `status.info` | 진행 중(`Running`, `Negotiating`, `Streaming`), 중립 안내 | `Theme.accent` 임시 겸용 | `{colors.primary}` (`#0052ff`, 텍스트/아이콘) + 중립 배지 `{colors.surface-strong}` (`#eef0f3`) |
| **Status** | `status.ok` | `factuality.gate == pass`, `supported`, `draft-read` 일치, `Confirmed` | `Theme.ok` | `{colors.semantic-up}` (`#05b169` — **텍스트·아이콘 전용, 배경 채움 금지**) |
| **Status** | `status.warn` | `Risk::Medium`, `partially_supported`, `ImageInspector::warn`, 오프라인·재연결, `PreviewFallback` | `Theme.warn` | `{colors.accent-yellow}` (`#f4b000`, 아이콘·보조 강조 전용; 본문 텍스트는 4.5:1 대비를 위해 `text.primary` 유지) |
| **Status** | `status.danger` | `Risk::High`, `contradicted`, `factuality.gate == fail`, `ImageInspector::block`, 정책 차단, 기기 폐기 | `Theme.danger` | `{colors.semantic-down}` (`#cf202f` — **텍스트·아이콘 전용, 버튼 배경 채움 금지**) |
| **Status** | `status.uncertain` | **`Uncertain`(결과 불명) 전용 상태** — `ok`(성공) 및 단순 `danger`와 시각·아이콘으로 명확히 분리, 재클릭 금지 배너 전용 | 없음 `[확장 예정]` | `DESIGN.md` 전용색 미명시 — 고대비 표면(`surface-dark`/`surface-strong`) + `accent-yellow`/`semantic-down` 구분 아이콘 + 명시적 한국어 라벨 병행 |
| **Border** | `border.subtle` / `border.strong` | 구분선, 카드 외곽, 입력창 테두리 | `Theme.border` | `subtle`: `1px {colors.hairline-soft}` (`#eef0f3`) / `strong`: `1px {colors.hairline}` (`#dee1e6`) |
| **Border** | `border.focus` | 키보드/스크린리더 포커스 링 (접근성 필수) | 없음 `[확장 예정]` | `2px {colors.primary}` (`#0052ff`, `text-input` 포커스 규칙) |
| **Typography** | `type.title` / `type.heading` / `type.body` / `type.caption` / `type.mono` | 계층형 문자 크기·행간·자간 스케일 (iOS 시스템 폰트 폴백 준수, ADR-023) | `MONO` 상수만 존재 | 대체 폰트 `Inter`(Display/Sans) + `JetBrains Mono`/`Geist Mono`(Mono). `title`: `title-lg` `32px/400`·`display-sm` `36px/400` *(Display weight 400 유지)*; `heading`: `title-md` `18px/600`·`title-sm` `16px/600`; `body`: `body-md` `16px/400`·`body-sm` `14px/400`; `caption`: `13px/400`·`12px/600`; `mono`: `number-display` `18px/500` |
| **Spacing** | `space.xs` ~ `space.xxl` | 패딩·간격 리듬 (4pt/8pt 기반 추상 단계) | 하드코딩 `p_*`/`gap_*` | 4px 기준: `xxs` `4px` · `xs` `8px` · `sm` `12px` · `base` `16px` · `md` `20px` · `lg` `24px` · `xl` `32px`(카드) · `xxl` `48px` · `section` `96px` |
| **Radius** | `radius.none` / `sm` / `md` / `lg` / `pill` | 카드, 말풍선, 배지, 버튼 모서리 반경 | 하드코딩 `rounded_*` | `none` `0px`(CTA 금지) · `xs` `4px` · `sm` `8px` · `md` `12px`(입력창) · `lg` `16px` · `xl` `24px`(카드) · `pill` `100px`(모든 CTA·배지·검색창) · `full` `9999px`(원형 아이콘) |
| **Elevation** | `elevation.flat` / `raised` / `modal` / `popover` | 계층별 그림자·깊이감 (다크 모드 시 표면 명도/테두리 보강) | 없음 `[확장 예정]` | `flat`(그림자/테두리 없음, 80% 표면) · `hairline`(`1px #dee1e6`) · `soft drop`(`0 4px 12px rgba(0, 0, 0, 0.04)`, 단일 그림자 티어) · 다크 모드는 `{colors.surface-dark-elevated}` 카드 레이어링 |
| **Motion** | `motion.fast` / `motion.normal` / `motion.reduced` | 상태 전이 애니메이션 길이 (`Reduce Motion` OS 설정 시 즉시 전환) | 없음 `[확장 예정]` | `DESIGN.md` Known Gaps(`Animation timings out of scope`) — OS 기본 모션 및 `Reduce Motion` 즉시 전환 준수 |

> **`DESIGN.md` (`coinbase`) 적용 시 주요 제약 (Do's & Don'ts 연계):**
> - **단일 브랜드 강조색:** Coinbase Blue(`#0052ff`)만 액션 강조색으로 사용하며, 상태색(`#05b169`, `#cf202f`, `#f4b000`)을 버튼 배경으로 채우지 않는다.
> - **Display Weight 400 고정:** 큰 제목을 Bold(`700`) 처리하지 않고 `400`으로 차분한 톤을 유지한다.
> - **Pill / Card 반경 일관성:** 모든 CTA 버튼(`44px` 이상, 히어로 `56px`)은 `pill`(`100px`), 카드는 `xl`(`24px`), 입력창은 `md`(`12px`), 아이콘 플레이트는 `full`(`9999px`)을 사용한다.
> - **라이선스 폰트 대체:** `CoinbaseDisplay`/`CoinbaseSans` → `Inter`(및 플랫폼 시스템 폰트 폴백), `CoinbaseMono` → `JetBrains Mono` 또는 `Geist Mono`를 사용한다(수치·예산·해시 표기에 Mono 적용).

### 5.3 플랫폼 공통 불변 규칙 (어떤 `DESIGN.md` 스타일보다 항상 우선)

1. **레이아웃 및 줄바꿈 규칙 (ADR-023 — 실측 회귀 방지):**
   - 가로 flex/HStack/Row 내부의 가변 폭 자식(`flex_1` / `weight(1f)` / `frame(maxWidth: .infinity)`)은 반드시 **`min_w_0`**(축소 허용) 제약을 부여해 긴 한국어 문장·URL·해시·도구 출력이 컨테이너를 밀어 넘치지 않게 한다.
   - 대화 말풍선 최대 폭은 뷰포트의 **85%** 이하로 제한한다.
   - 모든 이미지(첨부 이미지, 스크린샷, WebRTC 캔버스)는 원본 비율 상자(`aspect_ratio`) + `Contain` 맞춤으로 렌더링한다.
   - 대화 입력창(컴포저)은 내용에 따라 자동 확장하되 **최대 6줄**에서 내부 스크롤로 전환한다.
2. **Safe Area 및 키보드 인셋:**
   - iOS(노치/Dynamic Island/홈 인디케이터), Android(상태바/내비게이션 바/제스처 인셋), 온스크린 키보드 높이를 모든 화면(S1~S7)에 필수 반영한다 (`bottom = max(ime.bottom, safe_area.bottom)` — `crates/ui/src/lib.rs:2125-2127` 준수; SwiftUI `safeAreaInset`, Compose `WindowInsets.safeDrawing` + `imePadding`).
3. **한글 IME 조합 보호 (ADR-012):**
   - 한글·일본어 등 IME 조합 중(`marked_range.is_some()` / iOS `markedTextRange != nil` / Android `TextFieldValue.composition != null`)에는 `Enter`/`Return` 키가 절대 메시지 전송(`SendMessage`)을 트리거하지 않는다.
   - Desktop은 `Enter` 전송 / `Shift+Enter` 줄바꿈, 모바일은 키보드 `Return` 줄바꿈 + 명시적 전송 버튼으로 오전송을 원천 차단한다.
4. **다크/라이트 모드 및 QR 예외:**
   - 모든 UI 요소는 `DesignTokens`의 라이트/다크 대응 쌍을 사용해 OS 외관 전환에 즉시 반응한다.
   - 단, S7의 페어링 QR 코드 영역만 카메라 인식 안정성을 위해 고대비 정적 밝은 배경 + 어두운 모듈 + 충분한 Quiet Zone 패딩을 유지한다(`crates/ui/src/lib.rs:2062-2082` 원칙 보존).
5. **접근성 (Accessibility):**
   - **색상 단독 전달 금지:** `EvalReport`의 사실성(`supported`/`partially_supported`/`contradicted`/`unverifiable`), `Risk`(`Low`/`Medium`/`High`), `Uncertain`(결과 불명), `PausedSensitive`(민감 화면 가림)는 색상 토큰과 함께 **명시적 한국어 라벨 + 구분 아이콘 + 스크린리더(VoiceOver/TalkBack) 접근성 설명**을 반드시 병행한다.
   - **동적 폰트 및 터치 타깃:** iOS Dynamic Type / Android Font Scale 확대 시에도 버튼·배지 텍스트가 잘리지 않고 줄바꿈/스크롤되어야 하며, 인터랙티브 요소의 최소 터치 영역은 iOS `44×44pt`, Android `48×48dp`를 보장한다.
   - **명암 대비 및 포커스:** 본문 텍스트 최소 `4.5:1`, 대형 텍스트·아이콘·포커스 링(`border.focus`) 최소 `3:1`(WCAG AA)을 어떤 `DESIGN.md` 스타일 적용 시에도 강제 검증한다.
6. **보안·프라이버시 UI 불변식:**
   - 비밀번호·토큰 입력 필드는 항상 마스킹 처리하고 복사/클립보드 추출을 차단한다(`crates/ui/src/input.rs` `TextInput::masked()` 규칙을 SwiftUI `SecureField` / Compose `PasswordVisualTransformation`에 동일 적용).
   - 모바일 앱이 백그라운드/앱 스위처로 전환될 때 민감 화면(S5 최종 게시 승인 모달, S6 브라우저 관전, S7 계정 폼)의 OS 프리뷰 스냅샷을 가림 처리하고, S6 영상 스트림은 즉시 일시정지한다.
   - 승인·발행 UI는 `draft-read` 재조회 미완료, 해시 불일치, 오프라인, `Uncertain` 상태에서 승인/재발행 버튼을 절대 활성화하지 않는다(Fail-Closed).
7. **UI 이모지 전면 금지 (기하학적 아이콘 단일 원칙):**
   - 모든 플랫폼(iOS SwiftUI, Android Compose, macOS GPUI)과 HTML/PNG 시안의 버튼·배지·배너·탭·상태 표시·빈 상태/오류 문구에는 **이모지(유니코드 이모지 및 장식용 픽토그램 포함)를 절대 사용하지 않는다.**
   - 시각적 구분이 필요한 경우 플랫폼 공식 기하학적 벡터 아이콘(SF Symbols / Material Symbols / 미니멀 SVG)과 명시적 한국어 텍스트 라벨만 사용한다.
8. **파괴적 액션 확인 다이얼로그 & 비차단 토스트 피드백:**
   - 되돌리기 어려운 액션(`DeleteArtifact`, `CloseSession`, `DeletePromptFavorite`, `RevokeDevice`, `EmergencyStop`, `RevokeRubricConsent`)은 실행 전 **명시적 확인 다이얼로그**를 반드시 거친다.
   - `복사됨`, `프롬프트 저장됨`, `승인 전달됨` 같은 비파괴 완료 피드백은 하단 비차단 토스트(자동 소멸)로 알리되, `Uncertain`(결과 불명)이나 보안·정책 오류는 절대 토스트로 덮어 사라지게 하지 않고 지속 배너로 유지한다.

---

## 6. 완료 전 자가 점검 및 추적표

### 6.1 스킬 체크리스트 검증 결과

| 점검 항목 (`pao-ui-spec-writer` & `design-guide`) | 충족 여부 | 검증 근거 |
| --- | --- | --- |
| `crates/client/src/facade.rs` 실제 심볼(`AppFacade`, `AppIntent` 20종, `AppSnapshot`, `AppSection`, `FacadeError`, `SessionSummaryVm`, `ActiveSessionVm`, `ApprovalCardVm`) 100% 일치 및 현행/확장 구분 | **통과** | 제0장, 제3장 (c)/(d), 제4.1~4.2절에 `[현행 구현]` / `[부분 구현]` / `[확장 예정/목표]` 태그로 명확 분리 (`crates/ui`의 `AppFacade` 기연동 및 잔여 이관 범위 포함) |
| S1~S7 모든 화면에 (a) 목적·접근주체, (b) ASCII 와이어프레임, (c) 바인딩 데이터, (d) 사용자 액션, (e) **6대 상태(초기/로딩/정상/빈/오류/오프라인·재연결)** 누락 없이 작성 | **통과** | 제3장 S1, S2, S3, S4, S5, S6, S7 각각 5대 항목 및 6대 상태 전이표 완비 |
| 정책 불변식(재조회 대조, `Uncertain` 재클릭 금지, 비보상 사실성/취향 분리, `PausedSensitive` 민감 화면 가림, Owner/Device 분리, `author_id` 격리, PAO Relay 기본 + Tailscale 고급 옵션) UI 흐름 반영 | **통과** | 제2.3절, S1, S3, S4, S5, S6, S7 및 제5.3절 반영 완료 |
| `project.config.json#design` 및 루트 `DESIGN.md`(`coinbase`) 출처 준수, `DesignTokens` 1:1 매핑 및 Known Gaps 임의 창작 금지 | **통과** | 제0장, 제5.1~5.2절에서 `style = "coinbase"` / `DESIGN.md` 원문 토큰 매핑 완료 및 미명시 항목(Hover·Motion·Overlay) 명시 |
| 쓰기 경로 제한 준수 (`docs/UI_SPEC.md` 외 파일 무수정) | **통과** | `docs/UI_SPEC.md` 1개 파일만 작성 |

### 6.2 핵심 보안·정책 불변식 ↔ 화면 반영 추적표

| 정책·아키텍처 불변식 | UI 반영 화면 및 메커니즘 |
| --- | --- |
| **지인 기본 경로(PAO Relay + QR 1회 스캔) & Tailscale 고급 옵션** | **S1**: 기본 영역에 카메라 QR 스캔 + 클립보드 붙여넣기 배치, Tailscale Direct는 접힘 토글 + Owner 토큰 입력 금지 + 기기 키 기반 Noise IK/서명 챌린지(1회용 페어링 코드/QR 포함) + 루프백·검증된 Tailnet(`100.64.0.0/10`, `*.ts.net`) 외 `wss://` 강제 (`POL-SEC-03`) |
| **원고 4,000자 요약 절단 금지 (`DraftRevision` ID + SHA-256)** | **S3 / S5**: 원고 정본 패널 전체 렌더링, `revision_id` + `content_sha256` 명시 및 승인 모달 바인딩 |
| **사실성 비보상 (`EvalReport` 축 A/B 분리) & 모바일 읽기 우선** | **S3**: 모바일은 세로 뷰포트 ~80% 원고 읽기 우선 + 1줄 분리 요약 필(탭 시 축 A/B 바텀 시트) + 하단 `[수정 요청하기]` 접힘 액션 바; 데스크톱은 분할 패인. 합산 점수 금지, 사실 오류 1건 시 임시저장 잠금 |
| **`AuthorRubric` 무마찰 온보딩 · `author_id` 격리 · 동의 철회** | **S4**: `"기본 기준으로 첫 글 바로 써보기"`(첫 글 피드백 후 v1 승인 후보 제안) + 3문항 30초 경량 A/B 선택기(경로 2 기본) + 기존 글 업로드(경로 1), 본인 평가서만 조회, 철회 시 원문+파생 예시 삭제 범위 추적 |
| **외부 게시 `draft-read` 대조 · 분리 TTL/원클릭 재검증 · 2단계 `Uncertain` 복구** | **S5**: 비개발자 한국어 요약 + `"기술 상세 보기"` 점진적 공개(Author 접힘/Owner 펼침), `PublishIntent` 분리 TTL(2~24h) 및 만료 시 `[Re-verify & Reopen Approval]`, `ApproveForSession` 제거, `Uncertain` 재발행 영구 잠금 + Step 1 확인(`draft-read`+스크린샷) → Step 2 `[이미 올라가 있어요]`/`[안 올라갔어요]` |
| **WebRTC 1단계 수신 전용 · 민감 화면 가림 · 원격 인증 에스컬레이션** | **S6 / S5**: 단일 탭 수신 전용 뷰, 세션 만료 사전 경고, `PausedSensitive` 불투명 가림 오버레이 + 원격 Author용 `[Owner에게 Mac 인증 도움 요청하기]`(비밀·프레임 미노출) → Owner Mac 로컬 완료 후 재개, `PreviewFallback`, Phase 2 `BrowserLease` 예약 슬롯 |
| **Owner/Device 역할 분리 · 쿼터 추상화 vs 정확한 원장 · Candidate-Only 성찰** | **S2 / S3 / S4 / S7**: Author 모바일 `S2`/`S3`는 친화적 쿼터 바(`오늘 작성 가능 3/5편` · `여유/주의/한도 도달`), S4는 본인 `author_id`의 `AuthorRubric` 및 `MemoryEntry(AuthorProfile)` 후보만 승인 가능, Owner Desktop `S7`은 정확한 USD·토큰·`unknown (CLI)` 원장 및 공용 `MemoryEntry(SiteMemory/ProjectMemory)`·`SkillPrompt`·`ChannelRecipe` 승격·관리 제어(`Role::Owner` 및 `promote_candidate` 호출자 역할 검증 이중 강제) |
