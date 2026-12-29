//! How many tokens each source put into one invocation's prompts (SEEN): pure, no I/O.

use std::collections::{BTreeMap, HashMap};

use flow_contracts::{
    ComposedPromptBundle, ComposedPromptPart, PromptPartOrigin, PromptPartSourceCategory,
    PromptSection, PromptSourceShare, PromptTokenizer, RecordedPromptPart, TokenCountMethod,
};

use crate::{
    estimate_token_count,
    project_rules::{HANDED_BACK_SLOT, render_template_with_lookup},
};

/// The source of one part and its originating item. A plugin's part (its skill, or what its
/// context provider returned) has the source `<plugin>/<name>`, so its item is the plugin.
#[must_use]
pub fn categorize_prompt_part(
    part: &ComposedPromptPart,
) -> (PromptPartSourceCategory, Option<String>) {
    use PromptPartOrigin as O;
    use PromptPartSourceCategory as C;
    let source = part.source.clone();
    match part.origin {
        O::AgentSystem => (C::Agent, source),
        O::ProjectInstruction | O::ProjectFolders | O::ArtDirection => (C::Project, source),
        O::SkillsAndRules | O::LibrarySkills => (C::LibrarySkill, source),
        O::PluginSkill => (C::PluginSkill, plugin_of(source)),
        O::PinnedContext => (C::PinnedFile, source),
        O::PluginContext => (C::PluginContext, plugin_of(source)),
        O::MainTemplate => (C::Flow, source),
        O::HandoffBrief | O::PeerQuestion | O::HandedInput => (C::Handoff, source),
        O::CardContext => (C::Card, source),
        O::RuntimeFooter => (C::RuntimeContext, source),
    }
}

fn plugin_of(source: Option<String>) -> Option<String> {
    source.map(|s| s.split('/').next().unwrap_or_default().to_owned())
}

/// Every part of `bundle`, system parts first, with its tokens: counted by the tokenizer whose
/// id is `tokenizer_hint` (the model's, from its harness definition) when one is registered,
/// else estimated.
#[must_use]
pub fn measure_prompt_bundle(
    bundle: &ComposedPromptBundle,
    tokenizer_hint: Option<&str>,
    tokenizers: &[&dyn PromptTokenizer],
) -> Vec<RecordedPromptPart> {
    let tokenizer = tokenizer_hint.and_then(|id| tokenizers.iter().find(|t| t.id() == id));
    let sections = [
        (PromptSection::System, &bundle.system_parts),
        (PromptSection::Main, &bundle.main_parts),
    ];
    sections
        .into_iter()
        .flat_map(|(section, parts)| parts.iter().map(move |part| (section, part)))
        .map(|(section, part)| {
            let (category, item) = categorize_prompt_part(part);
            let (tokens, method) = match tokenizer {
                Some(t) => (t.count_tokens(&part.content), TokenCountMethod::Counted),
                None => (
                    u64::try_from(estimate_token_count(&part.content)).unwrap_or(u64::MAX),
                    TokenCountMethod::Estimated,
                ),
            };
            RecordedPromptPart {
                section,
                origin: part.origin,
                category,
                item,
                tokens,
                method,
            }
        })
        .collect()
}

/// A node's main template as its CLI gets it, split for the record (SEEN): the template's own
/// words as one [`PromptPartOrigin::MainTemplate`] part, then one
/// [`PromptPartOrigin::HandedInput`] part per slot `handed` names (a loop's handed-back slot
/// always is), in the order the template names them, with the text the slot was filled with.
/// A slot `apart` names reads empty: its text is a part of its own already. Any other slot
/// reads its value from `vars`, the values the node's prompt is rendered with
/// ([`crate::project_rules::node_prompt_variables`] and the run's own), as
/// [`crate::project_rules::render_node_prompt`] renders them. A template that renders empty
/// sends the prompt input, which is then the one handed part. The parts' sources are left unset.
#[must_use]
pub fn split_main_template(
    template: &str,
    vars: &HashMap<&str, String>,
    handed: impl Fn(&str) -> bool,
    apart: impl Fn(&str) -> bool,
) -> Vec<ComposedPromptPart> {
    let first_round = (vars.get("iteration")).is_none_or(|i| i.parse::<u32>().unwrap_or(0) <= 1);
    let is_handed = |key: &str| key.starts_with(HANDED_BACK_SLOT) || handed(key);
    let mut slots: Vec<String> = Vec::new();
    let own = render_template_with_lookup(template, |key| {
        if is_handed(key) {
            slots.push(key.to_owned());
            Some("")
        } else if apart(key) || (first_round && key.starts_with(HANDED_BACK_SLOT)) {
            Some("")
        } else {
            vars.get(key).map(String::as_str)
        }
    });
    let own = own.trim_matches(['\r', '\n']);
    let part = |origin, source: Option<&str>, content: &str| ComposedPromptPart {
        origin,
        source: source.map(str::to_owned),
        content: content.to_owned(),
    };
    let mut parts: Vec<ComposedPromptPart> = Vec::new();
    if !own.trim().is_empty() {
        parts.push(part(PromptPartOrigin::MainTemplate, None, own));
    }
    for key in &slots {
        let shown = (first_round && key.starts_with(HANDED_BACK_SLOT))
            .then_some("")
            .or_else(|| vars.get(key.as_str()).map(String::as_str))
            .unwrap_or_default();
        if !shown.trim().is_empty() {
            parts.push(part(PromptPartOrigin::HandedInput, Some(key), shown));
        }
    }
    let input = flow_contracts::ports::HARNESS_IN_PROMPT;
    match vars.get(input).filter(|p| !p.trim().is_empty()) {
        Some(prompt) if parts.is_empty() => {
            vec![part(PromptPartOrigin::HandedInput, Some(input), prompt)]
        }
        Some(_) | None => parts,
    }
}

