# ORCHESTRATION — PAO 이중 에이전트 오케스트레이션 기획 및 아키텍처 명세

> 목적: Personal Agent OS(PAO) v2.1 마이그레이션과 향후 기능 확장을 **일관된 품질·보안·확장성**으로 추진하고, 앱 내부의 사용자 상호작용 에이전트까지 **단일 계약(Single Source of Truth)** 으로 통제하기 위한 오케스트레이션 설계서다.

---

## 1. 설계 철학과 핵심 원칙

1. **권한 분리와 단일 권위 (Single Authority & Least Privilege)**
   - 어떤 에이전트도 스스로 권한을 확장하지 못한다.
   - 런타임 상태·승인·예산·브라우저 소유권의 최종 권위는 Mac Host의 `Single Actor`([apps/host/src/engine.rs](../apps/host/src/engine.rs))가 유지한다.
   - 모든 에이전트는 자신에게 부여된 `CapabilityScope`(허용 도구·경로·Origin·예산·승인 정책) 안에서만 동작한다.
2. **엄격한 중복 제거 (Strict DRY)**
   - 구축용 에이전트(Build Plane)와 사용자 상호작용 에이전트(Runtime Plane)는 서로 다른 역할을 수행하지만, **프로필·권한·모델 라우팅·정책 평가 계약은 하나의 도메인 모델(`pao_core::orchestration`)과 단일 선언 파일(`.agents/orchestration/registry.json`)** 을 공유한다.
   - 기존 Host 정책 엔진(`pao_core::evaluate`)을 복제하지 않고, 에이전트 권한 필터를 감싸는 **데코레이터 합성(`evaluate_agent_action`)** 으로 확장한다.
3. **디자인 변경에 강한 저결합 구조 (Explicit Facade + Headless ViewModel + `DesignTokens`)**
   - 비주얼 디자인 가이드(`project.config.json#design` → `DESIGN.md`, 현재 `coinbase`)가 향후 전면 교체되더라도 도메인 로직이 흔들리지 않도록 설계한다.
   - 앱의 모든 비즈니스 기능은 **명시적 퍼사드(`pao_client::facade::AppFacade`)** 뒤에 숨기고, 화면 계층(`crates/ui`)은 **불변 스냅샷(`AppSnapshot`)과 의도(`AppIntent`)** 만 주고받는다.
   - 디자인 개편 시 교체되는 범위는 프레젠테이션(렌더러·디자인 토큰)으로 한정되며, 프로토콜·상태 동기화·권한 검증 로직은 수정하지 않는다.
4. **동시성과 안전성 (Single Actor + Bounded Workers)**
   - 상태 전이는 단일 Actor로 직렬화하여 경쟁 조건을 제거하고, 무거운 추론·관측·검증 작업은 제한된 워커에서 병렬 실행한다.
   - 공유 워크스페이스와 브라우저 탭에는 배타적 리스(Lease)를 부여해 동시 쓰기를 금지한다.
5. **사람이 한눈에 이해하는 물리적 구조**
   - 폴더 이름과 모듈 경계만으로 "이 코드가 어느 책임 계층에 속하는지" 즉시 파악할 수 있게 계층을 분리한다.

---

## 2. 이중 오케스트레이션 구조 (Dual-Plane Architecture)

PAO의 오케스트레이션은 **구축 평면(Build Plane)** 과 **런타임 평면(Runtime Plane)** 두 축으로 나뉜다.

