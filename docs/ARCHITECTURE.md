# ARCHITECTURE

> **v2.1 통합 기준선 안내:** 본 문서는 코어 Host·클라이언트 기본 아키텍처 원칙을 설명하며, PAO v2.1 확장(이중 오케스트레이션, 개인화 메모리, 멀티 프로바이더/`agy`, WebRTC 관전, `AppFacade`/`DesignTokens`·`DESIGN.md`)의 최신 명세는 [docs/PRD.md](PRD.md), [docs/POLICY.md](POLICY.md), [docs/UI_SPEC.md](UI_SPEC.md), [docs/ORCHESTRATION.md](ORCHESTRATION.md)를 함께 참조한다.

## 1. 원칙
1. **Host가 진실의 원천이다.** 작업 상태, 권한, 승인, 세션은 Mac의 Host Daemon이 SQLite 이벤트 로그로 소유한다. 클라이언트는 이벤트를 구독하는 뷰다.
2. **AI 출력은 신뢰하지 않는 입력이다.** 도구 실행, 실행 계획, 브라우저 액션, 스킬 메타데이터는 모두 AI의 "제안"이며 Policy Engine을 거친다.
3. **작업 상태와 연결 상태는 분리한다.** 클라이언트가 끊겨도 작업은 진행되고, 승인이 필요한 지점에서는 멈춰서 기다린다.
4. **불확실하면 멈춘다.** 승인 타임아웃, 연결 끊김, 결과 불명확(외부 부작용)은 모두 deny 또는 `Interrupted`로 처리하며, 자동 재시도하지 않는다.

## 2. 구성도

```
 iOS / Android / Mac client ──PAO Relay (Noise IK + QR 기본) / Tailscale Direct (옵션)──┐
                                                                     │
┌──────────────────────────── apps/host (Tokio) ─────────────────────┴──┐
│  Axum WS gateway ── Session hub (per-client cursor, replay)           │
│        │                                                              │
│  core::Engine (단일 actor, 모든 상태 전이를 직렬화)                    │
│   ├─ Task 상태기계        ├─ Policy Engine       ├─ Approval Engine    │
│   └─ emits Event → store::EventStore (SQLite, append-only)             │
│        │                                                              │
│  agents::{claude, mock}     browser::ego   vault::Broker          │
│   (child process, stdio JSON)    (ego-browser)  (Keychain, 별도 신뢰영역)│
└───────────────────────────────────────────────────────────────────────┘
```

### 단일 Engine actor
모든 상태 변경은 하나의 `mpsc` 채널을 통해 Engine task에서 처리한다. 장점: 경쟁 조건 없이 이벤트 순서(sequence)가 결정된다. 한계: 처리량이 actor 하나에 묶인다. `ponytail:` 개인 Host에서는 충분하고, 병목이 측정되면 세션 단위 actor로 분할한다.

## 3. 핵심 도메인 (crates/core)

```rust
pub enum TaskState {
    Queued, Planning, Running,
    WaitingForApproval { approval_id: ApprovalId },
    WaitingForInput { request_id: RequestId },
    Paused, Retrying { attempt: u32 }, Recovering,
    Completed, Failed { reason: String }, Cancelled, Interrupted,
}

pub struct Event {
    pub seq: u64,              // Host 전역 단조 증가, SQLite rowid
    pub id: EventId,           // UUIDv7
    pub at: Timestamp,
    pub session_id: SessionId,
    pub task_id: Option<TaskId>,
    pub causation: Option<CommandId>, // 이 이벤트를 만든 클라이언트 명령
    pub body: EventBody,
}
```

상태 전이 표(허용되지 않은 전이는 `Err(InvalidTransition)`, 이벤트를 쓰지 않음):

| from \ to | Running | WaitingForApproval | WaitingForInput | Paused | Completed/Failed | Cancelled | Interrupted |
|---|---|---|---|---|---|---|---|
| Queued/Planning | ✓ | | | | ✓(Failed) | ✓ | ✓ |
| Running | | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ |
| WaitingForApproval | ✓(승인/거절 응답 후) | | | | ✓ | ✓ | ✓ |
| WaitingForInput | ✓ | | | | | ✓ | ✓ |
| Paused | ✓ | | | | | ✓ | |
| Interrupted | ✓(Recovering 경유) | | | | ✓(Failed) | ✓ | |

`Interrupted`는 Host가 재시작될 때 `Running` 상태로 남아 있던 모든 작업에 부여한다. 자동 재개는 하지 않는다. CLI 세션 재개(`--resume` / `thread/resume`)는 사용자 명령이 있을 때만 수행한다.

