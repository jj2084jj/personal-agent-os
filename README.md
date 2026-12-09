<p align="center">
  <img src="assets/app-icon.jpeg" alt="Personal Agent OS" width="104" style="border-radius: 22px;" />
</p>

<h1 align="center">Personal Agent OS (PAO)</h1>

<p align="center">
  <strong>Mac에서 실행되는 Claude Code · Antigravity(<code>agy</code>) · Codex CLI · Direct API를 데스크톱과 iPhone에서 통합 제어하는 개인용 AI 에이전트 OS</strong><br/>
  이벤트 소싱 SQLite 상태 관리 · OS 샌드박스 &amp; 1회성 승인 게이트 · Noise IK E2E 원격 릴레이 · AI 사무실(직원/팀 자동화) · 브라우저 라이브 뷰
</p>

<p align="center">
  <a href="#주요-기능">주요 기능</a> ·
  <a href="#스크린샷">스크린샷</a> ·
  <a href="#ai-직원-및-팀-설정-방법">직원 설정 방법</a> ·
  <a href="#아키텍처">아키텍처</a> ·
  <a href="#보안-및-정책-모델">보안 모델</a> ·
  <a href="#빠른-시작">빠른 시작</a>
</p>

<p align="center">
  <img src="https://img.shields.io/badge/rust-edition%202024-666666?labelColor=2b2d31&logo=rust&logoColor=white" alt="Rust Edition 2024" />
  <img src="https://img.shields.io/badge/platforms-macOS%20%7C%20iOS-666666?labelColor=2b2d31&logo=apple&logoColor=white" alt="macOS and iOS" />
  <img src="https://img.shields.io/badge/UI-GPUI-5b8def?labelColor=2b2d31" alt="GPUI Native UI" />
  <img src="https://img.shields.io/badge/relay-Noise%20IK%20E2E-3fb950?labelColor=2b2d31" alt="Noise IK E2E Encryption" />
  <img src="https://img.shields.io/badge/state-SQLite%20Event%20Log-666666?labelColor=2b2d31&logo=sqlite&logoColor=white" alt="SQLite Event Log" />
  <a href="https://github.com/jj2084jj/personal-agent-os/stargazers"><img src="https://img.shields.io/github/stars/jj2084jj/personal-agent-os?labelColor=2b2d31&color=666666&logo=github" alt="GitHub stars" /></a>
</p>

---

<p align="center">
  <img src="docs/screenshots/desktop-chat-approval.png" alt="Personal Agent OS Desktop UI with Live High-Risk Approval Gate" width="74%" />
  <img src="docs/screenshots/mobile-chat.png" alt="Personal Agent OS Mobile Responsive UI with Live Approval Card" width="24%" />
</p>

## 주요 기능

- **멀티 런타임 오케스트레이션 & `Auto` 라우팅 (`ADR-028`, `ADR-029`)**
  - 하나의 Mac 호스트 데몬(`pao-host`) 아래에서 **Claude Code, Antigravity(`agy`), Codex CLI, Direct/Local HTTP API**(Anthropic · OpenAI · Google Gemini · 로컬 LLM)를 통합 제어합니다.
  - 대화 도중 프로바이더/모델을 전환해도 컨텍스트 핸드오프가 유지되며, 로컬 설정(`mcp_servers.json`)에 등록한 외부 HTTP MCP 서버(예: ClipFlow)를 세션에 자동 주입합니다.
- **AI 사무실 & 자율 직원 시스템 (`ADR-025`, `ADR-027`, `ADR-031`)**
  - 부서별 **방(Room)**과 **AI 직원(Employee/Schedule)**을 배치해 작업 보드, 단계별 하위 작업(Subtasks) 체인, Cron 정기 실행 및 즉시 실행을 관리합니다.
  - 실행 결과를 기반으로 한 **자동 평가-개선 루프(Eval-Improve Loop)**와 리비전 롤백, 격리된 `git worktree` 기반 병렬 DAG 워크플로를 지원합니다.
- **가드된 브라우저 자동화 & 실시간 라이브 뷰 (`ADR-005`, `ADR-032`)**
  - 고정된 `ego-browser` 템플릿으로 DOM 스냅샷 우선 분석, Origin 검증 자동 로그인, 워크스페이스 격리 파일 업로드를 수행합니다.
  - LLM에 프레임을 전송하거나 디스크에 저장하지 않고 **3–5 FPS 읽기 전용 브라우저 라이브 뷰**로 데스크톱과 iPhone에서 실시간 진행 화면을 확인할 수 있습니다.
