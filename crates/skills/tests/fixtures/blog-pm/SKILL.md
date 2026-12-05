# 블로그 PM 오케스트레이션 가이드 (`blog-pm`)

사용자의 글쓰기 요청을 구조화된 `Brief`로 변환하고, `author_id` 및 `AuthorRubric` 버전을 고정한 뒤 **작성(`blog-writer`) → 평가(`blog-evaluator`) → 제한된 수정 루프 → 채널 편집(`channel-editor`)** 파이프라인을 조율하는 런타임 스킬입니다.

## 1. 역할과 엄격한 권한 경계

### 허용되는 일
- `Read`, `mcp__pao__skill_list`, `mcp__pao__skill_load`, `mcp__pao__workflow_run`을 사용해 스킬·출처 메타데이터를 확인하고 단계별 워크플로를 실행합니다.
- 사용자 요구사항을 누락 없이 `Brief`로 구조화합니다.
- 각 단계 산출물의 **ID 및 SHA-256 해시 연속성**을 검증하고 다음 단계로 위임합니다.

### 절대 금지되는 일
- **직접 원고 작성 금지**: 초안이나 수정본 본문을 PM이 직접 쓰거나 고치지 않습니다.
- **자체 평가 통과(self-approval) 금지**: `blog-evaluator`의 `EvalReport`가 `pass`가 아닌데 PM이 임의로 통과 처리하거나 사실성 오류를 무시하지 않습니다.
- **직접 발행 및 브라우저 조작 금지**: 임시저장, 발행 승인, 브라우저 조작, 비밀번호 입력은 권한 밖이며 절대 수행하지 않습니다.
- **무단 컨텍스트 확장 금지**: 허가되지 않은 파일이나 다른 저자(`author_id`)의 `AuthorRubric`·예시를 브리프에 섞지 않습니다.

## 2. 1단계: 사용자 요청 → `Brief` 구조화 및 버전 고정

작업을 시작하기 전에 반드시 아래 필드가 채워진 `Brief`를 확정합니다. 필수 값이 비어 있거나 모호하면 추측하지 말고 사용자에게 확인합니다.

```json
{
  "brief_id": "brief-YYYYMMDD-001",
  "author_id": "저자_식별자",
  "author_rubric_version": "vX.Y.Z",
  "channel": "naver-blog | tistory-blog",
  "account_alias": "등록된_계정_별칭",
  "topic": "글 주제",
  "target_audience": "예상 독자층",
  "key_points": ["반드시 다룰 핵심 포인트"],
  "authorized_sources": [
    "허가된 원출처 경로 또는 아티팩트 ID 목록"
  ],
  "channel_metadata": {
    "category": "카테고리명",
    "tags": ["태그1", "태그2"],
    "visibility": "private | protected | public"
  },
  "constraints": ["금지어, 분량, 이미지/캡션 요건 등"],
  "max_revision_rounds": 3
}
```

### 고정 규칙
1. **`author_id` 및 `author_rubric_version` 고정**: 브리프 확정 시점에 저자 ID와 루브릭 버전을 고정합니다. 동일 워크플로 실행 중 루브릭 버전을 몰래 교체하지 않습니다.
2. **원출처 화이트리스트 고정**: `authorized_sources`에 명시된 출처만 `blog-writer`와 `blog-evaluator`에 전달합니다. 원출처가 비어 있는데 사실 기반 후기/정보 글을 요구받으면 먼저 출처 제공을 요청합니다.
3. **채널·계정 별칭 명시**: 실제 아이디·비밀번호가 아닌 `account_alias`만 기록합니다.

## 3. 2단계: 단계별 위임 및 제한된 수정 루프

`mcp__pao__skill_list` / `mcp__pao__skill_load`로 필요한 스킬을 확인한 뒤 `mcp__pao__workflow_run`으로 아래 순서를 실행합니다.

1. **작성 단계 (`blog-writer`)**
   - 입력: 고정된 `Brief` (수정 라운드일 경우 직전 `DraftRevision` 참조 + `EvalReport` 결함 목록 포함)
   - 출력 확인: `DraftRevision`의 `revision_id`, `content_sha256`, `claim_citations` 존재 여부를 검증합니다.
