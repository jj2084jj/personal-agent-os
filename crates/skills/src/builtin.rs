//! Built-in skills, compiled in from `skills/` (generated list; keep in sync with the directory).

pub const BUILTIN: &[(&str, &str)] = &[
    (
        include_str!("../../../skills/blog-evaluator/skill.toml"),
        include_str!("../../../skills/blog-evaluator/SKILL.md"),
    ),
    (include_str!("../../../skills/blog-pm/skill.toml"), include_str!("../../../skills/blog-pm/SKILL.md")),
    (include_str!("../../../skills/blog-writer/skill.toml"), include_str!("../../../skills/blog-writer/SKILL.md")),
    (
        include_str!("../../../skills/browser-operator/skill.toml"),
        include_str!("../../../skills/browser-operator/SKILL.md"),
    ),
    (
        include_str!("../../../skills/image-inspector/skill.toml"),
        include_str!("../../../skills/image-inspector/SKILL.md"),
    ),
    (include_str!("../../../skills/naver-blog/skill.toml"), include_str!("../../../skills/naver-blog/SKILL.md")),
    (include_str!("../../../skills/tistory-blog/skill.toml"), include_str!("../../../skills/tistory-blog/SKILL.md")),
];