```text
================================================================================
[Plane 1] 구축 오케스트레이션 (Build / Delivery Plane — .agents/, 10인 체계)
================================================================================
                          ┌──────────────────────────┐
                          │    메인 에이전트: PM      │
                          │  문서 갱신/요약 · 계획    │
                          │  작업 분해 · 게이트 판정  │
                          └────────────┬─────────────┘
                                       │ (단일 계약: registry.json)
   ┌───────────────────────────┬───────┴───────┬───────────────────────────┐
   ▼                           ▼               ▼                           ▼
[명세 작성 3인]            [구현·디자인 2인]   [품질·검증·보안 3인]        [성찰 1인]
• policy-writer (POLICY)   • developer        • qa (TDD/Holdout)          • reflector
• prd-writer (PRD)         • designer         • verifier (읽기 전용)        (읽기 전용,
• ui-spec-writer (UI_SPEC)   (DESIGN.md)      • security (읽기 전용)         Idle 0회)

================================================================================
[Plane 2] 사용자 상호작용 오케스트레이션 (Runtime Plane — crates/core + host, 6인)
================================================================================
   Desktop / Mobile UI ──(AppIntent / AppSnapshot)──▶ AppFacade (crates/client)
                                                           │ Direct WS / Noise IK
                                                           ▼
                                            Host Single Actor (apps/host)
                                                           │
                                    AgentRegistry + PolicyFirstRouter (crates/core)
                                                           │ (권한 교집합 · 예산 · 모델 할당)
           ┌───────────────────────────┬───────────────────┴───────────────────┐
           ▼                           ▼                                       ▼
 [블로그 4역할 파이프라인]    [범용 웹 자동화]                         [시각 검수]
 • blog-pm (조율)             • browser-operator                       • image-inspector
 • blog-writer (작성)           (Ego 고정 템플릿, 일반 웹 작업)           (읽기 전용 비전 QA)
 • blog-evaluator (평가)
 • channel-editor (임시저장·재조회·승인 후 발행)
           └────────────── (+ 신규 스킬 에이전트 플러그인 확장) ──────────────┘
```

---

## 3. 에이전트 역할·권한·모델 할당 매트릭스

모든 에이전트의 선언적 정의는 [.agents/orchestration/registry.json](../.agents/orchestration/registry.json)에 단일 원천으로 보관한다.

### 3.1 구축 에이전트 (Build Plane — 10인 체계)

| 에이전트 | 역할 및 핵심 책임 | 전용 스킬 | 허용 권한 범위 (하드 검증 대상) | 할당 모델 티어 |
|---|---|---|---|---|
| **PM (`pm`, 메인)** | 공통 계약 시트 확정, DecisionGate 해결, Fan-Out 승자 선정, 문서 갱신·요약, 최종 판정 | `pao-pm` | `docs/**`, `README.md`, `.agents/**` (프로덕션 코드 수정 금지) | `Reasoning` (`pro`) |
| **정책서 작성 (`policy-writer`)** | 규범 문체(`MUST`/`MUST NOT`)·정책 ID(`POL-*`)·Fail-Closed·위협/코드 매트릭스 작성 | `pao-policy-writer` | **오직 `docs/POLICY.md`** (타 파일·셸 변경 금지) | `Reasoning` (`pro`) |
| **기획서 작성 (`prd-writer`)** | PAO v2.1 + 블로그 플랫폼 통합 PRD, 지인 QR 온보딩, 수직 슬라이스, KPI/Go-No-Go 작성 | `pao-prd-writer` | **오직 `docs/PRD.md`** (타 파일·정책 위반 기능 금지) | `Reasoning` (`pro`) |
| **화면설계서 작성 (`ui-spec-writer`)** | `AppFacade`(`AppIntent`/`AppSnapshot`) 기반 S1~S7 6대 상태·`DesignTokens`(`DESIGN.md`) 명세 | `design-guide`, `pao-ui-spec-writer` | **오직 `docs/UI_SPEC.md`** (타 파일·비주얼 하드코딩 금지) | `Balanced` (`inherit`) |
| **개발자 (`developer`)** | Rust 코어/Host/UniFFI 및 iOS·Android 구현, Single 또는 `ParallelFanOut`(isolated branch) 경합 | `pao-developer` 외 4종(`incremental-implementation`, `debugging-and-error-recovery`, `code-simplification`, `code-review-and-quality`) | `crates/**`, `apps/**`, `ios/**`, `android/**`, `scripts/**`, `skills/**` | `Coding` (`inherit`) |
| **디자인 (`designer`)** | `getdesign.md` MCP → `DESIGN.md` 동기화, `DesignTokens` 구현, iOS/Android/Desktop UI 저결합 유지 | `design-guide`, `pao-ui-spec-writer` | `DESIGN.md`, `docs/**`, `crates/ui/**`, `ios/**`, `android/**` | `Balanced` (`inherit`) |
| **QA (`qa`)** | 실패 테스트(TDD), 동시 승인·크래시·비용 회귀, 보류 시험 세트(holdout) 관리 | `pao-qa`, `test-driven-development` | `crates/**/tests/**`, `apps/**/tests/**`, `fixtures/**` | `Balanced` (`inherit`) |
| **검증 (`verifier`)** | 문서 간 용어/심볼 대조 + `fmt`, `clippy`, `test`, `deny`, `audit` 실측 게이트 | `pao-verifier` | **엄격한 읽기 전용** (파일 수정 시 SHA-256 가드 즉시 실패) | `Fast` (`flash`) |
| **보안 (`security`)** | 신뢰 경계, T1~T22 회귀, 저자 격리, 비밀 누출, 문서 간 보안 모순 적대적 감사 | `pao-security-reviewer` | **엄격한 읽기 전용** (파일 수정 시 SHA-256 가드 즉시 실패) | `Reasoning` (`pro`) |
| **성찰 후보 추출 (`reflector`)** | 작업 종료 시 1회 실행, 계층형 메모리·스킬 개선안을 **Candidate JSON**으로만 추출 (Idle 0회) | `pao-reflector` | **엄격한 읽기 전용** (자동 덮어쓰기·승격 전면 금지) | `Fast` (`flash`) |

