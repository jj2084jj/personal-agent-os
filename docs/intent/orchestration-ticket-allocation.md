# 오케스트레이션 티켓 사전 할당 및 비충돌 병렬 실행 의도

- 확정한 날: 2026-12-03
- 근거: D-001, D-002, D-003, D-004
- 무엇: Build Plane 오케스트레이션에 사전 티켓 분해·할당 계획 단계와 경로 비충돌 격리 worktree 병렬 실행 체계를 도입한다.
- 목표(Why): 작업 순서대로 순차 TODO를 티켓 할당하되 서로 겹치지 않는 작업은 병렬로 진행해 처리 속도와 안전성(충돌 방지·비용 통제)을 함께 확보한다.
- 대상(Who): Build Plane 오케스트레이션의 PM 코디네이터, 구축 에이전트, 그리고 할당표를 승인·검토하는 프로젝트 소유자.
- 완료 기준(Success): `crates/core/src/coordinator.rs`의 경로 충돌·Wave 스케줄러 및 테스트 구현, `.agents/workflows/pao_migration.py`의 사전 할당표 확인·worktree 병렬 실행·보류 티켓 최종 전 재확인(ORCH-03) 연동, `pao-pm` 및 정책 문서 반영 후 `cargo test`와 `./scripts/kb-gate.sh` 통과.
- 제약 조건(Constraint): 할당 전 계획표 작성 및 소유자 확인 기본(ORCH-01), 쓰기 티켓 `owned_paths` 선언·경로 충돌 직렬화·비충돌 병렬 격리 worktree 실행(ORCH-02), 부분 실패·보류 시 독립 형제 계속 진행·의존 티켓 보류/스킵·최종 정리 전 1회 재확인(ORCH-03), 기존 `registry.json` 권한 경계·`DecisionGate`·예산 상한 유지.

## 범위 밖(Out of scope)

- Runtime Plane(`apps/host/src/engine/workflow.rs`) 티켓 병렬화
- 외부 이슈 트래커(GitHub Issues·Jira·Linear) 연동
- 격리 없는 공유 워크스페이스 동시 쓰기 실행
