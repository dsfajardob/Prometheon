//! What a pack changes, by the tests of the contract's `touches`.

use std::collections::BTreeSet;

use flow_contracts::{ThemeAssetKind, ThemePackManifest, ThemePackTouch};
use serde_json::Value;

/// Every touch, in the order the report lists layers.
pub(super) const TOUCHES: [ThemePackTouch; 10] = [
    ThemePackTouch::Tokens,
    ThemePackTouch::Fonts,
    ThemePackTouch::Icons,
    ThemePackTouch::Parts,
    ThemePackTouch::Layout,
    ThemePackTouch::Graph,
    ThemePackTouch::Terminal,
    ThemePackTouch::Images,
    ThemePackTouch::Sounds,
    ThemePackTouch::RawCss,
];

pub(super) fn holds_any(value: Option<&Value>) -> bool {
    value
        .and_then(Value::as_object)
        .is_some_and(|map| !map.is_empty())
}

/// What the pack changes, by the tests of the contract's `touches`: what is there counts,
/// whether this core knows it or not.
pub(super) fn found_touches(
    manifest: &ThemePackManifest,
    theme: &Value,
) -> BTreeSet<ThemePackTouch> {
    let has_kind = |kind| manifest.assets.iter().any(|a| a.kind == kind);
    let blocks = theme.get("tokens").and_then(Value::as_object);
    let groups = || {
        blocks
            .into_iter()
            .flat_map(|b| b.values())
            .filter_map(Value::as_object)
            .flat_map(|g| g.iter())
    };
    let tokens = groups().any(|(name, keys)| {
        if name == "custom" {
            keys.as_object()
                .is_some_and(|c| c.values().any(|g| holds_any(Some(g))))
        } else {
            holds_any(Some(keys))
        }
    });
    let fonts = groups().any(|(name, keys)| name == "font" && holds_any(Some(keys)))
        || theme.get("terminal").and_then(|t| t.get("font")).is_some()
        || has_kind(ThemeAssetKind::Font);
    let tests = [
        (ThemePackTouch::Tokens, tokens),
        (ThemePackTouch::Fonts, fonts),
        (ThemePackTouch::Icons, manifest.icons.is_some()),
        (ThemePackTouch::Parts, holds_any(theme.get("parts"))),
        (ThemePackTouch::Layout, holds_any(theme.get("slots"))),
        (ThemePackTouch::Graph, holds_any(theme.get("graph"))),
        (ThemePackTouch::Terminal, holds_any(theme.get("terminal"))),
        (
            ThemePackTouch::Images,
            has_kind(ThemeAssetKind::Image) || manifest.vectors.is_some(),
        ),
        (ThemePackTouch::Sounds, has_kind(ThemeAssetKind::Sound)),
        (ThemePackTouch::RawCss, manifest.raw_css.is_some()),
    ];
    tests
        .into_iter()
        .filter(|(_, found)| *found)
        .map(|(touch, _)| touch)
        .collect()
}