### 3.2 사용자 상호작용 에이전트 (Runtime Plane — 4역할 블로그 분리 + 범용 브라우저/비전)

권한은 항상 **`역할 고정 상한(CapabilityScope) ∩ 활성 스킬 ∩ 작업 계정/원고 범위`** 의 교집합으로 집행한다. 세션 중 다른 스킬을 로드해도 역할 고정 상한을 넓힐 수 없다.

| 하위 에이전트 ID | 역할 | 허용 도구 (Capability) | 금지 범위 / Origin 제한 | 할당 모델 티어 |
|---|---|---|---|---|
| `blog-pm` | 사용자 지시를 브리프로 구조화하고 저자 `AuthorRubric` 버전을 고정해 작성→평가→편집을 조율 | `workflow_run`, `skill_list`, `skill_load`, `Read` | 브라우저·파일 쓰기·발행 전면 금지 (조율만 수행) | `Reasoning` |
| `blog-writer` | 허가된 원출처와 저자 `AuthorRubric`·예시만 읽고 출처 연결된 `DraftRevision` 생성 | `Read`, `skill_load` | 브라우저·계정·발행·평가 이력 수정 전면 차단 | `Balanced` (한국어·저자 문체 최적화) |
| `blog-evaluator` | `DraftRevision`과 원출처·저자 평가서를 대조해 사실성/취향 분리 `EvalReport`만 산출 | `Read`, `skill_load` | 원고 수정·브라우저·발행 전면 차단 | `Reasoning` (엄밀한 근거 대조) |
| `channel-editor` | 승인된 `DraftRevision` 참조와 계정 별칭으로 채널 어댑터(네이버/티스토리) `draft-save`→`draft-read`→승인 후 `publish` 수행 | `blog_draft_save`, `blog_draft_read`, `blog_publish`, `browser_screenshot`, `browser_handoff`, `browser_resume`, `skill_load` | 임의 JS·`Bash`·`browser_login` 차단, 허용 Origin(`blog.naver.com`, `editor.blog.naver.com`, `www.tistory.com`, `*.tistory.com`)만 허용, 부작용 매번 승인 | `Fast` → 필요 시 최대 1회 `Balanced` 승격 |
| `browser-operator` | 일반 웹 탐색·관측·폼 입력·사용자 Handoff/Resume | `mcp__pao__browser_*` 고정 템플릿 도구만 | `Bash`/파일 쓰기 차단, `http(s)`만 허용, `browser_login` 매번 승인 | `Fast` → 최대 1회 `Balanced` 승격 |
| `image-inspector` | 스크린샷·첨부 이미지 확인, 레이아웃·캡션·가독성 검증 | `Read`, `browser_screenshot`, `skill_load` (읽기 전용) | 모든 쓰기·클릭·입력·발행 도구 전면 차단 | `Vision` (멀티모달 비전 특화) |

