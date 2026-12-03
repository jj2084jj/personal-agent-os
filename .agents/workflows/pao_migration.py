"""PAO v2.1 Migration & Feature Delivery Orchestration Workflow (Orca + Hermes PAO-Safe).

Single Source of Truth: `.agents/orchestration/registry.json` + `.agents/skills/*/SKILL.md`

Capabilities:
  - Durable Run checkpoint in `/tmp/pao-runs/<run_id>.json` (resume interrupted runs cleanly)
  - Orca `DecisionGate` (`blocked -> ask/reply` loop with PM; fail-closed escalation if Owner approval needed)
  - Orca `ParallelFanOut` (`fan_out: 2..=3` isolated `workspace="branch"` developers -> verifier/security compare -> PM picks 1 winner)
  - Hard SHA-256 write-path guard on `qa`/`developer` phases and strict read-only guard on Phase 5 gate & `reflector`
  - Hermes `Candidate-Only Reflection` (post-run 1-shot `reflector`, 0 idle calls, never auto-promotes)

Run via Antigravity `run_workflow`:
  ScriptPath = "<workspace>/.agents/workflows/pao_migration.py"
  Args = {"run_id": "p0-run-1", "milestone": "P0", "goal": "...", "plan_only": False, "fan_out": 1}
"""

from pathlib import Path, PurePosixPath
import fnmatch
import hashlib
import json
import re
import subprocess

# Repo root: explicit arg > run_workflow Cwd. (WORKSPACES[0] may be a parent dir such as $HOME.)
ROOT = Path(args.get("repo_root") or Path.cwd()).resolve()
REGISTRY_PATH = ROOT / ".agents" / "orchestration" / "registry.json"
REGISTRY = json.loads(REGISTRY_PATH.read_text(encoding="utf-8"))

TIERS = REGISTRY["model_tiers"]
BUILD_AGENTS = {entry["id"]: entry for entry in REGISTRY["build_agents"]}
PROTO = REGISTRY["coordinator_protocol"]

MAX_GATE_ROUNDS = int(PROTO["decision_gate"]["max_rounds_per_task"])
FAN_OUT_MIN = int(PROTO["parallel_fan_out"]["min_candidates"])
FAN_OUT_MAX = int(PROTO["parallel_fan_out"]["max_candidates"])
CHECKPOINT_DIR = Path(PROTO["durable_run"]["checkpoint_dir"])

MILESTONE = args.get("milestone", "P0")
GOAL = args.get("goal", f"PAO v2.1 {MILESTONE} 마일스톤 분석 및 구현")
SPEC_PATH = args.get(
    "spec_path",
    "docs/PRD.md (§5.2 P0~P5), docs/POLICY.md, docs/UI_SPEC.md, docs/ORCHESTRATION.md, DESIGN.md",
)
PLAN_ONLY = bool(args.get("plan_only", False))
FAN_OUT = int(args.get("fan_out", 1))
FEATURE_SLUG = re.sub(r"[^a-z0-9-]+", "-", str(args.get("feature_slug", MILESTONE.lower())).lower()).strip("-") or "feature"
CREATE_WORKTREE = bool(args.get("create_worktree", not PLAN_ONLY))
AUTO_PR = bool(args.get("auto_pr", False))
RUN_ID = str(args.get("run_id", f"pao-mig-{FEATURE_SLUG}"))

if FAN_OUT != 1 and not (FAN_OUT_MIN <= FAN_OUT <= FAN_OUT_MAX):
    raise ValueError(f"fan_out must be 1 or within {FAN_OUT_MIN}..={FAN_OUT_MAX}, got {FAN_OUT}")

SKIP_DIRS = {".git", "target", ".pao-worktrees", "node_modules"}
CHECKPOINT_DIR.mkdir(parents=True, exist_ok=True)
CHECKPOINT_FILE = CHECKPOINT_DIR / f"{RUN_ID}.json"


def load_checkpoint() -> dict:
    if CHECKPOINT_FILE.exists():
        return json.loads(CHECKPOINT_FILE.read_text(encoding="utf-8"))
    return {"run_id": RUN_ID, "milestone": MILESTONE, "status": "running", "phases": {}, "gates": []}


