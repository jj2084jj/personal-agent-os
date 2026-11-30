# SECURITY — 위협 모델, 샌드박스, Credential Broker

## 1. 보호 대상
| 자산 | 위치 | 노출되면 |
|---|---|---|
| 서비스 비밀번호/OTP 시드 | macOS Keychain / 외부 Vault | 계정 탈취 |
| 브라우저 세션 쿠키 | ego 프로필 | 계정 탈취(MFA 우회) |
| Host 기기 키, 페어링 키 | Keychain | Host 원격 제어 |
| AI CLI 인증 토큰 | `~/.claude`, `~/.codex` | 과금, 공급자 약관 위반 |
| 사용자 파일, 소스코드 | 디스크 | 유출/파괴 |

## 2. 신뢰 경계
```
[신뢰] Host Engine, Policy, Vault Broker   (Rust, 우리 코드)
   ↕ (a) 인증된 WS              클라이언트: 페어링된 기기만
   ↕ (b) stdio JSON             AI CLI 프로세스: 신뢰하지 않음. 출력 = 제안
   ↕ (c) OS 샌드박스             AI가 실행하는 명령: 신뢰하지 않음
   ↕ (d) Broker API             Vault: AI 프로세스와 다른 신뢰 영역
   ↕ (e) 페이지 → snapshot       웹 콘텐츠: 적대적(간접 프롬프트 인젝션)
```

## 3. 위협 → 대응 → 검증
| # | 위협 | 대응 | 검증(테스트) | 상태 |
|---|---|---|---|---|
| T1 | 프롬프트 인젝션으로 위험한 도구 실행 | 모든 도구 실행은 `can_use_tool`/`requestApproval` → Policy. 하드 deny 목록 | `claude_live::claude_rejected_tool_does_not_run` | ✅ Claude 실측 |
| T2 | 간접 인젝션(악성 웹페이지) | 스냅샷은 `<untrusted_page_content>`로 감싸 전달(닫는 태그 제거). 브라우저 액션은 enum만. 모든 부작용 도구는 승인 | `claude_live::page_prompt_injection_cannot_run_anything_unapproved` | ✅ |
| T3 | 승인된 명령의 권한 남용 (`cat ~/.ssh/id_*`) | ADR-006: CLI 샌드박스 + Host 하드 deny + 장기적으로 별도 OS 사용자 | `claude_live::sandbox_blocks_*`, `claude_cannot_read_outside_workspace_without_host` | ✅ 부분 (denyRead 목록 + 쓰기만, ADR-006 한계) |
| T4 | AI가 ego 스크립트로 쿠키/파일 탈취 | ADR-005: AI는 JS 작성 불가, 고정 템플릿 + JSON 이스케이프 | `pao-browser::arguments_cannot_break_out_of_the_template` | ✅ |
| T5 | 자격증명이 AI 컨텍스트/로그로 유출 | ADR-014: 비밀은 Keychain → 템플릿 직접 주입, Origin 정확 일치, 결과 스크럽, 매번 승인 | `claude_live::claude_logs_in_with_keychain_account_without_seeing_secret` | ✅ |
| T6 | 승인 재사용/변조 | `approval_id` 1회 소비 + `action_hash` 일치 | `core` proptest + `engine::tampered_or_reused_approval_is_refused` | ✅ |
| T7 | 리플레이/기기 사칭 | Noise IK 기기 키 인증 + 순번 nonce(재전송·순서 변조 복호화 실패), `cmd_id` 멱등 | `pao-e2e` 테스트, `client::relay` | ✅ (Relay 경로) |
| T8 | 분실 기기 | `pao-host device revoke` → 3초 내 연결 종료, 재접속 거부 | `client::relay::paired_device_chats…` | ✅ (iOS Keychain 속성은 미적용) |
| T9 | 탈취된 Host | 범위 밖(Host가 곧 신뢰 루트). Emergency Stop + 기기 키 회전으로 피해 제한 | — | 명시적 비보장 |
| T10 | 악성 스킬/MCP 서버 | 스킬은 권한을 좁히기만(ADR-016), 설치본 해시 고정·변조 시 미로드, 데이터 폴더는 에이전트 샌드박스 밖. MCP는 Host 서버만(`--strict-mcp-config`) | `pao-skills` 테스트, `engine::active_skill_restricts…`, `claude_loads_skill…` | ✅ |
| T11 | 사용자/프로젝트 설정 혼입(`permissions.allow`로 승인 우회) | Claude `--setting-sources "" --strict-mcp-config`(실측 `mcp_servers: []`). Codex는 범위 밖(ADR-010) | live 테스트 전부 이 플래그로 실행 | ✅ |
| T12 | 공급망 | `cargo deny`(licenses, advisories, bans, sources) + `cargo audit` | `scripts/check.sh` | ✅ |
| T13 | 무한 루프/비용 폭주 | 도구마다 승인, 워크플로 예산·시간 제한·동시성 상한, `stats`로 비용 추적 | `workflow::budget_stops_the_workflow` | ✅ (단일 대화 예산 상한은 없음) |

