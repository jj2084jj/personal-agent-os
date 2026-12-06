# 단일 부모 세션 /plan 모드 의도

- 확정한 날: 2026-12-06
- 근거: D-035, ORCH-10
- 무엇: 일반 채팅에서 복합 요청이 들어오거나 사용자가 `/plan`으로 시작하면 하위 세션을 새로 만들지 않고 현재 부모 세션 하나에서 부모 AI가 요청에 맞는 계획과 확인 질문을 작성하고 소유자 답변·승인 뒤 같은 세션에서 이어서 실행한다.
- 목표(Why): 다중 하위 세션을 띄울 때의 무거움과 단계별 질문을 사용자가 부모 채팅에서 직접 답변하지 못하는 단절을 없애고, 하나의 채팅 흐름 안에서 계획 확인·질의응답·실행을 끝내기 위해서다(`ORCH-10`).
- 대상(Who): 일반 채팅에서 복합 작업이나 `/plan` 모드를 사용하는 소유자(`Owner`)와 호스트 런타임.
- 완료 기준(Success): `Auto` 모드 복합 요청과 `/plan` 요청에서 하위 워크플로 세션(`WorkflowStarted`) 없이 부모 세션에서 계획·질의응답·승인(`실행` 버튼 또는 자연어) 후 같은 세션 연속 실행(`ORCH-10`), `내 설정` 사전 확인 꺼짐 시 단일 부모 세션 즉시 실행(`ORCH-10`), 일상 단어(`개발`, `마케팅`, `운영팀`)에 의한 `AI 사무실` 방 오탐 방지 및 명시적 `AI 사무실` 방·대표 스킬·정기 업무 워크플로 유지(`ORCH-14`, `ORCH-15`)를 `apps/host/tests/auto_routing.rs`·`ai_office_and_workflow.rs`와 `./scripts/kb-gate.sh`로 검증.
- 제약 조건(Constraint): `crates/protocol` v1 와이어 계약(`WorkflowPlanProposed`, `RespondWorkflowPlan`, `WorkflowPlanResolved`) 하위 호환성과 기존 권한·보안 경계(`~/.pao` 차단, `PAO_MCP_BLOCK_ALWAYS_ASK=1`, 외부 게시 별도 승인, `ORCH-10`·`ORCH-14`·`ORCH-15`)를 유지한다.

## 범위 밖(Out of scope)

- AI 사무실 방 실행과 정기 업무의 다중 워크플로 제거
- 프로토콜 v2 전용 계획 메시지 추가
- 고정 멀티 에이전트 워크플로 템플릿 확장