> **지인 배포 & 모바일 전략 (ADR-026):**
> - **모바일:** iOS(`Swift/SwiftUI`) + Android(`Kotlin/Jetpack Compose`) 각 네이티브 앱으로 제공하고, 상태·프로토콜·Noise IK·`AppFacade`는 Rust `crates/client` 1벌을 UniFFI로 공유한다(Mac 데스크톱 GPUI는 호스트 관리용 유지). 기기 키는 OS별 `KeyStore` 포트(Apple Keychain / Android Keystore)에 저장한다.
> - **원격 접속:** 지인 기본 경로는 **PAO E2E Relay(Noise IK) + QR 1회 스캔**, 운영자 사설망 옵션으로 **Tailscale Direct**를 병행한다.
> - **WebRTC:** 1단계는 **수신 전용 탭 관전**(단기 자격증명 사설 TURN, 민감 화면 송출 차단), 2단계에서 배타적 Lease 기반 원격 Handoff 제어를 추가한다.
> - **원고 인계:** 4,000자 채팅 요약 절단을 피하기 위해 원고 정본은 `DraftRevision`(수정본 ID + SHA-256 해시) 참조로 인계한다.

> 확장 규칙: 새로운 사용자 스킬 에이전트를 추가할 때는 코어 엔진을 수정하지 않고 `AgentRegistry`에 `AgentProfile`과 스킬(`skill.toml` + `SKILL.md`)만 등록한다 (Open-Closed Principle).

---

## 4. 프로젝트에 할당된 디자인 패턴과 중복 제거 전략

| 문제 영역 | 적용 디자인 패턴 | 구현 위치 | 기대 효과 |
|---|---|---|---|
| **UI 디자인 미확정·교체 대비** | **Explicit Facade + Headless ViewModel (MVVM) + Port/Adapter** | [crates/client/src/facade.rs](../crates/client/src/facade.rs) | UI가 `Connection`, `Command`, `Query`의 세부 구현을 알지 못한다. 오직 `AppFacade::dispatch(AppIntent)`와 `AppFacade::snapshot() -> AppSnapshot`만 사용한다. 디자인 전면 개편 시 UI 렌더러만 교체한다. |
| **에이전트 권한·정책 중복 방지** | **Decorator / Chain of Responsibility** | [crates/core/src/orchestration.rs](../crates/core/src/orchestration.rs) | `evaluate_agent_action()`이 에이전트별 `CapabilityScope`를 검사한 뒤 기존 `pao_core::evaluate()`에 위임한다. 하드 deny 규칙을 단 한 번만 유지한다. |
| **다중 에이전트 등록·조회** | **Registry Pattern** | `pao_core::orchestration::AgentRegistry` | Build/Runtime 에이전트를 공통 스키마로 관리하고 중복 ID·잘못된 권한 구성을 부팅 시점에 차단한다. |
| **역할별 모델 선택·교체** | **Strategy Pattern** | `pao_core::orchestration::ModelRouter` + `PolicyFirstRouter` | 비용·능력(Vision/Tool/Reasoning)·예산 조건에 따라 모델 라우팅 전략을 교체할 수 있으며, 향후 v2.1 P5 멀티 Provider/Runtime(`Claude Code/Antigravity CLI(agy)/Codex/Gemini CLI/OpenCode/Direct/Local API`)로 매끄럽게 연결된다. |
| **구축 파이프라인 & 코디네이터 (Orca)** | **Durable DAG + DecisionGate (`ask/reply`) + Isolated Fan-Out** | [crates/core/src/coordinator.rs](../crates/core/src/coordinator.rs)<br>[.agents/workflows/pao_migration.py](../.agents/workflows/pao_migration.py) | 워커가 모호함을 만나면 추정 대신 `blocked` + `DecisionGate`로 PM에게 질의하고, 고난도 태스크는 독립 worktree에서 2~3개 후보를 병렬 경합해 검증 후 단일 승자를 채택한다. |
| **계층형 메모리 & 성찰 (Hermes 안전 변형)** | **Layered Memory + Candidate-Only Reflection Gate** | [crates/core/src/coordinator.rs](../crates/core/src/coordinator.rs)<br>[.agents/skills/pao-reflector/SKILL.md](../.agents/skills/pao-reflector/SKILL.md) | 5계층 메모리(`AuthorProfile`/`SiteMemory`/`ProjectMemory`/`ExecutionTrace`/`EvaluationRecord`)를 격리하고, 작업 종료 후 `reflector`가 후보만 추출하며 **불변 Holdout 통과 + Owner 승인** 없이는 승격을 차단한다(Idle 0회). |
| **동시성 및 상태 일관성** | **Single Actor + Bounded Workers + Exclusive Lease** | [apps/host/src/engine.rs](../apps/host/src/engine.rs) | 상태 전이는 단일 Actor로 직렬화하고, 무거운 추론·브라우저·미디어 작업은 워커로 분리하되 동일 자원 동시 쓰기는 Lease로 막는다. |