/// The parts summed by source and item, largest first; each share's percent of all the
/// tokens, 0 when there are none.
#[must_use]
pub fn aggregate_prompt_source_shares(parts: &[RecordedPromptPart]) -> Vec<PromptSourceShare> {
    let sums = parts.iter().map(|part| PromptSourceShare {
        category: part.category,
        item: part.item.clone(),
        tokens: part.tokens,
        parts: 1,
        percent: 0.0,
        estimated: part.method == TokenCountMethod::Estimated,
    });
    merge_prompt_source_shares(sums)
}

/// Sums that were made apart (one store's, or one part's each) merged by source and item,
/// largest first, each with its percent of all the tokens (0 when there are none).
#[must_use]
pub fn merge_prompt_source_shares(
    sums: impl IntoIterator<Item = PromptSourceShare>,
) -> Vec<PromptSourceShare> {
    let mut by_source: BTreeMap<(PromptPartSourceCategory, Option<String>), PromptSourceShare> =
        BTreeMap::new();
    for sum in sums {
        let share = by_source
            .entry((sum.category, sum.item.clone()))
            .or_insert_with(|| PromptSourceShare {
                tokens: 0,
                parts: 0,
                estimated: false,
                ..sum.clone()
            });
        share.tokens = share.tokens.saturating_add(sum.tokens);
        share.parts = share.parts.saturating_add(sum.parts);
        share.estimated |= sum.estimated;
    }
    let total: u64 = (by_source.values().map(|s| s.tokens)).fold(0, u64::saturating_add);
    let mut shares: Vec<PromptSourceShare> = by_source.into_values().collect();
    for share in &mut shares {
        #[allow(clippy::cast_precision_loss)]
        let percent = if total == 0 {
            0.0
        } else {
            share.tokens as f64 * 100.0 / total as f64
        };
        share.percent = percent;
    }
    shares.sort_by_key(|s| std::cmp::Reverse(s.tokens));
    shares
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Words;
    impl PromptTokenizer for Words {
        fn id(&self) -> &'static str {
            "words"
        }
        fn count_tokens(&self, text: &str) -> u64 {
            u64::try_from(text.split_whitespace().count()).unwrap_or(0)
        }
    }

    fn part(origin: PromptPartOrigin, source: Option<&str>, content: &str) -> ComposedPromptPart {
        ComposedPromptPart {
            origin,
            source: source.map(str::to_owned),
            content: content.to_owned(),
        }
    }

    #[test]
    fn each_origin_maps_to_its_source_and_plugin_parts_name_their_plugin() {
        use PromptPartOrigin as O;
        use PromptPartSourceCategory as C;
        let cases = [
            (part(O::AgentSystem, None, "x"), (C::Agent, None)),
            (part(O::ProjectFolders, None, "x"), (C::Project, None)),
            (
                part(O::SkillsAndRules, Some("Tests first"), "x"),
                (C::LibrarySkill, Some("Tests first")),
            ),
            (
                part(O::PluginSkill, Some("brain/Brain notes"), "x"),
                (C::PluginSkill, Some("brain")),
            ),
            (
                part(O::PinnedContext, Some("spec.md"), "x"),
                (C::PinnedFile, Some("spec.md")),
            ),
            (
                part(O::PluginContext, Some("brain/recall"), "x"),
                (C::PluginContext, Some("brain")),
            ),
            (part(O::MainTemplate, None, "x"), (C::Flow, None)),
            (part(O::PeerQuestion, None, "x"), (C::Handoff, None)),
            (part(O::CardContext, None, "x"), (C::Card, None)),
            (part(O::RuntimeFooter, None, "x"), (C::RuntimeContext, None)),
        ];
        for (p, (category, item)) in cases {
            assert_eq!(
                categorize_prompt_part(&p),
                (category, item.map(str::to_owned)),
                "{:?}",
                p.origin
            );
        }
    }

    #[test]
    fn a_registered_tokenizer_counts_and_without_one_the_parts_are_estimated() {
        let bundle = ComposedPromptBundle {
            system_parts: vec![part(PromptPartOrigin::AgentSystem, None, "one two three")],
            main_parts: vec![part(PromptPartOrigin::MainTemplate, None, "abcdefgh")],
            warnings: Vec::new(),
        };
        let words: &dyn PromptTokenizer = &Words;
        let counted = measure_prompt_bundle(&bundle, Some("words"), &[words]);
        let got: Vec<_> = counted
            .iter()
            .map(|p| (p.section, p.tokens, p.method))
            .collect();
        assert_eq!(
            got,
            [
                (PromptSection::System, 3, TokenCountMethod::Counted),
                (PromptSection::Main, 1, TokenCountMethod::Counted)
            ]
        );
        for hint in [None, Some("other")] {
            let estimated = measure_prompt_bundle(&bundle, hint, &[words]);
            let got: Vec<_> = estimated.iter().map(|p| (p.tokens, p.method)).collect();
            assert_eq!(
                got,
                [
                    (3, TokenCountMethod::Estimated),
                    (2, TokenCountMethod::Estimated)
                ]
            );
        }
    }

    /// The flow step counts the template's own words; the text handed into a slot is a part of
    /// its own, a slot whose text is recorded apart reads empty, and an empty render sends the
    /// prompt input (SEEN review 8).
    #[test]
    fn a_template_splits_into_its_own_words_and_the_text_handed_into_its_slots() {
        let vars: HashMap<&str, String> = HashMap::from([
            ("brief", "Port the parser to Rust".to_owned()),
            ("session.context", "Earlier notes".to_owned()),
            ("iteration", "2".to_owned()),
            ("handed_back.verdict", "\n\n## Found\nTwo bugs".to_owned()),
        ]);
        let handed = |k: &str| k == "brief";
        let apart = |k: &str| k == "session.context";
        let template =
            "Execute {{brief}} in round {{iteration}}.\n{{session.context}}{{handed_back.verdict}}";
        let got: Vec<_> = split_main_template(template, &vars, handed, apart)
            .into_iter()
            .map(|p| (p.origin, p.source, p.content))
            .collect();
        assert_eq!(
            got,
            [
                (
                    PromptPartOrigin::MainTemplate,
                    None,
                    "Execute  in round 2.".to_owned()
                ),
                (
                    PromptPartOrigin::HandedInput,
                    Some("brief".to_owned()),
                    "Port the parser to Rust".to_owned()
                ),
                (
                    PromptPartOrigin::HandedInput,
                    Some("handed_back.verdict".to_owned()),
                    "\n\n## Found\nTwo bugs".to_owned()
                ),
            ]
        );
        let prompt_only = HashMap::from([("prompt", "Just this".to_owned())]);
        let got = split_main_template("{{brief}}", &prompt_only, handed, apart);
        assert_eq!(
            got.iter()
                .map(|p| (p.origin, p.content.as_str()))
                .collect::<Vec<_>>(),
            [(PromptPartOrigin::HandedInput, "Just this")]
        );
    }

    #[test]
    fn shares_sum_by_source_largest_first_and_no_tokens_is_zero_percent() {
        let recorded = |category, item: Option<&str>, tokens, method| RecordedPromptPart {
            section: PromptSection::Main,
            origin: PromptPartOrigin::MainTemplate,
            category,
            item: item.map(str::to_owned),
            tokens,
            method,
        };
        use PromptPartSourceCategory as C;
        use TokenCountMethod as M;
        let shares = aggregate_prompt_source_shares(&[
            recorded(C::Flow, None, 25, M::Counted),
            recorded(C::PluginSkill, Some("brain"), 50, M::Counted),
            recorded(C::PluginSkill, Some("brain"), 25, M::Estimated),
        ]);
        let got: Vec<_> = shares
            .iter()
            .map(|s| (s.category, s.tokens, s.parts, s.percent, s.estimated))
            .collect();
        assert_eq!(
            got,
            [
                (C::PluginSkill, 75, 2, 75.0, true),
                (C::Flow, 25, 1, 25.0, false)
            ]
        );
        let empty = aggregate_prompt_source_shares(&[recorded(C::Card, None, 0, M::Counted)]);
        assert_eq!(empty.first().map(|s| s.percent), Some(0.0));
        assert!(aggregate_prompt_source_shares(&[]).is_empty());
    }
}
