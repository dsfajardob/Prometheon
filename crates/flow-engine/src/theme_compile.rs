//! The theme compiler (EPC-025, ENGINE-03; spec THEMECONTRACT-04, §4.1, §5.2 and §5.3): a
//! checked theme pack becomes a stylesheet and a runtime object.
//!
//! The compiler is the safety boundary of the data layers. It reads only a pack that
//! `theme_pack::check_theme_pack` passed, parses every value again with `theme_values`, and
//! writes the stylesheet from typed values and from the contract's own names:
//!
//! - Every selector is built from names of the contract (parts, dimensions, states, the
//!   attribute forms of states) and from the pack id, whose grammar the check holds.
//! - No `url(` but the theme's asset route (`/api/themes/<id>/assets/<hash>.<ext>`) or, for a
//!   preview, a `data:` URL the compiler encodes itself; no `@import`, no `!important`, no `<`,
//!   no backslash, and no author text but a checked local font family, always quoted. The
//!   finished stylesheet is checked for all of it before it is returned.
//! - It starts with the app's layer order, so it can sit before or after the app's own
//!   stylesheet. Tokens and part rules of a pack go into `pm-pack`, the box a decoration needs
//!   (`position: relative; isolation: isolate`) into `components`, where any positioning
//!   utility of the component still wins. The built-in theme's tokens go into `theme`.
//!
//! The scope ([`CompileScope`]) says where the rules hold:
//!
//! - `Root`: `:root[data-theme-pack="<id>"]`, and `.dark` on the same element for the dark
//!   mode. Part rules leave out protected subtrees (`[data-protected]`); a guarded subtree takes
//!   part styles only once the contract's `guarded.part_styles` says so. The host's focus rule
//!   comes after every rule of the theme.
//! - `Preview`: the same rules under `[data-theme-preview="<id>"]`, a subtree that says its
//!   mode by carrying the class `dark` itself. Its font families are named after the pack, so a
//!   preview never changes the fonts of the pack the app wears.
//! - `Builtin`: the built-in theme, on `:root` and `:root.dark`, whose token rules also hold on
//!   every locked subtree (`[data-protected="locked"]`), so a locked surface always wears it;
//!   and a guarded subtree gets back every token outside the groups `guarded.token_groups`
//!   opens to a theme (colors and radius as decided). Dark is the root's class, never a bare
//!   `.dark`: xyflow puts `dark` on its own `.react-flow` element, and a bare `.dark` rule would
//!   set the built-in tokens there and hide the pack's from the whole graph canvas. The dark
//!   token rule also holds on an element that declares its own mode (`.dark[data-theme]`, a
//!   theme preview subtree), so a preview of the built-in theme in dark still wears it.
//!
//! Every token is written in every mode of the pack, as the theme lies over the built-in
//! pack, so the rules of a pack never depend on the order of other stylesheets. Inside the
//! flow canvas (`[data-part="graph-canvas"]`) the token groups the contract marks
//! `canvas: host` are set back to the built-in values, and `--control-scale` to 1. The control
//! heights are the heights at Comfortable; the compiler writes Compact's scale as a plain
//! number, `--control-scale-compact` (`density.compact / density.comfortable`), because CSS
//! cannot divide one length by another in every engine the app ships on. The page rule for
//! Compact reads it.
//!
//! A decoration (its `layer` kind) is drawn here, on a pseudo-element under the part's
//! content (`z-index: -1` inside the isolated part), never over a protected subtree: a part
//! that holds one draws no decoration at all (`:has([data-protected])`). The other effects are
//! written by the modules that own them, called at fixed points: `theme_effects` (plain CSS,
//! ENGINE-05), `theme_frames` (frames, marks, tape, corner marks, ENGINE-08) and
//! `theme_contrast` (the floors, ENGINE-06). Each gets the selectors built here and gives
//! back rules, generated pictures and whether the part needs its box.
//!
//! The runtime object holds what a stylesheet cannot: the slots (voices among them), the
//! anchors of margin notes, the graph, the terminal (its colors as `#rrggbb`, `#rrggbbaa` when
//! translucent), the icon sets, the art and the sounds, each value written back by the host.
//!
//! Pure: no I/O. The caller hands in the pack's files, which the compiler hashes for the
//! asset route or encodes for a preview.

