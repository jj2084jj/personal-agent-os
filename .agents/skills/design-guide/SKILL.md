---
name: design-guide
description: 프로젝트 중립 디자인 가이드 스킬. project.config.json의 design 소스(getdesign.md MCP 등)에서 DESIGN.md 디자인 시스템을 가져와 DesignTokens·테마 계층에 저결합으로 매핑할 때 쓴다. 디자인 가이드 조회·선정·교체, 화면설계 토큰 명세, UI 스타일 구현 요청에 사용한다.
---

# 범용 디자인 가이드 스킬 (`design-guide`)

이 스킬은 특정 프로젝트에 종속되지 않으며, 어떤 프로젝트의 오케스트레이션에서도 그대로 재사용한다.
비주얼 디자인의 구체 값(색상, 타이포그래피, 간격, 반경, 그림자, 컴포넌트 톤)은 외부 디자인 소스(`https://getdesign.md/`)에서 가져온 `DESIGN.md`를 단일 원천으로 삼고, 프로젝트 고유 설정은 모두 루트의 `project.config.json`에 둔다.

## 1. 프로젝트 설정 확인 (단일 원천)

작업 시작 시 루트의 `project.config.json`에서 `design` 블록을 먼저 읽는다.

```json
{
  "design": {
    "provider": "getdesign.md",
    "mcpServerName": "getdesign",
    "mcpUrl": "https://getdesign.md/api/mcp",
    "guidePath": "DESIGN.md",
    "style": null
  }
}
```

- 다른 프로젝트에서 이 오케스트레이션을 재사용할 때는 이 스킬 본문을 고치지 않고 `project.config.json`(및 MCP 설정 `.mcp.json`, `.agents/plugins/getdesign/mcp_config.json`)만 해당 프로젝트 값으로 바꾼다.
- `project.config.json`에 `design` 블록이 없으면 기본값으로 `provider: "getdesign.md"`, `mcpServerName: "getdesign"`, `guidePath: "DESIGN.md"`를 가정하고, 소유자에게 디자인 소스 설정 추가 여부를 확인한다.

## 2. 디자인 가이드 취득 및 동기화 절차

1. **로컬 `DESIGN.md` 우선 확인**
   - `guidePath`(기본 `DESIGN.md`)가 이미 존재하고 소유자가 교체를 요청하지 않았다면, 해당 파일을 현재 프로젝트의 공식 비주얼 디자인 가이드로 읽고 따른다.
2. **가이드가 없거나 선정·교체 요청 시 (`getdesign` MCP 활용)**
   - 세션에 연결된 `mcpServerName`(기본 `getdesign`, 엔드포인트 `design.mcpUrl`) MCP 도구를 사용해 카탈로그를 조회하거나, `design.style`에 지정된 디자인 시스템을 가져온다.
   - `design.style`이 비어 있고 소유자가 특정 스타일을 지목하지 않았다면, 제품 성격(대상 사용자, 플랫폼, 정보 밀도, 다크/라이트 여부)에 맞는 후보 2~3개의 핵심 특징(색감, 타이포그래피, 밀도, 적합한 화면 유형)을 요약해 소유자가 고르게 한다.
   - 확정된 디자인 시스템을 `guidePath`(`DESIGN.md`)로 저장하고, 필요하면 `project.config.json`의 `design.style`도 함께 기록한다.
   - **쓰기 권한 스코프 가드레일**: `DESIGN.md`와 `project.config.json` 저장·수정은 해당 경로에 쓰기 권한이 부여된 역할(예: `designer` 또는 메인 세션)만 수행한다. 화면설계서 전용 역할(`ui-spec-writer` 등 단일 문서 쓰기 제한이 있는 에이전트)은 `DESIGN.md`와 `getdesign` MCP를 **읽기 전용**으로만 참조하고 절대 다른 파일을 생성·수정하지 않는다.
3. **MCP 미연결·미인증·오프라인 대응 (추정 금지)**
   - `getdesign` MCP 도구가 현재 세션에 보이지 않거나 인증이 필요하면, 임의의 색상 코드나 가짜 토큰을 `getdesign.md` 출처인 것처럼 지어내지 않는다.
   - 대신 소유자에게 현재 상태(MCP 미연결/인증 필요)와 연결 방법(`.mcp.json` / `.agents/plugins/getdesign/mcp_config.json` 또는 `claude mcp add --scope user --transport http getdesign <mcpUrl>`, 최초 사용 시 브라우저 OAuth 승인)을 안내한다.
   - 비주얼이 아직 확정되지 않은 상태에서는 추상 시맨틱 토큰 계약(`DesignTokens`)만 먼저 유지하여 설계·개발을 막지 않는다.

## 3. 디자인 저결합(Decoupling) 불변 규칙

디자인 시스템을 언제든 `getdesign.md`의 다른 스타일로 갈아끼울 수 있도록 아래 경계를 반드시 지킨다.

