# 열린 질문

답이 나오면 그 질문에 답과 날짜를 적고, 제품 규칙·기획 결정이 생기면 `docs/decisions.tsv`에 행을 더한다(아키텍처·기술 ADR은 `docs/DECISIONS.md`에 기록한다). 질문 번호는 다시 쓰지 않는다.

| ID | 질문 | 누가 답하나 | 상태 | 관련 발견 |
| --- | --- | --- | --- | --- |
| Q-01 | ego-browser의 nodejs 스크립트에서 CDP `Page.startScreencast`로 탭 프레임을 받을 수 있는가, 아니면 주기적 `page.screenshot()`으로 대신해야 하는가 | 구현 첫 단계 실측(developer) | 답함 (2026-12-06): screencast는 ego가 프레임 ack를 막아 3장 뒤 멈춘다. `page.cdp("Page.captureScreenshot")` 반복으로 대신한다. 장당 약 60ms이고 초당 17장까지 나온다. 콘솔 출력은 끝날 때 한꺼번에 나오므로 프레임은 루프백 소켓으로 받는다(`ADR-032`) | |