- **Fail-Closed 보안 정책 & 1회성 `action_hash` 승인 (`ORCH-20`, `D-030`)**
  - 호스트 데이터, 시스템 자격증명, 브라우저 프로필, 셸 설정 변조를 원천 차단하고, 모든 런타임(CLI + Direct API Bash)에서 민감 환경변수를 제거(`scrub_sensitive_env`)합니다.
  - 외부 발행(`blog_publish`), 관리자 권한 명령, 파괴적 Git 작업, 비안전 패키지 설치 등은 SHA-256 `action_hash` 기반 1회성 사용자 승인을 강제합니다.
- **오프라인 복원 SQLite 호스트 & Noise IK E2E 원격 제어 (`ADR-018`, `ADR-019`)**
  - 모든 대화·작업 상태는 Mac 호스트의 append-only SQLite WAL(`events.db`, `memory.db`, `guides.db`)에 저장됩니다. 데스크톱 앱을 닫거나 iPhone 네트워크가 끊겨도 재접속 시 `seq` 기준으로 누락 이벤트를 자동 복구합니다.
  - 원격 접속은 5분 1회용 초대장(`pao-host pair`)과 `Noise_IK_25519_ChaChaPoly_BLAKE2s` 종단간 암호화를 사용하며, 기기별로 `office_access`와 `local_cli_control` 권한을 세밀하게 제한합니다.

---

## 스크린샷

<table>
  <tr>
    <td align="center" width="50%">
      <img src="docs/screenshots/desktop-ai-office.png" alt="AI Office Rooms, Pinned Employees and Pending Review Banner" /><br/>
      <sub><b>AI 사무실</b> — 팀 방 보드, 픽셀 데스크 아바타, 고정된 직원 카드, 검수 대기 배너</sub>
    </td>
    <td align="center" width="50%">
      <img src="docs/screenshots/desktop-browser-view-live.png" alt="Live View-Only Browser Stream" /><br/>
      <sub><b>브라우저 라이브 뷰</b> — 프레임 저장·LLM 전송 없는 3–5 FPS 실시간 진행 화면</sub>
    </td>
  </tr>
  <tr>
    <td align="center" width="50%">
      <img src="docs/screenshots/desktop-artifacts.png" alt="Workspace-Confined Artifact Viewer" /><br/>
      <sub><b>워크스페이스 아티팩트</b> — 활성 세션 워크스페이스에서 생성된 파일·스크린샷 미리보기</sub>
    </td>
    <td align="center" width="50%">
      <img src="docs/screenshots/desktop-admin-stats.png" alt="Owner Console Telemetry and Cost Stats" /><br/>
      <sub><b>관리자 콘솔: 통계 &amp; 비용</b> — 작업 성공률, 툴 호출, 승인/거부 이력, API 비용 집계</sub>
    </td>
  </tr>
</table>

<details>
  <summary>추가 화면 보기: DAG 워크플로 모니터 &amp; iPhone 브라우저 라이브 뷰</summary>
  <br/>
  <table>
    <tr>
      <td align="center" width="70%">
        <img src="docs/screenshots/desktop-admin-workflows.png" alt="Multi-Agent DAG Workflows" /><br/>
        <sub><b>Admin: DAG 워크플로</b> — 격리된 <code>git worktree</code> 병렬 단계 상태 모니터링</sub>
      </td>
      <td align="center" width="30%">
        <img src="docs/screenshots/mobile-browser-view-live.png" alt="Mobile Responsive Browser Live View" /><br/>
        <sub><b>모바일 라이브 뷰</b> — iPhone에서 실시간 브라우저 화면 확인 및 승인</sub>
      </td>
    </tr>
  </table>
</details>

---

## AI 직원 및 팀 설정 방법

PAO는 **팀(Room) → 팀 공통 지침(Guide) → 직원(Employee) → 단계별 하위 작업(Subtasks)** 구조로 AI 조직을 구성합니다. 개인 업무 가이드나 블로그 작성 규칙 같은 프라이빗 지침은 `.gitignore`로 제외되어 저장소에 올라가지 않습니다.

