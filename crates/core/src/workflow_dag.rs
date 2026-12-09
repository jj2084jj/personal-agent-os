//! Workflow DAG validation (Kahn topological sort) and identifier/model sanitizers.

use pao_protocol::WorkflowSpec;

pub const MAX_STEPS: usize = 20;

/// Validates an (untrusted) workflow and returns step indices in a topological order.
pub fn validate_workflow(w: &WorkflowSpec) -> Result<Vec<usize>, String> {
    if w.steps.is_empty() || w.steps.len() > MAX_STEPS {
        return Err(format!("a workflow needs 1..={MAX_STEPS} steps"));
    }
    if !(1..=4).contains(&w.max_parallel) {
        return Err("max_parallel must be 1..=4".into());
    }
    if w.budget_usd.is_some_and(|b| !(b > 0.0 && b.is_finite())) {
        return Err("budget_usd must be positive".into());
    }
    let index: std::collections::HashMap<&str, usize> =
        w.steps.iter().enumerate().map(|(i, s)| (s.id.as_str(), i)).collect();
    if index.len() != w.steps.len() {
        return Err("step ids must be unique".into());
    }
    for s in &w.steps {
        if !is_valid_slug(&s.id, 32) {
            return Err(format!("bad step id {:?} (a-z, 0-9, -; max 32)", s.id));
        }
        if s.prompt.trim().is_empty() || s.prompt.len() > 8000 {
            return Err(format!("step {}: prompt must be 1..8000 bytes", s.id));
        }
        if s.timeout_secs.is_some_and(|t| t == 0 || t > 6 * 3600) {
            return Err(format!("step {}: timeout_secs must be 1..=21600", s.id));
        }
        for d in &s.depends_on {
            if !index.contains_key(d.as_str()) || d == &s.id {
                return Err(format!("step {}: bad dependency {d:?}", s.id));
            }
        }
    }
    // Kahn's algorithm; anything left over is on a cycle.
    let mut indegree: Vec<usize> = w.steps.iter().map(|s| s.depends_on.len()).collect();
    let mut ready: Vec<usize> = (0..w.steps.len()).filter(|i| indegree[*i] == 0).collect();
    let mut order = vec![];
    while let Some(i) = ready.pop() {
        order.push(i);
        for (j, s) in w.steps.iter().enumerate() {
            if s.depends_on.iter().any(|d| index[d.as_str()] == i) {
                indegree[j] -= 1;
                if indegree[j] == 0 {
                    ready.push(j);
                }
            }
        }
    }
    if order.len() != w.steps.len() {
        return Err("dependency cycle".into());
    }
    Ok(order)
}

/// Lower-case ASCII slug (`[a-z0-9-]+`) bounded by `max_len`.
pub fn is_valid_slug(id: &str, max_len: usize) -> bool {
    !id.is_empty()
        && id.len() <= max_len
        && id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// Safe CLI model argument: non-empty, no leading `-` (option injection), ASCII safe set, max 100 chars.
pub fn is_valid_model_name(model: &str) -> bool {
    !model.starts_with('-')
        && !model.is_empty()
        && model.len() <= 100
        && model.chars().all(|c| c.is_ascii_alphanumeric() || "._:-[]".contains(c))
}