def save_checkpoint(state: dict) -> None:
    CHECKPOINT_FILE.write_text(json.dumps(state, ensure_ascii=False, indent=2), encoding="utf-8")


# Directory where agents actually edit code: the feature worktree once Phase 0 runs, else ROOT.
WORK_ROOT = ROOT


def snapshot_workspace() -> dict:
    snap = {}
    for p in WORK_ROOT.rglob("*"):
        rel = p.relative_to(WORK_ROOT)
        if any(part in SKIP_DIRS for part in rel.parts):
            continue
        if p.is_file():
            snap[rel.as_posix()] = hashlib.sha256(p.read_bytes()).hexdigest()
    return snap


def assert_read_only(before: dict, stage_label: str) -> None:
    after = snapshot_workspace()
    changed = sorted({k for k in set(before) | set(after) if before.get(k) != after.get(k)})
    if changed:
        raise PermissionError(f"[{stage_label}] Read-only stage modified files: {changed}")


def _matches_glob(rel_path: str, pattern: str) -> bool:
    """Matches a POSIX relative path against a registry `write_paths` glob (supports `**`)."""
    path_parts = PurePosixPath(rel_path).parts
    pat_parts = PurePosixPath(pattern).parts
    memo = {}

    def match(pi: int, gi: int) -> bool:
        key = (pi, gi)
        if key in memo:
            return memo[key]
        if gi == len(pat_parts):
            res = pi == len(path_parts)
        elif pat_parts[gi] == "**":
            res = match(pi, gi + 1) or (pi < len(path_parts) and match(pi + 1, gi))
        elif pi == len(path_parts):
            res = False
        else:
            res = fnmatch.fnmatchcase(path_parts[pi], pat_parts[gi]) and match(pi + 1, gi + 1)
        memo[key] = res
        return res

    return match(0, 0)


def assert_write_paths(before: dict, allowed_globs: list[str], stage_label: str) -> None:
    """Fails fast if any created/modified/deleted file falls outside `allowed_globs`."""
    after = snapshot_workspace()
    changed = sorted({k for k in set(before) | set(after) if before.get(k) != after.get(k)})
    unauthorized = [
        rel for rel in changed if not any(_matches_glob(rel, pattern) for pattern in allowed_globs)
    ]
    if unauthorized:
        raise PermissionError(
            f"[{stage_label}] Unauthorized file modifications outside {allowed_globs}: {unauthorized}"
        )


MODEL_OVERRIDE = args.get("model_override")  # e.g. "inherit" when a tier's quota is exhausted


def resolve_model(agent_id: str) -> str:
    if MODEL_OVERRIDE:
        return str(MODEL_OVERRIDE)
    return TIERS[BUILD_AGENTS[agent_id]["model_tier"]]["workflow_model"]


def load_skill_text(agent_id: str) -> str:
    blocks = []
    for skill_id in BUILD_AGENTS[agent_id].get("skill_ids", []):
        skill_path = ROOT / ".agents" / "skills" / skill_id / "SKILL.md"
        if skill_path.exists():
            blocks.append(f"=== REGISTERED SKILL: {skill_id} ===\n{skill_path.read_text(encoding='utf-8')}")
    return "\n\n".join(blocks)


def build_role_preamble(agent_id: str) -> str:
    cfg = BUILD_AGENTS[agent_id]
    write_rule = (
        f"허용 쓰기 경로: {', '.join(cfg['write_paths'])}"
        if cfg.get("allow_write")
        else "엄격한 읽기 전용 (단 1개의 파일도 수정/생성/삭제 금지)"
    )
    responsibilities = "\n".join(f"- {item}" for item in cfg["responsibilities"])
    denied = "\n".join(f"- {item}" for item in cfg["denied_actions"])
    skills = load_skill_text(agent_id)
    skill_section = f"\n\n{skills}" if skills else ""
    return (
        f"당신은 PAO 오케스트레이션의 `{cfg['name']}` ({cfg['id']}) 에이전트입니다.\n"
        f"작업 디렉터리(모든 읽기·쓰기·cargo 명령의 기준, 절대 경로): {WORK_ROOT}\n"
        f"이 디렉터리 밖의 저장소 사본(예: 메인 워킹트리 {ROOT})은 절대 수정하지 마세요.\n"
        f"{write_rule}\n"
        f"핵심 책임:\n{responsibilities}\n"
        f"금지 사항:\n{denied}\n"
        "공통 규칙: `.agents/rules/orchestration-core.md`와 `docs/ORCHESTRATION.md`를 준수하고 "
        "중복 코드 없이 기존 WIP와 프로토콜 v1 호환성을 보존하세요.\n"
        "DecisionGate 규칙: 요구사항 모호성·문서 충돌·보안 분기를 만나면 절대 추측하지 말고 "
        "`status: \"blocked\"`와 `decision_questions`를 반환해 PM 코디네이터에게 질의하세요."
        f"{skill_section}"
    )