mod parts;
mod runtime;
#[cfg(test)]
mod tests;
mod tokens;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use flow_contracts::{
    Blake3Hash, CompiledThemePack, ThemeAssetKind, ThemeCompiledAsset, ThemeContrastResult,
    ThemePackMode, ThemePackRefusal, ThemePackTheme, ThemeSizeUnit,
};
use serde_json::{Map, Value};

use crate::theme_contract::{PartSpec, ThemeContract};
use crate::theme_pack::{CheckedThemePack, ThemePackEntry};
use crate::theme_values::{CssVar, RefGroup, TokenRef, VarOf};

pub use runtime::{hex_color, oklch_to_srgb};
pub use tokens::ModeValues;

/// Raised whenever the compiler writes the same pack differently, so the compiled hash
/// changes with a core update that compiles differently.
const COMPILER_VERSION: &str = "1";
/// The part whose subtree is the flow canvas.
const CANVAS_PART: &str = "graph-canvas";

/// Where the compiled rules hold.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompileScope {
    /// The whole app, while the pack is applied.
    Root,
    /// A subtree that shows the pack beside the app's own look (the specimen).
    Preview,
    /// The built-in theme, which also resets locked and guarded subtrees.
    Builtin,
}

/// What the compiler reads.
#[derive(Clone, Copy, Debug)]
pub struct CompileInput<'a> {
    pub contract: &'a ThemeContract,
    /// The built-in theme, which every pack lies over.
    pub base: &'a ThemePackTheme,
    pub pack: &'a CheckedThemePack,
    /// The pack's files, as they were checked: the assets are read from them.
    pub files: &'a [ThemePackEntry<'a>],
    pub scope: CompileScope,
}

/// One rule of CSS, written by the host: a selector built from contract names, and
/// declarations of the host's properties with values written from typed values.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Rule {
    pub selector: String,
    pub declarations: Vec<(String, String)>,
}

impl Rule {
    #[must_use]
    pub fn new(selector: impl Into<String>) -> Self {
        Self {
            selector: selector.into(),
            declarations: Vec::new(),
        }
    }

    pub fn set(&mut self, property: &str, value: impl Into<String>) {
        self.declarations.push((property.to_owned(), value.into()));
    }
}

/// A picture the host draws from checked path data (a frame, a mark, a tile, a torn edge):
/// an SVG document that holds only `path` elements with resolved colors. A rule names it as
/// `var(--asset-<id>)`, which the compiler declares with the picture's address.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GeneratedPicture {
    pub id: String,
    pub svg: String,
}

/// One rule wrapped inside a host `@media (<query>)` block (for example
/// `prefers-reduced-transparency: reduce` or `prefers-reduced-motion: reduce`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaRule {
    pub query: String,
    pub rule: Rule,
}

/// One host `@keyframes <name> { <body> }` block, deduplicated per stylesheet by `name`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Keyframe {
    pub name: String,
    pub body: String,
}

/// What an effect module gives back for one effect of one style block.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EffectOutput {
    pub rules: Vec<Rule>,
    /// Rules that belong inside a host `@media (<query>)` block; the compiler groups them so
    /// each query appears at most once per stylesheet.
    pub media_rules: Vec<MediaRule>,
    /// `@keyframes` blocks referenced by `rules`, deduplicated by name across the stylesheet.
    pub keyframes: Vec<Keyframe>,
    pub pictures: Vec<GeneratedPicture>,
    /// Effects left out because the part lacks the flag or place, reported in `CompiledTheme`.
    pub skipped: Vec<String>,
    /// The part needs its own box (`position: relative; isolation: isolate`) for what is
    /// drawn on its pseudo-elements.
    pub isolate: bool,
}

