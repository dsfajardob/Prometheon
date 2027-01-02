use std::collections::BTreeSet;
use std::error::Error;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::theme_pack::{ThemeCheckContext, check_theme_pack};
use crate::theme_values::{Color, Decimal, Oklch};

use super::*;

type TestResult = Result<(), Box<dyn Error>>;
type Files = Vec<(String, Vec<u8>, bool)>;

const CONTRACT: &[u8] = include_bytes!("../../../../definitions/theme-contract.json");
const BASE_THEME: &[u8] = include_bytes!("../../../../definitions/themes/base/theme.json");
const MANIFEST: &str = "prometheon-theme.json";
const REFRESH: &str = "refresh the golden files with the commands in the documentation of \
                       src/bin/compile_theme.rs, run from the repository root";
const GUARD: &str = ":not(:where([data-protected], [data-protected] *))";

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read_folder(folder: &Path) -> Result<Files, Box<dyn Error>> {
    let mut files = Vec::new();
    let mut folders = vec![folder.to_path_buf()];
    while let Some(dir) = folders.pop() {
        for entry in std::fs::read_dir(&dir)? {
            let path = entry?.path();
            if path.is_dir() {
                folders.push(path);
            } else {
                let inside = path
                    .strip_prefix(folder)?
                    .to_string_lossy()
                    .replace('\\', "/");
                files.push((inside, std::fs::read(&path)?, false));
            }
        }
    }
    files.sort();
    Ok(files)
}

/// A pack of `tests/fixtures/themes/hostile/` (JSON written out, `$hex` or `$text`).
fn hostile(name: &str) -> Result<Files, Box<dyn Error>> {
    let pack: Value = serde_json::from_slice(&std::fs::read(
        root().join("tests/fixtures/themes/hostile").join(name),
    )?)?;
    let mut files = Vec::new();
    for (path, spec) in pack
        .get("files")
        .and_then(Value::as_object)
        .ok_or("no files")?
    {
        let bytes = if let Some(hex) = spec.get("$hex").and_then(Value::as_str) {
            (0..hex.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(hex.get(i..i + 2).unwrap_or("00"), 16))
                .collect::<Result<Vec<u8>, _>>()?
        } else if let Some(text) = spec.get("$text").and_then(Value::as_str) {
            text.as_bytes().to_vec()
        } else {
            serde_json::to_vec_pretty(spec)?
        };
        files.push((path.clone(), bytes, false));
    }
    Ok(files)
}

fn fixture(name: &str) -> Result<Files, Box<dyn Error>> {
    read_folder(&root().join("tests/fixtures/themes").join(name))
}

fn base_pack() -> Result<Files, Box<dyn Error>> {
    read_folder(&root().join("definitions/themes/base"))
}

/// The files with one JSON file changed.
fn with_json(
    mut files: Files,
    file: &str,
    edit: impl Fn(&mut Value),
) -> Result<Files, Box<dyn Error>> {
    for entry in &mut files {
        if entry.0 == file {
            let mut value: Value = serde_json::from_slice(&entry.1)?;
            edit(&mut value);
            entry.1 = serde_json::to_vec(&value)?;
        }
    }
    Ok(files)
}

fn entries(files: &Files) -> Vec<ThemePackEntry<'_>> {
    files
        .iter()
        .map(|(path, bytes, link)| ThemePackEntry {
            path,
            bytes,
            link: *link,
        })
        .collect()
}

struct Fx {
    contract: ThemeContract,
    base: ThemePackTheme,
}

impl Fx {
    fn new() -> Result<Self, Box<dyn Error>> {
        Ok(Self {
            contract: ThemeContract::from_slice(CONTRACT)?,
            base: serde_json::from_slice(BASE_THEME)?,
        })
    }

    fn check(&self, files: &Files, builtin: bool) -> Result<CheckedThemePack, Box<dyn Error>> {
        check_theme_pack(
            &entries(files),
            &ThemeCheckContext {
                contract: &self.contract,
                base: &self.base,
                core_version: "0.1.0",
                builtin,
                installed: false,
            },
        )
        .map_err(|refusal| format!("refused: {refusal:?}").into())
    }

    fn compile_with(
        &self,
        contract: &ThemeContract,
        files: &Files,
        scope: CompileScope,
    ) -> Result<CompiledTheme, Box<dyn Error>> {
        let checked = self.check(files, scope == CompileScope::Builtin)?;
        Ok(compile_theme(&CompileInput {
            contract,
            base: &self.base,
            pack: &checked,
            files: &entries(files),
            scope,
        })?)
    }

    fn compile(&self, files: &Files, scope: CompileScope) -> Result<CompiledTheme, Box<dyn Error>> {
        self.compile_with(&self.contract, files, scope)
    }
}

/// The bodies of every rule whose selector is exactly `selector`.
fn rules<'a>(css: &'a str, selector: &str) -> Vec<&'a str> {
    let head = format!("\n{selector} {{\n");
    css.match_indices(&head)
        .filter_map(|(i, _)| {
            let body = css.get(i + head.len()..)?;
            body.get(..body.find("\n}")?)
        })
        .collect()
}

fn rule<'a>(css: &'a str, selector: &str) -> Result<&'a str, String> {
    rules(css, selector)
        .into_iter()
        .next()
        .ok_or_else(|| format!("no rule {selector}"))
}

fn has(body: &str, property: &str, value: &str) -> bool {
    body.lines()
        .any(|l| l.trim() == format!("{property}: {value};"))
}

