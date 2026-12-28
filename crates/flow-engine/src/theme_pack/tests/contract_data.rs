//! The checker reads the data of contract 1.2, never a copy of it: each test changes the
//! contract handed in and shows the check follow it. The hostile packs 54 and 91 to 97 pin the
//! refusals of the contract as shipped.

use super::*;

fn with_contract(patch: &Value) -> Result<Fixture, Box<dyn Error>> {
    let mut raw: Value = serde_json::from_slice(CONTRACT)?;
    merge(&mut raw, patch);
    Ok(Fixture {
        contract: ThemeContract::from_json(raw)?,
        base: serde_json::from_slice(BASE_THEME)?,
    })
}

/// `_valid.json` with a merge patch for the manifest and one for theme.json.
fn pack(manifest: Value, theme: Value) -> Result<Files, Box<dyn Error>> {
    patched(&Map::from_iter([
        (THEME_MANIFEST_FILE.to_owned(), manifest),
        ("theme.json".to_owned(), theme),
    ]))
}

fn theme_of(checked: &CheckedThemePack) -> Value {
    Value::Object(checked.theme.0.clone().into_iter().collect())
}

fn refused_at(result: R<CheckedThemePack>, at: &str) -> bool {
    matches!(result, Err(ThemePackRefusal::InvalidValue { path, .. }) if path == at)
}

#[test]
fn touches_are_found_by_the_tests_the_contract_hands_in() -> TestResult {
    // annotations that name their anchors, even none, touch layout and apply as one entry.
    let files = pack(
        json!({ "touches": ["tokens", "layout"] }),
        json!({ "annotations": { "anchors": [] } }),
    )?;
    let checked = Fixture::new()?.pass(&files)?;
    assert_eq!(
        checked.touches,
        [ThemePackTouch::Tokens, ThemePackTouch::Layout]
    );
    assert!(checked.report.applied.contains(&ThemeLayerCount {
        layer: ThemePackTouch::Layout,
        applied: 1
    }));
    // A contract whose layout test reads slots only does not find it.
    let slots_only = with_contract(
        &json!({ "touches": { "found_by": { "tests": { "layout": [{ "theme": "/slots/*" }] } } } }),
    )?;
    assert!(matches!(
        slots_only.check(&files, false),
        Err(ThemePackRefusal::TouchesMismatch { found, .. }) if found == [ThemePackTouch::Tokens]
    ));
    // `except` is read: an empty custom group is no token.
    let files = pack(
        json!({}),
        json!({ "tokens": { "shared": { "radius": null, "custom": { "color": {} } } } }),
    )?;
    assert!(matches!(
        Fixture::new()?.check(&files, false),
        Err(ThemePackRefusal::TouchesMismatch { found, .. }) if found.is_empty()
    ));
    Ok(())
}

#[test]
fn the_order_of_number_slots_is_the_contracts() -> TestResult {
    let at = "theme.json#/slots/meter.critical-zone";
    let zone = |value: f64| {
        pack(
            json!({ "touches": ["tokens", "layout"] }),
            json!({ "slots": { "meter.critical-zone": value } }),
        )
    };
    let shipped = Fixture::new()?;
    assert!(refused_at(shipped.check(&zone(0.25)?, false), at));
    shipped.pass(&zone(0.1)?)?;
    // The order turned around: the critical zone at least the low zone (0.2 in base).
    let turned = with_contract(&json!({ "slots": { "meter.critical-zone": {
        "at_most": null,
        "at_least": "meter.low-zone"
    } } }))?;
    turned.pass(&zone(0.25)?)?;
    assert!(refused_at(turned.check(&zone(0.1)?, false), at));
    Ok(())
}