---

## 5. 사람이 이해하기 쉬운 물리적 프로젝트 구조

```text
personal-agent-os/
├── .agents/                          # [Build Plane] 개발·문서·마이그레이션 오케스트레이션
│   ├── orchestration/
│   │   └── registry.json             # 전 에이전트(Build 10 + Runtime 6) 권한·스킬·코디네이터 SSOT
│   ├── plugins/
│   │   └── getdesign/                # Antigravity 워크스페이스 MCP 플러그인 (getdesign.md)
│   ├── rules/
│   │   └── orchestration-core.md     # 전 에이전트 공통 아키텍처·DRY·보안·UI 저결합 규칙
│   ├── skills/
│   │   ├── design-guide/SKILL.md           # [프로젝트 중립] getdesign.md MCP → DESIGN.md·DesignTokens 스킬
│   │   ├── pao-pm/SKILL.md                 # 메인 PM 코디네이터 런북 (DecisionGate/Fan-Out/게이트)
│   │   ├── pao-policy-writer/SKILL.md      # 정책서(docs/POLICY.md) 규범 작성 스킬
│   │   ├── pao-prd-writer/SKILL.md         # 기획서(docs/PRD.md) 제품 기획 스킬
│   │   ├── pao-ui-spec-writer/SKILL.md     # 화면설계서(docs/UI_SPEC.md) 저결합 스킬
│   │   ├── pao-developer/SKILL.md          # Rust/iOS/Android 구현·DRY·패턴 스킬
│   │   ├── pao-qa/SKILL.md                 # TDD·회귀·Holdout 검증 스킬
│   │   ├── pao-security-reviewer/SKILL.md  # 보안 적대적 감사(읽기 전용) 스킬
│   │   ├── pao-verifier/SKILL.md           # 정합성·심볼·빌드 검증(읽기 전용) 스킬
│   │   └── pao-reflector/SKILL.md          # 작업 종료 후 Candidate-Only 성찰(읽기 전용) 스킬
│   └── workflows/
│       ├── pao_docs.py               # 6단계 적대적 문서 파이프라인 (DecisionGate + SHA-256 가드 + 체크포인트)
│       └── pao_migration.py          # 7단계 마이그레이션 파이프라인 (DecisionGate + Branch Fan-Out + Reflection)
├── .mcp.json                         # Claude Code 워크스페이스 MCP 설정 (getdesign.md)
├── DESIGN.md                         # getdesign.md 확정 디자인 가이드 (Coinbase 스타일)
├── project.config.json               # 프로젝트 고유 설정 (이름, 발견 접두어, design 소스 URL/경로)
│
├── docs/                             # 설계·기획·정책·시안 문서 (PM이 최신화·요약 관리, docs/README.md 색인)
│   ├── README.md                     # 문서 목차 (scripts/kb-gate.sh 100% 색인 검증)
│   ├── PRD.md                        # PAO v2.1 통합 제품 기획서 (F1~F6, Personal Settings, P0~P5, KPI)
│   ├── POLICY.md                     # 규범적 통합 정책서 (POL-*, T1~T31 매트릭스)
│   ├── UI_SPEC.md                    # AppFacade 계약 기반 저결합 화면설계서 (S1~S7 + 개인 설정 시트)
│   ├── ui-spec-board.html            # 한 화면 통합 디자인 시안 보드 (S1~S6 모바일 + S7 Desktop 3-Pane + 내 설정)
│   ├── design-preview.html           # S1~S7 6대 상태 · E2E 플로우 · 상시 정책 체커 보드
│   ├── ARCHITECTURE.md               # Host·클라이언트 전체 아키텍처
│   ├── ORCHESTRATION.md              # (본 문서) 이중 오케스트레이션 기획·패턴 명세
│   ├── DECISIONS.md                  # ADR 기록 (ADR-001 ~ ADR-027+)
│   ├── PROTOCOL.md                   # v1 와이어 계약 및 하위 호환 규칙
│   ├── SECURITY.md                   # 위협 모델 T1~T22 (POLICY.md에서 T1~T31 통합 추적)
│   └── ROADMAP.md                    # 단계별 진척 및 검증 기준
│
├── crates/                           # [도메인 & 공통 라이브러리 — 하위→상위 단방향 의존]
│   ├── protocol/                     # Wire 타입, 버전 협상, 고정 fixture
│   ├── core/                         # 순수 도메인 (상태기계, 정책, 승인 해시, orchestration, coordinator)
│   ├── store/                        # SQLite 이벤트 로그 + 명령 멱등성 (+ v2.1 ledger/snapshot)
│   ├── agents/                       # 실행 어댑터 (+ v2.1 Provider Registry/Model Router)
│   ├── browser/                      # Ego 고정 템플릿 어댑터 (+ v2.1 PbD/Typed Runner)
│   ├── vault/                        # 계정 레지스트리 + 암호화 금고 (+ v2.1 Broker 격리)
│   ├── skills/                       # 스킬 레지스트리 + 해시 잠금 (+ v2.1 workflow.json)
│   ├── e2e/                          # Noise IK 종단간 암호화
│   ├── client/                       # UI 비의존 클라이언트 + 명시적 AppFacade/ViewModel
│   ├── ui/                           # 공유 GPUI 프레젠테이션 (디자인 교체 가능 계층)
│   ├── memory/                       # 개인화 메모리 (SQLite FTS5 5계층 + AuthorRubric + PromptFavorite)
│   ├── media/                        # WebRTC 1단계 수신 관전·시그널링·DTLS 바인딩·TURN 정책·PreviewFallback·BrowserLease
│   └── mobile-ffi/                   # 모바일 네이티브 공용 FFI 브리지 (C ABI/JSON + Android/iOS KeyStore 콜백)
│
├── mobile/                           # 네이티브 모바일 토큰·셸 자산 (ios/DesignTokens.swift, android/DesignTokens.kt)
│
├── apps/                             # [실행 바이너리 — 조합 계층]
│   ├── host/                         # Mac Host 데몬 (Single Actor, WS, MCP, Relay Bridge)
│   ├── desktop/                      # macOS GPUI 앱
│   ├── mobile/                       # iOS GPUI 앱 (ios/ Xcode 래퍼로 서명)
│   └── relay/                        # 암호문 중계 서버
│
└── skills/                           # 사용자 상호작용 스킬 정의 (skill.toml + SKILL.md)
```