#[test]
fn the_golden_files_pin_default_sentinel_and_extreme() -> TestResult {
    let fx = Fx::new()?;
    let golden = root().join("tests/fixtures/compiled-themes");
    for (stem, files, scope) in [
        ("default", base_pack()?, CompileScope::Builtin),
        ("sentinel", fixture("sentinel")?, CompileScope::Root),
        ("extreme", fixture("extreme")?, CompileScope::Root),
    ] {
        let compiled = fx.compile(&files, scope)?;
        assert!(
            compiled.skipped.is_empty(),
            "{stem} left out {:?}",
            compiled.skipped
        );
        let css = std::fs::read_to_string(golden.join(format!("{stem}.css")))?;
        assert!(
            css == compiled.pack.stylesheet,
            "{stem}.css is stale: {REFRESH}"
        );
        let runtime = std::fs::read_to_string(golden.join(format!("{stem}.runtime.json")))?;
        let written = serde_json::to_string_pretty(&compiled.pack.runtime)? + "\n";
        assert!(
            runtime == written,
            "{stem}.runtime.json is stale: {REFRESH}"
        );
    }
    Ok(())
}

#[test]
fn the_fixtures_use_only_names_this_core_knows() -> TestResult {
    let fx = Fx::new()?;
    let sentinel = fx.check(&fixture("sentinel")?, false)?;
    assert_eq!(
        sentinel.report.unknown, 0,
        "{:?}",
        sentinel.report.unknown_names
    );
    assert!(sentinel.ignored.is_empty(), "{:?}", sentinel.ignored);
    let extreme = fx.check(&fixture("extreme")?, false)?;
    assert_eq!(
        extreme.report.unknown, 0,
        "{:?}",
        extreme.report.unknown_names
    );
    // The guarded slots and anchor are checked, then left out: the runtime never names them.
    let compiled = fx.compile(&fixture("extreme")?, CompileScope::Root)?;
    for slot in ["question.layout", "question.art", "stop.model"] {
        assert!(
            extreme
                .ignored
                .contains(&format!("theme.json#/slots/{slot}")),
            "{slot}"
        );
        assert!(!compiled.pack.runtime.slots.contains_key(slot), "{slot}");
    }
    Ok(())
}

fn collect_locals(value: &Value, out: &mut BTreeSet<String>) {
    match value {
        Value::Object(map) => {
            for (key, v) in map {
                if key == "local" {
                    let names = v.as_array().into_iter().flatten().filter_map(Value::as_str);
                    out.extend(names.map(str::to_owned));
                } else {
                    collect_locals(v, out);
                }
            }
        }
        Value::Array(items) => items.iter().for_each(|v| collect_locals(v, out)),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {}
    }
}

/// The rules every compiled stylesheet keeps (spec §9.2): no address but the theme's own, no
/// `@import`, no `!important`, no `<`, every part a part of the contract, no text of the
/// author's but a checked local font family, and no decoration over a protected subtree.
fn assert_safe(
    fx: &Fx,
    compiled: &CompiledTheme,
    files: &Files,
    scope: CompileScope,
) -> TestResult {
    let css = &compiled.pack.stylesheet;
    for refused in ["@import", "!important", "<", "\\", "expression("] {
        assert!(!css.contains(refused), "{refused} in the stylesheet");
    }
    let route = format!("url(\"/api/themes/{}/assets/", compiled.pack.id.0);
    for (i, _) in css.match_indices("url(") {
        let tail = css.get(i..).unwrap_or_default();
        let ok = tail.starts_with(&route)
            || (scope == CompileScope::Preview && tail.starts_with("url(\"data:"));
        assert!(
            ok,
            "an address outside the theme's assets: {}",
            tail.get(..40).unwrap_or(tail)
        );
    }
    let checked = fx.check(files, scope == CompileScope::Builtin)?;
    let mut allowed: BTreeSet<String> = [
        "", "woff2", "locked", "guarded", "false", "reduced", "off", "wdth", "wght", "slnt",
        "opsz", "ital",
    ]
    .iter()
    .map(|s| (*s).to_owned())
    .collect();
    allowed.insert(compiled.pack.id.0.clone());
    for (name, part) in &fx.contract.parts {
        allowed.insert(name.clone());
        for values in [
            &part.variants,
            &part.sizes,
            &part.tones,
            &part.kinds,
            &part.statuses,
            &part.states,
        ] {
            allowed.extend(values.iter().cloned());
        }
    }
    for families in fx.contract.value_types.font_fallbacks.values() {
        allowed.extend(families.iter().cloned());
    }
    // The local families of the theme, and of the built-in pack it lies over.
    for theme in [&checked.theme, &fx.base] {
        collect_locals(
            &Value::Object(theme.0.clone().into_iter().collect()),
            &mut allowed,
        );
    }
    for quoted in css.split('"').skip(1).step_by(2) {
        let host = quoted.starts_with("/api/themes/")
            || quoted.starts_with("data:")
            || ["theme-", "asset-", "preview-", "builtin-"]
                .iter()
                .any(|p| quoted.starts_with(p));
        assert!(
            host || allowed.contains(quoted),
            "author text in the stylesheet: {quoted}"
        );
    }
    for (i, _) in css.match_indices("[data-part=\"") {
        let tail = css.get(i + 12..).unwrap_or_default();
        let part = tail.get(..tail.find('"').unwrap_or(0)).unwrap_or_default();
        assert!(fx.contract.parts.contains_key(part), "{part} is no part");
    }
    for line in css
        .lines()
        .filter(|l| l.ends_with("::before {") || l.ends_with("::after {"))
    {
        assert!(
            line.contains(":not(:where(:has([data-protected])))"),
            "{line}"
        );
    }
    Ok(())
}

#[test]
fn every_compiled_stylesheet_holds_only_what_the_host_writes() -> TestResult {
    let fx = Fx::new()?;
    let cases = [
        (base_pack()?, CompileScope::Builtin),
        (fixture("sentinel")?, CompileScope::Root),
        (fixture("sentinel")?, CompileScope::Preview),
        (fixture("extreme")?, CompileScope::Root),
        (fixture("extreme")?, CompileScope::Preview),
        (hostile("_rich.json")?, CompileScope::Root),
        (hostile("_rich.json")?, CompileScope::Preview),
        (hostile("_valid.json")?, CompileScope::Root),
    ];
    for (files, scope) in cases {
        let compiled = fx.compile(&files, scope)?;
        assert_safe(&fx, &compiled, &files, scope)?;
    }
    Ok(())
}

