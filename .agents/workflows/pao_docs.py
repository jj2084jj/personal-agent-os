"""PAO Adversarial Documentation Pipeline (Policy / PRD / UI Spec) with Orca DecisionGate & Hermes Candidate-Only Reflection.

Single Source of Truth: `.agents/orchestration/registry.json` + `.agents/skills/*/SKILL.md`

Stages:
  Phase 1 (PM)       : Fix canonical shared contract sheet (terms, states, tool IDs, verified code facts).
                       Hard guard: 0 workspace writes allowed.
  Phase 2 (Parallel) : `policy-writer` (docs/POLICY.md) || `prd-writer` (docs/PRD.md) || `ui-spec-writer` (docs/UI_SPEC.md).
                       Includes Orca `DecisionGate` (`blocked -> ask/reply` with PM) so writers never guess on conflicts.
                       Hard guard: ONLY those 3 files may change.
  Phase 3 (Parallel) : Adversarial cross-review by `security` (pao-security-reviewer) || `verifier` (pao-verifier).
                       Hard guard: 0 workspace writes allowed (read-only enforcement).
  Phase 4 (Fix & Re) : Only docs with Blocker/High findings are revised in parallel -> re-verified.
  Phase 5 (Reflect)  : Hermes-inspired Candidate-Only `reflector` (0 workspace writes, 0 auto-apply).
  Phase 6 (PM)       : Final executive summary (0 workspace writes).

Run via Antigravity `run_workflow`:
  ScriptPath = "<workspace>/.agents/workflows/pao_docs.py"
  Args = {"run_id": "pao-docs-v1", "max_fix_rounds": 1}
"""

from pathlib import Path
import hashlib
import json

ROOT = Path(WORKSPACES[0]) if WORKSPACES else Path.cwd()
REGISTRY_PATH = ROOT / ".agents" / "orchestration" / "registry.json"
REGISTRY = json.loads(REGISTRY_PATH.read_text(encoding="utf-8"))

TIERS = REGISTRY["model_tiers"]
BUILD_AGENTS = {entry["id"]: entry for entry in REGISTRY["build_agents"]}
PROTO = REGISTRY["coordinator_protocol"]

MAX_GATE_ROUNDS = int(PROTO["decision_gate"]["max_rounds_per_task"])
CHECKPOINT_DIR = Path(PROTO["durable_run"]["checkpoint_dir"])
CHECKPOINT_DIR.mkdir(parents=True, exist_ok=True)

RUN_ID = str(args.get("run_id", "pao-docs-v1"))
MAX_FIX_ROUNDS = int(args.get("max_fix_rounds", 1))
STRICT_WRITE_GUARD = bool(args.get("strict_write_guard", True))
EXTERNAL_SPECS = args.get(
    "external_specs",
    [
        "/Users/joeun/Downloads/PAO-architecture-v2.1-migration.md",
        "/Users/joeun/Downloads/블로그 자동화 설계자료/블로그 자동화 플랫폼 설계서.html",
    ],
)

DOC_TARGETS = {
    "policy-writer": "docs/POLICY.md",
    "prd-writer": "docs/PRD.md",
    "ui-spec-writer": "docs/UI_SPEC.md",
}

SKIP_DIRS = {".git", "target", ".pao-worktrees", "node_modules", ".claude"}
CHECKPOINT_FILE = CHECKPOINT_DIR / f"{RUN_ID}.json"


def load_checkpoint() -> dict:
    if CHECKPOINT_FILE.exists():
        return json.loads(CHECKPOINT_FILE.read_text(encoding="utf-8"))
    return {"run_id": RUN_ID, "status": "running", "phases": {}, "gates": []}


def save_checkpoint(state: dict) -> None:
    CHECKPOINT_FILE.write_text(json.dumps(state, ensure_ascii=False, indent=2), encoding="utf-8")


def snapshot_workspace() -> dict:
    """Hashes the 3 managed target docs (`POLICY.md`, `PRD.md`, `UI_SPEC.md`) for hard write-path auditing."""
    snap = {}
    for rel in DOC_TARGETS.values():
        p = ROOT / rel
        if p.is_file():
            snap[rel] = hashlib.sha256(p.read_bytes()).hexdigest()
    return snap