/// One effect of one style block, as the compiler hands it to `theme_effects` or
/// `theme_frames`.
#[derive(Clone, Copy)]
pub struct EffectCall<'a> {
    pub contract: &'a ThemeContract,
    pub pack_id: &'a str,
    pub scope: CompileScope,
    pub part: &'a str,
    pub spec: &'a PartSpec,
    /// The effect's name in the contract (`glass`). A pattern fill is called as `pattern`.
    pub effect: &'a str,
    /// The value as the check passed it.
    pub value: &'a Value,
    /// The place of the block: its state, and the dimension and value it is written for.
    pub state: Option<&'a str>,
    pub facet: Option<(&'a str, &'a str)>,
    /// The element the block styles.
    pub selector: &'a str,
    /// The same element where something may be drawn on its pseudo-elements: never on a part
    /// that holds a protected subtree.
    pub pseudo: &'a str,
    /// The decoration layer the value belongs to (`before`, `after`), for a decoration.
    pub layer: Option<&'a str>,
    /// The part also carries a mark, which takes `::after`.
    pub carries_mark: bool,
    /// The CSS variable of a token reference.
    pub var_of: VarOf<'a>,
    /// The tokens of each mode of the pack, to resolve a color for a generated picture.
    pub modes: &'a [ModeValues],
    /// The pack's drawings (`vectors.json`), checked.
    pub vectors: Option<&'a Value>,
}

/// What the contrast floors read (ENGINE-06).
#[derive(Clone, Copy)]
pub struct ContrastView<'a> {
    pub contract: &'a ThemeContract,
    pub modes: &'a [ModeValues],
    /// The part styles of the theme, checked.
    pub parts: Option<&'a Map<String, Value>>,
    /// The art of the theme, checked.
    pub art: Option<&'a Map<String, Value>>,
}

/// A compiled theme, with what the wire does not carry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompiledTheme {
    pub pack: CompiledThemePack,
    /// The bytes of each generated picture, for the daemon to serve on the asset route.
    pub generated: Vec<(ThemeCompiledAsset, Vec<u8>)>,
    /// What the compiler left out, as `theme.json` paths with the reason.
    pub skipped: Vec<String>,
    /// The results of the contrast floors (ENGINE-06), for the report.
    pub contrast: Vec<ThemeContrastResult>,
}

/// Why a checked pack could not be compiled.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CompileError {
    #[error("the compiled stylesheet is {size} bytes, over the {max} the contract allows")]
    TooLarge { size: u64, max: u64 },
    /// The input is not what the check returns, or the output broke a rule of its own. Never
    /// expected for a pack that passed the check.
    #[error("the theme could not be compiled: {0}")]
    Unusable(String),
}

impl From<CompileError> for ThemePackRefusal {
    fn from(error: CompileError) -> Self {
        match error {
            CompileError::TooLarge { size, max } => Self::TooLarge {
                path: String::new(),
                size: u32::try_from(size).unwrap_or(u32::MAX),
                max: u32::try_from(max).unwrap_or(u32::MAX),
                unit: ThemeSizeUnit::Bytes,
            },
            CompileError::Unusable(detail) => Self::Unreadable { detail },
        }
    }
}

type C<T> = Result<T, CompileError>;

fn unusable(what: impl Into<String>) -> CompileError {
    CompileError::Unusable(what.into())
}