### 1. UI에서 방(팀)과 직원 만들기
1. 데스크톱 또는 모바일 앱의 **AI 사무실(AI Office)** 탭으로 이동합니다.
2. **방 추가/편집**에서 팀 이름(예: `마케팅`, `개발`, `운영팀`), 설명, 아바타, 허용 스킬을 지정합니다.
3. 해당 방에서 **직원 추가**를 눌러 아래 항목을 입력합니다.
   - **이름 & 역할 프롬프트**: 직원의 전문 분야, 작업 규칙, 금지 사항 정의
   - **대표 스킬 (`representative_skill`)**: 특정 런타임 스킬(예: 채널 편집·브라우저 작업)에 바인딩할 경우 지정
   - **실행 스케줄 (`cron_expr`)**: 정기 실행 주기 설정 (기본 비활성화 상태로 두고 **즉시 실행** 버튼으로 호출 가능)
   - **하위 작업 (`subtasks`)**: `1단계 자료 수집 → 2단계 초안 작성 → 3단계 검수 요약`처럼 순차 실행할 체크리스트 정의
4. 직원 카드의 **실행** 버튼을 누르거나 추가 지시사항을 입력하면 현재 채팅 세션에서 바로 작업을 수행하며, 중간에 확인이 필요할 경우 사용자 입력을 기다린 뒤 이어서 진행합니다.

### 2. 팀 공통 지침(`.md`) 자동 주입하기
개인 맞춤 지침(톤앤매너, 블로그 글쓰기 가이드, 코드 리뷰 체크리스트 등)은 로컬 디렉터리에 마크다운으로 관리할 수 있습니다.

```text
ai-company/
├── 마케팅/readme.md     # 마케팅 팀 공통 지침 (예: 콘텐츠 톤, SEO 체크리스트)
├── 개발/readme.md       # 개발 팀 공통 지침 (예: 코드 컨벤션, 보호 경로 규칙)
└── 운영팀/readme.md     # 운영 팀 공통 지침 (예: 리포트 양식, 장애 대응 기준)
```

- `pao-host`는 해당 팀 직원이 실행될 때 `ai-company/<팀이름>/readme.md`를 자동으로 읽어 `~/.pao/guides.db`(`key = "team:<팀이름>"`)에 동기화하고, 직원 프롬프트 상단에 `[소속 팀 지침 (team:<팀이름>)]`으로 자동 주입합니다.
- `ai-company/` 폴더 전체는 `.gitignore`에 등록되어 있어 개인 가이드가 Git에 커밋되지 않습니다.

### 3. 스크립트로 팀·직원 일괄 등록하기 (선택)
여러 명의 직원을 코드로 관리하고 싶다면 `scripts/seed-<팀명>-team.py` 형태로 로컬 시드 스크립트를 작성해 `$PAO_HOME/events.db`(`office_rooms`, `office_schedules`)와 `$PAO_HOME/guides.db`(`guides`)에 멱등(idempotent)하게 등록할 수 있습니다. `scripts/seed-*-team.py` 역시 `.gitignore`로 제외됩니다.

### 4. 외부 HTTP MCP 연동 (예: ClipFlow)
`$PAO_HOME/mcp_servers.json`에 외부 HTTP MCP 서버의 URL과 인증 헤더를 등록하면 Claude, `agy`, Codex 세션에서 자동으로 해당 툴을 사용할 수 있습니다.

---

## 아키텍처

모든 상태 변경은 `apps/host`의 단일 Tokio `mpsc` Engine Actor를 통과합니다. 데스크톱과 iPhone 클라이언트는 `crates/client`(`AppFacade`)로 단조 증가하는 `seq` 커서를 동기화하고, 공통 GPUI 뷰(`crates/ui`)를 렌더링합니다. 원격 접속 트래픽은 `Noise_IK_25519_ChaChaPoly_BLAKE2s` 종단간 암호화로 `apps/relay`를 통과합니다.