## 4. Agent Adapter (crates/agents)

```rust
pub fn start(spec: StartSpec, events: UnboundedSender<AgentEvent>) -> io::Result<AgentHandle>;
pub struct AgentHandle { pub control: UnboundedSender<AgentControl> } // drop = kill process
pub enum AgentControl { Send(String), Respond { native_id, allow, input, reason } }
pub enum AgentEvent {
    Attached { resume_token }, TextDelta(String), Message(String),
    ToolStarted { call_id, name, input }, ToolFinished { call_id, ok, output },
    ApprovalRequested { native_id, tool, input },   // 에이전트는 Respond가 올 때까지 대기
    Usage { input_tokens, output_tokens, cost_usd }, TurnEnded { ok, error }, Exited { code },
}
```
구현: `claude`(실제 CLI), `mock`(테스트용, 결정적). trait을 두지 않는 이유는 ADR-011.

Claude Code 매핑 (실측, FEASIBILITY §2):

| 기능 | 메시지 |
|---|---|
| 세션 ID | `system/init.session_id` → `AgentAttached{resume_token}` |
| 메시지 | stdin `{"type":"user","message":{"role":"user","content":...}}` |
| 스트리밍 | `stream_event` `content_block_delta/text_delta` → `HostMsg::Delta`(저장하지 않음) |
| 승인 요청 | `control_request{subtype:can_use_tool}` |
| 승인 응답 | `control_response{response:{behavior:"allow",updatedInput}}` / `{behavior:"deny",message}` |
| 도구 | `assistant.content[tool_use]`, `user.content[tool_result]` |
| 사용량 | `result.usage`, `total_cost_usd` |
| 취소 | 프로세스 종료(ADR-011) |
| 재개 | `--resume <session_id>` |

격리 플래그: `--setting-sources "" --strict-mcp-config --settings <sandbox>`. 사용자나 프로젝트 설정의 `permissions.allow`가 Host 승인을 우회하지 못하게 하려는 것이다.

## 5. Policy & Approval (crates/core)

```rust
pub enum Decision { Allow, Deny { reason: String }, Ask(ApprovalRequest) }

pub struct ApprovalRequest {
    pub id: ApprovalId,
    pub task_id: TaskId,
    pub agent: AgentKind,
    pub action: ActionDescriptor,      // tool, 정규화된 인자
    pub action_hash: [u8; 32],         // SHA-256(canonical JSON of action)
    pub risk: Risk,                    // Low | Medium | High | Critical
    pub expires_at: Timestamp,
}
```

- 정책 평가 순서: 하드 deny 규칙(Keychain/`~/.ssh`/워크스페이스 밖 쓰기 등) → 세션 범위 허용(Approve Scoped) → 기본 `Ask`.
- 승인 응답은 `approval_id`와 `action_hash`를 함께 보내야 한다. Engine은 대기 중인 요청과 해시가 일치할 때만 수용한다(승인 후 인자 변경 방지). 처리된 `approval_id`는 다시 받지 않는다(재사용 방지).
- 연결이 끊겨도 요청은 유지된다(Task는 계속 `WaitingForApproval`). 만료 시간(기본 10분)이 지나면 Engine이 deny로 응답하고 `Resolution::Expired`를 기록한다.
- Claude는 한 turn에 승인 요청을 여러 개 동시에 보낼 수 있다. 남은 요청이 있으면 Task는 `WaitingForApproval{다음 id}`에 머문다.
- `ApproveForSession`: 해당 도구를 세션 동안 자동 허용한다. 에이전트 프로세스가 종료되면(취소, 재시작) 해제된다. 하드 deny가 항상 먼저 적용된다.

## 6. 신뢰 경계
`SECURITY.md` §2 참조. 요약: (a) 클라이언트 ↔ Host, (b) Host ↔ AI 프로세스, (c) AI 프로세스 ↔ OS(샌드박스), (d) Host ↔ Vault, (e) 브라우저 페이지 콘텐츠 ↔ AI.

## 7. 미정 / 이후 Phase
- 저장소: `events`(append-only)와 `commands`(멱등성) 2개 테이블. 프로젝션은 부팅 때 전체 재생으로 메모리에 재구성한다. `ponytail:` 이벤트가 약 100만 개를 넘으면 스냅샷을 도입한다.
- 오케스트레이션(`engine/workflow.rs`, ADR-017), 스킬(`crates/skills`, ADR-016), 지표·평가(`stats.rs`, `eval.rs`): Phase 4에서 구현.
- Relay·페어링(`crates/e2e`, `apps/relay`, `bridge.rs`, ADR-018): 구현. 다중 사용자: 미구현.
