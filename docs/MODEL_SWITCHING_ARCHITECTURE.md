# 대화 모델·타사 프로바이더 전환 아키텍처 설계서

- 관련 결정: `docs/DECISIONS.md` **ADR-028**, ADR-009, ADR-011, ADR-024, ADR-025
- 관련 정책: `POL-AUTH-04`(격리 검증 게이트), `POL-BUDGET-02`(CLI 불명 비용 분리), `POL-BUDGET-05`(데이터 유출·저자 쿼터), `POL-SEC-01`(비밀 평문 금지), `POL-UI-03`(모델 ID 안전 검증)
- 대상 크레이트: `crates/protocol`, `crates/agents`, `apps/host`, `crates/client`, `crates/ui`

## 1. 배경 및 현재 구조(As-Is) 진단

현재 `대화 > 모델 변경` 파이프라인은 다음과 같이 5계층으로 연결되어 있다.

```
crates/ui (ChatApp)
  └─ AppIntent::SetModel { model }
crates/client (AppFacade / State)
  └─ Command::SetModel { session_id, model }
apps/host (Engine)
  └─ s.model = model; emit(EventBody::ModelChanged { model })
crates/agents (start -> claude / agy / codex / mock)
  └─ CLI spawn 시 --model <m> 전달
```

### 현재 확인된 구조적 한계 4가지

| # | 문제 | 코드 위치 | 실제 영향 |
| --- | --- | --- | --- |
| 1 | **세션 중간 `SetModel` 미반영** | `apps/host/src/engine.rs` (`Command::SetModel`, `ensure_agent`) | `s.model`만 바꾸고 실행 중인 `s.agent_handle`을 유지함. `ensure_agent()`는 `agent_handle.is_some()`이면 즉시 반환하므로, 1턴 이상 대화가 진행된 세션에서는 기존 `--model` 프로세스(또는 `codex` 클로저의 초기 `spec.model`)가 그대로 사용됨. |
| 2 | **세션 단위 `AgentKind` 고정** | `crates/protocol/src/lib.rs`, `crates/ui/src/lib.rs` | `SessionCreated` 이후 `agent: AgentKind`를 바꿀 수 있는 명령이 없어, 타사 런타임(Claude ↔ Codex/GPT ↔ Antigravity/Gemini) 전환 시 새 세션을 새로 생성해야 함. |
| 3 | **`ProviderRegistry`와 실행 경로 단절** | `crates/agents/src/providers.rs`, `apps/host/src/server.rs`, `apps/host/src/engine.rs` | 9개 `ConnectionProfile`과 `POL-AUTH-04`/`POL-BUDGET-*` 게이트가 `Query::Providers` 표시용으로만 쓰이고, `Engine::ensure_agent()`는 `AgentKind` enum만 직접 분기함. UI 모델 목록(`CLAUDE_MODELS`, `AGY_MODELS`, `CODEX_MODELS`)도 하드코딩으로 이중 관리됨. |
| 4 | **커스텀 모델 런타임 호환성 미검증** | `crates/ui/src/lib.rs` (`apply_custom_session_model`), `apps/host/src/engine.rs` (`validate_model`) | 문자열 안전성(`is_valid_model_name`)만 검사하여, Claude 세션에 `gpt-5-codex` 같은 타사 모델 ID를 입력해도 차단되지 않음. |

## 2. 목표 아키텍처(To-Be)

타사 모델(Anthropic Claude, OpenAI GPT, Google Gemini, Local LLM)을 단일 계약으로 전환할 수 있도록 **단일 원천 카탈로그 + 런타임 어댑터 계층 + Host 컨텍스트 핸드오프** 구조로 통합한다.

```mermaid
flowchart LR
    UI["UI (Model Picker)"] -->|"profile_id + model_id"| Facade["AppFacade (AppIntent)"]
    Facade -->|"Command::SetModel / SwitchProvider"| Engine["Host Engine (Single Actor)"]
    Engine --> Reg["ProviderRegistry (카탈로그 · POL-AUTH-04 · POL-BUDGET)"]
    Reg --> CLI["CLI Adapter (claude / agy / codex)"]
    Reg --> API["Direct / Local API Adapter (Anthropic / OpenAI / Gemini / Ollama)"]
    Engine -.->|"타사 전환 시 최근 대화 요약·히스토리 주입"| Handoff["Context Handoff (events.db)"]
    Handoff --> CLI
    Handoff --> API
```

