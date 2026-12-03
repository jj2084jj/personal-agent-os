# 네이버 블로그 채널 편집 가이드 (`naver-blog` v2.0.0)

`channel-editor`가 승인된 `DraftRevision` 참조와 계정 별칭(`account_alias`)만 받아 네이버 블로그 스마트에디터(`https://blog.naver.com`, `https://editor.blog.naver.com`)에서 **임시저장 → 재조회 대조 → 소유자 일회성 해시 승인 후 발행**을 수행하는 스킬입니다.

## 1. 보안 및 도구 실행 원칙 (구버전 `Bash`/임의 JS 전면 폐기)

- **허용 도구만 사용**: `mcp__pao__blog_draft_save`, `mcp__pao__blog_draft_read`, `mcp__pao__blog_publish`, `mcp__pao__browser_screenshot`, `mcp__pao__browser_handoff`, `mcp__pao__browser_resume`만 사용합니다.
- **절대 금지**:
  - `Bash`, `Write`, `Edit`, 임의 Node.js/Playwright 스크립트, 임의 JS(`page.evaluate`) 실행 금지
  - `mcp__pao__browser_login` 호출 및 비밀번호 직접 입력·조회 금지
  - 승인된 `DraftRevision`의 사실 내용이나 본문을 채널 편집 단계에서 임의로 개작·창작하는 행위 금지
- **허용 출처**: `https://blog.naver.com`, `https://editor.blog.naver.com`만 조작합니다. 로그인·2FA·보안문자(CAPTCHA) 화면이 나타나면 반드시 소유자 핸드오프(`browser_handoff`)로 전환합니다.

## 2. 네이버 스마트에디터 도메인 지식 및 주의사항

### `contenteditable` 에디터 특성 및 편집 안전 규칙
- 네이버 블로그 스마트에디터는 `contenteditable` 기반 블록형 WYSIWYG 에디터입니다.
- **절대 `Ctrl+A` / `Cmd+A` 사용 금지**: 현재 텍스트 블록 또는 문서 전체가 선택되어 **글 전체가 한 번에 삭제될 치명적 위험**이 있습니다.
- **안전한 텍스트 선택 원칙** (채널 어댑터 동작 검증 및 핸드오프 안내 시 준수):
  - 한 줄만 수정할 때는 **`Home` → `Shift+End`**로 현재 줄만 선택합니다.
  - 한 단락만 선택할 때는 해당 단락을 **트리플 클릭**합니다.
- **컴포넌트 분리 구조**:
  - 텍스트 문단, 이미지, 지도(장소 정보)는 각각 독립된 스마트에디터 컴포넌트입니다.
  - **이미지 캡션 위치**: 캡션 영역은 반드시 **각 이미지 컴포넌트 바로 아래**에 별도 존재합니다. 캡션 수정 시 이미지 자체를 선택한 뒤 바로 아래 캡션 영역에 정확히 포커스가 들어갔는지 확인해야 하며, 인접 본문 문단을 덮어쓰지 않아야 합니다.
- **분할 입력 및 저장 주기 (Save Cadence)**:
  - 긴 본문은 한 번에 무리하게 주입하지 않고 섹션·문단 단위로 안정적으로 반영합니다.
  - 대량 편집이나 이미지 캡션 일괄 반영 시 중간 단계마다 임시저장(`blog_draft_save`)을 수행해 유실을 방지합니다.
  - 핸드오프 중 사용자가 실수로 내용을 삭제했다면 즉시 저장하지 말고 `Ctrl+Z` / `Cmd+Z`로 복구한 뒤 재조회(`blog_draft_read`)로 상태를 확인합니다.