DECISION_QUESTION_PROP = {
    "type": "array",
    "items": {
        "type": "object",
        "properties": {
            "question": {"type": "string"},
            "requires_owner_approval": {"type": "boolean"},
        },
        "required": ["question", "requires_owner_approval"],
    },
}

GATE_REPLY_SCHEMA = {
    "type": "object",
    "properties": {
        "escalate_to_owner": {"type": "boolean"},
        "owner_escalation_reason": {"type": "string"},
        "answers": {"type": "array", "items": {"type": "string"}},
    },
    "required": ["escalate_to_owner", "owner_escalation_reason", "answers"],
}

PLAN_SCHEMA = {
    "type": "object",
    "properties": {
        "milestone": {"type": "string"},
        "summary_ko": {"type": "string"},
        "needs_ui_screenshot": {"type": "boolean"},
        "repo_gaps": {"type": "array", "items": {"type": "string"}},
        "tasks": {
            "type": "array",
            "items": {
                "type": "object",
                "properties": {
                    "id": {"type": "string"},
                    "title": {"type": "string"},
                    "assigned_agent": {"type": "string"},
                    "scope_paths": {"type": "array", "items": {"type": "string"}},
                    "todo_items": {"type": "array", "items": {"type": "string"}},
                    "acceptance": {"type": "string"},
                },
                "required": ["id", "title", "assigned_agent", "scope_paths", "todo_items", "acceptance"],
            },
        },
        "docs_to_update": {"type": "array", "items": {"type": "string"}},
    },
    "required": ["milestone", "summary_ko", "needs_ui_screenshot", "repo_gaps", "tasks", "docs_to_update"],
}

PR_BODY_SCHEMA = {
    "type": "object",
    "properties": {
        "pr_title": {"type": "string"},
        "changes_md": {"type": "string"},
        "screenshots_as_is_to_be_md": {"type": "string"},
        "issues_md": {"type": "string"},
        "considerations_md": {"type": "string"},
    },
    "required": ["pr_title", "changes_md", "screenshots_as_is_to_be_md", "issues_md", "considerations_md"],
}

AUDIT_SCHEMA = {
    "type": "object",
    "properties": {
        "agent": {"type": "string"},
        "status": {"type": "string", "enum": ["pass", "needs_changes", "blocked"]},
        "findings": {"type": "array", "items": {"type": "string"}},
        "required_checks": {"type": "array", "items": {"type": "string"}},
        "decision_questions": DECISION_QUESTION_PROP,
    },
    "required": ["agent", "status", "findings", "required_checks", "decision_questions"],
}

IMPL_SCHEMA = {
    "type": "object",
    "properties": {
        "status": {"type": "string", "enum": ["done", "blocked"]},
        "changed_files": {"type": "array", "items": {"type": "string"}},
        "patterns_applied": {"type": "array", "items": {"type": "string"}},
        "tests_run": {"type": "array", "items": {"type": "string"}},
        "notes": {"type": "string"},
        "decision_questions": DECISION_QUESTION_PROP,
    },
    "required": ["status", "changed_files", "patterns_applied", "tests_run", "notes", "decision_questions"],
}

WINNER_SCHEMA = {
    "type": "object",
    "properties": {
        "winner_index": {"type": "integer"},
        "rationale_ko": {"type": "string"},
        "merge_instructions_ko": {"type": "string"},
    },
    "required": ["winner_index", "rationale_ko", "merge_instructions_ko"],
}