/// A lowercase name of the contract or of a pack, safe inside a selector or a property.
fn is_name(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 64
        && text
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

/// A name the compiler writes into CSS; a name outside the grammar stops the compile.
fn name(text: &str) -> C<&str> {
    if is_name(text) {
        Ok(text)
    } else {
        Err(unusable("a name of the contract is not a plain name"))
    }
}

/// The selectors and names of one scope.
#[derive(Clone, Debug)]
struct Scope {
    kind: CompileScope,
    id: String,
    /// The pack has both modes, so its rules say which one they hold in.
    two_modes: bool,
}

impl Scope {
    /// The element of the scope, in a mode (`None`: whatever the mode).
    fn root(&self, mode: Option<&str>) -> String {
        let dark = mode == Some("dark") && self.two_modes;
        let light = mode == Some("light") && self.two_modes;
        match self.kind {
            CompileScope::Root | CompileScope::Preview => {
                let base = if self.kind == CompileScope::Root {
                    format!(":root[data-theme-pack=\"{}\"]", self.id)
                } else {
                    format!("[data-theme-preview=\"{}\"]", self.id)
                };
                match (dark, light) {
                    (true, _) => format!("{base}.dark"),
                    (false, true) => format!("{base}:not(.dark)"),
                    (false, false) => base,
                }
            }
            CompileScope::Builtin => match (dark, light) {
                (true, _) => ":root.dark".to_owned(),
                (false, true) => ":root:not(.dark)".to_owned(),
                (false, false) => ":root".to_owned(),
            },
        }
    }

    /// The selector of the token rule of a mode. The built-in theme also holds on every
    /// locked subtree, and its dark rule on a preview subtree that declares dark
    /// (`.dark[data-theme]`); a light rule is written first and is outweighed by the dark one.
    fn tokens(&self, mode: Option<&str>) -> String {
        let dark = mode == Some("dark") && self.two_modes;
        match self.kind {
            CompileScope::Root | CompileScope::Preview => {
                if dark {
                    self.root(mode)
                } else {
                    self.root(None)
                }
            }
            CompileScope::Builtin if dark => {
                ":root.dark, :root.dark [data-protected=\"locked\"], .dark[data-theme]".to_owned()
            }
            CompileScope::Builtin => ":root, [data-protected=\"locked\"]".to_owned(),
        }
    }

    /// Part rules leave out protected subtrees, except under the built-in theme.
    /// A preview scopes the exclusion to protected elements *inside* the preview container so
    /// a specimen mounted inside a locked dialog still renders preview part styles.
    fn guard(&self, part_styles_in_guarded: bool) -> String {
        match self.kind {
            CompileScope::Builtin => String::new(),
            CompileScope::Root if part_styles_in_guarded => {
                ":not(:where([data-protected=\"locked\"], [data-protected=\"locked\"] *))"
                    .to_owned()
            }
            CompileScope::Root => ":not(:where([data-protected], [data-protected] *))".to_owned(),
            CompileScope::Preview if part_styles_in_guarded => format!(
                ":not(:where([data-theme-preview=\"{}\"] [data-protected=\"locked\"], [data-theme-preview=\"{}\"] [data-protected=\"locked\"] *))",
                self.id, self.id
            ),
            CompileScope::Preview => format!(
                ":not(:where([data-theme-preview=\"{}\"] [data-protected], [data-theme-preview=\"{}\"] [data-protected] *))",
                self.id, self.id
            ),
        }
    }

    /// The family the faces of a font role are written under (`font.family.role`).
    fn family(&self, role: &str) -> String {
        match self.kind {
            CompileScope::Root => format!("theme-{role}"),
            CompileScope::Preview => format!("preview-{}-{role}", self.id),
            CompileScope::Builtin => format!("builtin-{role}"),
        }
    }

    /// The family a packaged font is reachable by (`asset-<id>`, spec §6.3).
    fn asset_family(&self, asset: &str) -> String {
        match self.kind {
            CompileScope::Root => format!("asset-{asset}"),
            CompileScope::Preview => format!("preview-{}-asset-{asset}", self.id),
            CompileScope::Builtin => format!("builtin-asset-{asset}"),
        }
    }
}

/// The CSS variable of a token reference, from the contract or the theme's own tokens.
fn var_of_ref(c: &ThemeContract, token: &TokenRef) -> Option<CssVar> {
    match token.group() {
        RefGroup::Color => c
            .token("color", token.name())
            .and_then(|t| CssVar::new(&t.css).ok()),
        RefGroup::Custom => {
            CssVar::new(&format!("{}{}", c.custom_tokens.css_prefix, token.name())).ok()
        }
    }
}

const fn mode_name(mode: ThemePackMode) -> &'static str {
    match mode {
        ThemePackMode::Light => "light",
        ThemePackMode::Dark => "dark",
    }
}