### 설계 원칙
1. **단일 원천(Single Source of Truth)**: 모델 카탈로그, 검증 상태(`Candidate`/`Verified`/`Failed`), 격리 게이트 상태(`gate_ready`)는 `ProviderRegistry`가 유일하게 소유한다. UI는 하드코딩 상수 대신 Host가 내려준 `ProviderStatusWire`를 렌더링한다.
2. **하위 호환성(Additive-Only Protocol)**: `crates/protocol` v1 규약에 따라 기존 `Command::SetModel`, `EventBody::ModelChanged`, `AgentKind`를 유지하고 신규 필드(`#[serde(default)]`)와 신규 variant만 추가한다.
3. **Fail-Closed 보안·예산 경계 유지**: 어떤 타사 모델로 전환하더라도 `POL-AUTH-04`(격리·승인 미검증 CLI 차단), `POL-BUDGET-02`(하드캡 시 CLI 차단), `POL-BUDGET-05`(데이터 유출·저자 쿼터), `POL-SEC-01`(키 평문 노출 금지)을 우회할 수 없다.

## 3. 세부 설계

### 3.1 단일 원천 카탈로그 및 UI 연동

`crates/protocol/src/lib.rs`의 `ProviderStatusWire`에 모델 목록과 기본 모델 필드를 additive 방식으로 추가한다.

```rust
pub struct ProviderModelWire {
    pub model_id: String,
    pub label: String,
    /// "candidate" | "verified" | "failed" (ADR-009)
    pub verification: String,
    #[serde(default)]
    pub failure_reason: Option<String>,
}

pub struct ProviderStatusWire {
    pub id: String,
    pub provider: String,
    pub runtime: String,
    pub billing: String,
    pub egress: String,
    pub gate_ready: bool,
    pub gate_reason: Option<String>,
    #[serde(default)]
    pub display_name: String,
    #[serde(default)]
    pub default_model: String,
    #[serde(default)]
    pub models: Vec<ProviderModelWire>,
}
```

- **UI 변경 (`crates/ui/src/lib.rs`)**:
  - `CLAUDE_MODELS`, `AGY_MODELS`, `CODEX_MODELS` 하드코딩 상수를 제거(또는 오프라인 초기 폴백 전용으로 축소)하고 `admin_panel().providers`를 기준으로 모델 셀렉터를 렌더링한다.
  - `gate_ready == false`인 프로파일(예: 격리 검증 전 `agy-cli`, `codex-cli`, `gemini-cli`)은 비활성 배지와 사유(`gate_reason`)를 명시한다.
  - 모델별 `verification == "failed"`인 항목은 `ADR-009`에 따라 실패 사유를 툴팁/보조 문구로 표시한다.

### 3.2 동일 런타임 내 모델 변경 즉시 반영 (`Command::SetModel` 수정)

`apps/host/src/engine.rs`에서 `Command::SetModel { session_id, model }` 수신 시 다음 규칙을 적용한다.

1. **실행 중 턴 가드**: 해당 세션에 진행 중인 태스크(`live_task(session_id).is_some()`)가 있으면 `ErrorCode::InvalidState`("응답 생성 중에는 모델을 변경할 수 없습니다")를 반환하거나, 다음 턴 적용 대기 상태로 명확히 분기한다. 1차 구현은 **진행 중 턴이 없을 때만 변경 허용(Fail-Closed)** 으로 단순화한다.
2. **프로파일-모델 호환성 검증**: 활성 세션의 `profile_id`(또는 `AgentKind` 매핑 프로파일)에 대해 `ProviderRegistry`로 `requested_model` 유효성 및 `ModelVerificationState::Failed` 여부를 확인한다.
3. **에이전트 핸들 재초기화**:
   - **상주 프로세스 CLI (`claude`, `agy`)**: `s.model` 갱신 후 `s.agent_handle = None`으로 기존 자식 프로세스를 종료한다. 단, `s.resume_token`은 유지한다. 다음 `SendMessage` 시 `ensure_agent()`가 기존 `--resume <token>`과 새 `--model <new_model>`로 프로세스를 재스폰해 대화 맥락을 유지하면서 모델만 즉시 교체한다.
   - **턴별 스폰 CLI (`codex`)**: `s.agent_handle = None`으로 기존 루프 태스크를 종료하고 `s.resume_token`(Codex `thread_id`)을 유지하면, 다음 `SendMessage` 시 새 `StartSpec.model`로 `codex exec resume --model <new_model> <thread_id>`가 실행된다.
   - **Direct / Local API 어댑터**: 프로세스 재스폰 없이 다음 요청 페이로드의 `model` 필드만 교체한다.