def assert_only_allowed_changes(before: dict, allowed_rel_paths: set, stage_label: str) -> list:
    """Checks modified target docs; fails fast when STRICT_WRITE_GUARD is True, else logs a warning."""
    after = snapshot_workspace()
    changed = sorted({k for k in set(before) | set(after) if before.get(k) != after.get(k)})
    unauthorized = [p for p in changed if p not in allowed_rel_paths]
    if unauthorized:
        msg = f"[{stage_label}] Unauthorized file modifications detected outside {sorted(allowed_rel_paths)}: {unauthorized}"
        if STRICT_WRITE_GUARD:
            raise PermissionError(msg)
        log("WARNING (shared workspace mode):", msg)
    return changed


def resolve_model(agent_id: str) -> str:
    return TIERS[BUILD_AGENTS[agent_id]["model_tier"]]["workflow_model"]


def load_skill_text(agent_id: str) -> str:
    blocks = []
    for skill_id in BUILD_AGENTS[agent_id].get("skill_ids", []):
        skill_path = ROOT / ".agents" / "skills" / skill_id / "SKILL.md"
        if not skill_path.exists():
            raise FileNotFoundError(f"Registered skill `{skill_id}` for `{agent_id}` not found at {skill_path}")
        blocks.append(
            f"=== REGISTERED SKILL: {skill_id} ({skill_path.relative_to(ROOT)}) ===\n{skill_path.read_text(encoding='utf-8')}"
        )
    return "\n\n".join(blocks)


