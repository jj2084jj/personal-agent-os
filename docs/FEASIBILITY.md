# FEASIBILITY — Phase 0 실측 결과 (2026-11-30)

범례: ✅ 실측으로 확인 · ⚠️ 부분 확인/제약 있음 · ⏳ 미검증(사유 명시) · ❌ 불가

환경: Apple M1, macOS 26.3.1, Xcode 26.6, Rust 1.100.1 (rustup, `aarch64-apple-ios`, `aarch64-apple-ios-sim` 타깃), Claude Code 2.1.283, codex-cli 0.141.0, ego-browser 0.6.4.22 (chromium 158, node 26.13), 디스크 여유 54GB.

## 1. GPUI — macOS / iOS

| 항목 | 결과 | 근거 |
|---|---|---|
| upstream iOS 백엔드 존재 | ✅ | zed `e442ac5b`, `crates/gpui_ios`(~3.5k줄). `gpui_platform.rs:64`에서 `target_os="ios"`일 때 선택. PR #63068(2026-10-14 머지) |
| crates.io 배포 | ❌ | `gpui` 0.2.2(2025-10)는 iOS 분리 이전 버전. `gpui_ios`는 `publish=false` → **git 의존성을 rev로 고정해야 함** |
| `cargo check` iOS sim | ✅ | `cargo check -p gpui_ios --example ios --target aarch64-apple-ios-sim --features runtime_shaders` → Finished |
| `cargo check` macOS | ✅ | `cargo check -p gpui_platform --features runtime_shaders` → Finished |
| 사전 컴파일 Metal 셰이더 | ⚠️ | Xcode 26은 `xcodebuild -downloadComponent MetalToolchain`이 필요. 설치 전까지는 `runtime_shaders` feature 사용 |
| 한글 IME | ⚠️ 코드 존재 | `text_input.rs:294-315` `UITextInput` marked text(`setMarkedText`/`unmarkText`) 구현. 실기기 미검증 |
| Safe Area / 키보드 inset | ⚠️ 코드 존재 | `window.rs:654` `safeAreaInsets` |
| Return 키, 하드웨어 키보드 단축키 | ❌ upstream 미구현 | PR #63068 본문. **채팅 입력의 "전송"에 직접 영향** → 우회: 전송 버튼, 또는 `insertText("\n")` 경로를 가로채는 패치 |
| 편집 메뉴(복사/붙여넣기 UI), 파일 선택기 | ❌ 미구현 | `platform.rs:315,330`. 이미지 첨부에 필요 → `PHPickerViewController` 브리지를 직접 구현해야 함 |
| 실기기 빌드/실행 | ⏳ | iPhone 연결과 Apple 개발자 서명이 필요함(사용자 작업). upstream도 실기기는 "link까지만" 검증된 상태 |

**판단(ADR-007)**: GPUI upstream을 git rev로 고정해 사용한다. Phase 2 첫 작업으로 실기기 스파이크를 진행하며, 통과 기준은 한글 조합 입력, 전송, 스크롤, 백그라운드 복귀다. 실패하면 **SwiftUI 셸 + Rust 코어(UniFFI)**로 전환한다. 이 경우 UI 코드만 Swift가 되고 도메인/프로토콜은 Rust로 유지된다. 전환 비용을 낮추기 위해 클라이언트 상태와 동기화 로직은 UI와 분리된 `client` 모듈에 둔다.

## 2. Claude Code — 구조화 인터페이스

명령: `claude -p --input-format stream-json --output-format stream-json --verbose --include-partial-messages --permission-prompt-tool stdio --model haiku --setting-sources "" --strict-mcp-config`

| 항목 | 결과 | 근거 |
|---|---|---|
| 세션 시작/ID | ✅ | 첫 메시지 `system/init`에 `session_id`, `tools`, `model`, `mcp_servers: []` 포함 |
| 토큰 스트리밍 | ✅ | `stream_event/content_block_delta` 31건 |
| **도구 실행 전 Host 승인** | ✅ | Bash 실행 전 `control_request{subtype:"can_use_tool", tool_name:"Bash", input:{command:"touch probe.txt"}, permission_suggestions:[...]}` 수신 |
| Host deny 시 미실행 | ✅ | `control_response{behavior:"deny"}` 응답 후 `probe.txt`가 **생성되지 않음** |
| 사용자 설정/MCP 격리 | ✅ | `--setting-sources "" --strict-mcp-config` 사용 시 `mcp_servers: []` |
| 사용량/비용 | ✅ | `result.usage`, `total_cost_usd`(0.0199 USD/turn, haiku) |
| 이벤트 종류 | ✅ | `system/{init,status,thinking_tokens}`, `stream_event/*`, `assistant`, `user`, `control_request/can_use_tool`, `rate_limit_event`, `result/success` |
| 승인(allow) | ✅ | `{behavior:"allow", updatedInput: <원래 input>}` → 파일 생성 확인 |
| 중단(interrupt) | ⚠️ 미확인 | `control_request{subtype:"interrupt"}` 전송 시 응답 미관측 → 취소는 프로세스 종료로 구현(ADR-011) |
| 재개(`--resume`) | ✅ | Host 재시작 후 `--resume`으로 이전 대화 맥락 유지(실바이너리 E2E: 코드워드 기억) |
| OS 샌드박스 | ✅ | `--settings`의 `sandbox.enabled` + `filesystem.denyRead`. `--setting-sources ""`와 함께 써도 적용됨(ADR-006) |