#[test]
fn every_token_and_every_part_of_the_sentinel_reaches_the_stylesheet() -> TestResult {
    let fx = Fx::new()?;
    let compiled = fx.compile(&fixture("sentinel")?, CompileScope::Root)?;
    let css = &compiled.pack.stylesheet;
    let theme: Value = serde_json::from_slice(&std::fs::read(
        root().join("tests/fixtures/themes/sentinel/theme.json"),
    )?)?;
    let root_selector = ":root[data-theme-pack=\"sentinel\"]";
    for (mode, selector) in [
        ("light", root_selector.to_owned()),
        ("dark", format!("{root_selector}.dark")),
    ] {
        let body = rules(css, &selector)
            .into_iter()
            .find(|b| b.contains("--accent:"))
            .ok_or("no token rule")?;
        for (group, keys) in &fx.contract.tokens {
            for (key, spec) in keys {
                assert!(
                    body.contains(&format!("  {}: ", spec.css)),
                    "{group}.{key} in {mode}"
                );
            }
        }
        let colors = theme
            .pointer(&format!("/tokens/{mode}/color"))
            .and_then(Value::as_object);
        for (key, value) in colors.ok_or("no colors")? {
            let color = Color::parse(value.as_str().ok_or("color")?)?;
            let var = &fx.contract.token("color", key).ok_or("token")?.css;
            assert!(has(body, var, &color.to_string()), "{key} in {mode}");
        }
        assert!(has(body, "--x-sentinel-glow", "oklch(0.7 0.1234 200)"));
        assert!(has(body, "--x-sentinel-lean", "0.0123"));
        assert!(has(body, "--x-sentinel-thick", "2.01px"));
        assert!(has(
            body,
            "--font-sans",
            "\"theme-sans\", \"Sentinel Sans\", -apple-system, BlinkMacSystemFont, \"Segoe UI\", Roboto, sans-serif"
        ));
        assert!(has(body, "--control-scale-compact", "0.8001"));
        assert!(has(body, "color-scheme", mode));
    }
    for (name, part) in &fx.contract.parts {
        let selector = format!("{root_selector} [data-part=\"{name}\"]{GUARD}");
        // A part drawn only inside a guarded surface takes no part style (D-099).
        let written = !rules(css, &selector).is_empty();
        assert_eq!(written, !part.flags.contains("protected"), "{name}");
    }
    assert_eq!(
        compiled.pack.preload_fonts,
        vec!["sentinel-face".to_owned()]
    );
    Ok(())
}

#[test]
fn a_solid_background_clears_a_gradient_or_picture_an_earlier_block_drew() -> TestResult {
    // N2: a hover or variant fill only set `background-color`, so the base key gradient showed
    // through it (faceplate drew flat gradients to get around it; those still win).
    let fx = Fx::new()?;
    let gradient = json!({ "kind": "linear", "angle": 180, "stops": [
        { "color": "{color.secondary}", "at": 0 }, { "color": "{color.muted}", "at": 100 }
    ] });
    let flat = json!({ "kind": "linear", "angle": 180, "stops": [
        { "color": "{color.accent}", "at": 0 }, { "color": "{color.accent}", "at": 100 }
    ] });
    let files = with_json(hostile("_valid.json")?, MANIFEST, |m| {
        m["id"] = json!("solid_over_gradient");
        m["touches"] = json!(["tokens", "parts"]);
    })?;
    let files = with_json(files, "theme.json", |t| {
        *t = json!({
            "tokens": { "shared": { "radius": { "md": 6 } } },
            "parts": {
                "button": {
                    "base": { "background": gradient },
                    "hover": { "background": "{color.accent}" },
                    "pressed": { "background": flat },
                    "variant": { "ghost": { "base": { "background": "transparent" } } }
                },
                "card": {
                    "base": { "background": "{color.card}" },
                    "hover": { "background": "{color.muted}" }
                }
            }
        });
    })?;
    let compiled = fx.compile(&files, CompileScope::Root)?;
    assert!(compiled.skipped.is_empty(), "{:?}", compiled.skipped);
    let css = compiled.pack.stylesheet;
    let root = ":root[data-theme-pack=\"solid_over_gradient\"]";
    let button = format!("{root} [data-part=\"button\"]");
    let base = rule(&css, &format!("{button}{GUARD}"))?;
    assert!(base.contains("background-image: linear-gradient("));
    let hover = rule(
        &css,
        &format!("{button}:where([data-state~=\"hover\"], :hover){GUARD}"),
    )?;
    assert!(hover.contains("background-color: ") && has(hover, "background-image", "none"));
    let ghost = rule(
        &css,
        &format!("{button}:where([data-variant=\"ghost\"]){GUARD}"),
    )?;
    assert!(
        ghost.contains("background-color: ") && has(ghost, "background-image", "none"),
        "{ghost}"
    );
    // A gradient over a gradient keeps writing its own image.
    let pressed = css
        .split("\n}")
        .find(|r| r.contains(&format!("{button}:where([data-state~=\"pressed\"]")))
        .ok_or("no pressed rule")?;
    assert!(
        pressed.contains("background-image: linear-gradient(")
            && !has(pressed, "background-image", "none")
    );
    // With no image below, a solid fill writes only its color.
    let card = format!("{root} [data-part=\"card\"]");
    let card_hover = rule(
        &css,
        &format!("{card}:where([data-state~=\"hover\"], :hover){GUARD}"),
    )?;
    assert!(card_hover.contains("background-color: ") && !card_hover.contains("background-image"));
    Ok(())
}