### 3.3 세션 내 타사 런타임/프로바이더 전환 (`SwitchProvider`) 및 컨텍스트 핸드오프

대화 도중 Claude ↔ GPT(OpenAI) ↔ Gemini(Google) ↔ Local LLM 간 전환을 지원하기 위해 프로토콜과 엔진을 확장한다.

#### 프로토콜 추가 (`crates/protocol/src/lib.rs`)
- `Command::SwitchProvider { session_id: SessionId, profile_id: String, model: Option<String> }`
- `EventBody::ProviderChanged { profile_id: String, agent: AgentKind, model: Option<String>, handoff_messages: u32 }`
- `Session` 상태에 `profile_id: String` 필드를 추가(기존 이벤트 리플레이 시 `AgentKind`에서 기본 `profile_id` 자동 추론: `Claude -> "claude-cli"`, `Agy -> "agy-cli"`, `Codex -> "codex-cli"`).

#### 타사 전환 시 컨텍스트 핸드오프(Context Handoff) 규약
벤더별 CLI `resume_token`은 서로 호환되지 않으므로, Host가 단일 원천(`events.db`)을 기반으로 맥락을 이관한다.

| 전환 유형 | `agent_handle` 처리 | `resume_token` 처리 | 대화 맥락 이관 방식 |
| --- | --- | --- | --- |
| **동일 프로파일 내 모델 변경** (예: Sonnet → Opus) | 유휴 핸들 드롭 | **유지** | CLI `--resume` / `exec resume` 그대로 사용 |
| **CLI ↔ 타사 CLI 전환** (예: Claude → Codex/agy) | 기존 핸들 종료 | **초기화 (`None`)** | `events.db`에서 최근 N턴(`TaskCreated`, `AgentMessage`, 핵심 `ToolFinished` 요약)을 직렬화해 첫 턴 컨텍스트로 주입 |
| **CLI ↔ Direct/Local API 전환** | 기존 핸들 종료 | **초기화 (`None`)** | `events.db`에서 표준 메시지 배열(`user`/`assistant`)을 재구성해 API `messages` 파라미터로 전달 |
| **Direct API ↔ 타사 Direct API 전환** (예: OpenAI → Gemini) | 핸들 유지/교체 | 불필요 | `events.db` 기반 표준 메시지 배열을 대상 벤더 포맷으로 변환해 무중단 전송 |

#### 핸드오프 안전 규칙
- **비밀·민감 출력 제외**: 핸드오프 컨텍스트 생성 시 `browser_login` 결과나 대용량 도구 stdout 원문은 제외하고, 요약·사용자 지시·어시스턴트 응답만 포함한다.
- **토큰 예산 제한**: 핸드오프 컨텍스트는 최근 10~20턴 또는 최대 문자/토큰 상한(예: 12,000자)으로 절단(truncate)하며, 초과분은 이전 대화 수만 명시한다.
- **세션 승인(`s.allowed`) 초기화**: 타사 런타임으로 전환 시 기존 프로세스에 부여된 `ApproveForSession` 캐시(`s.allowed`)를 반드시 비운다(`s.allowed.clear()`).

### 3.4 Direct / Local API 어댑터 연결 (`crates/agents`)

`crates/agents/src/providers.rs`에 이미 선언된 API 프로파일(`anthropic-direct`, `openai-direct`, `google-direct`, `local-api`)을 실제 실행 계층과 연결한다.