---

## 6. 기능 개발 & v2.1 마이그레이션 기본 실행 프로토콜 (PM 주도 파이프라인)

모든 기능 개발 요청과 마일스톤(`P0`~`P5`)은 아래 **8단계 기본 오케스트레이션 흐름**을 거쳐 PR 단위로 반영한다.

0. **Phase 0 — 전용 워크트리 & 새 브랜치 생성 + 내용 검토 (`pm`)**
   - 메인 워킹트리(WIP)를 보호하기 위해 `git worktree add -b feat/<slug> ../.pao-worktrees/dev/<slug> HEAD`로 격리 작업 공간을 생성하고, 요청 내용·영향 범위·UI 스크린샷(`ego-browser`) 필요 여부를 검토한다.
1. **Phase 1 — 에이전트별 할당 범위 TODO 분해 (`pm`)**
   - 실제 코드·WIP와 명세의 차이를 대조하고, 하위 에이전트별 할당 범위(`assigned_agent`, `scope_paths`, `todo_items`, `acceptance`)가 명시된 TODO 목록과 문서 업데이트 계획을 확정한다.
2. **Phase 2 — 설계 및 보안 사전 감사 (`designer` ∥ `security`, 병렬 + DecisionGate)**
   - `designer`: 신규 기능이 `AppFacade` / `AppSnapshot` / `AppIntent` 경계와 `DesignTokens`(`DESIGN.md`)에 어떻게 연결될지 계약만 정의한다.
   - `security`: 해당 작업이 건드리는 신뢰 경계(T1~T22, 비밀 누출, 권한 상승, Origin 검증) 체크리스트를 발급한다.