#[test]
fn part_rules_follow_the_contract_order_and_hold_display_sizes_to_the_part() -> TestResult {
    let fx = Fx::new()?;
    let css = fx
        .compile(&fixture("sentinel")?, CompileScope::Root)?
        .pack
        .stylesheet;
    let root = ":root[data-theme-pack=\"sentinel\"]";
    let at = |s: &str| css.find(&format!("\n{s} {{")).ok_or(format!("no rule {s}"));
    let button = format!("{root} [data-part=\"button\"]");
    let primary = format!("{button}:where([data-variant=\"primary\"]){GUARD}");
    let hover = format!(
        "{button}:where([data-variant=\"primary\"]):where([data-state~=\"hover\"], :hover){GUARD}"
    );
    let disabled = format!(
        "{button}:where([data-state~=\"disabled\"], :disabled, [aria-disabled]:not([aria-disabled=\"false\"])){GUARD}"
    );
    assert!(at(&primary)? < at(&hover)? && at(&hover)? < at(&disabled)?);
    let title = rule(&css, &format!("{root} [data-part=\"page-title\"]{GUARD}"))?;
    assert!(has(title, "font-size", "min(var(--text-display-1), 128px)"));
    let step = rule(&css, &format!("{root} [data-part=\"step-title\"]{GUARD}"))?;
    assert!(has(step, "font-size", "min(var(--text-display-1), 54px)"));
    // heading-3 is 16.03 px in light and 19.03 px in dark, and font-min.heading 18.01 px:
    // light sets the section heading in sans, dark in the heading face.
    let light = rule(
        &css,
        &format!("{root}:not(.dark) [data-part=\"section-heading\"]{GUARD}"),
    )?;
    let dark = rule(
        &css,
        &format!("{root}.dark [data-part=\"section-heading\"]{GUARD}"),
    )?;
    assert!(has(light, "font-family", "var(--font-sans)"));
    assert!(has(dark, "font-family", "var(--font-heading)"));
    let badge = rule(&css, &format!("{root} [data-part=\"badge\"]{GUARD}"))?;
    assert!(has(
        badge,
        "letter-spacing",
        "calc(var(--x-sentinel-lean) * 1em)"
    ));
    let card_box = rule(&css, &format!("{root} :where([data-part=\"card\"])"))?;
    assert!(has(card_box, "position", "relative") && has(card_box, "isolation", "isolate"));
    let before = rule(
        &css,
        &format!("{root} [data-part=\"card\"]{GUARD}:not(:where(:has([data-protected])))::before"),
    )?;
    for (property, value) in [
        ("z-index", "-1"),
        ("pointer-events", "none"),
        ("inset", "2px"),
    ] {
        assert!(has(before, property, value), "{property}");
    }
    let focus = css.find("[data-part]:focus-visible {").ok_or("focus")?;
    let last_part_rule = css.rfind(&format!("{GUARD} {{")).ok_or("parts")?;
    assert!(
        last_part_rule < focus,
        "the focus rule comes after every rule of the theme"
    );
    Ok(())
}

#[test]
fn the_built_in_scope_locks_and_guards_and_the_canvas_keeps_the_host_sizes() -> TestResult {
    let fx = Fx::new()?;
    let css = fx
        .compile(&base_pack()?, CompileScope::Builtin)?
        .pack
        .stylesheet;
    assert!(css.contains("@layer theme {\n:root, [data-protected=\"locked\"] {\n"));
    assert!(
        css.contains("\n:root.dark, :root.dark [data-protected=\"locked\"], .dark[data-theme] {\n")
    );
    // Dark is the root's class: xyflow's `.react-flow.dark` must not take the built-in tokens.
    assert!(
        !css.lines()
            .any(|l| l.starts_with(".dark ") || l.starts_with(".dark,"))
    );
    for selector in [
        "[data-protected=\"guarded\"]",
        ":root.dark [data-protected=\"guarded\"]",
    ] {
        let guarded = rule(&css, selector)?;
        // Colors and radius are the theme's there; fonts, sizes and shadows are the host's.
        assert!(!guarded.contains("--background:") && !guarded.contains("--radius-lg:"));
        assert!(has(guarded, "--font-heading", "var(--font-sans)"));
        assert!(has(guarded, "--text-sm", "14px") && guarded.contains("--elevation-card:"));
    }
    assert!(
        !css.contains("focus-visible"),
        "the built-in look keeps its own focus rings"
    );
    // The built-in look is flat: each shadow token is one transparent layer, never `none`, so
    // a ring laid on a shadowed control (a primary button, a pressed toggle) is still drawn.
    let root = rule(&css, ":root, [data-protected=\"locked\"]")?;
    for token in ["--elevation-card", "--elevation-primary", "--elevation-pop"] {
        assert!(has(root, token, "0 0 #0000"), "{token}");
    }
    assert!(!css.contains("--elevation-card: none;"));

    // A pack's density and heights reach the page, never the canvas (PARTS-02 review: 40 px
    // at Comfortable, 40 × 0.6667 at Compact, 32 px on the canvas).
    let files = with_json(hostile("_valid.json")?, "theme.json", |theme| {
        *theme = json!({ "tokens": { "shared": {
            "density": { "comfortable": 0.3, "compact": 0.2 },
            "control": { "height-md": 40 }
        } } });
    })?;
    let pack = fx.compile(&files, CompileScope::Root)?.pack.stylesheet;
    let id = fx.check(&files, false)?.manifest.id.0;
    let scope = format!(":root[data-theme-pack=\"{id}\"]");
    let page = rules(&pack, &scope)
        .into_iter()
        .find(|b| b.contains("--spacing:"))
        .ok_or("page")?;
    assert!(
        has(page, "--control-height-md", "40px") && has(page, "--control-scale-compact", "0.6667")
    );
    let canvas = rule(&pack, &format!("{scope} [data-part=\"graph-canvas\"]"))?;
    for (property, value) in [
        ("--control-height-md", "32px"),
        ("--spacing", "0.25rem"),
        ("--control-scale", "1"),
        ("--text-sm", "14px"),
    ] {
        assert!(has(canvas, property, value), "{property}");
    }
    assert!(
        !canvas.contains("--text-display-1"),
        "a step a part picks keeps the theme's value"
    );
    Ok(())
}