```mermaid
flowchart LR
    subgraph Clients["Clients (Shared GPUI + AppFacade)"]
        Desktop["Mac Desktop (apps/desktop) — Owner Role"]
        Mobile["iPhone App (apps/mobile) — Device Role + UIKit & Keychain"]
    end

    Relay["apps/relay — Opaque Ciphertext Relay"]

    subgraph Host["apps/host (Mac Daemon — Trust Root)"]
        GW["server.rs — WS Gateway (Owner / Ephemeral Device + MediaUploadGrant)"]
        Bridge["bridge.rs — Noise IK + 3s Revocation Check"]
        Engine["engine.rs + office.rs + workflow.rs — Single Actor"]
        Store[("crates/store & memory — SQLite WAL")]
        Vault[("crates/vault & skills — vault.enc (XChaCha20) + lockfile")]
    end

    subgraph Untrusted["Untrusted Execution Boundary"]
        Runtimes["Claude Code / agy / Codex CLI — Stream I/O + Seatbelt"]
        MCP["pao-host mcp — ego-browser, git_run, pkg_install"]
        ExtMCP["External HTTP MCPs (~/.pao/mcp_servers.json, e.g. Clipflow)"]
    end

    Desktop <-->|"Direct WS + Owner Token"| GW
    Mobile <-->|"Noise IK"| Relay
    Relay <-->|"Noise IK"| Bridge
    Bridge <-->|"Local WS + Ephemeral Device Token"| GW
    GW <-->|"Command / Query / Events"| Engine
    Engine <--> Store
    Engine <--> Vault
    Engine <-->|"control_request / stream-json"| Runtimes
    Runtimes <-->|"MCP (stdio)"| MCP
    Runtimes -.->|"Scoped Bearer"| ExtMCP
    Mobile -.->|"64 KiB Stream (Ephemeral MediaImport Grant)"| ExtMCP
    MCP -.->|"Origin-checked secrets & locked skills"| Vault
```

**Workspace dependency direction:**

```text
apps/*  ──►  (agents, browser, vault, store, memory, skills, e2e, client, ui)  ──►  crates/core  ──►  crates/protocol
```

---

## 보안 및 정책 모델

모든 툴 호출은 실행 전 `crates/core::evaluate` 정책 엔진을 위에서 아래로 통과합니다([`docs/SECURITY.md`](docs/SECURITY.md), [`docs/POLICY.md`](docs/POLICY.md)):

| 우선순위 | 규칙 | 판정 |
|---|---|---|
| **1** | 활성 `device-workspaces/<id>` 밖의 호스트 DB·토큰·볼트 접근 | **Hard Deny** |
| **2** | SSH 키, 시스템 키체인, 클라우드/GPG 자격증명, CLI 인증 파일, 브라우저 쿠키/프로필 접근 | **Hard Deny** |
| **3** | 클립보드·화면 캡처 명령 또는 셸/자동시작 설정 변조 | **Hard Deny** |
| **4** | 활성 `skill_load` 정책 또는 역할 권한 상한 밖의 툴 호출 *(스킬은 권한을 좁히기만 함)* | **Deny** |
| **5** | `ALWAYS_ASK`(`mcp__pao__blog_publish`), 간접 발행 클릭, 관리자 권한·재귀 삭제·호스트 종료·파괴적 Git·비안전 패키지 설치 | **Ask User (`Risk::High`, 1회성 `action_hash`)** |
| **6** | 나머지 정책 내 작업 (macOS Seatbelt, 워크스페이스 루트, MCP 경로 격리 내에서 실행) | **Auto Allow** |

- **Owner vs. Ephemeral Device 역할 분리 (`ORCH-15`, `ORCH-19`):** 로컬 데스크톱은 Owner 권한으로 동작하고, 원격 기기는 연결마다 발급되는 임시 메모리 토큰으로 `office_access`(`Off`/`ReadOnly`/`Manage`)와 선택적 `local_cli_control` 권한만 부여받습니다.
- **OS 샌드박스 & 환경변수 스크러빙 (`ADR-006`, `ORCH-20`):** 모든 에이전트 런타임과 Direct API `Bash` 실행 시 민감 환경변수를 제거(`scrub_sensitive_env`)하고, Claude Code 셸과 `pkg_install`은 macOS Seatbelt로 감쌉니다.
- **암호화 볼트 (`ADR-020`):** 계정 자격증명은 XChaCha20-Poly1305로 암호화되어 저장되며, 복호화 키는 macOS 보안 저장소에만 보관합니다.
- **E2E 릴레이 (`ADR-018`):** `Noise_IK_25519_ChaChaPoly_BLAKE2s`와 단조 증가 논스로 릴레이 서버의 도청·위조·재전송을 차단합니다.

---

## 프로젝트 구조

