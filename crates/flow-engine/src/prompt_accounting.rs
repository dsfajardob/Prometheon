//! How many tokens each source put into one invocation's prompts (SEEN): pure, no I/O.

use std::collections::BTreeMap;

use flow_contracts::{
    ComposedPromptBundle, ComposedPromptPart, PromptPartOrigin, PromptPartSourceCategory,
    PromptSection, PromptSourceShare, PromptTokenizer, RecordedPromptPart, TokenCountMethod,
};

use crate::estimate_token_count;

/// The source of one part and its originating item. `plugin_skills` names the plugin skill
/// texts of the bundle as (skill name, plugin): such a part is the plugin's, not the library's.
/// A plugin context part's source is `<plugin>/<provider>`, so its item is the plugin.
#[must_use]
pub fn categorize_prompt_part(
    part: &ComposedPromptPart,
    plugin_skills: &[(&str, &str)],
) -> (PromptPartSourceCategory, Option<String>) {
    use PromptPartOrigin as O;
    use PromptPartSourceCategory as C;
    let source = part.source.clone();
    let plugin_of = |name: &str| plugin_skills.iter().find(|(skill, _)| *skill == name);
    match part.origin {
        O::AgentSystem => (C::Agent, source),
        O::ProjectInstruction | O::ProjectFolders | O::ArtDirection => (C::Project, source),
        O::SkillsAndRules | O::LibrarySkills => match source.as_deref().and_then(plugin_of) {
            Some((_, plugin)) => (C::PluginSkill, Some((*plugin).to_owned())),
            None => (C::LibrarySkill, source),
        },
        O::PinnedContext => (C::PinnedFile, source),
        O::PluginContext => {
            let plugin = source.map(|s| s.split('/').next().unwrap_or_default().to_owned());
            (C::PluginContext, plugin)
        }
        O::MainTemplate => (C::Flow, source),
        O::HandoffBrief | O::PeerQuestion => (C::Handoff, source),
        O::CardContext => (C::Card, source),
        O::RuntimeFooter => (C::RuntimeContext, source),
    }
}

/// Every part of `bundle`, system parts first, with its tokens: counted by the tokenizer whose
/// id is `tokenizer_hint` (the model's, from its harness definition) when one is registered,
/// else estimated.
#[must_use]
pub fn measure_prompt_bundle(
    bundle: &ComposedPromptBundle,
    plugin_skills: &[(&str, &str)],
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
            let (category, item) = categorize_prompt_part(part, plugin_skills);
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

/// The parts summed by source and item, largest first; each share's percent of all the
/// tokens, 0 when there are none.
#[must_use]
pub fn aggregate_prompt_source_shares(parts: &[RecordedPromptPart]) -> Vec<PromptSourceShare> {
    let total: u64 = parts.iter().map(|p| p.tokens).fold(0, u64::saturating_add);
    let mut by_source: BTreeMap<(PromptPartSourceCategory, Option<String>), PromptSourceShare> =
        BTreeMap::new();
    for part in parts {
        let share = by_source
            .entry((part.category, part.item.clone()))
            .or_insert_with(|| PromptSourceShare {
                category: part.category,
                item: part.item.clone(),
                tokens: 0,
                parts: 0,
                percent: 0.0,
                estimated: false,
            });
        share.tokens = share.tokens.saturating_add(part.tokens);
        share.parts = share.parts.saturating_add(1);
        share.estimated |= part.method == TokenCountMethod::Estimated;
    }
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
        fn id(&self) -> &str {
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
        let plugins = [("Brain notes", "brain")];
        let cases = [
            (part(O::AgentSystem, None, "x"), (C::Agent, None)),
            (part(O::ProjectFolders, None, "x"), (C::Project, None)),
            (
                part(O::SkillsAndRules, Some("Tests first"), "x"),
                (C::LibrarySkill, Some("Tests first")),
            ),
            (
                part(O::SkillsAndRules, Some("Brain notes"), "x"),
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
                categorize_prompt_part(&p, &plugins),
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
        let counted = measure_prompt_bundle(&bundle, &[], Some("words"), &[words]);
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
            let estimated = measure_prompt_bundle(&bundle, &[], hint, &[words]);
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
