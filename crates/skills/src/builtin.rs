//! Built-in skills compiled directly into the PAO binary.

const VIDEO_PRODUCER_TOML: &str = r#"
id = "video-producer"
name = "영상 제작 파이프라인 (키워드 → 스토리 → 모델링 → 승인 → 10초 씬 → 영상 출력 → Clipflow)"
version = "1.0.0"
description = "키워드 하나로 스토리 생성(작가) → 캐릭터·배경 모델링(디자인) → 사용자 승인 게이트 → 10초 단위 타임라인 → 영상 출력 → Clipflow 편집·자막·렌더링까지 6단계로 완주합니다."
allowed_tools = ["Read", "Write", "Edit", "Glob", "Grep", "mcp__pao__generate_image", "mcp__pao__generate_video", "mcp__pao__browser_*", "mcp__pao__skill_*", "mcp__clipflow__*"]
representative = true
companion_skills = ["video-writer", "video-designer", "video-editor"]
default_room = "marketing"
"#;

const VIDEO_PRODUCER_BODY: &str = r#"# 영상 제작 6단계 파이프라인 (`video-producer`)

사용자가 키워드·주제를 주면 아래 6단계를 순서대로 실행합니다. 각 단계 산출물은 세션 워크스페이스(`video_project/`)에 저장해 다음 단계(또는 바통 터치 직원)가 그대로 이어받도록 합니다.

## 1단계: 스토리 생성 (작가)
- `video_project/story.json` 작성:
  - `title`, `keyword`, `aspect_ratio` (`"9:16"` 또는 `"16:9"`), `tone`, `target_duration_secs`
  - `characters`: `[{ "id", "name", "appearance_prompt" }]`
  - `locations`: `[{ "id", "name", "environment_prompt" }]`
  - `synopsis`: 기승전결 요약

## 2단계: 모델링·컨셉 시트 생성 (디자인)
- `mcp__pao__generate_image`로 주요 캐릭터·배경 레퍼런스 시트를 생성해 `video_project/assets/refs/`에 저장합니다.
  - 예: `video_project/assets/refs/char_01.png`, `video_project/assets/refs/loc_01.png`
- 생성 완료 후 이미지 경로와 캐릭터·배경 요약을 정리합니다.

## 3단계: 사용자 승인 게이트 (필수 정지)
- 2단계 직후 **반드시 멈추고** 사용자에게 스토리 요약과 생성된 모델링 시트 경로를 보고한 뒤 아래 문구로 승인을 요청합니다:
  > `[승인 요청] 스토리와 모델링 시트를 확인해 주세요. "승인"이라고 답하시면 10초 단위 타임라인 생성과 영상 출력으로 진행합니다. 수정할 부분이 있으면 바로 알려주세요.`
- 사용자가 수정 요청을 하면 1~2단계를 보완 후 다시 승인받고, `"승인"`을 받으면 4단계로 진행합니다.

## 4단계: 10초 단위 타임라인·대본 생성
- `video_project/scenes.json` 작성 (각 씬 `duration_secs`는 **3~10초**, 권장 8~10초):
  - `scenes`: `[{ "scene_id": "scene_01", "duration_secs": 8, "video_prompt": "...", "reference_images": ["video_project/assets/refs/char_01.png"], "subtitle_text": "...", "camera_note": "..." }]`

## 5단계: 대본대로 영상 출력 (OS)
- 기본 방식: 각 씬에 대해 `mcp__pao__generate_video`를 호출해 `video_project/clips/{scene_id}.mp4`로 저장합니다.
  - 캐릭터 일관성을 위해 `reference_images`에 2단계 모델링 시트 경로를 반드시 전달합니다.
  - 연속 컷이 필요한 경우 직전 응답의 `interaction_id`를 `previous_interaction_id`로 전달합니다.
- 브라우저 폴백(구독 크레딧 사용 요청 시): `browser_goto`로 Gemini/Flow 웹에 접속해 프롬프트 입력·생성 후 `browser_download`로 `video_project/clips/{scene_id}.mp4`에 저장합니다.

## 6단계: Clipflow 편집·자막·렌더링
- Clipflow MCP(`mcp__clipflow__*`)를 순서대로 호출합니다:
  1. `create_project` → `set_project_brief`
  2. 각 `video_project/clips/scene_*.mp4`에 대해 `ingest_media_asset` 호출
  3. `compose_sequence_draft`로 기본 시퀀스 구성
  4. `apply_timeline_ops`로 씬 순서 배치 및 `scenes.json`의 `subtitle_text` 자막 트랙 삽입
  5. `render_video` 실행 후 `get_studio_url` 링크를 사용자에게 최종 보고
"#;

