# Relay 서버 배포

Relay는 iPhone과 Mac의 Host 사이에서 **암호문만 전달**합니다. 키나 대화 내용은 서버에 없으므로, 서버가 침해되어도 내용은 노출되지 않습니다(종단간 암호화, docs/DECISIONS.md ADR-018).

## 필요한 것
- 리눅스 서버 1대 (systemd 사용; Ubuntu/Debian/Amazon Linux 등). 사양은 최소로 충분합니다.
- 도메인 1개 (예: `relay.example.com`) — 서버 IP를 가리키는 DNS A 레코드
- 서버 방화벽/보안그룹: **80, 443 포트 열기** (8787은 열지 않음 — 내부 전용)

## 1. Mac에서 소스 묶음 만들기
```sh
cd ~/Desktop/work/personal-agent-os
./deploy/relay/package.sh                 # → dist/pao-relay-src.tar.gz
scp dist/pao-relay-src.tar.gz <user>@<server>:~
```

## 2. 서버에서 설치
```sh
tar xzf pao-relay-src.tar.gz && cd pao-relay
sudo apt install -y build-essential curl   # (Debian/Ubuntu) C 링커
sudo ./install.sh                          # Rust 설치 → 빌드 → /usr/local/bin → systemd 등록·시작
```
확인: `systemctl status pao-relay` (127.0.0.1:8787에서 대기)

## 3. HTTPS (Caddy)
```sh
sudo apt install -y caddy                  # https://caddyserver.com/docs/install
sudo cp Caddyfile /etc/caddy/Caddyfile     # relay.example.com 을 내 도메인으로 수정
sudo systemctl reload caddy                # 인증서는 Caddy가 자동 발급·갱신
```
확인 (Mac에서) — `101`이 나오면 HTTPS·프록시·Relay가 모두 정상입니다:
```sh
curl -s -o /dev/null -w "%{http_code}\n" --http1.1 \
  -H "Connection: Upgrade" -H "Upgrade: websocket" -H "Sec-WebSocket-Version: 13" \
  -H "Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==" \
  https://relay.example.com/client/00000000000000000000000000000000
```

## 4. Mac Host를 Relay에 연결
```sh
PAO_RELAY_URL=wss://relay.example.com ./target/release/pao-host serve
```
로그에 `relay connected`가 보이면 성공입니다. Mac은 서버로 나가는 연결만 하므로 Mac 방화벽 설정은 필요 없습니다.

## 5. iPhone 설치·페어링
```sh
PAO_RELAY_URL=wss://relay.example.com ./scripts/ios-device.sh <iPhone UDID>
# UDID: xcrun devicectl list devices --json-output - | grep udid
```
첫 실행 시 iPhone에서 "로컬 네트워크" 팝업이 나오면 허용. 페어링 코드는 5분·1회용입니다.

## 운영
| 작업 | 명령 |
|---|---|
| 로그 | `journalctl -u pao-relay -f` |
| 재시작 | `sudo systemctl restart pao-relay` |
| 업데이트 | 새 묶음을 받아 `sudo ./install.sh` 다시 실행 |
| 기기 차단 (Mac) | `pao-host device list` → `pao-host device revoke <id>` |

## 컨테이너로 운영하는 경우
묶음 디렉터리에서 `docker build -t pao-relay .` → 8787 포트를 플랫폼의 HTTPS 로드밸런서 뒤에 둡니다.

## 알아둘 점
- Relay는 방(room) 하나에 Host 하나만 받습니다. 같은 방을 다른 누군가 먼저 점유하면 접속이 거부될 수 있습니다(내용 노출은 불가, 서비스 방해만 가능). 이 경우 Relay를 재시작하세요.
- 검증 상태: macOS에서 묶음 단독 빌드·실행·WebSocket 응답까지 확인. 리눅스 빌드와 systemd/Caddy 구성은 실제 서버에서 아직 실행해 보지 않았습니다.