/// The file extension an asset is served with, from the media type its bytes gave.
fn extension(media_type: &str) -> C<&'static str> {
    Ok(match media_type {
        "image/png" => "png",
        "image/jpeg" => "jpeg",
        "image/webp" => "webp",
        "image/avif" => "avif",
        "image/svg+xml" => "svg",
        "font/woff2" => "woff2",
        "audio/ogg" => "ogg",
        "audio/wav" => "wav",
        _ => {
            return Err(unusable(
                "an asset has a media type the compiler does not serve",
            ));
        }
    })
}

const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Standard base64 with padding, for the `data:` URLs of a preview.
fn base64(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk.first().copied().unwrap_or(0),
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                let index = ((n >> (18 - 6 * i)) & 63) as usize;
                out.push(char::from(BASE64.get(index).copied().unwrap_or(b'A')));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// The address an asset is loaded from in a scope: the asset route of an installed pack, or a
/// `data:` URL in a preview, where no route serves the pack.
fn compiled_asset(
    scope: &Scope,
    id: &str,
    media_type: &str,
    bytes: &[u8],
    generated: bool,
) -> C<ThemeCompiledAsset> {
    let hash = blake3::hash(bytes).to_hex().to_string();
    let path = match scope.kind {
        CompileScope::Preview => format!("data:{media_type};base64,{}", base64(bytes)),
        CompileScope::Root | CompileScope::Builtin => format!(
            "/api/themes/{}/assets/{hash}.{}",
            scope.id,
            extension(media_type)?
        ),
    };
    Ok(ThemeCompiledAsset {
        id: name(id)?.to_owned(),
        hash: Blake3Hash::new(hash),
        media_type: media_type.to_owned(),
        path,
        generated,
    })
}

/// `url("<path>")`, for a path the compiler made itself.
fn url(asset: &ThemeCompiledAsset) -> String {
    format!("url(\"{}\")", asset.path)
}

/// Everything the rules of one compile need.
struct Cx<'a> {
    c: &'a ThemeContract,
    pack: &'a CheckedThemePack,
    theme: &'a Map<String, Value>,
    scope: Scope,
    modes: Vec<ModeValues>,
    /// The built-in theme alone, per mode: the values of the canvas reset.
    base_modes: Vec<ModeValues>,
    assets: BTreeMap<String, ThemeCompiledAsset>,
    skipped: Vec<String>,
    pictures: Vec<GeneratedPicture>,
}

impl Cx<'_> {
    fn var_of(&self) -> impl Fn(&TokenRef) -> Option<CssVar> + '_ {
        |token| var_of_ref(self.c, token)
    }

    /// The variable a picture is reachable by.
    fn picture_var(&self, asset: &str) -> C<String> {
        if self.assets.contains_key(asset) || self.pictures.iter().any(|p| p.id == asset) {
            Ok(format!("var(--asset-{})", name(asset)?))
        } else {
            Err(unusable("a picture names an asset the pack does not list"))
        }
    }
}

fn theme_map(theme: &ThemePackTheme) -> Map<String, Value> {
    theme.0.clone().into_iter().collect()
}