```
crates/agents/src/
├── lib.rs          # StartSpec에 profile_id / history_messages 추가, start() 디스패치
├── providers.rs    # ConnectionProfile, ProviderRegistry, 정책 게이트 (기존)
├── claude.rs       # Claude Code CLI 어댑터 (기존)
├── agy.rs          # Antigravity CLI 어댑터 (기존)
├── codex.rs        # Codex CLI 어댑터 (기존)
├── api/            # [신규] Host 중재 HTTP 스트리밍 어댑터 (DirectApi / LocalApi)
│   ├── mod.rs      # 공통 메시지 모델, SSE 스트리밍, 도구 호출 루프, AgentEvent 변환
│   ├── anthropic.rs# Anthropic Messages API
│   ├── openai.rs   # OpenAI Responses / Chat Completions API (LocalApi OpenAI 호환 포함)
│   └── google.rs   # Google Gemini generateContent / streamGenerateContent API
└── mock.rs         # 테스트용 Mock 어댑터 (기존)
```

- **도구 실행과 승인 일원화**: `api/` 어댑터가 LLM으로부터 `tool_use` / `function_call` 응답을 받으면 기존 CLI 어댑터와 동일하게 `AgentEvent::ApprovalRequested`를 발행한다. Host `Engine`의 정책·승인·스킬·MCP 파이프라인을 100% 그대로 재사용한다.
- **자격증명 주입 (`POL-SEC-01`)**: `ConnectionProfile.credential_ref`(예: `keychain:openai-api-key`)는 `apps/host`가 `pao_vault` / Keychain에서 런타임 메모리에만 조회해 HTTP `Authorization` 헤더에 주입하며, 이벤트 로그·에이전트 컨텍스트·UI 스냅샷에는 절대 기록하지 않는다.
- **실시간 검증 상태 반영 (`ADR-009`)**: `AgentEvent::TurnEnded` 결과를 `ProviderRegistry::record_model_turn_result()`에 연결해, 모델 호출 실패 시 해당 모델을 `Failed { reason }`으로 표시한다.

## 4. 단계별 구현 계획 (Vertical Slices)

| 단계 | 목표 | 주요 변경 파일 | 완료 기준 (Verification) |
| --- | --- | --- | --- |
| **Slice 1** | **세션 중간 `SetModel` 즉시 반영 버그 수정** | `apps/host/src/engine.rs`, `apps/host/tests/ws.rs` | 1턴 실행 후 `SetModel` 호출 시 기존 `agent_handle` 드롭 + `resume_token` 유지 + 다음 턴에 새 `--model`로 재스폰되는 통합 테스트 통과 |
| **Slice 2** | **단일 원천 카탈로그 연결** | `crates/protocol/src/lib.rs`, `apps/host/src/server.rs`, `crates/ui/src/lib.rs` | `Query::Providers`가 모델 목록·검증 상태 반환, UI 하드코딩 모델 배열 제거, `gate_ready == false` 프로파일 비활성 표시 |
| **Slice 3** | **세션 내 `SwitchProvider` + 컨텍스트 핸드오프** | `crates/protocol/src/lib.rs`, `crates/client/src/facade.rs`, `apps/host/src/engine.rs`, `crates/ui/src/lib.rs` | 활성 세션에서 타사 런타임 전환 시 `ProviderChanged` 이벤트 기록, `s.allowed` 초기화, `events.db` 최근 대화 주입 후 이어서 응답 |
| **Slice 4** | **Direct / Local API 어댑터 구현** | `crates/agents/src/api/*`, `apps/host/src/engine.rs` | `anthropic-direct`, `openai-direct`, `google-direct`, `local-api` 스트리밍·도구 승인·`MeteredUsd` 비용 집계 및 무중단 타사 전환 테스트 통과 |

## 5. 테스트 및 게이트 체크리스트

- [ ] `Command::SetModel`: 진행 중 태스크가 있을 때 `InvalidState` 거부, 유휴 시 핸들 드롭 후 다음 턴 새 모델 적용
- [ ] `Command::SwitchProvider`: 미검증 CLI(`RolloutStage::BlockedUnverified`) 선택 시 `POL-AUTH-04`로 fail-closed 거부
- [ ] `Command::SwitchProvider`: 타사 전환 시 `s.allowed`(세션 승인 캐시) 및 `s.resume_token` 초기화 확인
- [ ] `ProviderRegistry`: `LocalOnly` 정책 세션에서 클라우드 모델(OpenAI/Google/Anthropic) 전환 시 거부
- [ ] 프로토콜 호환성: 구버전 클라이언트/이벤트 로그 리플레이 시 `#[serde(default)]` 역직렬화 무결성 유지
- [ ] `./scripts/kb-gate.sh` 및 `./scripts/check.sh` 통과
