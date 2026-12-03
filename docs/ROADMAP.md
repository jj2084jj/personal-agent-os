# ROADMAP

> **v2.1 통합 기준선 안내:** 아래 Phase 0~5는 초기 코어 런타임(v1) 달성 이력이며, 현재 v2.1 통합 마일스톤(`P0`~`P5`)·정책·화면설계·오케스트레이션 기준선은 [docs/PRD.md](PRD.md), [docs/POLICY.md](POLICY.md), [docs/UI_SPEC.md](UI_SPEC.md), [docs/ORCHESTRATION.md](ORCHESTRATION.md), 루트 [DESIGN.md](../DESIGN.md)를 단일 원천(SSOT)으로 따른다. (v2.1 코어 소프트웨어 마일스톤 완료: `P0` 신뢰·예산·호스트 격리 PR #7~#9, `P1` `crates/memory`·Coinbase `DesignTokens` GPUI S2/S3/S5/S6/`내 설정` PR #10~#11/#16, `P2` Ego 프로필 격리·`HostMemory` 연동·PbD 레시피 엔진 PR #15, `P3` 불변 `HoldoutEvaluator`·`ReflectorRunGuard`, `P4` `crates/media` WebRTC 상태기계·시그널링·DTLS/TURN·`PreviewFallback` + `crates/mobile-ffi`·Swift/Kotlin 토큰 PR #14, `P5` `ProviderRegistry` Fail-Closed 게이트 + `Protocol v1` E2E 동기화 PR #18.)

각 Phase는 인수 기준을 **실제로 실행해서** 통과해야 완료된다. 미검증 항목은 "완료"로 표기하지 않는다.

## Phase 0 — Feasibility ✅ (부분, 2026-11-30)
결과: `FEASIBILITY.md`. 남은 항목: Codex 승인 왕복(계정), Tailscale, iOS 실기기.

## Phase 1 — Core Runtime (Mac 단독, UI 없음) ✅ 2026-11-30 (Claude)
작업 (의존 순서):
1. Workspace 골격, CI 스크립트 (`fmt`, `clippy -D warnings`, `test`, `deny`, `audit`)
2. `protocol`: ClientMsg/HostMsg/Command/Event 타입 + JSON fixture 계약 테스트
3. `core`: TaskState 전이, Policy(하드 deny + Ask), Approval(1회 소비 + action_hash) — property test
4. `store`: SQLite events/commands/projections, 재시작 후 프로젝션 재구성
5. `agents::mock` → `agents::claude` (stdio, 프로세스 감독, kill-on-drop, OS 샌드박스)
6. `apps/host`: Engine actor + Axum WS + 개발용 REPL(`pao-host repl`)

인수 기준:
- [x] CLI 클라이언트로 Claude Code 세션 생성 → 스트리밍 응답 수신 (실바이너리 `serve`+`repl`)
- [x] Bash 도구 요청 → `WaitingForApproval` → 승인 시 실행, 거절 시 파일 미생성 (`claude_live`)
- [x] 승인 대기 중 Host kill → 재시작 → 작업이 `Interrupted`, 이벤트 이력 보존, `--resume`으로 맥락 유지
- [x] 같은 `cmd_id` 2회 전송 → 1회만 실행 / 같은 `approval_id` 2회 → 2번째 거부
- [x] 변조된 `action_hash` 승인 → 거부
- [x] 워크스페이스 밖 쓰기, denyRead 경로 읽기 → 승인 후에도 차단 (ADR-006, 한계 명시)
- [ ] ~~Codex로 같은 시나리오~~ → 범위 제외 (ADR-010)

## Phase 2 — Remote Client 🟡 진행 중
- [x] `crates/client`: 자동 재연결(지수 백오프), `resume_from` 재생, 오프라인 명령 큐와 같은 `cmd_id` 재전송 — `tests/reconnect.rs`(Host가 나중에 떠도 1회만 실행)
- [x] `apps/desktop` GPUI 채팅 UI: 세션 생성/목록, 스트리밍, 도구 실행 표시, 승인 카드(승인/세션 승인/거절), 작업 취소, 긴급 중지, 다크 모드
- [x] 데스크톱 ↔ Host WebSocket 연결 확인(실프로세스)
- [ ] 데스크톱 화면 육안 확인, 한글 IME 입력: 이 환경에 화면 녹화/손쉬운 사용 권한이 없어 Claude가 확인하지 못함 → 사용자 확인 필요
- [ ] **iOS 실기기 GPUI 스파이크** (ADR-007 분기점) — iPhone 필요
- [ ] 기기 페어링(QR, Ed25519) — iOS 클라이언트와 함께
- [ ] Tailscale 원격 접속 — 설치 필요
- 미구현(의도): Markdown 렌더링, 여러 줄 입력, 이미지 첨부. 텍스트는 줄바꿈만 적용된 평문으로 표시한다.

원 계획:
1. **iOS 실기기 GPUI 스파이크** (ADR-007 분기점)
2. 기기 페어링(QR, Ed25519), WS 재연결/재생
3. GPUI 채팅 UI (desktop → iOS), Approval Inbox
인수: iPhone(Tailscale)에서 Mac Claude Code 실행 · 앱 종료 후 재접속 시 이력 복원 · Wi-Fi↔셀룰러 전환 중 누락/중복 없음 · 한글 IME.

## Phase 3 — Browser & Credentials ✅ 2026-11-30 (APNs 제외)
- [x] ego 템플릿 어댑터(`crates/browser`) + MCP 도구, handOff/resume
- [x] 계정 레지스트리 + Keychain(`crates/vault`, `pao-host account`), Origin 검증 자동 입력
- [x] 시나리오 5(로그인), 12(프롬프트 인젝션) 실제 Claude 검증
- [ ] APNs: Apple 개발자 인증서와 푸시 발송 서버 필요
- [ ] 1Password/Bitwarden 어댑터, ego 프로필 선택

원 계획:
ego 템플릿 액션, handOff 로그인, Account Registry, Keychain Broker, APNs(승인 알림 — 서버 측 푸시 발송 주체가 필요하므로 Phase 5 Relay와 연계 검토), 인젝션 fixture E2E.

## Phase 4 — Skill & Orchestration ✅ 2026-11-30
- [x] 기본 스킬 18개, 레지스트리(해시 잠금·버전 고정·롤백·비활성화·의존성), Progressive Disclosure, Host 강제
- [x] `pao-host stats`(성공률·도구 호출·승인·정책 거부·비용·지연·스킬별), `skill eval`(격리 실행, 현재 vs 후보) — 실제 Claude로 실행 확인
- [x] DAG 워크플로: 검증, 동시성, 자원 잠금, worktree 격리, 예산, 시간 제한, 실패·취소 전파, 재시작 처리, AI 제안 → 승인
- [ ] 데스크톱 UI에 워크플로 진행 표시(이벤트는 있음, 화면 없음)

원 계획:
`skill.toml` 정책 강제, Progressive Disclosure 로딩, DAG 스케줄러(동시성/예산/취소 전파), git worktree 격리, eval 지표 수집. 이 Phase 전까지는 Direct 모드만 지원한다.

## 2026-12-01 추가 작업
- [x] 관리 화면: 기기(QR·초대 복사·폐기), 워크플로 진행, 계정(금고), 스킬, 통계, 감사 로그
- [x] 승인 대기함, 모델 선택, Markdown 표시, 결과물 뷰어(텍스트·이미지), 채팅 인라인 이미지
- [x] 입력창: 여러 줄 자동 확장(최대 6줄), 데스크톱 Enter 전송/Shift+Enter 줄바꿈, iPhone 편집 막대(전체 선택·복사·잘라내기·붙여넣기)
- [x] iPhone 첫 연결: Mac에서 초대 복사 → iPhone '붙여넣기로 연결'(유니버설 클립보드), 초대는 iPhone Keychain에 저장
- [x] 자체 금고(vault.enc)·가져오기, 세션 종료 시 브라우저 정리, 작업별 비용 상한(`PAO_TASK_BUDGET_USD`)
- [x] 결과물 삭제 버튼(두 번 확인, 워크스페이스 안 파일만, 감사 이벤트)
- [ ] iPhone 카메라 QR 스캔, 고정폭 글꼴 번들(iOS), 결과물 자동 정리 규칙, 사용자 실기기 확인

## Phase 5 — Production 🟡
- [x] E2E 암호화 Relay(`apps/relay`, `crates/e2e`), QR 페어링(`pao-host pair`), 기기 폐기, 데스크톱 `PAO_INVITE` 접속
- [x] 시나리오 7·10의 Relay 경로, Relay 평문 미노출 검증
- [x] Relay 배포 파일(`deploy/relay`: 소스 묶음, install.sh, systemd 강화 유닛, Caddy, Dockerfile) — macOS 단독 빌드 검증, 리눅스 서버 실행은 미검증
- [x] iOS 앱(`apps/mobile`, 공유 UI `crates/ui`): 시뮬레이터에서 Relay 경유 페어링·연결·한글 키보드·Safe Area 확인, 실기기 서명 빌드 성공
- [x] iPhone 14 Pro 실기기 설치·E2E 페어링·Host 연결 (2026-12-01, Mac 임시 Relay·같은 Wi-Fi). 무료 개발자 계정: 기기당 앱 3개, 프로필 7일
- [ ] 실기기 한글 IME·대화·승인 사용자 확인, 클라우드 Relay로 셀룰러 접속
- [ ] 다중 사용자 격리(PostgreSQL), 자동 업데이트·코드 서명, 외부 보안 감사

원 계획:
E2E 암호화 Relay(Noise), 다중 사용자(PostgreSQL), 외부 Vault, 배포/업데이트 서명, 보안 감사.

## 부록: 원 프롬프트 문서 목록 매핑
| 원 문서 | 위치 |
|---|---|
| PRODUCT, REQUIREMENTS, ROADMAP, IMPLEMENTATION_PLAN | ROADMAP |
| ARCHITECTURE, DOMAIN_MODEL, AGENT_ADAPTER, AGENT_RUNTIME, APPROVAL_ENGINE, RECOVERY, DATABASE | ARCHITECTURE |
| PROTOCOL | PROTOCOL |
| SECURITY, THREAT_MODEL, SANDBOX, CREDENTIAL_BROKER, VAULT | SECURITY |
| FEASIBILITY, TECH_STACK, BROWSER_INTEGRATION | FEASIBILITY |
| DECISIONS | DECISIONS |
| ORCHESTRATION, ORCHESTRATOR, SKILL_SYSTEM, SKILL_EVALUATION, CONTEXT_ENGINE, MEMORY | Phase 4 시작 시 작성 |
| GPUI_DESIGN_SYSTEM, UI_UX | Phase 2 스파이크 후 작성 |
| TEST_STRATEGY, OBSERVABILITY, DEPLOYMENT | 각 Phase 인수 기준 + Phase 5 |