#[test]
fn a_preview_is_scoped_to_its_subtree_and_carries_its_assets() -> TestResult {
    let fx = Fx::new()?;
    let compiled = fx.compile(&fixture("sentinel")?, CompileScope::Preview)?;
    let css = &compiled.pack.stylesheet;
    assert!(!css.contains(":root"), "a preview never styles the page");
    assert!(css.contains("\n[data-theme-preview=\"sentinel\"].dark {\n"));
    // Preview part rules exclude only protected elements *inside* the preview container, so a
    // specimen rendered inside a locked dialog still gets its preview part CSS.
    let preview_guard = ":not(:where([data-theme-preview=\"sentinel\"] [data-protected], [data-theme-preview=\"sentinel\"] [data-protected] *))";
    assert!(
        css.contains(&format!(
            "[data-theme-preview=\"sentinel\"] [data-part=\"button\"]{preview_guard}"
        )),
        "preview button rule must scope its protected exclusion inside the preview container"
    );
    assert!(
        !css.contains(GUARD),
        "preview stylesheet must not exclude an outer [data-protected] ancestor"
    );
    let guarded_preview_scope = Scope {
        kind: CompileScope::Preview,
        id: "sentinel".to_owned(),
        two_modes: false,
    };
    assert_eq!(
        guarded_preview_scope.guard(true),
        ":not(:where([data-theme-preview=\"sentinel\"] [data-protected=\"locked\"], [data-theme-preview=\"sentinel\"] [data-protected=\"locked\"] *))"
    );
    assert!(css.contains("font-family: \"preview-sentinel-sans\";"));
    assert!(css.contains("url(\"data:font/woff2;base64,d09GMg"));
    assert!(
        compiled
            .pack
            .assets
            .iter()
            .all(|a| a.path.starts_with("data:"))
    );
    assert_eq!(base64(b"Man"), "TWFu");
    assert_eq!(base64(b"Ma"), "TWE=");
    assert_eq!(base64(b"M"), "TQ==");
    Ok(())
}

#[test]
fn a_one_mode_pack_writes_its_mode_whatever_the_page_says() -> TestResult {
    let fx = Fx::new()?;
    let files = with_json(hostile("_valid.json")?, MANIFEST, |manifest| {
        manifest["modes"] = json!(["dark"]);
    })?;
    let compiled = fx.compile(&files, CompileScope::Root)?;
    let css = &compiled.pack.stylesheet;
    assert!(!css.contains(".dark"));
    assert!(css.contains("  color-scheme: dark;\n") && !css.contains("color-scheme: light"));
    let colors = compiled
        .pack
        .runtime
        .terminal
        .get("colors")
        .and_then(Value::as_object);
    assert_eq!(
        colors.map(|c| c.keys().cloned().collect::<Vec<_>>()),
        Some(vec!["dark".to_owned()])
    );
    Ok(())
}

#[test]
fn the_terminal_gets_the_base_palette_as_hex() -> TestResult {
    let fx = Fx::new()?;
    let runtime = fx
        .compile(&base_pack()?, CompileScope::Builtin)?
        .pack
        .runtime;
    let colors = runtime.terminal.get("colors").ok_or("colors")?;
    // Plain achromatic `base` terminal colors with xterm's default ANSI colors preserved.
    for (pointer, hex) in [
        ("/light/background", "#fafafa"),
        ("/light/foreground", "#090909"),
        ("/light/selection", "#1616162e"),
        ("/light/ansi/1", "#be123c"),
        ("/light/ansi/14", "#0284c7"),
        ("/dark/background", "#0d0d0d"),
        ("/dark/foreground", "#f2f2f2"),
        ("/dark/selection", "#ffffff38"),
        ("/dark/ansi/9", "#fda4af"),
    ] {
        assert_eq!(
            colors.pointer(pointer).and_then(Value::as_str),
            Some(hex),
            "{pointer}"
        );
    }
    let white = Oklch {
        l: Decimal::ONE,
        c: Decimal::ZERO,
        h: Decimal::ZERO,
        alpha: Decimal::ONE,
    };
    assert_eq!(hex_color(&white), "#ffffff");
    Ok(())
}

#[test]
fn the_runtime_holds_slots_notes_graph_art_and_sounds_written_back() -> TestResult {
    let fx = Fx::new()?;
    let runtime = fx
        .compile(&hostile("_rich.json")?, CompileScope::Root)?
        .pack
        .runtime;
    // Guarded entries (the question's art and anchor) and unknown names never reach the app.
    assert!(!runtime.art.contains_key("question.art"));
    let anchors = runtime.annotations.ok_or("anchors")?;
    assert!(anchors.contains(&"home.live".to_owned()));
    assert!(
        !anchors
            .iter()
            .any(|a| a == "question.recommended" || a == "future.anchor")
    );
    assert_eq!(runtime.sounds.get("notify"), Some(&json!("chime")));
    let sprite = runtime
        .art
        .get("empty.default")
        .and_then(|a| a.pointer("/sprite/frames"));
    assert_eq!(sprite, Some(&json!(4)));
    assert_eq!(
        runtime.graph.get("ports"),
        Some(&json!({ "shape": "socket", "lit": "edge" }))
    );
    let series = runtime
        .graph
        .get("charts")
        .and_then(|c| c.pointer("/series/0"));
    assert_eq!(series, Some(&json!("var(--primary)")));
    let font = runtime.terminal.get("font").and_then(Value::as_str);
    assert!(
        font.is_some_and(|f| f.starts_with("\"theme-terminal\", ")),
        "{font:?}"
    );
    let icons = runtime.icons.get("default").ok_or("icons")?;
    assert!(icons.get("grid").is_some() && icons.get("icons").is_some_and(Value::is_object));
    Ok(())
}