REFLECTION_SCHEMA = {
    "type": "object",
    "properties": {
        "candidates": {
            "type": "array",
            "items": {
                "type": "object",
                "properties": {
                    "id": {"type": "string"},
                    "author_id": {"type": "string"},
                    "memory_layer": {
                        "type": "string",
                        "enum": ["AuthorProfile", "SiteMemory", "ProjectMemory", "ExecutionTrace", "EvaluationRecord"],
                    },
                    "target": {
                        "type": "string",
                        "enum": ["SkillPrompt", "ChannelRecipe", "AuthorRubric", "MemoryEntry"],
                    },
                    "proposal_ko": {"type": "string"},
                    "holdout_check_ko": {"type": "string"},
                },
                "required": ["id", "memory_layer", "target", "proposal_ko", "holdout_check_ko"],
            },
        }
    },
    "required": ["candidates"],
}

state = load_checkpoint()
if state["phases"].get("worktree"):
    WORK_ROOT = Path(state["phases"]["worktree"]["path"])
pm = None  # created after Phase 0 so its preamble points at the feature worktree


async def run_with_decision_gate(
    agent_id: str,
    task_prompt: str,
    schema: dict,
    role_title: str,
    workspace_mode: str = "inherit",
) -> dict:
    """Runs a stateful worker; if it returns status='blocked', routes questions to PM and resumes."""
    worker = agent(
        prompt=build_role_preamble(agent_id),
        role=role_title,
        model=resolve_model(agent_id),
        workspace=workspace_mode,
    )
    res = await worker(task_prompt, schema=schema)
    rounds = 0
    while res.get("status") == "blocked" and res.get("decision_questions"):
        rounds += 1
        if rounds > MAX_GATE_ROUNDS:
            del worker
            raise RuntimeError(f"[{agent_id}] exceeded max DecisionGate rounds ({MAX_GATE_ROUNDS})")
        questions = res["decision_questions"]
        log(f"DecisionGate #{rounds} from {agent_id}: {len(questions)} question(s)")
        reply = await pm(
            f"하위 에이전트 `{agent_id}`가 작업을 멈추고 DecisionGate 질문을 올렸습니다:\n"
            f"{json.dumps(questions, ensure_ascii=False, indent=2)}\n\n"
            "정책 변경·보안 예외·외부 과금처럼 반드시 Owner 승인이 필요하면 `escalate_to_owner: true`를 반환하고, "
            "기존 ADR/문서/코드로 해결 가능하면 명확한 구속력 답변을 `answers`에 담아 반환하세요.",
            schema=GATE_REPLY_SCHEMA,
        )
        state["gates"].append({"agent": agent_id, "round": rounds, "questions": questions, "reply": reply})
        save_checkpoint(state)
        if reply["escalate_to_owner"]:
            state["status"] = "blocked_owner"
            save_checkpoint(state)
            del worker
            raise RuntimeError(f"Owner approval required for DecisionGate from {agent_id}: {reply['owner_escalation_reason']}")
        res = await worker(
            f"PM 코디네이터 DecisionGate 답변:\n{json.dumps(reply['answers'], ensure_ascii=False, indent=2)}\n\n"
            "위 결정에 따라 작업을 완료하고 최종 결과를 반환하세요.",
            schema=schema,
        )
    del worker
    return res


# ---------------------------------------------------------------------------
# Phase 0: Dedicated Git Worktree & Feature Branch Setup (Default Feature Flow)
# ---------------------------------------------------------------------------
worktree_info = state["phases"].get("worktree")
if CREATE_WORKTREE and worktree_info is None:
    phase(f"0. 전용 워크트리 & 새 브랜치 생성 (feat/{FEATURE_SLUG})")
    branch_name = f"feat/{FEATURE_SLUG}"
    wt_path = (ROOT.parent / ".pao-worktrees" / "dev" / FEATURE_SLUG).resolve()
    wt_path.parent.mkdir(parents=True, exist_ok=True)
    if not wt_path.exists():
        branch_exists = (
            subprocess.run(
                ["git", "-C", str(ROOT), "show-ref", "--verify", "--quiet", f"refs/heads/{branch_name}"]
            ).returncode
            == 0
        )
        cmd = (
            ["git", "-C", str(ROOT), "worktree", "add", str(wt_path), branch_name]
            if branch_exists
            else ["git", "-C", str(ROOT), "worktree", "add", "-b", branch_name, str(wt_path), "HEAD"]
        )
        res_wt = subprocess.run(cmd, capture_output=True, text=True)
        if res_wt.returncode != 0:
            raise RuntimeError(f"Failed to create worktree {wt_path}: {res_wt.stderr.strip()}")
    worktree_info = {"branch": branch_name, "path": str(wt_path)}
    state["phases"]["worktree"] = worktree_info
    save_checkpoint(state)
    log(f"Worktree ready: {worktree_info['branch']} @ {worktree_info['path']}")