3. **Phase 3 — 실패 테스트 우선 설계 (`qa` + DecisionGate)**
   - 구현 전에 핵심 회귀·경계값·동시성 실패 테스트 케이스를 설계한다.
4. **Phase 4 — 구현 (`developer`, Single 또는 Orca Isolated Fan-Out ×2~3)**
   - DRY·패턴 원칙을 준수하며 최소 단위로 구현하고, 고난도 태스크는 독립 `branch` 워크트리 병렬 경합 후 PM이 단일 승자를 선정한다.
5. **Phase 5 — 다중 게이트 검증 (`qa` ∥ `verifier` ∥ `security`, 병렬)**
   - `qa`: 신규/회귀 테스트 통과 확인.
   - `verifier`: `cargo fmt`, `cargo clippy -D warnings`, `cargo test`, `cargo deny`, `cargo audit` 및 프로토콜 계약 확인.
   - `security`: 사전 감사 체크리스트 충족 여부 최종 승인.
6. **Phase 6 — 작업 종료 성찰 후보 추출 (`reflector`, 읽기 전용, Idle 0회)**
   - 반복 오류·개선안을 `ImprovementCandidate` JSON으로만 추출(Holdout + Owner 승인 전 자동 적용 금지).
7. **Phase 7 — PM 문서 갱신 및 최종 요약 (`pm`)**
   - `docs/ROADMAP.md`, `docs/DECISIONS.md`, `docs/ARCHITECTURE.md`, `docs/SECURITY.md` 변경 사항을 갱신하고 실측 결과를 요약한다.
   - **토큰 절감 원칙 (Targeted Context Loading & `/compact`):** `docs/{PRD,POLICY,UI_SPEC}.md` 전체를 매 턴 통째로 적재하지 않고, 담당 역할과 마일스톤에 해당하는 **특정 섹션(예: `PRD.md §5.2`, `POLICY.md §10`, `UI_SPEC.md §4.1`)만 범위 지정 조회**한다. 마일스톤/PR 묶음 완료 후나 대화가 길어질 때는 사용자에게 단독 **`/compact`** 실행을 선제 권장해 누적 입력 토큰을 줄이며, 런타임에서도 기억 `<= 2,000` 토큰·스킬 `<= 3,000` 토큰·Idle LLM `0`회·WebRTC 프레임 유발 호출 `0`회를 준수한다.
8. **Phase 8 — 최종 Git PR 생성 (`pm`, 필수 4개 섹션)**
   - 모든 게이트 통과 후 아래 표준 형식으로 Git PR을 올린다:
     1. **변경 내용:** 핵심 요약, 변경 파일, 적용 디자인 패턴, 실측 검증 결과
     2. **스크린샷 (`ego-browser` — AS-IS → TO-BE / TODO):** UI/웹 변경 시 `ego-browser`로 캡처한 변경 전후 비교 이미지 (UI 무변경 작업은 사유와 함께 `해당 없음` 표기)
     3. **이슈:** 발견·해결한 이슈, DecisionGate 해결 내역, 미검증·잔여 리스크
     4. **고민한 점:** 트레이드오프, 대안 비교(Fan-Out 선정 근거 포함), ADR·성찰 후보
