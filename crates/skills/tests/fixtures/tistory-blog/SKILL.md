# 티스토리 블로그 채널 편집 가이드 (`tistory-blog`)

`channel-editor`가 승인된 `DraftRevision` 참조와 계정 별칭(`account_alias`)만 받아 티스토리(`https://www.tistory.com`)에서 **임시저장 → 재조회 대조 → 소유자 일회성 해시 승인 후 발행**을 수행하는 스킬입니다.

## 1. 허용 출처 및 도구 경계

- **허용 출처**: `https://www.tistory.com` (및 등록된 계정 별칭의 티스토리 관리/에디터 경로)만 조작합니다.
- **허용 도구**: `mcp__pao__blog_draft_save`, `mcp__pao__blog_draft_read`, `mcp__pao__blog_publish`, `mcp__pao__browser_screenshot`, `mcp__pao__browser_handoff`, `mcp__pao__browser_resume`.
- **절대 금지**:
  - `Bash`, `Write`, `Edit`, 임의 JS 주입 및 `mcp__pao__browser_login` 사용 금지
  - 카카오 계정 아이디·비밀번호·보호글 비밀번호를 평문으로 입력 요구하거나 로그에 남기는 행위 금지
  - 승인된 `DraftRevision`의 사실 내용·문구를 임의로 변형하거나 누락하는 행위 금지

## 2. 티스토리 채널 특성 및 메타데이터 안전 규칙

### 카테고리·태그·공개범위 안전 검증
발행 전 반드시 아래 세 가지 메타데이터를 승인된 요청과 정확히 대조합니다.

1. **공개범위 (`visibility`: `private` | `protected` | `public`)**
   - 임시저장 및 검증 단계에서는 기본값을 **비공개(`private`) 또는 임시저장**으로 유지합니다.
   - 승인된 요청에 `public`(공개) 또는 `protected`(보호)가 명시되지 않았는데 임의로 공개 전환하지 않습니다.
   - `protected`(보호) 글의 비밀번호 설정이 필요하면 에이전트가 임의 생성·하드코딩하지 말고 소유자 핸드오프 또는 승인된 안전 채널 지시를 따릅니다.
2. **카테고리 (`category`)**
   - 대상 블로그(`account_alias`)에 실제로 존재하는 정확한 카테고리명인지 재조회(`blog_draft_read`) 단계에서 확인합니다.
   - 지정된 카테고리가 없거나 이름이 불일치하면 임의로 “카테고리 없음”이나 다른 카테고리로 발행하지 않고 `stop_and_report` 합니다.
3. **태그 (`tags`)**
   - 티스토리 태그 입력 규칙(쉼표 구분, 중복 제거, 개수·길이 제한)을 준수합니다.
   - 태그 문자열 앞의 불필요한 `#` 중복이나 잘림이 발생하지 않았는지 재조회 결과에서 확인합니다.

### 에디터 서식 무결성 주의사항
- 티스토리 기본모드/마크다운/HTML 모드 전환 시 헤딩(`H2`/`H3`), 코드블록, 표, 인용구, 이미지 캡션 및 대체 텍스트(`alt`)가 깨지지 않는지 확인합니다.
- 긴 본문은 단락 손실 없이 반영되었는지 저장 후 즉시 재조회해 비교합니다.

### 도메인 하네스 압축 지침 (실측 REA 기반 — 장애 시 `docs/guides/tistory-blog-editor.md` 참조)
- **URL 라우팅**: `^https?://[^/]+\.tistory\.com/manage/(newpost|post/\d+|newnotice|newpage|newtemplate)([/?#].*)?$` (커스텀 도메인은 경로 `/manage/newpost` + `#post-editor-app` 및 `Config.service === 'tistory'`로 2차 판별)
- **네이티브 `confirm` 5지점**: 진입 자동저장(`"이어서 작성하시겠습니까"` — 임시저장 목록 선택 시 취소, 자동저장 복원 시 확인), 임시저장 불러오기(`"불러오시겠습니까"`), 임시저장 삭제, 모드 전환(`기본모드↔마크다운↔HTML`), 이탈 방지(`beforeunload`)
- **핵심 영역·실측 Gotchas**:
  - 본문은 동일 출처 iframe `#editor-tistory_ifr`(TinyMCE 4.9.6). 기존 임시저장본의 `figure[data-ke-type="image"]`를 덮어쓰지 않고 보존해야 `[##_Image|kage@..._##]` 치환 메타데이터가 유지됩니다.
  - `맞춤법` 실행 시 상단 툴바를 `.grammar_wrapper`가 가로채므로, 툴바 조작 전 `.grammar_close`(`종료`)를 먼저 닫아야 합니다.
  - `글자색`(`#mceu_7`)·`배경색`(`#mceu_8`) 내부 `.mce-open`은 `0×0` 히트박스이므로 상위 컨테이너 자체를 대상으로 합니다.
  - 한글 슬러그 인코딩 오타 시 404 대신 무권한 화면이 뜨며, `blog.kakaocdn.net` 이미지는 페이지 내 `fetch` 시 CORS가 차단됩니다.
  - 태그 입력(`input#tagText`) 후 Enter/쉼표 등록, 저장 확인 문구 `"작성 중인 글이 저장되었습니다."` 대조.
  - **Ref**: 상세 6대 영역·번들 역분석 원문은 `docs/guides/tistory-blog-editor.md` (셀렉터 실패·UI 개편 시에만 조회).