if worktree_info:
    WORK_ROOT = Path(worktree_info["path"])
pm = agent(prompt=build_role_preamble("pm"), role="PM (코디네이터)", model=resolve_model("pm"))

# ---------------------------------------------------------------------------
# Phase 1: PM Scope Review & Scoped TODO Allocation per Agent
# ---------------------------------------------------------------------------
if "plan" not in state["phases"]:
    phase(f"1. PM 내용 검토 및 에이전트별 할당 범위 TODO 분해 ({MILESTONE})")
    log(f"Run `{RUN_ID}` | Loaded {len(BUILD_AGENTS)} build agents | fan_out={FAN_OUT} | worktree={worktree_info}")
    plan = await pm(
        f"""기능 개발 / 마일스톤 `{MILESTONE}` 작업을 시작합니다.
목표: {GOAL}
참고 명세: {SPEC_PATH}
전용 워크트리/브랜치: {json.dumps(worktree_info, ensure_ascii=False)}

1. 실제 저장소 코드(`docs/`, `crates/`, `apps/`)와 현재 git WIP 상태를 검토하세요.
2. 명세와 실제 코드의 차이를 정리하고, **각 하위 에이전트(`designer`, `security`, `qa`, `developer`, `verifier`)별 할당 범위 TODO**(`assigned_agent`, `scope_paths`, `todo_items`, `acceptance`)를 명확히 분해하세요.
3. UI/웹 화면 변화가 있어 `ego-browser` AS-IS → TO-BE 스크린샷 비교가 필요한지 `needs_ui_screenshot`에 표시하세요.
4. 디자인 저결합(`AppFacade`/`AppSnapshot`/`AppIntent` + `DesignTokens`)과 DRY 원칙을 계획에 반영하세요.""",
        schema=PLAN_SCHEMA,
    )
    state["phases"]["plan"] = plan
    save_checkpoint(state)
else:
    plan = state["phases"]["plan"]
    log("Resumed Phase 1 plan from checkpoint:", CHECKPOINT_FILE)

# ---------------------------------------------------------------------------
# Phase 2: Parallel Pre-Review (Designer + Security with DecisionGate)
# ---------------------------------------------------------------------------
if "pre_reviews" not in state["phases"]:
    phase("2. 디자인 계약 & 보안 사전 감사 (병렬 + DecisionGate)")
    pre_reviews = await parallel(
        ["designer", "security"],
        lambda role_id: run_with_decision_gate(
            role_id,
            (
                f"PM 계획:\n{json.dumps(plan, ensure_ascii=False, indent=2)}\n\n"
                + (
                    "UI 디자인이 나중에 변경되어도 로직이 흔들리지 않도록 `AppFacade`/`AppSnapshot`/`AppIntent` "
                    "계약과 화면 상태 흐름을 검토하고, `project.config.json`(design) 및 `DESIGN.md`(`design-guide` 스킬) 기준의 "
                    "`DesignTokens` 매핑 경계를 확인하세요."
                    if role_id == "designer"
                    else "신뢰 경계, T1~T22 위협, 승인 해시, 비밀 누출, 최소 권한 관점에서 구현 전 필수 체크리스트를 도출하세요."
                )
            ),
            AUDIT_SCHEMA,
            BUILD_AGENTS[role_id]["name"],
        ),
    )
    state["phases"]["pre_reviews"] = pre_reviews
    save_checkpoint(state)
else:
    pre_reviews = state["phases"]["pre_reviews"]
    log("Resumed Phase 2 pre-reviews from checkpoint")