/// Compiles a checked pack for a scope. See the module documentation.
///
/// # Errors
/// [`CompileError::TooLarge`] when the stylesheet is over the contract's `compiled_bytes`;
/// [`CompileError::Unusable`] when the input is not a checked pack.
pub fn compile_theme(input: &CompileInput<'_>) -> C<CompiledTheme> {
    let c = input.contract;
    let pack = input.pack;
    let id = pack.manifest.id.0.as_str();
    if !is_name(id) {
        return Err(unusable("the pack id is not a plain name"));
    }
    let modes: Vec<&'static str> = pack.manifest.modes.iter().map(|m| mode_name(*m)).collect();
    let scope = Scope {
        kind: input.scope,
        id: id.to_owned(),
        two_modes: modes.len() > 1,
    };
    let theme = theme_map(&pack.theme);
    let base = theme_map(input.base);
    let files: BTreeMap<&str, &[u8]> = input.files.iter().map(|f| (f.path, f.bytes)).collect();
    let mut assets = BTreeMap::new();
    for asset in &pack.assets {
        let bytes = files
            .get(asset.file.as_str())
            .ok_or_else(|| unusable("an asset of the pack is not among its files"))?;
        let compiled = compiled_asset(&scope, &asset.id, asset.media_type, bytes, false)?;
        assets.insert(asset.id.clone(), compiled);
    }
    let mut cx = Cx {
        c,
        pack,
        theme: &theme,
        modes: modes
            .iter()
            .map(|m| ModeValues::new(c, &base, &theme, m))
            .collect(),
        base_modes: modes
            .iter()
            .map(|m| ModeValues::new(c, &base, &Map::new(), m))
            .collect(),
        scope,
        assets,
        skipped: Vec::new(),
        pictures: Vec::new(),
    };

    let parts = parts::part_rules(&mut cx)?;
    let mut generated = Vec::new();
    for picture in &cx.pictures {
        let compiled = compiled_asset(
            &cx.scope,
            &picture.id,
            "image/svg+xml",
            picture.svg.as_bytes(),
            true,
        )?;
        generated.push((compiled, picture.svg.as_bytes().to_vec()));
    }
    let tokens = tokens::token_rules(&cx, &generated)?;

    let stylesheet = stylesheet(&cx, &tokens, &parts)?;
    let max = c.assets.limits.compiled_bytes;
    let size = measured_stylesheet_bytes(&stylesheet, &cx.scope);
    if size > max {
        return Err(CompileError::TooLarge { size, max });
    }
    check_output(&stylesheet, &cx.scope)?;

    let (runtime, runtime_pictures) = runtime::runtime(&cx, tokens.terminal_font.clone())?;
    for picture in &runtime_pictures {
        let compiled = compiled_asset(
            &cx.scope,
            &picture.id,
            "image/svg+xml",
            picture.svg.as_bytes(),
            true,
        )?;
        generated.push((compiled, picture.svg.as_bytes().to_vec()));
    }
    let contrast = crate::theme_contrast::contrast(&ContrastView {
        contract: c,
        modes: &cx.modes,
        parts: theme.get("parts").and_then(Value::as_object),
        art: theme.get("art").and_then(Value::as_object),
    });
    let mut compiled_assets: Vec<ThemeCompiledAsset> = cx.assets.values().cloned().collect();
    compiled_assets.extend(generated.iter().map(|(asset, _)| asset.clone()));
    let app_icon_path = pack.manifest.app_icon.as_deref().and_then(|icon_id| {
        compiled_assets
            .iter()
            .find(|a| !a.generated && a.id == icon_id)
            .map(|a| a.path.clone())
    });
    let preload_fonts = tokens.preload;
    let runtime_json =
        serde_json::to_string(&runtime).map_err(|_| unusable("the runtime object"))?;
    let assets_json =
        serde_json::to_string(&compiled_assets).map_err(|_| unusable("the asset list"))?;
    let mut hasher = blake3::Hasher::new();
    for part in [
        COMPILER_VERSION,
        stylesheet.as_str(),
        runtime_json.as_str(),
        assets_json.as_str(),
    ] {
        hasher.update(part.as_bytes());
        hasher.update(&[0]);
    }
    if let Some(icon_path) = app_icon_path.as_deref() {
        hasher.update(b"app_icon:");
        hasher.update(icon_path.as_bytes());
        hasher.update(&[0]);
    }
    Ok(CompiledTheme {
        pack: CompiledThemePack {
            id: pack.manifest.id.clone(),
            version: pack.manifest.version.clone(),
            modes: pack.manifest.modes.clone(),
            compiled_hash: Blake3Hash::new(hasher.finalize().to_hex().to_string()),
            stylesheet,
            assets: compiled_assets,
            preload_fonts,
            runtime,
            raw_css_path: None,
            app_icon_path,
        },
        generated,
        skipped: cx.skipped,
        contrast,
    })
}