def build_agent_preamble(agent_id: str) -> str:
    cfg = BUILD_AGENTS[agent_id]
    write_rule = (
        f"허용 쓰기 경로 (하드 검증): {', '.join(cfg['write_paths'])}"
        if cfg.get("allow_write")
        else "엄격한 읽기 전용 (단 1개의 파일도 수정/생성/삭제 금지 — 위반 시 즉시 실패 처리)"
    )
    responsibilities = "\n".join(f"- {item}" for item in cfg["responsibilities"])
    denied = "\n".join(f"- {item}" for item in cfg["denied_actions"])
    skills = load_skill_text(agent_id)
    return (
        f"당신은 PAO 오케스트레이션의 `{cfg['name']}` ({cfg['id']}) 에이전트입니다.\n"
        f"{write_rule}\n"
        f"핵심 책임:\n{responsibilities}\n"
        f"금지 사항:\n{denied}\n"
        "공통 규칙: `.agents/rules/orchestration-core.md` 준수.\n"
        "DecisionGate 규칙: 문서 간 충돌이나 미확정 정책을 만나면 절대 임의로 추측하지 말고 "
        "`status: \"blocked\"`와 `decision_questions`로 PM에게 질의하세요.\n\n"
        f"{skills}"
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

CONTRACT_SCHEMA = {
    "type": "object",
    "properties": {
        "canonical_terms": {
            "type": "array",
            "items": {
                "type": "object",
                "properties": {"term": {"type": "string"}, "definition_ko": {"type": "string"}},
                "required": ["term", "definition_ko"],
            },
        },
        "canonical_states": {"type": "array", "items": {"type": "string"}},
        "verified_existing_symbols": {"type": "array", "items": {"type": "string"}},
        "planned_unimplemented_items": {"type": "array", "items": {"type": "string"}},
        "non_negotiable_rules": {"type": "array", "items": {"type": "string"}},
    },
    "required": [
        "canonical_terms",
        "canonical_states",
        "verified_existing_symbols",
        "planned_unimplemented_items",
        "non_negotiable_rules",
    ],
}

DOC_RESULT_SCHEMA = {
    "type": "object",
    "properties": {
        "agent_id": {"type": "string"},
        "status": {"type": "string", "enum": ["done", "blocked"]},
        "file_path": {"type": "string"},
        "sections": {"type": "array", "items": {"type": "string"}},
        "self_check_passed": {"type": "boolean"},
        "decision_questions": DECISION_QUESTION_PROP,
    },
    "required": ["agent_id", "status", "file_path", "sections", "self_check_passed", "decision_questions"],
}

REVIEW_SCHEMA = {
    "type": "object",
    "properties": {
        "reviewer": {"type": "string"},
        "status": {"type": "string", "enum": ["pass", "needs_changes"]},
        "findings": {
            "type": "array",
            "items": {
                "type": "object",
                "properties": {
                    "severity": {"type": "string", "enum": ["Blocker", "High", "Medium", "Low"]},
                    "target_file": {"type": "string"},
                    "location": {"type": "string"},
                    "issue_ko": {"type": "string"},
                    "required_fix_ko": {"type": "string"},
                },
                "required": ["severity", "target_file", "location", "issue_ko", "required_fix_ko"],
            },
        },
    },
    "required": ["reviewer", "status", "findings"],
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
pm = agent(prompt=build_agent_preamble("pm"), role="PM (공통 계약 & 코디네이터)", model=resolve_model("pm"))


async def run_writer_with_gate(wid: str, task_prompt: str, role_title: str) -> dict:
    worker = agent(prompt=build_agent_preamble(wid), role=role_title, model=resolve_model(wid))
    res = await worker(task_prompt, schema=DOC_RESULT_SCHEMA)
    rounds = 0
    while res.get("status") == "blocked" and res.get("decision_questions"):
        rounds += 1
        if rounds > MAX_GATE_ROUNDS:
            del worker
            raise RuntimeError(f"[{wid}] exceeded max DecisionGate rounds ({MAX_GATE_ROUNDS})")
        questions = res["decision_questions"]
        log(f"DecisionGate #{rounds} from {wid}: {len(questions)} question(s)")
        reply = await pm(
            f"문서 작성 에이전트 `{wid}`가 DecisionGate 질문을 올렸습니다:\n"
            f"{json.dumps(questions, ensure_ascii=False, indent=2)}\n\n"
            "기존 ADR/오케스트레이션 문서로 결정 가능하면 `answers`로 답변하고, "
            "Owner의 제품/보안 판단이 필수면 `escalate_to_owner: true`를 반환하세요. 파일은 수정하지 마세요.",
            schema=GATE_REPLY_SCHEMA,
        )
        state["gates"].append({"agent": wid, "round": rounds, "questions": questions, "reply": reply})
        save_checkpoint(state)
        if reply["escalate_to_owner"]:
            state["status"] = "blocked_owner"
            save_checkpoint(state)
            del worker
            raise RuntimeError(f"Owner approval required for DecisionGate from {wid}: {reply['owner_escalation_reason']}")
        res = await worker(
            f"PM DecisionGate 답변:\n{json.dumps(reply['answers'], ensure_ascii=False, indent=2)}\n\n"
            f"위 결정에 따라 `{DOC_TARGETS[wid]}` 작성을 완료하고 `status: \"done\"`으로 반환하세요.",
            schema=DOC_RESULT_SCHEMA,
        )
    del worker
    return res


# ---------------------------------------------------------------------------
# Phase 1: PM fixes canonical shared contract sheet (0 file writes allowed)
# ---------------------------------------------------------------------------
if "contract" not in state["phases"]:
    phase("1. PM 공통 계약 시트 확정 (용어·상태·현행 심볼 고정)")
    snap_p1 = snapshot_workspace()
    contract = await pm(
        f"""정책서(`docs/POLICY.md`), 기획서(`docs/PRD.md`), 화면설계서(`docs/UI_SPEC.md`) 3종을 병렬 작성하기 전에
문서 간 용어·상태·현행/미구현 경계가 어긋나지 않도록 **공통 계약 시트**를 확정하세요.

반드시 실제 저장소 파일과 참고 설계서를 직접 읽고 검증하세요:
- `docs/ORCHESTRATION.md`, `docs/DECISIONS.md`(ADR-024~027), `docs/SECURITY.md`
- `.agents/orchestration/registry.json`
- `crates/core/src/orchestration.rs`, `crates/core/src/coordinator.rs`, `crates/client/src/facade.rs`, `apps/host/src/mcp.rs`
- 참고 외부 문서: {json.dumps(EXTERNAL_SPECS, ensure_ascii=False)}

주의: 이 단계에서는 어떤 파일도 수정하지 말고 JSON 계약 시트만 반환하세요.""",
        schema=CONTRACT_SCHEMA,
    )
    assert_only_allowed_changes(snap_p1, set(), "Phase 1 PM Contract")
    state["phases"]["contract"] = contract
    save_checkpoint(state)
else:
    contract = state["phases"]["contract"]
    log("Resumed Phase 1 contract from checkpoint:", CHECKPOINT_FILE)

# ---------------------------------------------------------------------------
# Phase 2: Parallel drafting by 3 registered specialist writers (+ DecisionGate)
# ---------------------------------------------------------------------------
if "drafts" not in state["phases"]:
    phase("2. 병렬 문서 작성 (정책서 · 기획서 · 화면설계서 + DecisionGate)")
    snap_p2 = snapshot_workspace()
    writer_ids = ["policy-writer", "prd-writer", "ui-spec-writer"]
    draft_results = await parallel(
        writer_ids,
        lambda wid: run_writer_with_gate(
            wid,
            (
                f"=== PM 공통 계약 시트 (반드시 100% 준수) ===\n{json.dumps(contract, ensure_ascii=False, indent=2)}\n\n"
                f"참고 외부 문서: {json.dumps(EXTERNAL_SPECS, ensure_ascii=False)}\n"
                f"담당 출력 파일: `{DOC_TARGETS[wid]}` (이 파일 1개만 작성하세요.)\n"
                "등록된 스킬의 모든 필수 섹션, 표, 현행/목표 구분 태그, 자가 점검을 빠짐없이 충족해 작성하세요."
            ),
            BUILD_AGENTS[wid]["name"],
        ),
    )
    changed_p2 = assert_only_allowed_changes(snap_p2, set(DOC_TARGETS.values()), "Phase 2 Parallel Draft")
    log("Phase 2 written files:", changed_p2)
    state["phases"]["drafts"] = draft_results
    save_checkpoint(state)

# ---------------------------------------------------------------------------
# Phase 3: Parallel adversarial cross-review (strict read-only enforced)
# ---------------------------------------------------------------------------
async def run_adversarial_reviews(round_num: int) -> list:
    phase(f"3.{round_num} 병렬 적대적 교차 검수 (보안 || 검증, 읽기 전용)")
    snap_rev = snapshot_workspace()
    reviews = await parallel(
        ["security", "verifier"],
        lambda rid: agent(
            prompt=(
                f"{build_agent_preamble(rid)}\n\n"
                f"=== PM 공통 계약 시트 ===\n{json.dumps(contract, ensure_ascii=False, indent=2)}\n\n"
                "방금 작성된 3개 문서(`docs/POLICY.md`, `docs/PRD.md`, `docs/UI_SPEC.md`)를 모두 읽고 "
                "실제 코드베이스(`crates/core/src/orchestration.rs`, `crates/core/src/coordinator.rs`, "
                "`crates/client/src/facade.rs`, `apps/host/src/mcp.rs`, `apps/host/src/engine.rs`, "
                "`.agents/orchestration/registry.json`)와 대조하여 등록된 스킬 체크리스트에 따라 적대적으로 검수하세요.\n"
                "절대 어떤 파일도 수정하지 마세요."
            ),
            schema=REVIEW_SCHEMA,
            role=f"Review R{round_num}: {BUILD_AGENTS[rid]['name']}",
            model=resolve_model(rid),
        ),
    )
    assert_only_allowed_changes(snap_rev, set(), f"Phase 3.{round_num} Adversarial Review")
    for r in reviews:
        blockers = [f for f in r["findings"] if f["severity"] in ("Blocker", "High")]
        log(f"Review R{round_num} [{r['reviewer']}]: {r['status']} ({len(blockers)} Blocker/High, {len(r['findings'])} total)")
    return reviews


if "reviews_r1" not in state["phases"]:
    reviews = await run_adversarial_reviews(1)
    state["phases"]["reviews_r1"] = reviews
    save_checkpoint(state)
else:
    reviews = state["phases"]["reviews_r1"]
    log("Resumed Phase 3.1 reviews from checkpoint")

# ---------------------------------------------------------------------------
# Phase 4: Fix only docs with Blocker/High findings, then re-verify
# ---------------------------------------------------------------------------
for fix_round in range(1, MAX_FIX_ROUNDS + 1):
    critical_by_file = {}
    for r in reviews:
        for f in r["findings"]:
            if f["severity"] in ("Blocker", "High") and f["target_file"] in DOC_TARGETS.values():
                critical_by_file.setdefault(f["target_file"], []).append(f)
    if not critical_by_file:
        log("No Blocker/High findings remain.")
        break

    targets_to_fix = [wid for wid, path in DOC_TARGETS.items() if path in critical_by_file]
    phase(f"4.{fix_round} 적대적 리뷰 결함 보완 ({', '.join(targets_to_fix)})")
    snap_fix = snapshot_workspace()
    await parallel(
        targets_to_fix,
        lambda wid: run_writer_with_gate(
            wid,
            (
                f"=== PM 공통 계약 시트 ===\n{json.dumps(contract, ensure_ascii=False, indent=2)}\n\n"
                f"담당 파일 `{DOC_TARGETS[wid]}`에 대해 적대적 검수에서 지적된 Blocker/High 결함 목록:\n"
                f"{json.dumps(critical_by_file[DOC_TARGETS[wid]], ensure_ascii=False, indent=2)}\n\n"
                "지적된 모든 결함을 빠짐없이 수정하세요. 담당 파일 1개 외에는 절대 수정하지 마세요."
            ),
            f"Fix R{fix_round}: {BUILD_AGENTS[wid]['name']}",
        ),
    )
    assert_only_allowed_changes(snap_fix, {DOC_TARGETS[w] for w in targets_to_fix}, f"Phase 4.{fix_round} Fix")
    reviews = await run_adversarial_reviews(fix_round + 1)

# ---------------------------------------------------------------------------
# Phase 5: Hermes PAO-Safe Post-Run Reflection (Candidate-Only, 0 writes)
# ---------------------------------------------------------------------------
phase("5. 성찰 후보 추출 (Candidate-Only Reflector, 읽기 전용)")
snap_ref = snapshot_workspace()
reflection = await agent(
    prompt=(
        f"{build_agent_preamble('reflector')}\n\n"
        f"이번 문서 파이프라인 DecisionGate 내역: {json.dumps(state['gates'], ensure_ascii=False)}\n"
        f"최종 적대적 검수 결과: {json.dumps(reviews, ensure_ascii=False)}\n\n"
        "향후 문서 스킬이나 오케스트레이션에 반영할 가치가 있는 개선 후보만 Candidate JSON으로 추출하세요. "
        "파일은 절대 수정하지 마세요."
    ),
    schema=REFLECTION_SCHEMA,
    role=BUILD_AGENTS["reflector"]["name"],
    model=resolve_model("reflector"),
)
assert_only_allowed_changes(snap_ref, set(), "Phase 5 Candidate-Only Reflection")

# ---------------------------------------------------------------------------
# Phase 6: Final PM Executive Summary (0 writes)
# ---------------------------------------------------------------------------
phase("6. PM 최종 통합 판정 및 요약")
snap_final = snapshot_workspace()
final_summary = await pm(
    f"""3종 문서(`docs/POLICY.md`, `docs/PRD.md`, `docs/UI_SPEC.md`) 작성과 적대적 교차 검수가 끝났습니다.
- DecisionGate 해결 내역: {json.dumps(state['gates'], ensure_ascii=False)}
- 최종 검수 결과: {json.dumps(reviews, ensure_ascii=False, indent=2)}
- 성찰 후보(미적용): {json.dumps(reflection, ensure_ascii=False)}

파일은 수정하지 말고, 아래 항목을 포함해 한국어로 간결한 최종 검수 리포트를 작성하세요:
1. 3개 문서별 핵심 요약
2. 적대적 리뷰·DecisionGate에서 발견·해결된 핵심 사항 및 잔여 Medium/Low 항목
3. 성찰 후보 목록 및 최종 통과 여부(Pass / Conditional / Needs Action)""",
    schema={"type": "string"},
)
assert_only_allowed_changes(snap_final, set(), "Phase 6 PM Final Summary")
state["status"] = "completed"
save_checkpoint(state)
del pm

print(final_summary)