# ---------------------------------------------------------------------------
# Phase 3: QA TDD Spec (with DecisionGate)
# ---------------------------------------------------------------------------
if "qa_plan" not in state["phases"]:
    phase("3. QA 실패 테스트 우선(TDD) 명세")
    snap_qa = snapshot_workspace()
    qa_plan = await run_with_decision_gate(
        "qa",
        (
            f"PM 계획:\n{json.dumps(plan, ensure_ascii=False, indent=2)}\n\n"
            f"디자인/보안 사전 검토:\n{json.dumps(pre_reviews, ensure_ascii=False, indent=2)}\n\n"
            "구현 전 반드시 먼저 실패해야 할 테스트 케이스(단위/통합/동시성/보안/회귀) 목록과 검증 방법을 작성하세요."
            + (" (plan_only 모드이므로 파일은 수정하지 마세요.)" if PLAN_ONLY else "")
        ),
        AUDIT_SCHEMA,
        BUILD_AGENTS["qa"]["name"],
    )
    if PLAN_ONLY:
        assert_read_only(snap_qa, "Phase 3 QA TDD Spec (plan_only)")
    else:
        assert_write_paths(snap_qa, BUILD_AGENTS["qa"]["write_paths"], "Phase 3 QA TDD Spec")
    state["phases"]["qa_plan"] = qa_plan
    save_checkpoint(state)
else:
    qa_plan = state["phases"]["qa_plan"]
    log("Resumed Phase 3 QA spec from checkpoint")

impl_result = state["phases"].get("impl_result")
winner_decision = state["phases"].get("winner_decision")
gate_results = state["phases"].get("gate_results", [])

# ---------------------------------------------------------------------------
# Phase 4: Developer Implementation (Single OR Orca Isolated Worktree Fan-Out)
# ---------------------------------------------------------------------------
if not PLAN_ONLY and impl_result is None:
    base_dev_prompt = (
        f"PM 계획:\n{json.dumps(plan, ensure_ascii=False, indent=2)}\n\n"
        f"디자인/보안 요구사항:\n{json.dumps(pre_reviews, ensure_ascii=False, indent=2)}\n\n"
        f"QA 실패 테스트 명세:\n{json.dumps(qa_plan, ensure_ascii=False, indent=2)}\n\n"
        "위 요구사항과 테스트를 충족하도록 최소 단위로 구현하고 관련 테스트를 실행하세요."
    )
    if FAN_OUT == 1:
        phase("4. 개발자 구현 (Single)")
        snap_dev = snapshot_workspace()
        impl_result = await run_with_decision_gate(
            "developer", base_dev_prompt, IMPL_SCHEMA, BUILD_AGENTS["developer"]["name"], workspace_mode="inherit"
        )
        assert_write_paths(snap_dev, BUILD_AGENTS["developer"]["write_paths"], "Phase 4 Developer Implementation")
    else:
        phase(f"4. 개발자 병렬 경합 구현 (Orca Fan-Out x{FAN_OUT}, isolated branch worktrees)")
        strategies = [
            "전략 A: 최소 변경·단순 함수 조합 중심 (기존 구조 최대한 유지)",
            "전략 B: 명시적 Trait/Port 경계와 모듈 분리 중심 (장기 확장성 극대화)",
            "전략 C: 상태 기계·불변식 검증과 동시성 격리 최우선",
        ][:FAN_OUT]
        candidates = await parallel(
            list(enumerate(strategies)),
            lambda item: run_with_decision_gate(
                "developer",
                f"{base_dev_prompt}\n\n[병렬 경합 후보 #{item[0] + 1}] {item[1]}",
                IMPL_SCHEMA,
                f"Developer Candidate #{item[0] + 1}",
                workspace_mode="branch",
            ),
        )
        phase("4.5. PM 병렬 후보 비교 및 단일 승자 선정")
        winner_decision = await pm(
            f"병렬 경합 후보 {len(candidates)}개의 결과입니다:\n"
            f"{json.dumps(candidates, ensure_ascii=False, indent=2)}\n\n"
            "DRY·동시성·보안·테스트 통과·유지보수성을 기준으로 단 1개의 승자 인덱스(0-based)와 이유, 통합 지침을 선정하세요.",
            schema=WINNER_SCHEMA,
        )
        idx = max(0, min(len(candidates) - 1, winner_decision["winner_index"]))
        impl_result = candidates[idx]
        state["phases"]["winner_decision"] = winner_decision
        log(f"Fan-Out winner: Candidate #{idx + 1} — {winner_decision['rationale_ko']}")

    state["phases"]["impl_result"] = impl_result
    save_checkpoint(state)