```text
personal-agent-os/
├── Cargo.toml                 # Rust edition 2024 workspace manifest
├── deny.toml                  # cargo-deny 라이선스·보안 권고 규칙
├── assets/                    # 앱 아이콘 원본(app-icon.jpeg) 및 macOS/Android 생성 아이콘
├── .agents/                   # 내부 오케스트레이션 레지스트리 및 개발 스킬
├── crates/
│   ├── protocol/              # 와이어 프로토콜 타입(ClientMsg, HostMsg, Command, Query, Event)
│   ├── core/                  # 순수 도메인 로직: 상태 머신, 정책 엔진, action_hash, DAG, 라우팅
│   ├── store/ & memory/       # SQLite WAL 저장소: events.db, guides.db, AI Office, memory.db
│   ├── agents/                # 런타임 어댑터(Claude, agy, Codex, Direct API, Mock) + MCP 주입
│   ├── client/                # AppFacade / AppSnapshot / AppIntent, 동기화 엔진, 64 KiB 업로더
│   ├── browser/               # 고정 ego-browser 템플릿, SSRF/Origin 가드, Live JPEG 스트림
│   ├── vault/ & skills/       # 암호화 볼트, SHA-256 잠금 스킬 로더
│   ├── e2e/                   # Noise IK 핸드셰이크, 60 KiB 청킹, 리플레이 방어
│   └── ui/                    # 공통 GPUI UI (DesignTokens, Chat, Browser View, AI Office, UIKit 브리지)
├── apps/
│   ├── host/                  # 단일 Engine Actor 데몬, Axum WS 게이트웨이, MCP 서버, Noise 브리지, CLI
│   ├── desktop/               # macOS GPUI 데스크톱 앱 (+ 오프스크린 스냅샷 기능)
│   ├── mobile/                # iOS GPUI 모바일 앱
│   └── relay/                 # 암호문 전용 WebSocket 릴레이 서버
├── ios/ & deploy/relay/       # Xcode 프로젝트(Assets.xcassets 포함) 및 Linux 릴레이 배포 번들
├── scripts/                   # check.sh, kb-gate.sh, ios-device.sh, ios-sim.sh, setup-app-icon.sh
└── docs/                      # 아키텍처, PRD, 정책, UI_SPEC, ADRs (ADR-001~032), decisions.tsv
```

---

## 빠른 시작

### 사전 요구사항 및 빌드

- **macOS** (`pao-host`, `pao-desktop`, Seatbelt, iOS 빌드용; `pao-relay`는 Linux/macOS 지원)
- **Rust Edition 2024** (`rustup update stable`), **에이전트 CLI** (`claude` / `agy` / `codex`) 또는 Direct API 키
- **선택 사항:** `ego-browser` (`~/.local/bin/ego-browser`), 외부 MCP 서버 설정, Xcode + `rustup target add aarch64-apple-ios aarch64-apple-ios-sim`

```sh
git clone https://github.com/jj2084jj/personal-agent-os.git
cd personal-agent-os
cargo build --release -p pao-host -p pao-desktop    # 원격 접속 시 -p pao-relay 추가
```

### 로컬 실행

```sh
# 터미널 1 — Host 데몬 시작 (ws://127.0.0.1:7878/ws, 데이터는 ~/.pao/에 저장)
./target/release/pao-host serve

# 터미널 2 — GPUI 데스크톱 UI 실행 (또는 터미널 REPL: pao-host repl)
./target/release/pao-desktop
```

### 원격 E2E 릴레이 & iPhone 설치

```sh
# 1. 릴레이 실행 (또는 deploy/relay/로 배포) 후 Host 연결
./target/release/pao-relay 0.0.0.0:8787
PAO_RELAY_URL=wss://relay.example.com ./target/release/pao-host serve

# 2. 5분 1회용 페어링 초대장 발급 (또는 데스크톱 Admin -> Devices)
PAO_RELAY_URL=wss://relay.example.com ./target/release/pao-host pair

# 3a. 원격 Mac 데스크톱 연결                 # 3b. iPhone 실기기 배포 (시뮬레이터는 scripts/ios-sim.sh)
PAO_INVITE='<invite-json>' ./target/release/pao-desktop
PAO_RELAY_URL=ws://<mac-lan-ip>:8787 ./scripts/ios-device.sh <IPHONE_UDID>
```

> 초대장을 내장하지 않고 iPhone 앱을 처음 실행한 경우, Mac에서 발급한 초대장 JSON을 복사해 iPhone의 **Paste to Connect** 버튼으로 연결할 수 있습니다.

### 앱 아이콘 변경 (macOS · iOS · Android)

`assets/app-icon.jpeg`(1024×1024 이상 정사각형 이미지)를 교체한 뒤 아래 스크립트를 실행하면 macOS(`.icns`), iOS(`ios/Assets.xcassets/AppIcon.appiconset`), Android(`assets/icon/android/mipmap-*`) 아이콘 세트가 한 번에 재생성됩니다.

