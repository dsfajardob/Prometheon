//! Prompt history (FTR-PROMPTVER): a definition's edit history reduced to the versions where one
//! prompt changed. The history itself is the one version store of FTR-VERSIONS (D-087).

use flow_contracts::{EntityVersionSummary, PromptTarget, VersionDiffEntry};
use serde_json::{Map, Value};

use crate::version_diff::diff_definitions;

/// Returns a backtick fence strictly longer than any consecutive backtick run in `text`
/// (minimum length 3), so embedded outputs cannot break out of their fenced block.
pub(crate) fn backtick_fence(text: &str) -> String {
    let mut max_run = 0_usize;
    let mut cur = 0_usize;
    for ch in text.chars() {
        if ch == '`' {
            cur += 1;
            max_run = max_run.max(cur);
        } else {
            cur = 0;
        }
    }
    "`".repeat(max_run.max(2) + 1)
}

/// The text of `target` in one saved definition: an agent's prompt, or the task a flow node asks
/// of its agent (`agents[].overrides.main_prompt`). `None` when the definition has none.
#[must_use]
pub fn prompt_text<'a>(definition: &'a Value, target: &PromptTarget) -> Option<&'a str> {
    let agent_field = |key: &str| {
        definition
            .get(key)
            .or_else(|| definition.get("runtime")?.get(key))?
            .as_str()
    };
    match target {
        PromptTarget::AgentSystemPrompt { .. } => agent_field("system_prompt"),
        PromptTarget::AgentMainPrompt { .. } => agent_field("main_prompt"),
        PromptTarget::FlowNodeTask { node_id, .. } => definition
            .get("agents")?
            .as_array()?
            .iter()
            .find(|a| a.get("node_id").and_then(Value::as_str) == Some(node_id.as_str()))?
            .get("overrides")?
            .get("main_prompt")?
            .as_str(),
    }
}

/// Reduces a history (oldest first, each summary with its saved definition) to the versions where
/// `target`'s text changed, newest first, each carrying its change against the version before.
/// When older versions were pruned (the oldest kept is not revision 1), the oldest kept is only
/// the baseline: it did not introduce the prompt.
#[must_use]
pub fn prompt_history(
    versions: &[(EntityVersionSummary, &Value)],
    target: &PromptTarget,
) -> Vec<EntityVersionSummary> {
    let field = match target {
        PromptTarget::AgentSystemPrompt { .. } => "system_prompt".to_owned(),
        PromptTarget::AgentMainPrompt { .. } => "main_prompt".to_owned(),
        PromptTarget::FlowNodeTask { node_id, .. } => {
            format!("agents[{node_id}].overrides.main_prompt")
        }
    };
    let wrap = |text: Option<&str>| {
        Value::Object(Map::from_iter([(
            field.clone(),
            Value::from(text.unwrap_or_default()),
        )]))
    };
    let mut previous = None;
    let mut out = Vec::new();
    for (index, (summary, definition)) in versions.iter().enumerate() {
        let text = prompt_text(definition, target);
        if index == 0 && summary.revision > 1 {
            previous = text;
            continue;
        }
        let change = diff_definitions(&wrap(previous), &wrap(text))
            .into_iter()
            .next()
            .map(|entry| VersionDiffEntry {
                before: entry.before.filter(|t| !t.is_empty()),
                after: entry.after.filter(|t| !t.is_empty()),
                ..entry
            });
        if change.is_some() {
            out.push(EntityVersionSummary {
                prompt_change: change,
                ..summary.clone()
            });
        }
        previous = text;
    }
    out.reverse();
    out
}

#[cfg(test)]
mod tests {
    use flow_contracts::{AgentId, FlowId, NodeId};
    use serde_json::json;

    use super::*;

    fn summary(revision: u32) -> EntityVersionSummary {
        EntityVersionSummary {
            revision,
            saved_at_utc_ms: i64::from(revision),
            summary: String::new(),
            restored_from: None,
            origin: None,
            prompt_change: None,
        }
    }

    fn changes(
        first: u32,
        defs: &[Value],
        target: &PromptTarget,
    ) -> Vec<(u32, Option<String>, Option<String>)> {
        let versions: Vec<_> = defs
            .iter()
            .enumerate()
            .map(|(i, d)| (summary(u32::try_from(i).unwrap_or(0) + first), d))
            .collect();
        prompt_history(&versions, target)
            .into_iter()
            .map(|v| {
                let c = v.prompt_change.unwrap_or(VersionDiffEntry {
                    field: String::new(),
                    before: None,
                    after: None,
                });
                (v.revision, c.before, c.after)
            })
            .collect()
    }

    #[test]
    fn reduces_history_to_versions_where_the_target_changed() {
        let s = |t: Option<&str>| Some(t.unwrap_or_default().to_owned()).filter(|t| !t.is_empty());
        let agent = |sys: &str, model: &str| json!({"system_prompt": sys, "main_prompt": "m", "model": model});
        let flow = |task: Option<&str>, other: &str| {
            json!({"agents": [
                {"node_id": "n_other", "overrides": {"main_prompt": other}},
                {"node_id": "n_1", "overrides": task.map(|t| json!({"main_prompt": t}))},
            ]})
        };
        let agent_id = AgentId::new("agt_1");
        let node_task = PromptTarget::FlowNodeTask {
            flow_id: FlowId::new("flw_1"),
            node_id: NodeId::from("n_1"),
        };
        let cases = [
            (
                1,
                vec![
                    agent("a", "x"),
                    agent("a", "y"),
                    agent("b", "y"),
                    agent("b", "z"),
                ],
                PromptTarget::AgentSystemPrompt {
                    agent_id: agent_id.clone(),
                },
                vec![(3, s(Some("a")), s(Some("b"))), (1, None, s(Some("a")))],
            ),
            // Revisions 1 to 4 were pruned: revision 5 is only the baseline.
            (
                5,
                vec![agent("a", "x"), agent("a", "y"), agent("b", "y")],
                PromptTarget::AgentSystemPrompt {
                    agent_id: agent_id.clone(),
                },
                vec![(7, s(Some("a")), s(Some("b")))],
            ),
            (
                1,
                vec![agent("a", "x"), agent("b", "x")],
                PromptTarget::AgentMainPrompt { agent_id },
                vec![(1, None, s(Some("m")))],
            ),
            (
                1,
                vec![
                    flow(None, "o"),
                    flow(Some("t1"), "o"),
                    flow(Some("t1"), "o2"),
                    flow(None, "o2"),
                ],
                node_task,
                vec![(4, s(Some("t1")), None), (2, None, s(Some("t1")))],
            ),
        ];
        for (first, defs, target, want) in cases {
            assert_eq!(changes(first, &defs, &target), want, "{target:?}");
        }
    }
}