### 도메인 하네스 압축 지침 (실측 REA 기반 — 장애 시 `docs/guides/naver-blog-editor.md` 참조)
- **표준 진입 규칙 (아이디 하드코딩 금지)**: 사용자가 특정 `blogId`를 명시하지 않은 한 `https://section.blog.naver.com/`의 `글쓰기`(`GoBlogWrite.naver`, `target="_blank"` 새 탭)로 진입해 현재 로그인된 블로그(`blog.naver.com/{blogId}?Redirect=Write&`)로 연결합니다.
- **프레임·입력 원칙**: 전체 UI는 `iframe#mainFrame`(`PostWriteForm.naver`) 내부에 격리되어 있으며, SmartEditor ONE 가상 문서 모델 특성상 가짜 DOM 수정이 증발하므로 어댑터의 진짜 입력(Real Input) 또는 검증된 문서 모델 반영 경로만 사용합니다.
- **실측 Blocker 핵심 요약**:
  - 진입 직후 자동저장 복구 모달(`.se-popup-alert-confirm`), 우측 도움말 패널(`.se-help-panel-close-button`), 열려 있는 발행 레이어를 먼저 정리해야 툴바 포인터 차단을 막을 수 있습니다.
  - 지연 로딩(Lazy-load) 이미지는 각 `.se-component`를 스크롤해 실제 CDN URL을 로드한 뒤(`Referer: https://blog.naver.com/`) 검수하며, 원본 이미지·EXIF 유실 없이 배치하고 메인 컷 1장에 `대표`(`represent: true`)를 지정합니다.
  - `수식`·`장소` 모달은 `Escape`만으로 닫히지 않으므로 `.se-popup-close-button` 닫기 버튼을 확인하고, `장소` 삽입은 `검색 → 항목 클릭 → 추가 → 확인` 3단계 확정을 따릅니다.
  - 표·코드·이미지 선택 시 2단 속성 툴바(`.se-property-toolbar`) DOM이 언마운트되므로 서식 조작 전 텍스트 문단(`.se-text-paragraph`)에 다시 포커스합니다.
  - 상단 본문 해시태그는 공백으로 구분해 `getTags()` 발행 태그와 자동 연동되는지 재조회로 확인하고, 저장 후 `"임시저장이 완료되었습니다."` 토스트를 검증합니다.
  - **Ref**: 상세 6대 영역·Blocker 8종·리뷰 표준 템플릿 원문은 `docs/guides/naver-blog-editor.md` (셀렉터 실패·UI 개편 시에만 조회).

### 블로그 글 구조 참고 (맛집·방문 리뷰 섹션 템플릿)
승인된 `DraftRevision`이 맛집/방문 리뷰 구조를 따를 때, 스마트에디터 컴포넌트 배치와 캡션 정렬을 아래 순서 기준으로 대조합니다. *(주의: 승인된 원고에 없는 항목을 채널 편집자가 임의로 추가하지 않습니다.)*

```text
1. 제목: [지역] [업종] [가게명] | [키워드] 솔직 후기
2. 해시태그: #지역맛집 #동네맛집 #음식종류
3. 인사말: 저자 AuthorRubric에 따른 오프닝 인사
4. 도입부: 위치·특징·가게명·방문 계기 소개
5. 지도 컴포넌트: 장소 정보 (원고/브리프에 포함된 경우)
6. 📍 외관 & 위치 섹션: 외관 사진 + 이미지 아래 캡션
7. 🍽️ 메뉴 섹션: 메뉴판 사진 + 메뉴/가격 캡션
8. ☕ 인테리어 섹션: 내부 사진 + 분위기 캡션
9. 🍚 음식 섹션: 음식 사진별 개별 캡션
10. ✅ 총평: 맛·분위기 평가 및 추천 상황
11. 해시태그 마무리
```

## 3. 표준 실행 파이프라인

### 1단계: 입력 무결성 확인
- `DraftRevision` ID(`revision_id`), 본문 해시(`content_sha256`), `EvalReport` 통과 여부, `account_alias`, 카테고리/태그/공개범위를 확인합니다.
- 채팅에 복붙·축약된 비공식 원고나 해시가 없는 입력은 거부하고 `stop_and_report` 합니다.

