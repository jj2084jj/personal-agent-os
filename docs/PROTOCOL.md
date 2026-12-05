# PROTOCOL — Client ↔ Host

전송: WebSocket, 텍스트 프레임, 프레임당 JSON 하나. 초기 경로는 Tailscale(WireGuard)이지만 **Tailscale은 네트워크 ACL일 뿐이며**, 애플리케이션 인증은 아래 기기 키로 별도 수행한다.

## 1. 메시지 (구현: `crates/protocol/src/lib.rs`)

별도의 봉투(envelope)는 두지 않는다. 버전은 Hello에서 한 번 협상하고, 상관관계는 `cmd_id`로 맺는다. JSON은 `{"type": "...", ...}` 형태의 internally tagged enum이다.

```rust
pub enum ClientMsg {
    Hello { protocol: u16, min_protocol: u16, token: String, resume_from: Option<u64> },
    Command { cmd_id: Uuid /* idempotency key */, cmd: Command },
    Ping,
}
pub enum HostMsg {
    Welcome { protocol: u16, latest_seq: u64 },
    Event(Event),                                   // 저장됨, seq 있음
    Delta { session_id, task_id, text },            // 실시간 전용, 저장 안 함
    BrowserFrame { session_id, title, url, jpeg_base64 }, // 관전 중 연결에만, 저장 안 함 (UX-10)
    BrowserIdle,                                    // 관전 중인데 에이전트 브라우저 탭 없음
    CommandResult { cmd_id, outcome: Outcome },
    Pong,
    Error { code: ErrorCode, message: String },
}
pub enum Command {
    CreateSession { agent: AgentKind, model: Option<String>, workspace: PathBuf },
    SendMessage { session_id, text },               // 에이전트가 없으면 resume_token으로 재기동
    RespondApproval { approval_id, action_hash, response: ApprovalResponse },
    Cancel { task_id },
    EmergencyStop,
}
pub enum ApprovalResponse { ApproveOnce, ApproveForSession, Reject { reason: Option<String> } }
```
고정 fixture: `crates/protocol/tests/fixtures/{client,host}_v1.json`. 이 파일이 바뀌면 major 버전을 올린다.

## 2. 인증

**Phase 1(현재)**: `~/.pao/token`(0600, 128bit 난수)을 Hello에 담아 상수 시간으로 비교한다. 같은 macOS 사용자의 프로세스는 이 파일을 읽을 수 있다. 다만 에이전트의 Bash는 샌드박스 `denyRead`로, Read 도구는 정책 하드 deny로 막혀 있다(SECURITY T14).

**Phase 2: 기기 페어링**
1. Host가 Ed25519 키쌍을 생성해 Keychain에 저장한다.
2. 페어링: Host UI가 QR을 표시한다 → `{host_id, host_pubkey, addr, pairing_token(32B, 5분, 1회용)}`.
3. 클라이언트가 자기 Ed25519 키를 생성하고(iOS Keychain, `ThisDeviceOnly`) `Pair{device_pubkey, name, pairing_token}`을 전송 → Host가 등록한다.
4. 매 연결마다 Host가 `nonce`를 보내고, 클라이언트가 `sign(nonce || host_id || protocol)`로 응답한다. 검증되기 전에는 다른 메시지를 처리하지 않는다.
5. 기기 폐기 = Host DB에서 공개키 삭제 + 해당 기기의 연결 즉시 종료.

`ponytail:` 채널 암호화는 Phase 2에서 Tailscale WireGuard에 맡긴다. Cloud Relay(Phase 5)에서는 Relay가 내용을 볼 수 없도록 기기 키 기반의 Noise(`snow` crate, `XX` 패턴)를 엔드투엔드로 추가한다. 독자 암호 프로토콜은 만들지 않는다.

## 3. 순서, 재연결, 재생
- `seq`는 Host 전역에서 단조 증가하며, SQLite `events.rowid`와 같다.
- 재연결: `Hello{resume_from: last_applied_seq}` → Host는 `seq > resume_from`인 이벤트를 순서대로 재전송한 뒤 실시간 스트림으로 전환한다. 클라이언트는 `seq <= last_applied`인 이벤트를 버린다(중복 제거).
- 재생과 실시간 구독은 Engine의 한 단계에서 함께 얻는다(`Subscribe`). 그래서 누락이나 중복이 없다(테스트 `tests/ws.rs`).
- 텍스트 delta는 저장하지 않는다. 완성된 텍스트는 `AgentMessage` 이벤트로 저장된다. 스트리밍 도중 재연결하면 해당 메시지가 끝날 때 전체를 받는다.
- 보존 기간과 스냅샷은 아직 없다(전체 로그 보존).

## 4. 멱등성
- Host는 `commands(cmd_id PRIMARY KEY, result)`를 저장한다. 같은 `cmd_id`가 다시 오면 저장된 결과를 그대로 반환하고 재실행하지 않는다.
- `RespondApproval`은 추가로 `approval_id` 1회 소비 규칙을 따른다(`ARCHITECTURE.md` §5).

## 5. 흐름 제어, 제한
- 수신 프레임 최대 1 MiB.
- Heartbeat: 클라이언트는 15초마다 Ping을 보낸다. Host는 45초 동안 아무 프레임도 받지 못하면 연결을 끊는다.
- 느린 클라이언트: broadcast 버퍼(4096)를 넘기면 연결을 끊는다. 클라이언트는 `resume_from`으로 재연결해 복구한다.

## 6. 버전 협상
- `Hello{protocol, min_protocol}`: Host는 `min(host.protocol, client.protocol)`이 양쪽 `min_protocol` 이상이면 그 버전을 사용하고, 아니면 `Error{UnsupportedProtocol}` 후 종료한다.
- 같은 major 버전 안에서는 필드 추가만 허용한다(serde `#[serde(default)]`, 알 수 없는 enum variant는 `#[serde(other)] Unknown`).
- 계약 테스트: `crates/protocol/tests/fixtures/*.json`의 고정 JSON을 역직렬화/재직렬화한다.