# ---------------------------------------------------------------------------
# Phase 5: Parallel Verification Gate (QA + Read-Only Verifier + Read-Only Security)
# ---------------------------------------------------------------------------
if not PLAN_ONLY and not gate_results:
    phase("5. 통합 검증 게이트 (QA + 검증 + 보안 병렬)")
    snap_gate = snapshot_workspace()
    gate_results = await parallel(
        ["qa", "verifier", "security"],
        lambda role_id: run_with_decision_gate(
            role_id,
            (
                f"개발자 산출물:\n{json.dumps(impl_result, ensure_ascii=False, indent=2)}\n\n"
                f"사전 요구사항:\n{json.dumps(pre_reviews, ensure_ascii=False, indent=2)}\n\n"
                "각자 권한 범위 내에서 실제 커맨드/코드 대조를 통해 통과 여부를 판정하세요. "
                "(최종 검증 게이트 단계이므로 qa·verifier·security 모두 엄격한 읽기 전용입니다.)"
            ),
            AUDIT_SCHEMA,
            f"Gate: {BUILD_AGENTS[role_id]['name']}",
        ),
    )
    assert_read_only(snap_gate, "Phase 5 Parallel Verification Gate")
    state["phases"]["gate_results"] = gate_results
    save_checkpoint(state)

# ---------------------------------------------------------------------------
# Phase 6: Hermes PAO-Safe Post-Run Reflection (Candidate-Only, Strict Read-Only)
# ---------------------------------------------------------------------------
if "reflection" not in state["phases"]:
    phase("6. 작업 종료 성찰 후보 추출 (Candidate-Only Reflector, 읽기 전용)")
    snap_ref = snapshot_workspace()
    reflection = await agent(
        prompt=(
            f"{build_role_preamble('reflector')}\n\n"
            f"이번 실행 요약:\n"
            f"- plan: {json.dumps(plan, ensure_ascii=False)}\n"
            f"- gates: {json.dumps(state['gates'], ensure_ascii=False)}\n"
            f"- impl: {json.dumps(impl_result, ensure_ascii=False)}\n"
            f"- final_gates: {json.dumps(gate_results, ensure_ascii=False)}\n\n"
            "반복 실수나 개선 가치가 큰 항목만 Candidate JSON으로 추출하세요. 파일은 절대 수정하지 마세요."
        ),
        schema=REFLECTION_SCHEMA,
        role=BUILD_AGENTS["reflector"]["name"],
        model=resolve_model("reflector"),
    )
    assert_read_only(snap_ref, "Phase 6 Candidate-Only Reflection")
    state["phases"]["reflection"] = reflection
    save_checkpoint(state)
else:
    reflection = state["phases"]["reflection"]

# ---------------------------------------------------------------------------
# Phase 7: PM Final Summary & Doc Update
# ---------------------------------------------------------------------------
phase("7. PM 문서 갱신 및 최종 요약")
final_report = await pm(
    f"""지금까지의 산출물을 취합하여 한국어 최종 요약 보고서를 작성하세요.
- run_id: {RUN_ID} (checkpoint: {CHECKPOINT_FILE})
- worktree: {json.dumps(worktree_info, ensure_ascii=False)}
- plan_only: {PLAN_ONLY}, fan_out: {FAN_OUT}
- 할당 범위 TODO: {json.dumps(plan['tasks'], ensure_ascii=False)}
- DecisionGate 내역: {json.dumps(state['gates'], ensure_ascii=False)}
- Fan-Out 승자 선정: {json.dumps(winner_decision, ensure_ascii=False)}
- 구현 결과: {json.dumps(impl_result, ensure_ascii=False)}
- 최종 게이트: {json.dumps(gate_results, ensure_ascii=False)}
- 성찰 후보(미적용, Holdout+Owner 승인 대기): {json.dumps(reflection, ensure_ascii=False)}

plan_only가 false이고 모든 게이트가 pass라면 필요한 문서(`docs/ROADMAP.md`, `docs/DECISIONS.md` 등)를 갱신하세요.
변경 파일, 실행한 테스트, 실패/미검증 사항, Reflection 후보를 명확히 보고하세요.""",
    schema={"type": "string"},
)