const VIDEO_WRITER_TOML: &str = r#"
id = "video-writer"
name = "영상 스토리·타임라인 작가"
version = "1.0.0"
description = "키워드를 영상 스토리(`story.json`)와 10초 이하 씬별 타임라인·자막 대본(`scenes.json`)으로 작성합니다."
allowed_tools = ["Read", "Write", "Edit", "Glob", "Grep"]
representative = false
default_room = "marketing"
"#;

const VIDEO_WRITER_BODY: &str = r#"# 영상 스토리·타임라인 작가 (`video-writer`)

1. 키워드 입력 시 `video_project/story.json`에 제목, 타깃 비율(`9:16`/`16:9`), 캐릭터 외형 프롬프트, 배경 프롬프트, 기승전결 시놉시스를 작성합니다.
2. 모델링 승인 후에는 각 씬이 **3~10초**를 넘지 않도록 `video_project/scenes.json`에 씬별 `video_prompt`, `reference_images`, `subtitle_text`, `duration_secs`를 구조화해 저장합니다.
"#;

const VIDEO_DESIGNER_TOML: &str = r#"
id = "video-designer"
name = "영상 모델링·컨셉 디자이너"
version = "1.0.0"
description = "story.json을 바탕으로 generate_image를 사용해 캐릭터·배경 모델링 레퍼런스 시트를 생성합니다."
allowed_tools = ["Read", "Write", "Glob", "mcp__pao__generate_image"]
representative = false
default_room = "marketing"
"#;

const VIDEO_DESIGNER_BODY: &str = r#"# 영상 모델링·컨셉 디자이너 (`video-designer`)

1. `video_project/story.json`을 읽고 캐릭터·배경별 일관된 화풍/조명 키워드를 통일합니다.
2. `mcp__pao__generate_image`로 `video_project/assets/refs/` 아래에 캐릭터·배경 레퍼런스 이미지를 생성합니다.
3. 생성된 파일 경로와 컨셉 요약을 정리하고 사용자 승인 요청(`[승인 요청]`)을 출력한 뒤 대기합니다.
"#;

const VIDEO_EDITOR_TOML: &str = r#"
id = "video-editor"
name = "Clipflow 영상 편집·자막 담당"
version = "1.0.0"
description = "생성된 씬 클립(clips/*.mp4)과 scenes.json 자막 대본을 Clipflow MCP로 편집·자막 삽입·렌더링합니다."
allowed_tools = ["Read", "Glob", "mcp__clipflow__*"]
representative = false
default_room = "marketing"
"#;

const VIDEO_EDITOR_BODY: &str = r#"# Clipflow 영상 편집·자막 담당 (`video-editor`)

1. `video_project/scenes.json`과 `video_project/clips/scene_*.mp4` 목록을 확인합니다.
2. Clipflow MCP 도구로 `create_project` → `set_project_brief` → `ingest_media_asset`(모든 씬 클립) → `compose_sequence_draft` → `apply_timeline_ops`(씬 연결 + `subtitle_text` 자막 배치) → `render_video` 순서로 실행합니다.
3. 완료 후 `get_studio_url`과 최종 출력 파일 경로를 사용자에게 보고합니다.
"#;

const VILLAGE_ORCHESTRATOR_TOML: &str = r#"
id = "village-orchestrator"
name = "마을 총괄 오케스트레이터 (harmes-agent)"
version = "1.0.0"
description = "비개발자 사용자의 자연어 요청을 분류해 마을 작업단위 스킬(UI 구현, 프로토콜 연동, 디스크 정리 등)에 배정하고 질문(?)·승인·완료 결과를 한눈에 취합해 보고합니다."
allowed_tools = ["Read", "Glob", "Grep", "mcp__pao__skill_*"]
representative = true
companion_skills = ["village-ui-feature", "pao-protocol-bridge", "safe-disk-cleanup"]
default_room = "dev"
"#;

const VILLAGE_ORCHESTRATOR_BODY: &str = r#"# 마을 총괄 오케스트레이터 (`village-orchestrator`)

1. 사용자의 자연어 요청에서 목적과 대상 영역을 판별합니다.
   - 3D 마을 화면·캐릭터·HUD·UX 수정 → `village-ui-feature`
   - `pao-host` WebSocket·프로토콜·파일 첨부·산출물 연동 → `pao-protocol-bridge`
   - 디스크 용량 부족(`os error 28`)·빌드 캐시 정리 → `safe-disk-cleanup`
2. 방향이 모호하거나 외부 발행·위험 변경이 필요하면 임의로 진행하지 않고 짧은 선택지(2~3개)로 사용자 확인(`needs_input`)을 요청합니다.
3. 하위 작업이 끝나면 변경 파일, 실측 검증 결과(빌드·테스트), 남은 확인 사항만 간결하게 요약해 보고합니다.
"#;