| T14 | 로컬 프로세스가 Host WS에 접속해 스스로 승인 | 토큰 인증. 토큰 파일은 에이전트 Bash에서 `denyRead`, Read 도구에서 하드 deny. 에이전트 밖의 같은 사용자 프로세스는 읽을 수 있음 | `sandbox_blocks_approved_read_of_host_data` | ⚠️ Phase 2 기기 키로 대체 |
| T15 | 클라이언트 값의 CLI 인자 주입(`model: "--dangerously-skip-permissions"`) | 모델 이름 허용 문자 검증, `-`로 시작 금지 | `engine::workspace_validation` | ✅ |

| T16 | "읽기 전용" 호출이 Host를 우회 | ADR-015: `permissions.ask`로 모든 도구를 Host에 묻게 하고, Host가 워크스페이스 내부 읽기만 자동 허용 | `claude_loads_skill_and_host_enforces_it`(ls가 Host에서 거부됨) | ✅ |
| T17 | Relay·네트워크가 내용 열람/변조 | ADR-018 Noise IK E2E, Relay는 암호문만 | `client::relay`(tap에 평문 없음), 잘못된 Host 키 거부 | ✅ |
| T18 | AI가 만든 실행 계획 | 검증(DAG·한도) 후 사용자 승인, 워크스페이스 고정, 단계마다 기존 승인 유지 | `workflow::ai_proposed_workflow_is_validated_and_needs_approval` | ✅ |

| T19 | 도난 기기로 기기 추가·계정 변경 | ADR-019 소유자/기기 역할 | `ws::device_role_cannot_pair_or_revoke_but_can_read` | ✅ |
| T20 | 결과물 뷰어·삭제로 워크스페이스 밖 파일 열람·삭제 | ADR-021 경로 정규화(심볼릭 링크 포함)·경계 검사·일반 파일만 | `ws::artifacts_are_confined_to_the_session_workspace`, `engine::delete_artifact_only_inside_the_workspace` | ✅ |
| T21 | 금고 파일 탈취·변조 | ADR-020 AEAD 암호화, 키는 Keychain, 변조 시 거부 | `pao-vault::vault_round_trip_and_import` | ✅ |
| T22 | 한 작업의 비용 폭주 | 작업별 비용 상한 | `engine::task_budget_stops_a_runaway_task` | ✅ |

## 4. Credential Broker (Phase 3)
```rust
pub struct CredentialRef { pub account_id: AccountId }          // AI가 볼 수 있는 유일한 것
pub struct Account {
    pub id: AccountId, pub service: String, pub alias: String, pub purpose: String,
    pub allowed_origins: Vec<Origin>,   // https://accounts.example.com 정확 일치
    pub auth: AuthKind,                  // BrowserSession | Password | Oauth | UserDirect
    pub keychain_item: Option<String>,   // Keychain service/account 키 (값 아님)
    pub allowed_agents: Vec<AgentKind>, pub approval: ApprovalPolicy,
}
```
`Fill{CredentialRef}` 처리 순서: (1) Policy: 이 agent/device/task에 허용된 계정인가 → (2) 현재 페이지 origin이 `allowed_origins`와 정확히 일치하는가(ego 템플릿이 직접 `location.origin`을 확인) → (3) 승인(정책에 따라) → (4) Broker가 Keychain에서 읽어 템플릿 인자로 주입 → (5) 스크립트 stdout은 Rust에서 버린다(필드 값 에코 방지). 비밀번호 평문 파일 저장 금지. 자체 Vault는 만들지 않는다(OS Keychain, 이후 1Password `op` CLI 어댑터).

## 5. 비보장 사항 (명시)
- 승인된 셸 명령의 내부 동작은 ADR-006 해결 전까지 OS 수준에서 제한되지 않는다.
- 외부 부작용(게시, 결제, 이메일)은 정확히 한 번 실행을 보장하지 않는다. 결과가 불확실하면 `Interrupted`로 두고 사용자가 확인(Reconciliation)한 뒤 진행한다.
- Host 사용자 계정이 탈취되면 보호하지 못한다.