# ---------------------------------------------------------------------------
# Phase 8: Standard Git PR Draft / Creation (변경내용 / ego-browser AS-IS→TO-BE / 이슈 / 고민한 점)
# ---------------------------------------------------------------------------
phase("8. Git PR 본문 조립 (변경내용 · ego-browser AS-IS→TO-BE · 이슈 · 고민한 점)")
pr_spec = await pm(
    f"""이번 작업 결과를 바탕으로 Git PR 제목과 본문 4개 필수 섹션을 작성하세요.
- 목표: {GOAL}
- 워크트리/브랜치: {json.dumps(worktree_info, ensure_ascii=False)}
- UI 스크린샷 필요 여부: {plan.get('needs_ui_screenshot', False)}
- 구현 결과: {json.dumps(impl_result, ensure_ascii=False)}
- DecisionGate 내역: {json.dumps(state['gates'], ensure_ascii=False)}
- Fan-Out 승자 근거: {json.dumps(winner_decision, ensure_ascii=False)}
- 최종 게이트: {json.dumps(gate_results, ensure_ascii=False)}
- 성찰 후보: {json.dumps(reflection, ensure_ascii=False)}

필수 섹션:
1. `changes_md`: 변경 내용 (핵심 요약, 변경 파일, 적용 디자인 패턴, 실측 검증 결과)
2. `screenshots_as_is_to_be_md`: 스크린샷 (`ego-browser` — AS-IS → TO-BE / TODO). UI/웹 변경이 있으면 AS-IS/TO-BE 캡처 경로 및 확인 포인트를 표로 정리하고, 미캡처 시 TODO 체크박스를 남기세요. UI 무변경 작업이면 사유와 함께 `해당 없음`을 명시하세요.
3. `issues_md`: 이슈 (발견/해결한 이슈, DecisionGate 해결 내역, 잔여·미검증 리스크)
4. `considerations_md`: 고민한 점 (트레이드오프, 대안 비교, 아키텍처 결정 근거, 성찰 후보)""",
    schema=PR_BODY_SCHEMA,
)

pr_markdown = (
    f"## 변경 내용\n\n{pr_spec['changes_md']}\n\n"
    f"## 스크린샷 (ego-browser: AS-IS → TO-BE / TODO)\n\n{pr_spec['screenshots_as_is_to_be_md']}\n\n"
    f"## 이슈\n\n{pr_spec['issues_md']}\n\n"
    f"## 고민한 점\n\n{pr_spec['considerations_md']}\n"
)
pr_body_file = CHECKPOINT_DIR / f"{RUN_ID}-pr-body.md"
pr_body_file.write_text(pr_markdown, encoding="utf-8")
state["phases"]["pr"] = {"title": pr_spec["pr_title"], "body_file": str(pr_body_file), "created": False}

all_gates_pass = bool(gate_results) and all(g.get("status") == "pass" for g in gate_results)
if AUTO_PR and not PLAN_ONLY and all_gates_pass and worktree_info:
    res_pr = subprocess.run(
        [
            "gh",
            "pr",
            "create",
            "--head",
            worktree_info["branch"],
            "--title",
            pr_spec["pr_title"],
            "--body-file",
            str(pr_body_file),
        ],
        cwd=worktree_info["path"],
        capture_output=True,
        text=True,
    )
    if res_pr.returncode == 0:
        state["phases"]["pr"]["created"] = True
        state["phases"]["pr"]["url"] = res_pr.stdout.strip()
        log("PR created:", res_pr.stdout.strip())
    else:
        log("PR creation skipped/failed (draft saved):", res_pr.stderr.strip())
else:
    log(f"PR body draft saved at {pr_body_file} (set auto_pr=True after push/approval to auto-create)")

state["status"] = "completed"
save_checkpoint(state)
del pm

print(final_report)
print(f"\n---\nPR Draft ({pr_spec['pr_title']}): {pr_body_file}\n")
print(pr_markdown)