인증: CLI 자체 로그인을 그대로 사용한다. 토큰을 추출하거나 복제하지 않는다.

## 3. Codex — app-server (JSON-RPC over stdio)

| 항목 | 결과 | 근거 |
|---|---|---|
| 프로토콜 스키마 | ✅ | `codex app-server generate-json-schema` → `docs/spikes/codex-schema/` (생성물, CLI 업그레이드 시 재생성하여 diff) |
| initialize / thread/start / turn/start | ✅ | 응답과 `thread/started`, `turn/started`, `item/*` 알림 수신 |
| 승인 요청 메서드 | ✅ 스키마 | ServerRequest: `item/commandExecution/requestApproval`, `item/fileChange/requestApproval`, `item/permissions/requestApproval`, `item/tool/requestUserInput`, `mcpServer/elicitation/request`. 응답 decision: `accept`/`acceptForSession`/`decline`/… |
| 모델 turn 실행 | ❌ **계정 문제** | `model/list`에 나온 5개 모델이 모두 `model_not_in_accessible_catalog`로 거부됨. `codex exec`(공식 CLI 단독)도 같은 오류 → 앱 문제가 아님 |
| **실제 승인 왕복** | ⏳ | 위 계정 문제로 실행하지 못함. Codex 구독/로그인을 정상화한 뒤 `probe_codex.py`와 같은 시나리오로 재검증해야 함 |
| 사용자 hooks 혼입 | ⚠️ | app-server 세션에서 `~/.codex/hooks.json`(sessionStart 등)이 실행됨. 비활성화 방법은 미확인 → T11 |

## 4. ego browser

| 항목 | 결과 | 근거 |
|---|---|---|
| 제어 인터페이스 | ✅ | `ego-browser nodejs`(stdin 또는 `-e`)만 제공. TaskSpace/Page API, `page.cdp()`. 별도 CDP 포트나 MCP 서버는 확인되지 않음 |
| 기본 동작 | ✅ | `goto(example.com)` → title `Example Domain`, `finish()` 정상 |
| CDP 쿠키 읽기 | ✅ 차단됨 | `Network.getCookies` → `Error: Reading cookies is not allowed` |
| 스크립트 권한 | ⚠️ 넓음 | `page.evaluate`(document.cookie 접근 가능), `import("node:fs/promises")` 가능 → ADR-005(AI가 JS를 작성하지 못하게 함) |
| 사용자 handOff | ✅ 문서 | `task.handOff()` / `takeOverTaskSpace()` → HITL 로그인 흐름(ADR-008) |
| 바이너리 위치 | ⚠️ | `~/.local/bin/ego-browser`가 셸 PATH에 없음 → Host 설정에 절대 경로 필요 |
| 업데이트 | ⚠️ | 업데이트 알림이 출력됨(현재 0.6.4.22). 업그레이드는 사용자 승인 후 진행 |

## 5. Tailscale
⏳ 미설치. 시스템 확장 승인이 필요해서 사용자가 직접 설치해야 함(Mac App Store 또는 tailscale.com, iPhone 앱 포함). 설치 후 검증 항목: Mac 100.x 주소로 iPhone에서 WS 접속, Wi-Fi ↔ 셀룰러 전환 시 재연결.

## 6. 프로세스 격리 / 승인 강제
- ✅ 도구 실행 "전" 게이트: Claude는 실측 완료, Codex는 스키마만 확인.
- ❌ 승인 "후" 격리: 승인된 명령은 사용자 권한 전체로 실행됨 → ADR-006, Phase 1에서 Codex Seatbelt 샌드박스와 Claude sandbox 설정을 실측해야 함.

## 7. 사용자 작업 필요 (블로커)
1. **Codex 계정**: 모든 모델이 거부되는 원인(플랜/로그인)을 해결해야 함. `codex logout && codex login` 후 `codex exec "say ok"`로 확인
2. **Tailscale** Mac과 iPhone에 설치, 같은 tailnet 로그인
3. **iPhone 실기기**: USB 연결, 개발자 모드 활성화, Xcode에 Apple ID(Team) 등록
4. (선택) `xcodebuild -downloadComponent MetalToolchain` (약 수백 MB)
5. (선택) ego lite 업데이트 승인