#[test]
fn a_font_role_left_out_follows_the_role_the_contract_names() -> TestResult {
    let set = |role: &str, to: &str| {
        pack(
            json!({ "touches": ["tokens", "fonts"] }),
            json!({ "tokens": { "shared": { "font": { role: to } } } }),
        )
    };
    // heading follows sans, so mono set in heading is set in sans.
    let mono_in_heading = set("mono", "{font.heading}")?;
    Fixture::new()?.pass(&mono_in_heading)?;
    let heading_follows_mono =
        with_contract(&json!({ "tokens": { "font": { "heading": { "follows": "mono" } } } }))?;
    assert!(refused_at(
        heading_follows_mono.check(&mono_in_heading, false),
        "theme.json#/tokens/shared/font/mono"
    ));
    // sans set in heading is a cycle while heading follows sans (hostile 31), none without.
    let sans_in_heading = set("sans", "{font.heading}")?;
    assert!(Fixture::new()?.check(&sans_in_heading, false).is_err());
    with_contract(&json!({ "tokens": { "font": { "heading": { "follows": null } } } }))?
        .pass(&sans_in_heading)?;
    Ok(())
}

#[test]
fn art_without_a_form_or_with_one_its_slot_does_not_take_is_left_out_and_reported() -> TestResult {
    let files = patched(&Map::from_iter([
        (
            THEME_MANIFEST_FILE.to_owned(),
            json!({ "vectors": "vectors.json", "touches": ["tokens", "images"] }),
        ),
        (
            "vectors.json".to_owned(),
            json!({ "drawings": { "corner": {
                "view_box": [0, 0, 32, 32],
                "paths": [{ "d": "M0 0 H32" }]
            } } }),
        ),
        (
            "theme.json".to_owned(),
            json!({ "art": {
                "backdrop.app": { "vector": "corner" },
                "brand.mark": { "fit": "cover" },
                "nav.footer": { "vector": "corner" }
            } }),
        ),
    ]))?;
    let checked = Fixture::new()?.pass(&files)?;
    for name in ["theme.json#/art/backdrop.app", "theme.json#/art/brand.mark"] {
        assert!(
            checked.report.unknown_names.iter().any(|u| u == name),
            "{name} in {:?}",
            checked.report.unknown_names
        );
    }
    assert_eq!(
        theme_of(&checked).pointer("/art"),
        Some(&json!({ "nav.footer": { "vector": "corner" } }))
    );
    // The outcomes are the contract's.
    let strict = with_contract(&json!({ "assets": { "art": { "outcomes": {
        "form_not_taken": { "outcome": "refused", "code": "invalid_value" }
    } } } }))?;
    assert!(refused_at(
        strict.check(&files, false),
        "theme.json#/art/backdrop.app"
    ));
    Ok(())
}

#[test]
fn only_the_parts_of_or_state_parts_tilt_while_dragging() -> TestResult {
    let tilt = |part: &str| {
        pack(
            json!({ "touches": ["tokens", "parts"] }),
            json!({ "parts": { part: { "dragging": { "tilt": 2 } } } }),
        )
    };
    let shipped = Fixture::new()?;
    for part in ["card", "board-card", "node-card"] {
        shipped.pass(&tilt(part)?)?;
    }
    for part in ["row", "resize-handle"] {
        assert!(refused_at(
            shipped.check(&tilt(part)?, false),
            &format!("theme.json#/parts/{part}/dragging/tilt")
        ));
    }
    let open = with_contract(&json!({ "effects": { "tilt": { "or_state_parts": null } } }))?;
    open.pass(&tilt("row")?)?;
    Ok(())
}

#[test]
fn the_caps_of_the_manifest_and_the_grammar_of_an_id_are_the_contracts() -> TestResult {
    let files = fixture_files("_valid.json")?;
    let manifest_field = |result: R<CheckedThemePack>| match result {
        Err(ThemePackRefusal::InvalidManifest { field, .. }) => field,
        Ok(_) | Err(_) => String::new(),
    };
    let short = with_contract(&json!({ "manifest": { "texts": { "max_chars": 5 } } }))?;
    assert_eq!(manifest_field(short.check(&files, false)), "name");
    let described = pack(json!({ "description": "Four" }), json!({}))?;
    Fixture::new()?.pass(&described)?;
    let terse = with_contract(&json!({ "manifest": { "description": { "max_chars": 3 } } }))?;
    assert_eq!(
        manifest_field(terse.check(&described, false)),
        "description"
    );

    let unsafe_id = |fx: &Fixture, files: &Files| {
        matches!(
            fx.check(files, false),
            Err(ThemePackRefusal::UnsafeId { .. })
        )
    };
    let narrow = with_contract(&json!({ "naming": { "pack_id": { "pattern": "^[a-z]{2,5}$" } } }))?;
    assert!(unsafe_id(&narrow, &files));
    let device =
        with_contract(&json!({ "naming": { "pack_id": { "device_names": "^(fixture)$" } } }))?;
    assert!(unsafe_id(&device, &files));
    // A contract narrows an id, never widens it past the core's own rule for a folder.
    let wide = with_contract(&json!({ "naming": { "pack_id": { "pattern": "^.+$" } } }))?;
    assert!(unsafe_id(
        &wide,
        &pack(json!({ "id": "Fixture Pack" }), json!({}))?
    ));
    wide.pass(&files)?;
    Ok(())
}

