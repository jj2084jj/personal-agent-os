# 문서 목차

이 저장소의 아키텍처 문서와 기획·정책 문서는 모두 이 표에 있다. 문서를 새로 만들거나 옮기면 이 표에 한 줄을 더하거나 고친다. `./scripts/kb-gate.sh` (`node tools/kb/check.mjs --strict`)가 `docs/` 안의 누락된 파일과 깨진 경로를 잡는다.

## 역할 분리 원칙

- **아키텍처·기술 결정(ADR)**: `docs/DECISIONS.md` (ADR-001~) — 런타임, 보안, 크레이트 경계, 프로토콜 등 기술 설계 결정.
- **제품 기획·개선 결정 및 정책**: `docs/decisions.tsv` + `docs/policy/` + `docs/intent/` — 인터뷰로 확정한 사용자 의도, 제품 규칙, 범위 밖 항목.

상태는 셋이다. **있음**은 채워졌다는 뜻이고, **진행**은 쓰는 중, **비어 있음**은 아직 쓰지 않았다는 뜻이다.

| 묶음 | 문서 | 자리 | 담은 것 | 상태 |
| --- | --- | --- | --- | --- |
| 목차 | 문서 목차 | `docs/README.md` | 이 표 | 있음 |
| 기획·명세 | 의도 (오케스트레이션 티켓 할당) | `docs/intent/orchestration-ticket-allocation.md` | Build Plane 사전 티켓 할당 및 비충돌 worktree 병렬 실행 의도 | 있음 |
| 기획·명세 | 의도 (런타임 Auto 모델 라우팅) | `docs/intent/runtime-auto-routing.md` | AI 플랫폼별 Auto 모델 자동 라우팅, 연결 AI 필터링 및 CLI 잔여량 조회 의도 | 있음 |
| 기획·명세 | 의도 (AI 사무실 및 대표 스킬 통합 워크플로) | `docs/intent/ai-office-and-unified-skill-workflow.md` | 대표 스킬 자동 연결·단일 채팅 통합·1회 일괄 승인 및 좌측 `AI 사무실` 방 단위 스킬·업무·정기 업무 관리 의도 | 있음 |
| 기획·명세 | 의도 (브라우저 실시간 관전) | `docs/intent/browser-live-view.md` | 초당 3~5장 화면 중계 기반 보기 전용 브라우저 관전 의도 | 있음 |
| 기획·명세 | 의도 (단일 부모 세션 /plan 모드) | `docs/intent/single-session-plan-mode.md` | 일반 채팅 복합 요청을 하위 세션 없이 부모 세션 하나의 /plan 흐름으로 계획·질의응답·실행하는 의도 | 있음 |
| 기획·명세 | 의도 (AI 직원 하위작업 · 캐릭터 · 알림) | `docs/intent/ai-employee-subtasks-and-notifications.md` | 대화 압축 기반 순차 하위작업 직원 고용·SVG 캐릭터·즐겨찾기 백그라운드 실행 게이지바·질문/완료 알림 및 협력 확장 스키마 의도 | 있음 |
| 기획·명세 | 의도 (모바일 원격 Mac CLI 제어) | `docs/intent/mobile-remote-cli-control.md` | 허용된 본인 아이폰으로 Mac 하위 프로젝트 폴더를 열어 신규 프로젝트 생성·개발·Host 중계 Git/패키지 설치를 OS 샌드박스 및 이중 보안 방어 하에 제어하는 의도 | 있음 |
| 기획·명세 | 의도 (3D 마을 UI 및 작업단위 스킬) | `docs/intent/village-game-ui.md` | 비개발자용 Three.js 3D 잔디밭 마을 UI(`apps/village-web`), `crates/skills` 작업단위 스킬 4종 및 `pao-host` 실연동 의도 | 있음 |
| 기획·명세 | 3D 마을 UI 기획·설계서 | `docs/GAME_VILLAGE_UI_PLAN.md` | 매트 클레이 캐릭터 4종, 상태 머신, 비개발자 HUD 및 아키텍처 상세 설계 | 있음 |
| 기획·명세 | 영역별 정책 | `docs/policy/` | 지금 따르는 제품 규칙(`ORCH`, `UX`). 틀은 `docs/policy/README.md` | 있음 |
| 기획·명세 | 기획 결정 기록 | `docs/decisions.tsv` | 언제, 무엇을, 왜 정했는가. 행을 지우지 않고 새 행이 대체한다 | 있음 |
| 기획·명세 | 열린 질문 | `docs/open-questions.md` | 아직 답이 없는 기획 질문 | 비어 있음 |
| 참고 분석 | 발견 목록 | `docs/baseline/findings.md` | 참고 원본에서 읽은 사실, 증거, 대조 질문, 처리 | 비어 있음 |
| 아키텍처 | 아키텍처 | `docs/ARCHITECTURE.md` | 시스템 구조, 크레이트 경계, 데이터 흐름 | 있음 |
| 아키텍처 | 모델·프로바이더 전환 설계 | `docs/MODEL_SWITCHING_ARCHITECTURE.md` | 대화 모델 변경 현황 진단, ProviderRegistry 단일 원천화, 타사(GPT·Gemini·Claude) 전환 및 컨텍스트 핸드오프 설계 | 있음 |
| 기획·명세 | 통합 제품 기획서 | `docs/PRD.md` | PAO v2.1 통합 제품 기획서 및 마일스톤 | 있음 |
| 기획·명세 | 통합 정책서 | `docs/POLICY.md` | 규범적 통합 보안·운영 정책서 | 있음 |
| 기획·명세 | 화면설계서 | `docs/UI_SPEC.md` | AppFacade 계약 기반 저결합 화면설계서 | 있음 |
| 기획·명세 | 화면 디자인 시안·플로우 보드 | `docs/design-preview.html` | DESIGN.md(Coinbase) 기반 S1~S7 6대 상태 시안, E2E 플로우 맵, 상시 정책·빈곳 체커 | 있음 |
| 기획·명세 | 한 화면 통합 디자인 시안 보드 | `docs/ui-spec-board.html` | `docs/UI_SPEC.md` × `DESIGN.md` 기준 S1~S6 모바일 프레임 + S7 macOS 3-Pane을 1개 캔버스에 Fit 표시 | 있음 |
| 아키텍처 | 기술 결정(ADR) | `docs/DECISIONS.md` | 아키텍처·기술 의사결정 기록(ADR-001~) | 있음 |
| 아키텍처 | 오케스트레이션 | `docs/ORCHESTRATION.md` | 멀티 에이전트 구축 체계, 역할·모델·게이트 | 있음 |
| 아키텍처 | 프로토콜 | `docs/PROTOCOL.md` | Host-Client WebSocket v1 와이어 규약 | 있음 |
| 아키텍처 | 보안 모델 | `docs/SECURITY.md` | 위협 모델, 권한 경계, 승인·격리 불변식 | 있음 |
| 아키텍처 | 타당성 실측 | `docs/FEASIBILITY.md` | 어댑터·브라우저·격리 실측 결과 | 있음 |
| 아키텍처 | 로드맵 | `docs/ROADMAP.md` | 마일스톤(Phase/P0~P5) 진행 현황 | 있음 |
| 자산 | 스크린샷 | `docs/screenshots/` | 데스크톱·모바일 UI 스크린샷 및 로고 자산 | 있음 |
| 스파이크 | 프로토콜 스파이크 | `docs/spikes/` | 외부 에이전트 프로토콜 스키마·실험 산출물 | 있음 |