#[test]
fn a_stylesheet_over_the_cap_is_refused_and_the_hash_follows_the_pack() -> TestResult {
    let fx = Fx::new()?;
    let files = fixture("sentinel")?;
    let mut small = fx.contract.clone();
    small.assets.limits.compiled_bytes = 1024;
    let refused = fx.compile_with(&small, &files, CompileScope::Root);
    assert!(refused.is_err_and(|e| e.to_string().contains("over the 1024")));
    let first = fx.compile(&files, CompileScope::Root)?.pack.compiled_hash;
    assert_eq!(
        first,
        fx.compile(&files, CompileScope::Root)?.pack.compiled_hash
    );
    let other = fx
        .compile(&fixture("extreme")?, CompileScope::Root)?
        .pack
        .compiled_hash;
    assert_ne!(first, other);
    Ok(())
}

#[test]
fn vector_art_slots_and_graph_backgrounds_emit_safe_compiled_svg_assets() -> TestResult {
    let fx = Fx::new()?;
    // 1. Two-mode `_rich.json` shares drawing `"corner"` between `art["brand.mark"]` and
    // `graph.background.vector`, resolving mode-dependent colors (`primary`, `current`) into
    // distinct `corner_light` and `corner_dark` generated SVG assets (deduplicated once).
    let rich = hostile("_rich.json")?;
    let root_rich = fx.compile(&rich, CompileScope::Root)?;
    let preview_rich = fx.compile(&rich, CompileScope::Preview)?;
    assert_eq!(
        root_rich.pack.runtime.art.get("brand.mark"),
        Some(&json!({ "vector": "corner" }))
    );
    assert_eq!(
        root_rich
            .pack
            .runtime
            .graph
            .get("background")
            .and_then(|bg| bg.get("vector")),
        Some(&json!("corner"))
    );
    let light_asset = root_rich
        .pack
        .assets
        .iter()
        .find(|a| a.id == "corner_light")
        .ok_or("missing corner_light")?;
    let dark_asset = root_rich
        .pack
        .assets
        .iter()
        .find(|a| a.id == "corner_dark")
        .ok_or("missing corner_dark")?;
    assert!(light_asset.generated && dark_asset.generated);
    assert_eq!(light_asset.media_type, "image/svg+xml");
    assert_eq!(dark_asset.media_type, "image/svg+xml");
    assert!(
        light_asset
            .path
            .starts_with("/api/themes/rich_pack/assets/")
    );
    assert!(light_asset.path.ends_with(".svg"));
    assert_ne!(light_asset.hash, dark_asset.hash);
    // Deduplicated: `corner` is shared by art and graph.background, emitted once per mode.
    assert_eq!(
        root_rich
            .pack
            .assets
            .iter()
            .filter(|a| a.id == "corner_light")
            .count(),
        1
    );
    let (_, light_svg_bytes) = root_rich
        .generated
        .iter()
        .find(|(a, _)| a.id == "corner_light")
        .ok_or("missing generated bytes for corner_light")?;
    let light_svg = std::str::from_utf8(light_svg_bytes)?;
    assert!(light_svg.starts_with("<svg xmlns=\"http://www.w3.org/2000/svg\""));
    assert!(light_svg.contains("<path d=\""));
    assert!(light_svg.ends_with("</svg>"));
    assert_eq!(
        blake3::hash(light_svg_bytes).to_hex().as_str(),
        light_asset.hash.as_str()
    );
    for forbidden in ["<script", "<style", "<image", "<use", "<a ", "javascript:"] {
        assert!(!light_svg.contains(forbidden), "{forbidden} in {light_svg}");
    }
    // Under Preview scope, generated vector assets use base64 `data:image/svg+xml;base64,` URLs.
    let preview_light = preview_rich
        .pack
        .assets
        .iter()
        .find(|a| a.id == "corner_light")
        .ok_or("missing preview corner_light")?;
    assert!(preview_light.path.starts_with("data:image/svg+xml;base64,"));

    // 2. Single-mode (or mode-invariant) drawings emit a single bare `<drawing_id>` asset for
    // art slots (`brand.mark`, `empty.default`, `empty.sessions`, `nav.footer`) AND
    // `graph.background.overlay.vector`.
    let mut single_files = hostile("_valid.json")?;
    single_files = with_json(single_files, MANIFEST, |m| {
        m["modes"] = json!(["dark"]);
        m["vectors"] = json!("vectors.json");
        m["touches"] = json!(["tokens", "graph", "images"]);
    })?;
    single_files = with_json(single_files, "theme.json", |t| {
        *t = json!({
            "tokens": { "shared": { "radius": { "md": 4 } } },
            "graph": {
                "background": {
                    "pattern": "dots",
                    "gap": 20,
                    "size": 1.2,
                    "overlay": { "vector": "crosshair", "tile": 240 }
                }
            },
            "art": {
                "brand.mark": { "vector": "flame" },
                "empty.default": { "vector": "flame" },
                "empty.sessions": { "vector": "owl" },
                "nav.footer": { "vector": "seal" }
            }
        });
    })?;
    let vectors_json = serde_json::to_vec_pretty(&json!({
        "drawings": {
            "flame": {
                "view_box": [0, 0, 24, 24],
                "paths": [{ "d": "M12 2 L20 20 L4 20 Z", "fill": "primary" }]
            },
            "owl": {
                "view_box": [0, 0, 32, 32],
                "paths": [{ "d": "M4 4 H28 V28 H4 Z", "stroke": "foreground", "width": 2 }]
            },
            "seal": {
                "view_box": [0, 0, 16, 16],
                "paths": [{ "d": "M2 8 H14", "stroke": "current", "width": 1.5 }]
            },
            "crosshair": {
                "view_box": [0, 0, 24, 24],
                "paths": [{ "d": "M12 4 V20 M4 12 H20", "stroke": "canvas-dots", "width": 1 }]
            }
        }
    }))?;
    single_files.push(("vectors.json".to_owned(), vectors_json, false));

    let single_compiled = fx.compile(&single_files, CompileScope::Root)?;
    for id in ["flame", "owl", "seal", "crosshair"] {
        let match_count = single_compiled
            .pack
            .assets
            .iter()
            .filter(|a| a.id == id && a.generated && a.media_type == "image/svg+xml")
            .count();
        assert_eq!(match_count, 1, "expected 1 generated SVG for {id}");
    }
    assert_eq!(
        single_compiled
            .pack
            .runtime
            .graph
            .get("background")
            .and_then(|bg| bg.pointer("/overlay/vector")),
        Some(&json!("crosshair"))
    );

    // 3. Two-mode drawing with a >58-char id falls back to a safe `svg-<16-hex>` base id without
    // violating the 64-byte asset id cap, and updates runtime.art to match.
    let long_id = "drawing_with_a_very_long_name_that_exceeds_fifty_eight_chars";
    assert!(long_id.len() > 58 && long_id.len() <= 64);
    let mut long_files = hostile("_valid.json")?;
    long_files = with_json(long_files, MANIFEST, |m| {
        m["modes"] = json!(["light", "dark"]);
        m["vectors"] = json!("vectors.json");
        m["touches"] = json!(["tokens", "images"]);
    })?;
    long_files = with_json(long_files, "theme.json", |t| {
        *t = json!({
            "tokens": { "shared": { "radius": { "md": 4 } } },
            "art": { "brand.mark": { "vector": long_id } }
        });
    })?;
    let long_vectors = serde_json::to_vec_pretty(&json!({
        "drawings": {
            long_id: {
                "view_box": [0, 0, 24, 24],
                "paths": [{ "d": "M2 2 L22 22", "stroke": "foreground", "width": 2 }]
            }
        }
    }))?;
    long_files.push(("vectors.json".to_owned(), long_vectors, false));
    let long_compiled = fx.compile(&long_files, CompileScope::Root)?;
    let allocated = long_compiled
        .pack
        .runtime
        .art
        .get("brand.mark")
        .and_then(|v| v.get("vector"))
        .and_then(Value::as_str)
        .ok_or("missing allocated brand.mark vector id")?;
    assert!(allocated.starts_with("svg-"), "{allocated}");
    assert!(
        long_compiled
            .pack
            .assets
            .iter()
            .any(|a| a.id == format!("{allocated}_light"))
    );
    assert!(
        long_compiled
            .pack
            .assets
            .iter()
            .any(|a| a.id == format!("{allocated}_dark"))
    );
    Ok(())
}