#[test]
fn a_reference_to_an_old_token_follows_its_alias_and_is_written_back() -> TestResult {
    let files = patched(&Map::from_iter([
        (
            THEME_MANIFEST_FILE.to_owned(),
            json!({ "vectors": "vectors.json", "touches": ["tokens", "fonts", "parts", "images"] }),
        ),
        (
            "vectors.json".to_owned(),
            json!({ "drawings": { "corner": {
                "view_box": [0, 0, 32, 32],
                "paths": [{ "d": "M0 0 H32", "fill": "old-primary" }]
            } } }),
        ),
        (
            "theme.json".to_owned(),
            json!({
                "tokens": { "shared": {
                    "color": { "ring": "{color.old-primary} / 0.85" },
                    "font": { "heading": "{font.old-sans}" }
                } },
                "parts": { "row": { "base": {
                    "radius": "old-md",
                    "shadow": "old-card",
                    "text": { "font": "old-sans" },
                    "transition": { "duration": "old-fast" },
                    "border": { "color": "{color.old-primary}" }
                } } }
            }),
        ),
    ]))?;
    // Without the aliases, a key a part style picks is no value of its choice.
    assert!(refused_at(
        Fixture::new()?.check(&files, false),
        "theme.json#/parts/row/base/radius"
    ));
    let fx = with_contract(&json!({ "aliases": { "tokens": {
        "color.old-primary": "color.primary",
        "font.old-sans": "font.sans",
        "radius.old-md": "radius.md",
        "elevation.old-card": "elevation.card",
        "motion.old-fast": "motion.fast"
    } } }))?;
    let checked = fx.pass(&files)?;
    let theme = theme_of(&checked);
    assert_eq!(
        theme.pointer("/tokens/shared"),
        Some(&json!({
            "color": { "ring": "{color.primary} / 0.85" },
            "font": { "heading": "{font.sans}" },
            "radius": { "md": 6 }
        }))
    );
    assert_eq!(
        theme.pointer("/parts/row/base"),
        Some(&json!({
            "radius": "md",
            "shadow": "card",
            "text": { "font": "sans" },
            "transition": { "duration": "fast" },
            "border": { "color": "{color.primary}" }
        }))
    );
    assert_eq!(
        checked
            .vectors
            .as_ref()
            .and_then(|v| v.pointer("/drawings/corner/paths/0/fill")),
        Some(&json!("primary"))
    );
    let mut used: Vec<(&str, &str)> = checked
        .report
        .aliases
        .iter()
        .map(|a| (a.path.as_str(), a.name.as_str()))
        .collect();
    used.sort_unstable();
    assert_eq!(
        used,
        [
            ("theme.json#/parts/row/base/border/color", "{color.primary}"),
            ("theme.json#/parts/row/base/radius", "md"),
            ("theme.json#/parts/row/base/shadow", "card"),
            ("theme.json#/parts/row/base/text/font", "sans"),
            ("theme.json#/parts/row/base/transition/duration", "fast"),
            ("theme.json#/tokens/shared/color/ring", "{color.primary}"),
            ("theme.json#/tokens/shared/font/heading", "{font.sans}"),
            ("vectors.json#/drawings/corner/paths/0/fill", "primary"),
        ]
    );
    Ok(())
}