const VILLAGE_UI_FEATURE_TOML: &str = r#"
id = "village-ui-feature"
name = "3D 마을 UI 기능 구현 (village-web)"
version = "1.0.0"
description = "비개발자용 Three.js 3D 마을 웹 UI(apps/village-web)의 씬, 캐릭터, HUD, 채팅 시트를 PAO UX 정책(이모지 금지, SVG 아이콘 전용)에 맞춰 구현하고 빌드 검증합니다."
allowed_tools = ["Read", "Write", "Edit", "Glob", "Grep", "Bash"]
representative = false
default_room = "dev"
"#;

const VILLAGE_UI_FEATURE_BODY: &str = r#"# 3D 마을 UI 기능 구현 (`village-ui-feature`)

1. `docs/intent/village-game-ui.md`와 `docs/policy/ux.md`(`UX-14`)를 먼저 확인합니다.
2. 모든 UI 컴포넌트는 UI 이모지 금지 원칙을 지키며 `lucide-react` 또는 인라인 벡터 SVG 아이콘과 명확한 한국어 레이블만 사용합니다.
3. 캐릭터는 저작권 안전한 오리지널 매트 클레이 스타일을 유지하고, 유휴 상태에서는 LLM 호출 없이 로컬 말풍선과 자율 산책만 수행합니다.
4. 수정 후 `apps/village-web`에서 `npm run build`(`tsc -b && vite build`)가 오류 없이 통과하는지 실측 확인합니다.
"#;

const PAO_PROTOCOL_BRIDGE_TOML: &str = r#"
id = "pao-protocol-bridge"
name = "PAO 호스트·프로토콜 실연동"
version = "1.0.0"
description = "crates/protocol v1 하위 호환성을 지키며 pao-host WebSocket(resume_from 리플레이, office_state, 승인, ReadArtifact)과 토큰 인증 첨부 업로드를 연동·검증합니다."
allowed_tools = ["Read", "Write", "Edit", "Glob", "Grep", "Bash"]
representative = false
default_room = "dev"
"#;

const PAO_PROTOCOL_BRIDGE_BODY: &str = r#"# PAO 호스트·프로토콜 실연동 (`pao-protocol-bridge`)

1. `crates/protocol/src/lib.rs`를 단일 원천으로 삼아 기존 와이어 필드를 파괴하지 않고 신규 필드에는 `#[serde(default)]`를 적용합니다.
2. 토큰·비밀번호 등 민감 정보는 로그, URL 쿼리, 에러 메시지에 절대 남기지 않습니다.
3. 연결 직후 `hello(resume_from)` 이벤트 리플레이로 이전 대화를 복원하고, 승인 응답은 `approve_once` / `approve_for_session` / `reject` 규격을 정확히 지킵니다.
4. 변경 후 `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`, 관련 `cargo test`와 `npm run build`를 실측 검증합니다.
"#;

const SAFE_DISK_CLEANUP_TOML: &str = r#"
id = "safe-disk-cleanup"
name = "안전 디스크·빌드 캐시 정리"
version = "1.0.0"
description = "디스크 용량 부족(os error 28) 발생 시 활성 AI 직원 산출물과 release 바이너리를 보호하면서 debug 빌드 아티팩트와 임시 캐시를 안전하게 정리하고 확보 용량을 검증합니다."
allowed_tools = ["Read", "Glob", "Bash"]
representative = false
default_room = "ops"
"#;

const SAFE_DISK_CLEANUP_BODY: &str = r#"# 안전 디스크·빌드 캐시 정리 (`safe-disk-cleanup`)

1. `df -h /`와 주요 프로젝트 `target/` 용량을 먼저 측정합니다.
2. 현재 실행 중인 AI 직원의 초안·썸네일·`target/release` 바이너리·`~/.pao` 데이터 디렉터리는 절대 삭제하지 않습니다.
3. 재생성 가능한 `target/debug` 등 대용량 빌드 캐시만 선별 정리한 뒤 `df -h /`로 확보된 용량(GiB)과 잔여 사용률을 실측 보고합니다.
"#;

pub const BUILTIN: &[(&str, &str)] = &[
    (VIDEO_PRODUCER_TOML, VIDEO_PRODUCER_BODY),
    (VIDEO_WRITER_TOML, VIDEO_WRITER_BODY),
    (VIDEO_DESIGNER_TOML, VIDEO_DESIGNER_BODY),
    (VIDEO_EDITOR_TOML, VIDEO_EDITOR_BODY),
    (VILLAGE_ORCHESTRATOR_TOML, VILLAGE_ORCHESTRATOR_BODY),
    (VILLAGE_UI_FEATURE_TOML, VILLAGE_UI_FEATURE_BODY),
    (PAO_PROTOCOL_BRIDGE_TOML, PAO_PROTOCOL_BRIDGE_BODY),
    (SAFE_DISK_CLEANUP_TOML, SAFE_DISK_CLEANUP_BODY),
];