### 2단계: 로그인·2FA·CAPTCHA 핸드오프
- 세션 만료, 네이버 로그인 화면, 2단계 인증(2FA), 기기 인증, CAPTCHA가 감지되면 즉시 작업을 멈추고 `mcp__pao__browser_handoff`를 호출합니다.
- 소유자가 브라우저에서 직접 인증을 마치고 `mcp__pao__browser_resume`으로 제어권을 반환한 뒤에만 다음 단계를 진행합니다.

### 3단계: 임시저장 (`mcp__pao__blog_draft_save`)
- 버전 고정된 네이버 채널 어댑터(`mcp__pao__blog_draft_save`)로 승인된 `DraftRevision`을 임시저장합니다.
- 기존에 작업하던 임시저장 글 ID를 이어서 수정하는 경우, 대상 글 ID가 의도한 글과 일치하는지 확인해 다른 임시저장 글을 덮어쓰지 않도록 합니다.

### 4단계: 재조회 및 시각 검증 (`mcp__pao__blog_draft_read` + `mcp__pao__browser_screenshot`)
- 임시저장 직후 반드시 `mcp__pao__blog_draft_read`로 서버에 저장된 실제 본문·제목·캡션·태그·공개설정을 다시 읽어옵니다.
- 승인된 `DraftRevision`과 항목별로 대조합니다:
  - 제목 누락/깨짐 여부
  - 본문 전체 길이·문단 순서·핵심 문장 누락 여부 (`Ctrl+A` 사고 등으로 인한 삭제 징후 포함)
  - 각 이미지 바로 아래 캡션의 정확한 배치 여부
  - 지도 컴포넌트/태그/카테고리/공개범위 일치 여부
- 필요 시 `mcp__pao__browser_screenshot`으로 에디터 레이아웃과 캡션 정렬을 시각 확인합니다.
- 불일치나 손상이 발견되면 발행으로 넘어가지 않고 즉시 중단·보고합니다.

### 5단계: 소유자 일회성 해시 승인 후 발행 (`mcp__pao__blog_publish`)
- 발행은 외부 부작용이 있는 작업이므로, **재조회 검증이 완료된 `revision_id` + `content_sha256` + `account_alias` + 공개범위**에 바인딩된 소유자의 일회성 해시 승인을 받은 뒤에만 `mcp__pao__blog_publish`를 호출합니다.
- 승인 이후 본문·캡션·공개범위가 단 하나라도 바뀌면 기존 승인은 무효화되며 재검증 및 재승인이 필요합니다.

## 4. `Uncertain` 발행 결과 Fail-Closed 규칙

`mcp__pao__blog_publish` 호출 중 타임아웃, 네트워크 단절, 리다이렉트 불명확, 또는 어댑터가 `Uncertain` 상태를 반환한 경우:
1. **절대 자동 재시도(`blog_publish` 재호출)하지 않습니다.** (중복 발행 위험 차단)
2. `mcp__pao__browser_screenshot`과 `mcp__pao__blog_draft_read`로 현재 화면 및 임시저장함/글 목록 상태를 증거로 확보합니다.
3. 결과를 `Uncertain`으로 기록하고 즉시 `stop_and_report`하여 소유자가 실제 발행 여부를 확인하도록 안내합니다.

## 5. 실행 전후 체크리스트

- [ ] 승인된 `DraftRevision` ID와 `content_sha256`, `account_alias`를 확인했는가?
- [ ] `Bash`/임의 JS/`browser_login` 없이 허가된 MCP 도구만 사용했는가?
- [ ] 인증·2FA·CAPTCHA 발생 시 `browser_handoff` → `browser_resume` 절차를 따랐는가?
- [ ] `blog_draft_save` 직후 `blog_draft_read`로 본문·캡션·태그·공개설정의 무결성을 대조했는가?
- [ ] 소유자 일회성 해시 승인을 확인한 뒤에만 `blog_publish`를 호출했는가?
- [ ] 발행 결과가 `Uncertain`일 때 자동 재시도 없이 즉시 fail-closed 보고했는가?