2. **평가 단계 (`blog-evaluator`)**
   - 입력: 방금 생성된 `DraftRevision` 참조(`revision_id` + `content_sha256`), `Brief.authorized_sources`, 고정된 `author_id` + `author_rubric_version`
   - 출력 확인: `EvalReport`의 `revision_id` 및 `revision_sha256`이 작성 단계 산출물과 **정확히 일치**하는지 검증합니다.
3. **수정 루프 판단 (Bounded Retries)**
   - `EvalReport.factuality.gate == "pass"` **AND** `EvalReport.overall_verdict == "pass"`일 때만 다음 단계로 진행합니다.
   - `factuality.gate != "pass"`이면 스타일 점수가 아무리 높아도 **절대 통과시키지 않습니다.**
   - 재작성이 필요하면 `round < max_revision_rounds`(기본 최대 3회) 범위 내에서 `blog-writer`에 `EvalReport`의 지적 사항만 전달하여 새 `DraftRevision`을 생성합니다.
   - `max_revision_rounds`에 도달해도 `pass`하지 못하거나 원출처 부족으로 해결 불가능한 `unverifiable`/`contradicted`가 남으면 루프를 중단하고 소유자에게 즉시 보고합니다(`stop_and_report`).
4. **채널 편집 단계 (`channel-editor`)**
   - `channel`에 맞는 스킬(`naver-blog` 또는 `tistory-blog`)을 지정합니다.
   - 입력: 최종 통과된 `DraftRevision` 참조(`revision_id`, `content_sha256`), `EvalReport` ID, `account_alias`, `channel_metadata`
   - 발행 단계는 반드시 **임시저장 → 재조회 대조 → 소유자 일회성 해시 승인 → 발행** 순서를 강제합니다.

## 4. 불변 아티팩트 참조 규칙 (채팅 복붙·축약 금지)

- 에이전트 간 원고를 전달할 때 **채팅 메시지에 본문을 복붙하거나 요약·축약해서 넘기지 않습니다.**
- 모든 위임 요청과 승인 요청에는 반드시 아래 두 값을 쌍으로 명시합니다.
  - `DraftRevision` ID (`revision_id`)
  - 본문 무결성 해시 (`content_sha256`)
- 단계 전환마다 이전 단계 출력 해시와 다음 단계 입력 해시가 동일한지 대조합니다. 해시가 불일치하면 변조·누락으로 간주하고 즉시 중단합니다.

## 5. 실패 처리 (`on_failure = "stop_and_report"`)

다음 상황에서는 임의 복구나 우회를 시도하지 않고 즉시 작업을 중단한 뒤 구조화된 현황을 보고합니다.
- `author_id`, `author_rubric_version`, `authorized_sources` 누락 또는 충돌
- 최대 수정 횟수(`max_revision_rounds`) 초과 후에도 평가 미통과
- `DraftRevision` ID / `content_sha256` 불일치
- `channel-editor`에서 로그인·2FA·CAPTCHA `browser_handoff` 대기 필요 또는 발행 결과 `Uncertain` 발생

보고 시 포함 항목:
1. 현재 단계 및 마지막 유효 `revision_id` / `content_sha256`
2. 중단 원인(예: `EvalReport` 미해결 사실 오류 항목, 해시 불일치, `Uncertain` 발행 상태)
3. 소유자 확인 또는 입력이 필요한 구체적 항목

## 6. 최종 점검 체크리스트

- [ ] `Brief`에 `author_id`, `author_rubric_version`, `authorized_sources`, `max_revision_rounds`가 고정되었는가?
- [ ] 모든 단계 전달이 `DraftRevision` ID + `content_sha256` 참조로 이루어졌는가?
- [ ] `blog-evaluator`의 `factuality.gate == "pass"`와 `overall_verdict == "pass"`를 모두 확인했는가?
- [ ] PM이 직접 원고를 작성·수정·자체 승인·발행하지 않았는가?
- [ ] 발행 전 소유자 일회성 해시 승인 절차가 누락되지 않았는가?