```sh
./scripts/setup-app-icon.sh assets/app-icon.jpeg
```

<details>
  <summary>CLI 레퍼런스 (계정, 스킬, 기기, 통계)</summary>

```sh
# 암호화 계정 관리
./target/release/pao-host account add github-work --service GitHub --origin https://github.com --username octocat
./target/release/pao-host account list | remove <id>

# 스킬 레지스트리 및 격리 평가
./target/release/pao-host skill list | show <id> | install <dir> | pin <id> [ver] | enable <id> | disable <id>
./target/release/pao-host skill eval <id> [--candidate <dir>] [--model haiku]

# 페어링된 기기 및 통계
./target/release/pao-host device list | revoke <device-id>
./target/release/pao-host stats
```

</details>

<details>
  <summary>환경 변수 목록</summary>

| 변수명 | 기본값 | 설명 |
|---|---|---|
| `PAO_HOME` | `~/.pao` | 호스트 데이터 디렉터리 (`events.db`, `memory.db`, `guides.db`, `mcp_servers.json`) |
| `PAO_ADDR` | `127.0.0.1:7878` | 호스트 WebSocket 리슨 주소 |
| `PAO_CLAUDE_BIN` / `PAO_AGY_BIN` / `PAO_CODEX_BIN` | `claude` / `agy` / `codex` | 에이전트 CLI 바이너리 경로 재정의 |
| `PAO_EGO_BIN` | `~/.local/bin/ego-browser` | `ego-browser` 실행 파일 경로 |
| `PAO_WORKSPACE` | `~/Desktop/work` | 데스크톱 UI 기본 워크스페이스 경로 |
| `PAO_RELAY_URL` | *(미설정)* | 릴레이 WebSocket URL (`ws://` 또는 `wss://`); 설정 시 `bridge.rs` 활성화 |
| `PAO_INVITE` | *(미설정)* | 원격 `pao-desktop` / `pao-mobile`용 페어링 초대장 JSON |
| `PAO_TASK_BUDGET_USD` | *(미설정)* | 작업당 API 비용 상한 (USD) |
| `PAO_WINDOW_SIZE` | `1100x760` | 데스크톱 창 크기 재정의 (예: `390x844`) |
| `PAO_ALLOW_LOOPBACK_BROWSER` | `1` | `0`으로 설정 시 `ego-browser`를 공인 URL로 제한 |
| `PAO_MCP_BLOCK_ALWAYS_ASK` | `0` | `1`로 설정 시 훅 없는 런타임에서 `ALWAYS_ASK` 툴 차단 |

</details>

---

## 테스트 및 문서

```sh
./scripts/check.sh                                        # rustfmt, clippy (-D warnings), 전체 테스트, deny, audit
./scripts/kb-gate.sh                                      # 문서·정책·링크 무결성 검증
cargo check --target aarch64-apple-ios -p pao-mobile      # iOS aarch64 크로스 컴파일 검증

# 오프스크린 GPUI 스냅샷 렌더링
cargo build --release -p pao-desktop --features snapshot
PAO_SNAPSHOT=preview.png PAO_SNAPSHOT_THEME=light PAO_SNAPSHOT_VIEW=chat ./target/release/pao-desktop
```

- [`docs/README.md`](docs/README.md) — 문서 및 제품 스펙 전체 색인
- [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) & [`docs/PROTOCOL.md`](docs/PROTOCOL.md) — Engine Actor 내부 구조 & WebSocket v1 프로토콜
- [`docs/SECURITY.md`](docs/SECURITY.md) & [`docs/DECISIONS.md`](docs/DECISIONS.md) — 위협 모델, Seatbelt 경계 & ADRs (`ADR-001`–`ADR-032`)
- [`docs/PRD.md`](docs/PRD.md), [`docs/POLICY.md`](docs/POLICY.md), [`docs/UI_SPEC.md`](docs/UI_SPEC.md) — 제품 요구사항, 정책 및 UI 명세
- [`docs/ORCHESTRATION.md`](docs/ORCHESTRATION.md), [`docs/MODEL_SWITCHING_ARCHITECTURE.md`](docs/MODEL_SWITCHING_ARCHITECTURE.md), [`docs/ROADMAP.md`](docs/ROADMAP.md) — 멀티 에이전트 오케스트레이션, 모델 전환 & 로드맵