/// The rules of the parts, in the order they are written.
#[derive(Default)]
struct PartRules {
    rules: Vec<Rule>,
    media_rules: Vec<MediaRule>,
    keyframes: BTreeMap<String, String>,
    /// Parts that need their own box, by name.
    isolate: BTreeSet<String>,
}

/// The token rules and the faces they name.
struct TokenRules {
    faces: Vec<String>,
    rules: Vec<Rule>,
    preload: Vec<String>,
    /// The terminal's font as a family list, when the theme sets one.
    terminal_font: Option<String>,
}

fn write_rule(out: &mut String, rule: &Rule) {
    write_rule_indented(out, rule, "");
}

fn write_rule_indented(out: &mut String, rule: &Rule, indent: &str) {
    if rule.declarations.is_empty() {
        return;
    }
    let _ = writeln!(out, "{indent}{} {{", rule.selector);
    for (property, value) in &rule.declarations {
        let _ = writeln!(out, "{indent}  {property}: {value};");
    }
    let _ = writeln!(out, "{indent}}}");
}

fn layer_names(c: &ThemeContract) -> C<String> {
    let names: Vec<&str> = c.layers.iter().map(|l| name(l)).collect::<C<_>>()?;
    Ok(names.join(", "))
}

fn stylesheet(cx: &Cx<'_>, tokens: &TokenRules, parts: &PartRules) -> C<String> {
    let c = cx.c;
    let (token_layer, part_layer, box_layer) = match cx.scope.kind {
        CompileScope::Builtin => ("theme", "pm-pack", "components"),
        CompileScope::Root | CompileScope::Preview => ("pm-pack", "pm-pack", "components"),
    };
    for layer in [token_layer, part_layer, box_layer] {
        if !c.layers.iter().any(|l| l == layer) {
            return Err(unusable(
                "the contract lacks a layer the compiler writes into",
            ));
        }
    }
    let mut out = format!(
        "/* The theme pack {} {}, compiled by the host. Generated: do not edit. */\n@layer {};\n",
        cx.scope.id,
        name_version(&cx.pack.manifest.version),
        layer_names(c)?
    );
    let mut layer = |name: &str, body: String| {
        if !body.is_empty() {
            let _ = write!(out, "@layer {name} {{\n{body}}}\n");
        }
    };
    let mut token_body = String::new();
    for face in &tokens.faces {
        token_body.push_str(face);
    }
    for rule in &tokens.rules {
        write_rule(&mut token_body, rule);
    }
    let mut part_body = String::new();
    for (kf_name, kf_body) in &parts.keyframes {
        let _ = write!(part_body, "@keyframes {} {{\n{kf_body}}}\n", name(kf_name)?);
    }
    for rule in &parts.rules {
        write_rule(&mut part_body, rule);
    }
    let mut media_groups: BTreeMap<&str, Vec<&Rule>> = BTreeMap::new();
    for entry in &parts.media_rules {
        if entry.rule.declarations.is_empty() {
            continue;
        }
        let group = media_groups.entry(entry.query.as_str()).or_default();
        if !group.contains(&&entry.rule) {
            group.push(&entry.rule);
        }
    }
    for (query, grouped) in media_groups {
        let _ = writeln!(part_body, "@media ({query}) {{");
        for rule in grouped {
            write_rule_indented(&mut part_body, rule, "  ");
        }
        part_body.push_str("}\n");
    }
    if cx.scope.kind != CompileScope::Builtin {
        let mut focus = Rule::new(format!("{} [data-part]:focus-visible", cx.scope.root(None)));
        focus.set("outline", "2px solid var(--ring)");
        focus.set("outline-offset", "2px");
        write_rule(&mut part_body, &focus);
    }
    let mut box_body = String::new();
    for part in &parts.isolate {
        let mut rule = Rule::new(format!(
            "{} :where([data-part=\"{}\"])",
            cx.scope.root(None),
            name(part)?
        ));
        rule.set("position", "relative");
        rule.set("isolation", "isolate");
        write_rule(&mut box_body, &rule);
    }
    if token_layer == part_layer {
        token_body.push_str(&part_body);
        layer(token_layer, token_body);
    } else {
        layer(token_layer, token_body);
        layer(part_layer, part_body);
    }
    layer(box_layer, box_body);
    Ok(out)
}

