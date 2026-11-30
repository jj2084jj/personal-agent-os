//! Built-in skills, compiled in from `skills/` (generated list; keep in sync with the directory).

pub const BUILTIN: &[(&str, &str)] = &[
    (
        include_str!("../../../skills/adversarial-review/skill.toml"),
        include_str!("../../../skills/adversarial-review/SKILL.md"),
    ),
    (
        include_str!("../../../skills/authentication/skill.toml"),
        include_str!("../../../skills/authentication/SKILL.md"),
    ),
    (
        include_str!("../../../skills/browser-automation/skill.toml"),
        include_str!("../../../skills/browser-automation/SKILL.md"),
    ),
    (include_str!("../../../skills/code-review/skill.toml"), include_str!("../../../skills/code-review/SKILL.md")),
    (
        include_str!("../../../skills/context-management/skill.toml"),
        include_str!("../../../skills/context-management/SKILL.md"),
    ),
    (include_str!("../../../skills/debugging/skill.toml"), include_str!("../../../skills/debugging/SKILL.md")),
    (include_str!("../../../skills/documentation/skill.toml"), include_str!("../../../skills/documentation/SKILL.md")),
    (
        include_str!("../../../skills/error-recovery/skill.toml"),
        include_str!("../../../skills/error-recovery/SKILL.md"),
    ),
    (
        include_str!("../../../skills/file-management/skill.toml"),
        include_str!("../../../skills/file-management/SKILL.md"),
    ),
    (
        include_str!("../../../skills/git-management/skill.toml"),
        include_str!("../../../skills/git-management/SKILL.md"),
    ),
    (
        include_str!("../../../skills/memory-management/skill.toml"),
        include_str!("../../../skills/memory-management/SKILL.md"),
    ),
    (include_str!("../../../skills/planning/skill.toml"), include_str!("../../../skills/planning/SKILL.md")),
    (include_str!("../../../skills/reasoning/skill.toml"), include_str!("../../../skills/reasoning/SKILL.md")),
    (include_str!("../../../skills/research/skill.toml"), include_str!("../../../skills/research/SKILL.md")),
    (
        include_str!("../../../skills/terminal-execution/skill.toml"),
        include_str!("../../../skills/terminal-execution/SKILL.md"),
    ),
    (include_str!("../../../skills/testing/skill.toml"), include_str!("../../../skills/testing/SKILL.md")),
    (include_str!("../../../skills/user-approval/skill.toml"), include_str!("../../../skills/user-approval/SKILL.md")),
    (include_str!("../../../skills/verification/skill.toml"), include_str!("../../../skills/verification/SKILL.md")),
];
