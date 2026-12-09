# Personal Agent OS (PAO) 에이전트 공통 지침

이 파일은 **Antigravity**와 **Claude Code**가 함께 읽는 프로젝트 공통 지침의 단일 원천이다.
- 공통 개발·보안·DRY 원칙: `.agents/rules/orchestration-core.md`
- 에이전트 스킬 단일 원천: `.agents/skills/` (`.claude/skills`는 심볼릭 링크로 동일 디렉터리를 가리킨다)

<!-- concept-to-spec:start -->
## 기획·정책 문서 목차와 역할 분리

모든 문서는 [docs/README.md](docs/README.md)에 등록한다. 문서를 새로 만들거나 옮기면 그 목차에 한 줄을 더한다.

- **제품 기획·개선 결정 및 정책** (`concept-to-spec` 흐름):
  1. [docs/decisions.tsv](docs/decisions.tsv): 제품 기획 확정·제안 결정 (append-only, `supersedes`로 대체)
  2. [docs/policy/README.md](docs/policy/README.md): 제품 정책의 틀·영역·정책 밖 결정 표
  3. [docs/open-questions.md](docs/open-questions.md): 아직 답이 없는 기획 질문
  4. [docs/baseline/findings.md](docs/baseline/findings.md): 참고 분석 발견 목록 (`baseline` 스킬로 대조)
  5. [project.config.json](project.config.json): 프로젝트 이름, 발견 접두어, 디자인 가이드 소스(`design`: `getdesign.md` MCP 등)
- **아키텍처·기술 의사결정(ADR)** (기존 PAO 체계 유지):
  - [docs/DECISIONS.md](docs/DECISIONS.md), [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md), [docs/ORCHESTRATION.md](docs/ORCHESTRATION.md), [docs/SECURITY.md](docs/SECURITY.md), [docs/PROTOCOL.md](docs/PROTOCOL.md), [docs/ROADMAP.md](docs/ROADMAP.md)

## 인터뷰 → 정책 → 구현 연결

- 오타 수정, 단순 조회, 지시가 명확한 작업은 인터뷰 없이 바로 진행한다.
- **"인터뷰해 줘"라고 명시하지 않더라도**, `"~ 기능 추가하고 싶어"`, `"~ 개선하고 싶어"`, `"~ 만들고 싶어"` 같은 새 기획·기능 추가·개선 요청에 목표(Why), 대상(Who), 완료 기준(Success), 제약 조건(Constraint) 가운데 하나라도 빠져 방향이 달라질 수 있으면, 계획이나 코드 작성 전에 자동으로 `interview` 스킬을 먼저 실행한다.
- 첫 인터뷰(`docs/intent/`에 해당 주제 의도 문서가 아직 없을 때)는 한 번에 한 질문씩 묻다가 약 95% 확정 후 소유자의 "예"를 받으면 `docs/decisions.tsv`, `docs/policy/`, `docs/intent/<주제>.md`를 한꺼번에 작성하고 그 턴을 멈춘다.
- 의도 문서 확정 뒤 구현·오케스트레이션은 새 세션에서 `docs/intent/<주제>.md`를 읽고 `pao-pm` 스킬 절차로 진행한다.
- 의도 문서가 이미 있는 상태에서 제품 규칙이 바뀌면 그 턴에 `policy` 스킬로 `docs/decisions.tsv`와 `docs/policy/`를 함께 고치고, `spec-review` 스킬로 원문 대조 검토를 거친다.
- 근거가 없는 까닭을 지어 넣지 않는다. 까닭이 기록에 없으면 소유자에게 묻는다.

## 단계별 스킬

| 단계 | 담당 스킬 |
| --- | --- |
| 인터뷰 질문과 의도 확정 | `interview` |
| 기획 결정 행, 정책 항목 작성·수정 | `policy` |
| 정책·의도 문장 원문 대조 검토 | `spec-review` |
| 참고 분석 발견 대조 및 추가 | `baseline` |
| 디자인 가이드 취득(`getdesign.md` MCP → `DESIGN.md`) 및 `DesignTokens` 매핑 | `design-guide` |
| 마일스톤 분해·멀티 에이전트 구현 오케스트레이션 | `pao-pm` |
| 수직 슬라이스 분할 구현 | `incremental-implementation` |
| 실패 테스트 우선(Red-Green-Refactor) 구현 | `test-driven-development` |
| 빌드·테스트·런타임 버그 근본원인 진단 및 복구 | `debugging-and-error-recovery` |
| 중요 결정·코드 신선 컨텍스트 적대적 교차검증(메인 세션 전용) | `doubt-driven-development` |
| 5축 코드 품질 리뷰 및 구조적 개선 제안 | `code-review-and-quality` |
| 동작 보존 리팩토링·복잡도 축소 | `code-simplification` |

## 게이트 검사

기획·정책 문서를 확정하거나 수정한 뒤에는 반드시 아래 게이트를 통과해야 한다.

```bash
./scripts/kb-gate.sh
```

코드 변경 시에는 기존 Rust CI 게이트도 함께 확인한다.

```bash
./scripts/check.sh
```
<!-- concept-to-spec:end -->

## orch-kit 통합 및 스킬 우선순위

이 저장소는 [jj2084jj/orch-kit](https://github.com/jj2084jj/orch-kit) v1.2.0 워크플로우 스킬(`sk-*`)과 PAO 고유 스킬(`pao-*`)을 함께 운용한다.

### 스킬 우선순위 (중복 해소 규칙)

- **Build-Plane 개발 워크플로우(6개 중복 역할)**: `orch-kit`의 `sk-*` 스킬을 우선 사용한다.
  - `sk-pm` (← `pao-pm`), `sk-dev` (← `pao-developer`), `sk-qa` (← `pao-qa`), `sk-verifier` (← `pao-verifier`), `sk-security` (← `pao-security-reviewer`), `sk-reflector` (← `pao-reflector`)
  - PAO 코드를 수정·감사할 때는 [.agents/local-overrides/pao-invariants.md](.agents/local-overrides/pao-invariants.md)의 PAO 고유 아키텍처·보안 불변식을 함께 적용한다.
  - 기존 `pao-*` 스킬은 레거시 호환용으로 보존하며, 신규 작업에서는 `sk-*`를 기준으로 진행한다.
- **PAO 전용 기획·정책·UI 스킬(비중복 4개)**: 기존 `pao-*` 스킬을 그대로 사용한다.
  - `pao-policy-writer`, `pao-prd-writer`, `pao-ui-spec-writer`, `pao-ux-auditor`
- **orch-kit 신규 추가 스킬(5개)**: 필요 시 직접 호출한다.
  - `sk-setup`, `sk-persona`, `sk-arch`, `sk-retro`, `sk-pr`

### orch-kit 업데이트 주의사항 (커스텀 파일 보호)

- `.agents/orchestration/registry.json` (PAO Dual-Plane v4, `pao-core` 테스트가 직접 파싱)과 `.agents/rules/orchestration-core.md`는 PAO 커스텀 파일이므로 **`orch-kit update --force`를 절대 실행하지 않는다**.
- 업스트림 동기화 시에는 `--force` 없이 업데이트한 뒤 `npx --yes github:jj2084jj/orch-kit doctor .`와 `npx --yes github:jj2084jj/orch-kit gate . --policy .orch-kit/gate-policy.json`으로 무결성을 검증한다.