#[test]
fn preview_excludes_inline_data_url_excess_but_still_caps_css_rules() -> TestResult {
    let fx = Fx::new()?;
    let max = fx.contract.assets.limits.compiled_bytes;
    assert_eq!(max, 262_144);

    // (a) A pack with >200 KiB of packaged font + image inflates `stylesheet.len()` well past
    // `compiled_bytes` (256 KiB) in `CompileScope::Preview`, yet compiles cleanly because the
    // base64 `data:` URL excess over root asset URLs is excluded.
    let mut big_assets = fixture("sentinel")?;
    for (path, bytes, _) in &mut big_assets {
        if path == "assets/sentinel-face.woff2" || path == "assets/sentinel-tile.png" {
            bytes.resize(220 * 1024, 0);
        }
    }
    let root_compiled = fx.compile(&big_assets, CompileScope::Root)?;
    let preview_compiled = fx.compile(&big_assets, CompileScope::Preview)?;
    assert!(
        (preview_compiled.pack.stylesheet.len() as u64) > max,
        "expected raw preview stylesheet ({}) to exceed compiled_bytes ({max})",
        preview_compiled.pack.stylesheet.len()
    );
    assert!(
        (root_compiled.pack.stylesheet.len() as u64) < max,
        "expected root stylesheet ({}) to stay below compiled_bytes ({max})",
        root_compiled.pack.stylesheet.len()
    );
    assert_safe(&fx, &preview_compiled, &big_assets, CompileScope::Preview)?;

    // (b) A pack whose actual CSS rules exceed 256 KiB still fails with `CompileError::TooLarge`
    // in `CompileScope::Preview` (even with the full 262,144-byte contract cap).
    let mut parts_obj = Map::new();
    for (part_name, spec) in &fx.contract.parts {
        if spec.flags.contains("protected") {
            continue;
        }
        let mut block = Map::new();
        block.insert(
            "transition".to_owned(),
            json!({ "duration": 150, "easing": "ease-out" }),
        );
        if spec.flags.contains("surface") {
            block.insert(
                "border".to_owned(),
                json!({ "width": 1, "style": "solid", "color": "{color.border}" }),
            );
            block.insert("radius".to_owned(), json!(6));
            block.insert(
                "shadow".to_owned(),
                json!([
                    { "x": 0, "y": 2, "blur": 6, "spread": 0, "color": "{color.border}" },
                    { "x": 0, "y": 4, "blur": 12, "spread": 0, "color": "{color.border-strong}" }
                ]),
            );
        }
        if spec.flags.contains("text") {
            block.insert(
                "text".to_owned(),
                json!({ "weight": 500, "tracking": 0.01, "transform": "none" }),
            );
        }
        let style_block = Value::Object(block);
        let mut entry = Map::new();
        entry.insert("base".to_owned(), style_block.clone());
        for st in &spec.states {
            entry.insert(st.clone(), style_block.clone());
        }
        for (dim, values) in [
            ("variant", &spec.variants),
            ("size", &spec.sizes),
            ("tone", &spec.tones),
            ("kind", &spec.kinds),
            ("status", &spec.statuses),
        ] {
            if values.is_empty() {
                continue;
            }
            let mut dim_map = Map::new();
            for val in values {
                let mut val_entry = Map::new();
                val_entry.insert("base".to_owned(), style_block.clone());
                for st in &spec.states {
                    val_entry.insert(st.clone(), style_block.clone());
                }
                dim_map.insert(val.clone(), Value::Object(val_entry));
            }
            entry.insert(dim.to_owned(), Value::Object(dim_map));
        }
        parts_obj.insert(part_name.clone(), Value::Object(entry));
    }
    let mut bloated_css = hostile("_valid.json")?;
    bloated_css = with_json(bloated_css, MANIFEST, |m| {
        m["id"] = json!("css_rules_over_the_preview_cap_test_pack");
        m["touches"] = json!(["tokens", "parts"]);
    })?;
    bloated_css = with_json(bloated_css, "theme.json", |t| {
        *t = json!({
            "tokens": { "shared": { "radius": { "md": 4 } } },
            "parts": Value::Object(parts_obj.clone())
        });
    })?;
    let checked = fx.check(&bloated_css, false)?;
    let Err(err) = compile_theme(&CompileInput {
        contract: &fx.contract,
        base: &fx.base,
        pack: &checked,
        files: &entries(&bloated_css),
        scope: CompileScope::Preview,
    }) else {
        return Err("preview stylesheet with >256 KiB of actual CSS rules must fail".into());
    };
    match err {
        CompileError::TooLarge {
            size,
            max: reported_max,
        } => {
            assert_eq!(reported_max, max);
            assert!(size > max, "expected size ({size}) > {max}");
        }
        CompileError::Unusable(detail) => {
            return Err(format!("expected TooLarge, got Unusable({detail})").into());
        }
    }
    Ok(())
}

