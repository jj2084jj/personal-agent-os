# 오케스트레이션 티켓 할당 정책 (ORCH)

Build Plane 오케스트레이션에서 순차 TODO를 티켓으로 분해하고, 사전 할당 계획 승인 및 비충돌 격리 worktree 병렬 실행을 규율하는 정책이다.

---

### ORCH-01 사전 티켓 할당 계획표 작성 및 소유자 승인 게이트
- 상태: 확정 · 개정 1
- 무엇: PM 코디네이터가 실제 에이전트에 티켓을 할당(Dispatch)하기 전에 순차 TODO를 티켓 단위로 분해한 할당 계획표(티켓 ID, 담당 에이전트, `depends_on`, `owned_paths`, 완료 기준, 병렬 Wave 배치, 예상 비용)를 먼저 작성하고 소유자 확인을 받은 뒤 실행한다. 다만 실행 인자로 `auto_dispatch=true`를 명시한 경우에만 소유자 확인을 생략한다.
- 왜: 소유자가 오케스트레이션 순서에 티켓 할당과 할당 전 사전 계획 단계가 포함되어야 한다고 정했고(Q3에서 할당 전 소유자 확인 기본, `auto_dispatch=true` 시 생략 채택), 병렬 worktree 실행 전 배치와 비용을 확인하기 위해서다.
- 예시: `pao_migration.py`를 기본 인자로 실행할 때 PM은 `T-01`~`T-04`의 Wave 배치표와 예상 비용을 먼저 제시하고 소유자 승인 후 워커를 띄운다. 반대로 `auto_dispatch=true` 없이 할당표 승인 전에 워커를 바로 실행하면 규칙 위반이다.
- 근거: D-002
- 보이는 곳: `crates/core/src/coordinator.rs`, `.agents/workflows/pao_migration.py`, `.agents/skills/pao-pm/SKILL.md`, `docs/ORCHESTRATION.md`
- 바뀐 기록:
  - 개정 1 (2026-12-03, D-002): 처음 정한 뜻

### ORCH-02 쓰기 티켓 `owned_paths` 선언 및 비충돌 격리 worktree 병렬 실행
- 상태: 확정 · 개정 1
- 무엇: 모든 쓰기 티켓은 수정할 파일·경로 범위(`owned_paths`)를 반드시 선언한다. `owned_paths`가 겹치는 쓰기 티켓은 같은 Wave에 배치하지 않고 선후 Wave로 자동 직렬화한다. `owned_paths`가 겹치지 않는 쓰기 티켓만 같은 병렬 Wave로 묶고, 병렬 실행되는 쓰기 티켓은 반드시 격리 worktree(`isolate_worktree=true`)에서 실행한 뒤 검증과 순차 반영을 거친다.
- 왜: 소유자가 순차 TODO 할당 후 겹치지 않는 작업만 병렬로 진행하되 격리 worktree 방식을 선택했다(Q2 답변 "워크트리").
- 예시: `crates/vault/**`를 수정하는 `T-01`과 `crates/ui/**`를 수정하는 `T-02`는 경로가 겹치지 않으므로 같은 Wave에서 각각 격리 worktree로 병렬 실행된 뒤 검증 후 순차 반영된다. 반면 `crates/core/src/lib.rs`를 함께 수정하는 `T-03`과 `T-04`는 경로가 겹치므로 `T-03` 완료 후 다음 Wave에서 `T-04`가 실행된다.
- 근거: D-003
- 보이는 곳: `crates/core/src/coordinator.rs`, `.agents/workflows/pao_migration.py`, `.agents/skills/pao-pm/SKILL.md`
- 바뀐 기록:
  - 개정 1 (2026-12-03, D-003): 처음 정한 뜻