- **허용 결합 범위**: `DESIGN.md`의 구체 수치(HEX/OKLCH 색상, 폰트 패밀리·크기, Spacing, Radius, Elevation, Motion)는 **오직 프레젠테이션 토큰·테마 계층(`DesignTokens`, 테마 파일, 스타일시트)** 에만 매핑한다.
- **금지 결합 범위**: 도메인 모델, 비즈니스 규칙, 상태 머신, API/프로토콜, 퍼사드/ViewModel 계약, 정보구조(IA), 화면 6대 상태 전이(`초기/로딩/정상/빈 상태/오류/오프라인`)에는 특정 색상·픽셀·컴포넌트 라이브러리 명칭을 하드코딩하지 않는다.
- **시맨틱 토큰 매핑 기준**: `DESIGN.md`의 원시 팔레트를 화면 코드에 직접 쓰지 말고, 의미 단위 토큰으로 매핑한다.
  - `Surface` (기본 배경, 카드/패널, 상승 표면, 오버레이)
  - `Text` (주 텍스트, 보조 텍스트, 비활성, 반전)
  - `Accent` (주 강조, 보조 강조, 호버/프레스)
  - `Status` (`Info`, `Ok`, `Warn`, `Danger`, `Uncertain` 등 프로젝트 상태 체계)
  - `Border / Divider`, `Typography Scale`, `Spacing`, `Radius`, `Elevation`
- **불변 우선순위**: 보안·정책·접근성 가드레일(명암 대비, 동적 폰트, 포커스 링, 스크린리더 레이블, Safe Area, 한글 IME 조합 보호, 승인 확인 및 민감 화면 가림)은 어떤 `DESIGN.md` 스타일보다 항상 우선한다.
- **UI 이모지 전면 금지 (No Emoji in UI)**: 모든 UI 컴포넌트, 화면 시안, 버튼·배지·배너·탭·상태 표시·빈 상태/오류 안내에 이모지(유니코드 이모지 및 장식용 픽토그램 포함)를 절대 사용하지 않는다. 시각적 구분이 필요할 때는 **기하학적·미니멀 벡터 아이콘(SVG / SF Symbols / Material Symbols)**과 명시적 텍스트 레이블만 사용한다.

## 4. 화면설계 및 구현 단계별 산출물 기준

- **화면설계서(`docs/UI_SPEC.md` 등) 작성 시**:
  - `DESIGN.md`가 있으면 출처(`getdesign.md` 스타일명·버전/취득일)와 `DESIGN.md → DesignTokens` 시맨틱 매핑 표를 명시한다.
  - `DESIGN.md`가 아직 없으면 "비주얼 미확정(`DESIGN.md` 대기)"을 명시하고, 향후 1:1 대입 가능한 추상 `DesignTokens` 슬롯만 정의한다.
- **UI 구현 시**:
  - 타깃 플랫폼(SwiftUI, Jetpack Compose, GPUI, Tailwind/CSS 등)의 테마 레이어에 `DESIGN.md` 토큰을 반영하되, 화면 컴포넌트는 시맨틱 토큰만 참조한다.
- **디자인 교체 시**:
  - `DESIGN.md` 갱신 → `DesignTokens` 테마 매핑 교체 → 시각 회귀/접근성 대비 확인 순서로 진행하며, 도메인·퍼사드·테스트 계약은 건드리지 않는다.

## 5. 타 프로젝트 재사용 최소 묶음

다른 프로젝트에서 이 디자인 오케스트레이션을 그대로 쓸 때는 아래 파일만 가져가 프로젝트 값만 바꾼다.

1. `.agents/skills/design-guide/SKILL.md` (본 스킬 — 수정 없이 그대로 복사)
2. `project.config.json`의 `design` 블록 (`mcpUrl`, `guidePath`, `style`만 새 프로젝트에 맞게 설정)
3. 워크스페이스 MCP 설정(전역 MCP를 이미 등록했다면 생략 가능):
   - `.mcp.json` (Claude Code용)
   - `.agents/plugins/getdesign/plugin.json`, `.agents/plugins/getdesign/mcp_config.json` (Antigravity용)

## 6. 완료 전 자가 점검

- `project.config.json`의 `design` 설정과 실제 참조한 MCP/가이드 경로가 일치하는가?
- 현재 역할에 허용된 쓰기 경로 밖(`DESIGN.md`, `project.config.json` 등)을 임의로 수정하지 않았는가?
- `getdesign` MCP나 `DESIGN.md`에 없는 색상·폰트·스타일을 임의로 지어내지 않았는가?
- 구체 비주얼 값이 토큰/테마 계층 밖(도메인·퍼사드·IA·상태 전이)으로 새어 나가지 않았는가?
- 보안·정책·접근성 불변 규칙이 새 디자인 스타일에 의해 약화되지 않았는가?
- UI 컴포넌트·화면 시안·상태 배지·안내 문구에 이모지가 단 1건도 남아 있지 않고 기하학적 아이콘(SVG/시스템 아이콘)과 텍스트 레이블만 사용했는가?