#[test]
fn compiled_theme_populates_app_icon_path_for_root_and_preview() -> TestResult {
    let fx = Fx::new()?;
    let without_icon = hostile("_rich.json")?;
    let compiled_without = fx.compile(&without_icon, CompileScope::Root)?;
    assert_eq!(compiled_without.pack.app_icon_path, None);

    let with_icon = with_json(without_icon, MANIFEST, |m| {
        m["app_icon"] = json!("smoke");
    })?;
    let root_compiled = fx.compile(&with_icon, CompileScope::Root)?;
    let root_icon = root_compiled
        .pack
        .app_icon_path
        .as_deref()
        .ok_or("expected root app_icon_path")?;
    assert!(
        root_icon.starts_with("/api/themes/rich_pack/assets/") && root_icon.ends_with(".png"),
        "unexpected root app_icon_path: {root_icon}"
    );
    assert_ne!(
        root_compiled.pack.compiled_hash, compiled_without.pack.compiled_hash,
        "declaring app_icon must change compiled_hash"
    );

    let preview_compiled = fx.compile(&with_icon, CompileScope::Preview)?;
    let preview_icon = preview_compiled
        .pack
        .app_icon_path
        .as_deref()
        .ok_or("expected preview app_icon_path")?;
    assert!(
        preview_icon.starts_with("data:image/png;base64,"),
        "unexpected preview app_icon_path: {preview_icon}"
    );
    Ok(())
}

#[test]
fn status_words_get_a_text_color_that_follows_the_status_color_unless_a_pack_sets_one() -> TestResult
{
    let fx = Fx::new()?;
    let selector = ":root[data-theme-pack=\"sentinel\"]";
    // The sentinel sets every status color and no text color: each text color is its status color.
    let compiled = fx.compile(&fixture("sentinel")?, CompileScope::Root)?;
    let css = &compiled.pack.stylesheet;
    for mode_selector in [selector.to_owned(), format!("{selector}.dark")] {
        let bodies = rules(css, &mode_selector);
        for status in ["idle", "running", "success", "warning", "error", "accent"] {
            let (word, mark) = (
                format!("--status-{status}-text"),
                format!("var(--status-{status})"),
            );
            assert!(
                bodies.iter().any(|b| has(b, &word, &mark)),
                "{mode_selector} {word}"
            );
        }
    }
    // A pack that sets one gets it in that mode only; the status color itself is unchanged.
    let files = with_json(fixture("sentinel")?, "theme.json", |theme| {
        theme["tokens"]["light"]["color"]["status-error-text"] = json!("oklch(0.4 0.15 27)");
    })?;
    let compiled = fx.compile(&files, CompileScope::Root)?;
    let css = &compiled.pack.stylesheet;
    let light = rules(css, selector);
    assert!(
        light
            .iter()
            .any(|b| has(b, "--status-error-text", "oklch(0.4 0.15 27)"))
    );
    assert!(
        !light
            .iter()
            .any(|b| has(b, "--status-error-text", "var(--status-error)"))
    );
    assert!(rules(css, &format!("{selector}.dark")).iter().any(|b| has(
        b,
        "--status-error-text",
        "var(--status-error)"
    )));
    // The built-in scope writes the text colors on the locked surfaces as well.
    let builtin = fx.compile(&base_pack()?, CompileScope::Builtin)?;
    let locked = rule(
        &builtin.pack.stylesheet,
        ":root, [data-protected=\"locked\"]",
    )?;
    assert!(has(
        locked,
        "--status-warning-text",
        "var(--status-warning)"
    ));
    Ok(())
}