### ORCH-03 병렬 Wave 부분 실패·보류 처리 및 최종 정리 전 1회 재확인
- 상태: 확정 · 개정 1
- 무엇: 병렬 Wave 실행 중 티켓 1건이 실패하거나 막히면(`blocked` 또는 충돌), 경로가 겹치지 않는 독립 형제 티켓은 중단하지 않고 끝까지 계속 진행하며, 실패하거나 보류된 티켓에 의존하는 후속 티켓만 보류 또는 스킵 처리한다. 이후 최종 정리·보고를 마치기 전에 보류된 티켓의 상태를 1회 재확인해 막힘이 해소되었으면 이어서 실행한다.
- 왜: 소유자가 막혀 보류된 항목은 최종 정리 전에 한 번 더 확인 후 작업하도록 정했고, Q4에서 독립 형제 계속 진행 + 의존 티켓만 보류/스킵 + 최종 정리 전 1회 재확인 안을 채택했다.
- 예시: Wave 1의 `T-01`(의존: 없음)과 `T-02`(의존: 없음)가 병렬 실행되다 `T-01`이 타 세션 수정 충돌로 보류되면 `T-02`는 끝까지 완료하고 `T-01`에 의존하는 `T-03`만 보류한다. 최종 정리 직전에 `T-01`의 충돌 해제 여부를 1회 재확인해 풀렸으면 `T-01`→`T-03`을 이어서 완료하고, 계속 막혀 있을 때만 최종 TODO로 남긴다.
- 근거: D-004
- 보이는 곳: `crates/core/src/coordinator.rs`, `.agents/workflows/pao_migration.py`, `.agents/rules/orchestration-core.md`, `.agents/skills/pao-pm/SKILL.md`
- 바뀐 기록:
  - 개정 1 (2026-12-03, D-004): 처음 정한 뜻

### ORCH-04 작업 규모·위험도별 3단계 트랙 판정 (Triage)
- 상태: 확정 · 개정 1
- 무엇: PM 코디네이터는 작업 착수 전에 요청의 규모와 위험도를 3단계 트랙으로 판정한다. Track 0(단순 조회·오타·문서 소수정)은 워크트리·파이프라인 없이 즉시 처리한다. Track 1(3개 이하 파일의 소규모 버그 수정·리팩토링이며 프로토콜·보안 경계·UI 계약 변경과 병렬 티켓이 불필요한 경우)은 워크트리 없이 해당 구현·검증 스킬(`test-driven-development`, `debugging-and-error-recovery`, `code-simplification` 등)과 기본 `fmt`/`clippy`/`test`만 실행한다. Track 2(신규 기능, 다중 크레이트 변경, 프로토콜·보안·`AppFacade` 계약 변경, 2개 이상 병렬 티켓이 필요한 경우)는 전용 워크트리와 사전 티켓 할당(`ORCH-01`)·비충돌 worktree 병렬 실행(`ORCH-02`)·전체 게이트·PR 흐름을 실행한다. 트랙 경계가 애매하면 PM이 임의로 결정하지 않고 Track 1과 Track 2 중 소유자에게 확인한다.
- 왜: 소유자가 요청마다 PM이 워크트리·오케스트레이션을 돌릴지 간단한 작업이라 스킬만 쓸지 판단하는 기준을 요구했고, 3단계 트랙(Track 0/1/2) 기준 추가를 승인했다.
- 예시: 단일 파일의 모델명 검증 버그를 고칠 때는 변경 파일이 1개이고 프로토콜·보안 경계 변화가 없으므로 Track 1로 판정해 워크트리 없이 TDD·테스트로 바로 처리한다. 반면 신규 기능으로 `crates/core`와 `crates/ui`를 함께 수정하고 2개 이상 티켓을 병렬로 나눠야 하면 Track 2로 판정해 전용 워크트리와 사전 티켓 할당표 승인 절차를 밟는다.
- 근거: D-005
- 보이는 곳: `.agents/rules/orchestration-core.md`, `.agents/skills/pao-pm/SKILL.md`, `docs/policy/orch.md`
- 바뀐 기록:
  - 개정 1 (2026-12-03, D-005): 처음 정한 뜻