/// The pack version as the comment shows it: `MAJOR.MINOR.PATCH` only.
fn name_version(version: &str) -> &str {
    if !version.is_empty() && version.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        version
    } else {
        "?"
    }
}

/// The stylesheet size held against `assets.limits.compiled_bytes`.
///
/// In [`CompileScope::Preview`], packaged assets and generated pictures are inlined as base64
/// `data:` URLs rather than served at `/api/themes/<id>/assets/<hash>.<ext>`. Packaged assets
/// are already held to their own byte caps (`2 MiB` font / `4 MiB` image / `16 MiB` pack), so
/// preview compiles subtract each inline `data:` URL's byte excess over its root asset URL
/// length while keeping actual CSS rules strictly bounded by `compiled_bytes`.
fn measured_stylesheet_bytes(css: &str, scope: &Scope) -> u64 {
    if scope.kind != CompileScope::Preview {
        return css.len() as u64;
    }
    // Root asset URL shape: `/api/themes/<id>/assets/<64-hex-blake3>.<ext>`
    let route_base = "/api/themes/".len() + scope.id.len() + "/assets/".len() + 64 + 1;
    let mut excess: usize = 0;
    let mut rest = css;
    while let Some(at) = rest.find("url(\"data:") {
        let after_prefix = rest.get(at + 5..).unwrap_or_default();
        let Some(end_quote) = after_prefix.find('"') else {
            break;
        };
        let data_url = after_prefix.get(..end_quote).unwrap_or_default();
        let ext_len = data_url
            .strip_prefix("data:")
            .and_then(|s| s.split_once(";base64,"))
            .and_then(|(media_type, _)| extension(media_type).ok())
            .map_or(4, str::len);
        let route_len = route_base + ext_len;
        excess = excess.saturating_add(data_url.len().saturating_sub(route_len));
        rest = after_prefix.get(end_quote + 1..).unwrap_or_default();
    }
    css.len().saturating_sub(excess) as u64
}

/// The rules every stylesheet the compiler returns keeps, checked on the finished text: no
/// address but the theme's own, and nothing that ends a value or opens another rule from
/// inside one. Selectors are built from contract names by construction.
fn check_output(css: &str, scope: &Scope) -> C<()> {
    for refused in ["!important", "@import", "<", ">", "\\", "expression("] {
        // `>` and `<` never appear: the compiler writes no child combinator.
        if css.contains(refused) {
            return Err(unusable(
                "the stylesheet holds text the compiler never writes",
            ));
        }
    }
    let route = format!("url(\"/api/themes/{}/assets/", scope.id);
    let mut rest = css;
    while let Some(at) = rest.find("url(") {
        let tail = rest.get(at..).unwrap_or_default();
        let allowed = tail.starts_with(&route)
            || (scope.kind == CompileScope::Preview && tail.starts_with("url(\"data:"));
        if !allowed {
            return Err(unusable(
                "the stylesheet loads something outside the theme's assets",
            ));
        }
        let end = tail.find(')').unwrap_or(tail.len());
        let inside = tail.get(5..end.saturating_sub(1)).unwrap_or_default();
        if inside
            .bytes()
            .any(|b| !(b.is_ascii_alphanumeric() || b"/._-:;,+=".contains(&b)))
        {
            return Err(unusable("an asset address holds a character it never has"));
        }
        rest = tail.get(end..).unwrap_or_default();
    }
    if css.matches('{').count() != css.matches('}').count() {
        return Err(unusable("the stylesheet's braces do not pair"));
    }
    Ok(())
}

/// Whether an asset is a picture or a font, by its id.
fn asset_kind(pack: &CheckedThemePack, id: &str) -> Option<ThemeAssetKind> {
    pack.assets.iter().find(|a| a.id == id).map(|a| a.kind)
}
