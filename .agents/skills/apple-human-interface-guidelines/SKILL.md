---
name: apple-human-interface-guidelines
description: >-
  PAO용 슬림 Apple Human Interface Guidelines(HIG) 레퍼런스 스킬. iOS/macOS 플랫폼 기본,
  접근성·타이포·다크모드·레이아웃·UX 라이팅, 설정·로딩·피드백·모달·폼 패턴, 버튼·사이드바·
  드롭다운(Pop-up)·시트·텍스트 입력 컴포넌트, 제스처·키보드, 그리고 Generative AI UX 가이드를
  점진적 로딩(Progressive Disclosure)으로 제공한다. iOS/macOS UI 설계·개선·UX 감사 시 사용한다.
---

# Apple Human Interface Guidelines (PAO Slim Edition)

> 원본 출처: [`milistu/agent-skills`](https://github.com/milistu/agent-skills/tree/main/skills/apple-human-interface-guidelines)에서 PAO(iOS + macOS + 생성형 AI 에이전트)에 직접 해당하는 핵심 30개 레퍼런스만 선별한 슬림 버전이다.

## PAO 적용 원칙 (필독)

- **필요한 파일만 점진적 로딩:** 전체 `reference/`를 한꺼번에 읽지 말고, 아래 Quick Reference 표에서 현재 작업과 직결된 1~3개 파일만 읽는다.
- **GPUI + `DesignTokens` 경계 준수:** PAO는 SwiftUI/UIKit 네이티브가 아니라 GPUI(Rust) 커스텀 렌더링과 `DESIGN.md` 기반 `DesignTokens` 단일 원천을 사용한다. Apple 전용 비주얼 API(SwiftUI 코드, Liquid Glass, SF Symbols 네이티브 호출)를 그대로 복붙하지 말고, **인체공학·터치 타깃(최소 44pt)·레이아웃 계층·네비게이션 일관성·접근성 대비(4.5:1)·키보드/제스처·생성형 AI UX 원칙**을 PAO 토큰과 `AppFacade` 계약에 맞게 번역해 적용한다.
- **PAO 불변식 우선:** PAO의 **UI 이모지 0건 규칙**(기하학적 벡터 아이콘 + 텍스트 레이블만 사용)과 보안 불변식(`ALWAYS_ASK`, 승인 해시)이 HIG 예시에 우선한다.

---

## Quick Reference: PAO 주요 UI/UX 작업별 레퍼런스

| 작업 | 먼저 읽을 레퍼런스 |
|---|---|
| iOS 모바일 화면 레이아웃·한 손 조작 점검 | `reference/getting-started/designing-for-ios.md`, `reference/foundations/layout-guidelines.md` |
| macOS 데스크톱 윈도우·단축키·사이드바 점검 | `reference/getting-started/designing-for-macos.md`, `reference/inputs/keyboards-guidelines.md`, `reference/components/navigation-and-search/sidebars.md` |
| 생성형 AI 채팅·스트리밍·중지·승인 UX | `reference/technologies/generative-ai-guidelines.md`, `reference/technologies/machine-learning-design.md`, `reference/patterns/loading-patterns.md` |
| 채팅 입력창·멀티라인 텍스트·선택/복사 | `reference/components/selection-and-input/text-fields.md`, `reference/components/content/text-views.md`, `reference/patterns/undo-and-redo.md` |
| 드롭다운(Select)·메뉴·버튼 터치 타깃 | `reference/components/menus-and-actions/pop-up-buttons.md`, `reference/components/menus-and-actions/menus-design-guidelines.md`, `reference/components/menus-and-actions/buttons.md` |
| 내 설정·세션 생성·폼 입력 흐름 | `reference/patterns/patterns-settings.md`, `reference/patterns/entering-data.md` |
| 시트·드로어·경고 다이얼로그·모달 | `reference/patterns/modality-guidelines.md`, `reference/components/presentation/sheets-guidelines.md`, `reference/components/presentation/alerts-component.md` |
| 스크롤·대화 목록·테이블 | `reference/components/presentation/scroll-views.md`, `reference/components/layout-and-organization/lists-and-tables.md` |
| 오류·상태 피드백·온보딩·UX 라이팅 | `reference/patterns/feedback-patterns.md`, `reference/patterns/onboarding.md`, `reference/foundations/writing-guidelines.md` |
| 색상·다크모드·타이포·접근성·모션 | `reference/foundations/accessibility.md`, `reference/foundations/color-guidelines.md`, `reference/foundations/dark-mode.md`, `reference/foundations/typography-guidelines.md`, `reference/foundations/motion-guidelines.md` |

---

## 1. Getting Started (플랫폼 기본)

| Reference | 용도 |
|---|---|
| `reference/getting-started/designing-for-ios.md` | iPhone 인체공학, 한 손 조작(중단/하단 컨트롤), 화면 컨트롤 절제 |
| `reference/getting-started/designing-for-macos.md` | macOS 윈도우, 메뉴 바, 키보드 단축키, 데스크톱 밀도 |

## 2. Foundations (핵심 공통 원칙)

| Reference | 용도 |
|---|---|
| `reference/foundations/accessibility.md` | 시각·운동·인지 접근성, 터치 타깃, 명도 대비 |
| `reference/foundations/color-guidelines.md` | 시맨틱 색상, 상태 구분, 대비 규칙 |
| `reference/foundations/dark-mode.md` | 다크모드 적응형 색상, 4.5:1 최소 대비, 표면 계층 |
| `reference/foundations/layout-guidelines.md` | 시각 계층, 반응형 레이아웃, Safe Area, 여백 |
| `reference/foundations/motion-guidelines.md` | 전환 애니메이션, Reduced Motion 대응 |
| `reference/foundations/typography-guidelines.md` | 서체 크기·굵기·행간 계층, Dynamic Type 개념 |
| `reference/foundations/writing-guidelines.md` | UX 라이팅, 버튼 레이블, 명확한 오류·안내 문구 |

## 3. Patterns (상호작용·UX 패턴)

| Reference | 용도 |
|---|---|
| `reference/patterns/entering-data.md` | 폼 검증, 자유 입력 대신 선택지 제공, 민감 입력 |
| `reference/patterns/feedback-patterns.md` | 상태, 오류, 완료, 경고 전달 패턴 |
| `reference/patterns/loading-patterns.md` | 진행률, 스트리밍·지연 시간 로딩, 플레이스홀더 |
| `reference/patterns/modality-guidelines.md` | 모달/드로어 사용 시점, 닫기 관례, 중첩 금지 |
| `reference/patterns/onboarding.md` | 첫 진입 안내, 점진적 학습, 권한 요청 타이밍 |
| `reference/patterns/patterns-settings.md` | 설정 화면 구조, 기본값, 핵심 항목 상단 배치 |
| `reference/patterns/undo-and-redo.md` | 실행 취소/다시 실행, 파괴적 액션 복구 |

## 4. Components (UI 구성 요소)

| Reference | 용도 |
|---|---|
| `reference/components/content/text-views.md` | 멀티라인 본문 텍스트 가독성·편집·선택 |
| `reference/components/layout-and-organization/lists-and-tables.md` | 세션 목록·설정 리스트·선택/편집 상태 |
| `reference/components/menus-and-actions/buttons.md` | 버튼 역할·스타일·터치 히트 영역 |
| `reference/components/menus-and-actions/menus-design-guidelines.md` | 메뉴 그룹핑, 레이블, 위험 액션 분리 |
| `reference/components/menus-and-actions/pop-up-buttons.md` | 상호 배타적 옵션 선택(Select 드롭다운) 규칙 |
| `reference/components/navigation-and-search/sidebars.md` | 좌측 사이드바·드로어 계층 및 토글 규칙 |
| `reference/components/presentation/alerts-component.md` | 확인/경고 다이얼로그, 파괴적 버튼 배치 |
| `reference/components/presentation/scroll-views.md` | 스크롤 중첩 방지, 가장자리 처리, 자연스러운 스크롤 |
| `reference/components/presentation/sheets-guidelines.md` | 바텀 시트·모달 시트 닫기 및 버튼 배치 |
| `reference/components/selection-and-input/text-fields.md` | 입력창 크기, 플레이스홀더, 검증, 가상 키보드 대응 |

## 5. Inputs (입력 방식)

| Reference | 용도 |
|---|---|
| `reference/inputs/gestures.md` | 플랫폼별 터치/스와이프 제스처 관례 |
| `reference/inputs/keyboards-guidelines.md` | 물리 키보드 단축키, 수정자 키, 포커스 이동 |

## 6. Technologies (AI / ML UX)

| Reference | 용도 |
|---|---|
| `reference/technologies/generative-ai-guidelines.md` | 생성형 AI 투명성, 사용자 제어권(중지/재시도), 환각 완화, 파괴적 작업 확인, 지연 시간 UX |
| `reference/technologies/machine-learning-design.md` | 신뢰도 표시, 피드백, 수정/보정 흐름 |
