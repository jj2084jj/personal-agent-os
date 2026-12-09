# PAO 도메인 불변식 오버라이드 (`local-overrides`)

이 파일은 `orch-kit`의 범용 스킬(`sk-dev`, `sk-security`, `sk-verifier`)로 PAO 코드를 구현·감사할 때 반드시 함께 지켜야 하는 **PAO 고유 아키텍처·보안 불변식**이다. (`orch-kit update`로 덮어쓰이지 않는다.)

## 1. Rust 워크스페이스 & 순수 코어 (`sk-dev`)
- **단방향 의존성:** `apps/* -> crates/* -> crates/core -> crates/protocol` (역방향·순환 의존 금지).
- **`crates/core` Zero-IO:** 파일시스템, 네트워크, 프로세스 실행, 환경변수, `SystemTime::now` 직접 호출 금지. 시각(`now_ms`)과 컨텍스트를 인자로 주입한다.
- **공통 승격:** 2곳 이상 반복되는 타입·유틸은 하위 크레이트(`protocol` → `core` → `client`)로 승격한다.

## 2. 퍼사드 & 크로스 플랫폼 UI 경계 (`sk-dev`)
- **퍼사드 우선:** 신규 클라이언트 기능은 `crates/client/src/facade.rs`(`AppFacade`, `AppIntent`, `AppSnapshot`, `CommandTransport`)에 먼저 계약을 정의한다.
- **프레젠테이션 분리:** `crates/ui`, SwiftUI, Compose에 프로토콜 조립·네트워크 상태·비즈니스 규칙을 넣지 않는다. 비주얼 값은 `DesignTokens`로만 매핑하고 `crates/ui/` 소스에는 이모지를 쓰지 않는다.

## 3. `crates/protocol` v1 하위 호환성 (`sk-dev`, `sk-verifier`)
- 기존 필드 삭제·개명·타입 변경 금지. 신규 필드는 반드시 `#[serde(default)]` 부여.
- 확장 가능한 와이어 enum은 `#[serde(other)] Unknown` 유지 및 고정 JSON 계약 fixture 테스트 추가.

## 4. 단일 액터 · SQLite WAL · Strict DRY (`sk-dev`)
- **단일 액터 원자성:** `apps/host/src/engine/`의 `Engine` 단일 액터가 상태를 소유하며 `SQLite WAL 영속화 → 인메모리 프로젝션 → 브로드캐스트` 순서를 원자적으로 지킨다.
- **핵심 판정 복제 금지:** `pao_core::evaluate`, `pao_core::action_hash`, `pao_core::can_transition`을 복제·우회하지 않고 `evaluate_agent_action`(`역할 상한 ∩ 활성 스킬 ∩ Host deny`)으로 위임한다.
- **Fail-Closed:** 권한 불명, 승인 해시 불일치·만료, 파싱 오류, 락 경합, 응답 유실 시 차단·`Uncertain`/`Interrupted` 기록으로 안전 실패하며 외부 부작용 명령을 자동 재시도하지 않는다.

## 5. PAO 보안 감사 경계 (`sk-security`)
- **권한·저자 격리:** `역할 상한 ∩ 활성 스킬 ∩ 작업 범위` 우회 금지. 지인/디바이스는 Owner 전용 기능(기기 초대·폐기, 금고 수정, 스킬 설치, 모델/예산 정책 변경) 및 타인 세션·워크스페이스·메모리·루브릭 접근 불가.
- **비밀 비노출:** 비밀번호·토큰·OTP·쿠키를 `argv`, 환경변수, 로그, SQLite 이벤트, 에러 메시지, 모델 컨텍스트에 남기지 않는다. 저장은 `KeyStore` 포트 / Host Vault(`vault.enc`)만 사용.
- **승인·미디어·오염 방지:** 승인 후 원고/대상/레시피 변경 시 기존 승인 해시 거부, 로그인·2FA·OTP 화면 송출·관측 즉시 차단, 기기 폐기 시 WebRTC·제어 연결·미사용 승인 즉시 해제, 웹/AI 후보의 정책·루브릭 자동 승격 금지.