## 3. 표준 실행 파이프라인

### 1단계: 입력 무결성 확인
- `DraftRevision` ID(`revision_id`), 본문 해시(`content_sha256`), `EvalReport` 통과 여부, `account_alias`, `category`, `tags`, `visibility`를 확인합니다.
- 해시 참조 없이 채팅에 복붙·축약된 초안이나 필수 메타데이터가 누락된 요청은 즉시 거부하고 보고합니다.

### 2단계: 카카오 로그인·2FA·보안 확인 핸드오프
- 티스토리 세션 만료, **카카오 계정 로그인**, 2단계 인증(카카오톡/OTP), 기기 인증, CAPTCHA가 나타나면 즉시 중단하고 `mcp__pao__browser_handoff`를 호출합니다.
- 소유자가 브라우저에서 직접 인증을 완료하고 `mcp__pao__browser_resume`으로 재개 신호를 보낸 뒤에만 이어서 진행합니다.

### 3단계: 임시저장 (`mcp__pao__blog_draft_save`)
- 버전 고정된 티스토리 채널 어댑터(`mcp__pao__blog_draft_save`)로 승인된 `DraftRevision`을 임시저장합니다.
- 기존 임시저장 글을 갱신할 때는 대상 `draft_id`가 정확한지 확인해 다른 글이나 발행된 기존 포스트를 덮어쓰지 않도록 합니다.

### 4단계: 재조회 대조 및 시각 확인 (`mcp__pao__blog_draft_read` + `mcp__pao__browser_screenshot`)
- `mcp__pao__blog_draft_save` 직후 반드시 `mcp__pao__blog_draft_read`를 호출해 티스토리 서버에 실제 저장된 상태를 읽어옵니다.
- 승인된 `DraftRevision` 및 요청 메타데이터와 항목별 diff 대조를 수행합니다:
  - 제목 일치 여부
  - 본문 텍스트·마크다운/HTML 구조(코드블록, 리스트, 헤딩, 링크) 손상 또는 절단 여부
  - 이미지 배치 및 캡션 일치 여부
  - `category`, `tags`, `visibility`(`private`/`protected`/`public`) 정확성
- 필요 시 `mcp__pao__browser_screenshot`으로 미리보기/에디터 렌더링 이상 여부를 확인합니다.
- 사소한 불일치라도 발견되면 발행을 진행하지 않고 원인을 보고합니다.

### 5단계: 소유자 일회성 해시 승인 후 발행 (`mcp__pao__blog_publish`)
- 재조회 대조가 100% 통과한 상태의 `(revision_id, content_sha256, account_alias, category, visibility)`에 바인딩된 **소유자 일회성 해시 승인**을 확인한 뒤에만 `mcp__pao__blog_publish`를 실행합니다.
- 승인 이후 본문 해시나 `visibility`(예: `private` → `public`), `category`가 변경되었다면 기존 승인은 즉시 무효이며 재승인 없이는 발행할 수 없습니다.

## 4. `Uncertain` 발행 결과 Fail-Closed 규칙

`mcp__pao__blog_publish` 실행 중 타임아웃, 응답 누락, 페이지 리다이렉트 오류, 또는 `Uncertain` 상태가 반환된 경우:
1. **절대 자동 재시도(`blog_publish` 재호출)하지 않습니다.** (중복 게시물 발행 위험 차단)
2. `mcp__pao__browser_screenshot`과 `mcp__pao__blog_draft_read`로 현재 글 관리 화면 및 임시저장 목록 상태를 확보합니다.
3. 상태를 `Uncertain`으로 명시해 즉시 `stop_and_report`하고 소유자가 실제 게시 여부를 확인한 뒤 후속 지시를 내리도록 합니다.

## 5. 실행 전후 체크리스트

- [ ] 허용 출처(`https://www.tistory.com`)와 허가된 MCP 채널 도구만 사용했는가?
- [ ] 카카오 로그인·2FA·CAPTCHA 발생 시 `browser_handoff` → `browser_resume` 절차를 따랐는가?
- [ ] `blog_draft_save` 직후 `blog_draft_read`로 본문·서식·카테고리·태그·공개범위(`private`/`protected`/`public`)를 대조했는가?
- [ ] `public` 또는 `protected` 전환이 승인된 요청에 명시되어 있는가?
- [ ] 소유자 일회성 해시 승인을 확인한 뒤에만 `blog_publish`를 호출했는가?
- [ ] 발행 결과 `Uncertain` 발생 시 자동 재시도 없이 fail-closed로 즉시 보고했는가?
