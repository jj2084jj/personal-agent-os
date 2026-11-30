# Personal Agent OS

Mac에서 실행되는 Claude Code를 원격(데스크톱 → 이후 iPhone)으로 제어하는 Rust 런타임.
모든 실행 상태, 권한, 승인은 Host의 이벤트 로그가 소유하고, AI가 요청하는 도구 실행은 전부 Host 승인을 거친다.

## 실행

```sh
cargo build --release -p pao-host -p pao-desktop
./target/release/pao-host serve      # Host 데몬 (ws://127.0.0.1:7878/ws, 데이터 ~/.pao)
./target/release/pao-desktop         # GPUI 데스크톱 클라이언트
./target/release/pao-host repl       # 터미널 클라이언트 (개발용)
./target/release/pao-host account add <id> --service S --alias A --purpose P --origin https://… --username U
./target/release/pao-host account import passwords.csv   # CSV 또는 `url 아이디 비밀번호` 줄 → 암호화 금고
./target/release/pao-host skill list | eval <id> [--candidate <dir>]
./target/release/pao-host stats
./target/release/pao-relay 0.0.0.0:8787   # 원격 접속용 Relay (TLS는 앞단 프록시)
PAO_RELAY_URL=wss://… ./target/release/pao-host serve   # Relay에 연결
PAO_RELAY_URL=wss://… ./target/release/pao-host pair    # 기기 페어링 QR
```

| 환경 변수 | 기본값 | 용도 |
|---|---|---|
| `PAO_HOME` | `~/.pao` | 이벤트 DB(`events.db`), 접속 토큰(`token`, 0600) |
| `PAO_ADDR` | `127.0.0.1:7878` | Host 주소. 원격 접속 시 Tailscale IP로 지정 |
| `PAO_CLAUDE_BIN` | `claude` | Claude Code 실행 파일 |
| `PAO_WORKSPACE` | `~/Desktop/work` | 데스크톱 앱의 기본 작업 폴더 |
| `PAO_RELAY_URL` | (없음) | Relay 주소. 설정하면 원격 기기(iPhone) 접속 가능 |
| `PAO_TASK_BUDGET_USD` | (없음) | 작업 1건 비용 상한 |

## iPhone
```sh
PAO_RELAY_URL=wss://… ./scripts/ios-device.sh <UDID>   # 서명·설치·실행 (Xcode 팀 필요)
```
첫 실행에서 Mac 앱 → 관리 → 기기 → 기기 추가 → 초대 복사, iPhone에서 '붙여넣기로 연결'.

## 검증

```sh
./scripts/check.sh                                                     # fmt, clippy, test, deny, audit
cargo test -p pao-host --test claude_live -- --ignored --test-threads=1 # 실제 Claude (수 센트)
cargo test -p pao-host --test mcp -- --ignored --test-threads=1          # 실제 ego 브라우저
cargo test -p pao-browser -p pao-vault -- --ignored                       # ego·Keychain
```

## 구조

```
crates/protocol   wire 타입 + v1 고정 fixture
crates/core       상태 전이, 정책, 승인 해시 (IO 없음)
crates/store      SQLite 이벤트 로그 + 명령 멱등성
crates/agents     Claude Code 어댑터(stream-json + OS 샌드박스) / Mock
crates/client     UI 비의존 클라이언트: 직접/Relay 연결, 재연결, 재전송, 화면 상태
crates/browser    ego 브라우저 고정 템플릿
crates/vault      계정 레지스트리 + 암호화 금고(vault.enc, 키는 Keychain)
crates/skills     스킬 레지스트리(해시 잠금, 버전, 의존성)
crates/e2e        Noise IK 종단간 암호화
crates/ui         데스크톱·iPhone 공유 GPUI 화면
apps/host         Engine actor(+워크플로) + WebSocket + MCP 서버 + Relay 브리지 + CLI
apps/desktop      GPUI 채팅 UI
apps/relay        암호문 중계 서버
apps/mobile       iOS 앱 (ios/ Xcode 래퍼로 서명)
deploy/relay      Relay 서버 배포 파일
skills/           기본 스킬 18개 (skill.toml = 정책, SKILL.md = 지침)
```

설계와 결정 근거는 `docs/` (ARCHITECTURE, PROTOCOL, SECURITY, FEASIBILITY, DECISIONS, ROADMAP).
