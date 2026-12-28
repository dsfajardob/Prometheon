//! Theme packs (D-095 to D-113): a look other than the built-in one is an installable data pack.
//!
//! A pack is data and never code: the manifest ([`THEME_MANIFEST_FILE`]), the theme
//! (`theme.json`), an optional icon set and optional drawings (`icons.json`, `vectors.json`),
//! packaged fonts, pictures and one sound, and an optional stylesheet of the author's own (raw
//! CSS, D-104). The host parses every value into a typed value and writes the stylesheet itself.
//! Only the raw CSS reaches the page as its author wrote it, and only behind two keys.
//!
//! What a pack may name and set is data, not a type: `definitions/theme-contract.json`. So the
//! theme, the icon set, the drawings and the sections of the runtime object travel here as open
//! JSON objects keyed by the contract's names, and `flow-engine` checks them against the
//! contract it is handed. The caps on sizes and counts (`assets.limits`) and the ids no pack may
//! take (`reserved_ids`) are the contract's too. A name the contract lacks is reported and
//! ignored, never an error.
//!
//! Where it lives: an installed pack is app-level configuration, in
//! `{FLOW_DATA_DIR}/themes/<id>/` (its files and the install record). The core finds packs only
//! there: it never reads a sibling folder or the network.
//!
//! A pack is written by its author, not by Prometheon, and nobody reviews it: install shows a
//! [`ThemePackNotice`] first and writes nothing until the user confirms its hash.
//!
//! The saved choice is `AppearancePreferences::theme_pack`. An id whose pack is missing or
//! cannot be used shows the built-in look and the setting is kept.
//!
//! A **path** in a report or a refusal names a place in a pack: the file, then a JSON Pointer
//! (RFC 6901) inside it, as in `theme.json#/slots/nav.model`.
//!
//! Shared with the other pack kinds (`crate::extensions`): the core range, the compatibility
//! states, the install record and the manifest caps.
//!
//! Types only: no logic, no I/O. The pure checks and the compiler live in `flow-engine`.
//!
//! Routes (docs/plan/LINE-C-THEMES.md §6.5):
//! - `GET /api/themes`: a [`ThemesListResponse`]. A read: it changes nothing.
//! - `POST /api/themes/preview` with a [`ThemePackSource`]: a [`ThemePackPreview`]. Nothing is
//!   written. A pack for a newer core is previewed, with
//!   `compatibility.status = "needs_newer_core"`; every other problem of [`ThemePackRefusal`]
//!   refuses the preview too.
//! - `POST /api/themes` with an [`InstallThemePackRequest`]: 201 and the [`InstalledThemePack`].
//! - `GET /api/themes/{id}`: the [`InstalledThemePack`].
//! - `GET /api/themes/{id}/compiled`: a [`CompiledThemePack`].
//! - `GET /api/themes/{id}/assets/{hash}.{ext}`: an asset's bytes, immutable.
//! - `PUT /api/themes/{id}/raw-css` with a [`ThemeRawCssConsentRequest`]: the
//!   [`InstalledThemePack`].
//! - `GET /api/themes/{id}/raw/{hash}.css`: the checked raw CSS, while it is in use.
//! - `DELETE /api/themes/{id}`: 204. The app falls back to the built-in look.
//!
//! Applying a theme is the settings PATCH; it has no route of its own. Every refusal is the one
//! error envelope with [`crate::ApiErrorEnvelope::theme_refusal`].

use std::{collections::BTreeMap, fmt, path::PathBuf};

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{
    Blake3Hash, ExtensionCompatibility, ExtensionCoreRange, PackInstallRecord, impl_branded_id,
};

/// The pack format this core reads. Raised only on a breaking change of the format. It is not
/// the version of the theme contract, which a manifest names as `contract`.
pub const THEME_PACK_SCHEMA_VERSION: u32 = 1;
/// The manifest's file name, at the root of a pack folder.
pub const THEME_MANIFEST_FILE: &str = "prometheon-theme.json";
/// The theme's usual file name; the manifest names the real one.
pub const THEME_DEFAULT_THEME_FILE: &str = "theme.json";
/// The folder of installed packs inside the app's data folder.
pub const THEME_PACKS_DIR: &str = "themes";
/// The built-in look (D-101): what safe mode, locked surfaces and an install with no pack
/// wear. No pack may take this id, and `AppearancePreferences::theme_pack` names it to choose
/// the built-in look over the configured default pack.
pub const BUILTIN_THEME_ID: &str = "base";
/// The most entries each list of a [`ThemePackReport`] names; its counts are always whole.
pub const THEME_REPORT_MAX_LISTED: usize = 200;

/// One JSON object of a pack, or of what the compiler makes of it, whose keys are names of the
/// theme contract. The wire fixes no key: the engine checks each against the contract.
pub type ThemeJsonObject = BTreeMap<String, serde_json::Value>;

/// A theme pack's id. It is also the pack's folder name once installed, so the pure check in
/// `flow-engine` allows only a short lowercase name that is a safe folder name on every system,
/// and refuses the ids the contract reserves.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct ThemePackId(pub String);
impl_branded_id!(ThemePackId);

/// A color mode a pack carries. A pack with one mode decides the mode while it is active; the
/// saved mode (`AppearancePreferences::theme`) is left alone.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type,
)]
#[serde(rename_all = "snake_case")]
pub enum ThemePackMode {
    Light,
    Dark,
}

/// One thing a pack changes. A manifest states its list and the host works the list out
/// itself: a manifest that says otherwise is refused, so the notice is true.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type,
)]
#[serde(rename_all = "snake_case")]
pub enum ThemeTouch {
    /// A token: color, type, radius, density, control sizes, elevation, motion.
    Tokens,
    /// A packaged font.
    Fonts,
    /// The icon set.
    Icons,
    /// A part style, its effects included.
    Parts,
    /// A slot: an alternative of the host, a voice, the margin notes.
    Layout,
    Graph,
    Terminal,
    /// A packaged picture, a sprite or a drawing.
    Images,
    Sounds,
    /// The author's own stylesheet.
    RawCss,
}

#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type,
)]
#[serde(rename_all = "snake_case")]
pub enum ThemeAssetKind {
    Font,
    Image,
    Sound,
}

/// One packaged file of a pack, as its manifest lists it. A file the manifest does not list is
/// refused.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ThemePackAsset {
    /// The name the theme refers to it by; a pack name of the contract (`naming.pack_names`).
    pub id: String,
    pub kind: ThemeAssetKind,
    /// Its path inside the pack, with `/` between the parts (`assets/fonts/Mono.woff2`).
    pub file: String,
    /// A variable font only: the axes it has (`wght`, `wdth`, `slnt`, `opsz`, `ital`). A theme
    /// may set no other axis on it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub axes: Vec<String>,
}

/// `prometheon-theme.json`: what a pack is, who made it and what it changes. A field this core
/// does not know is read past and is not installed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ThemePackManifest {
    /// [`THEME_PACK_SCHEMA_VERSION`].
    pub schema_version: u32,
    pub id: ThemePackId,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// The pack's own version, `MAJOR.MINOR.PATCH`.
    pub version: String,
    /// Who made it. Shown in the notice before install: the pack is theirs, not Prometheon's.
    pub author: String,
    /// Shown as text. The app never opens or fetches it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub homepage: Option<String>,
    /// An SPDX license identifier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
    /// A core newer than `max` still uses the pack: what the core added since keeps the
    /// built-in look.
    pub core: ExtensionCoreRange,
    /// The version of the theme contract the author wrote against.
    pub contract: u32,
    /// One or both.
    pub modes: Vec<ThemePackMode>,
    /// The theme's file name beside the manifest: a plain `.json` file name, no folder. So
    /// are `icons` and `vectors`.
    pub theme: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icons: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vectors: Option<String>,
    /// The raw CSS's file name beside the manifest: a plain `.css` file name. A pack that has
    /// one lists `raw_css` in `touches`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_css: Option<String>,
    pub touches: Vec<ThemeTouch>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assets: Vec<ThemePackAsset>,
    /// The id of a packaged picture shown in the theme list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
}

/// `theme.json`: the theme as its author wrote it, one object per section. The sections named
/// today are `tokens`, `parts` (an effect is a property of a part's style block), `slots` (a
/// voice and the margin-note switch are slots), `graph`, `terminal`, `sprites`, `annotations`
/// and `sounds`. Whatever a theme leaves out keeps the built-in value.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct ThemePackTheme(pub ThemeJsonObject);

/// A whole pack in one JSON file (`<id>.prometheon-theme-pack.json`): what a user picks when a
/// pack is passed around as a single file, and what an install sends inline. It is the only
/// archive form.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ThemePackFile {
    pub manifest: ThemePackManifest,
    pub theme: ThemePackTheme,
    /// `icons.json`: `{ sets: { <context>: set } }`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icons: Option<ThemeJsonObject>,
    /// `vectors.json`: `{ drawings: { <id>: drawing } }`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vectors: Option<ThemeJsonObject>,
    /// The raw CSS as text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_css: Option<String>,
    /// The bytes of each asset the manifest lists, by asset id, as standard base64.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub assets: BTreeMap<String, String>,
}

/// Where a pack to preview or install comes from. Always something the user picked: there is no
/// catalog of packs and nothing is fetched. A path is absolute; a relative one is refused as
/// `unreadable`. No zip and no tar: a pack passed around as one file is the single-file form.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ThemePackSource {
    /// A folder on this computer holding the manifest and the files it names.
    Folder { path: PathBuf },
    /// A single-file pack on this computer.
    File { path: PathBuf },
    /// A single-file pack the app read itself (a file picked in the browser).
    Inline { pack: Box<ThemePackFile> },
}

/// The contrast of one pair in one mode, as the engine measured it: a pair of the contract
/// (`contrast_pairs`), or one it derived from a part style, an effect or a picture.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ThemeContrastResult {
    pub mode: ThemePackMode,
    /// The text or the signal: the name of its color token, or the path of the value when the
    /// pack writes the color itself.
    pub color: String,
    /// What lies under it, named the same way.
    pub surface: String,
    /// The part the pair holds for, when it is not every use of the two.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub part: Option<String>,
    /// The worst ratio found, to 1: `4.5` is 4.5:1.
    pub ratio: serde_json::Number,
    /// The floor the pair is held to.
    pub floor: serde_json::Number,
}

/// How many entries of one layer of a pack this core applies.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ThemeLayerCount {
    pub layer: ThemeTouch,
    pub applied: u32,
}

/// A name the pack reaches through an alias of the contract. It works; `name` is the one to
/// write today.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ThemeAliasUse {
    pub path: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ThemeAssetReport {
    pub id: String,
    pub kind: ThemeAssetKind,
    pub bytes: u32,
}

/// That a pack carries raw CSS, its size and whether it is used. Never what it does: the host
/// cannot check that.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ThemeRawCssReport {
    pub bytes: u32,
    /// It is loaded: the developer switch is on and the user confirmed this version's raw CSS.
    pub used: bool,
}

/// What a pack brings to this core. Nothing here refuses a pack: an unknown name is ignored.
/// Each list names at most [`THEME_REPORT_MAX_LISTED`] entries; the counts are whole.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ThemePackReport {
    /// The layers the pack sets something in, each with how many of its entries apply.
    pub applied: Vec<ThemeLayerCount>,
    /// Names this core's contract does not have: reported and ignored.
    pub unknown: u32,
    /// Their paths, in path order.
    pub unknown_names: Vec<String>,
    pub aliased: u32,
    pub aliases: Vec<ThemeAliasUse>,
    /// The pairs measured, lowest ratio first. Each meets its floor: one that does not is a
    /// refusal, never a warning.
    pub contrast: Vec<ThemeContrastResult>,
    /// The assets and their sizes, by id.
    pub assets: Vec<ThemeAssetReport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_css: Option<ThemeRawCssReport>,
}

/// Why a pack is refused. Nothing is written when one is answered.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "code", rename_all = "snake_case")]
pub enum ThemePackRefusal {
    /// The source cannot be read as a pack: a missing file, a link, a path that is not
    /// absolute, something that is not JSON. `detail` never quotes the file's content.
    Unreadable {
        detail: String,
    },
    /// The id is not a safe folder name.
    UnsafeId {
        id: String,
    },
    /// The id is one the contract reserves: a pack may not replace the built-in look.
    BuiltinTheme {
        id: String,
    },
    UnsupportedSchemaVersion {
        schema_version: u32,
    },
    /// A manifest field is missing, too long or not in its form; `field` names it.
    InvalidManifest {
        field: String,
        reason: String,
    },
    NeedsNewerCore {
        core: String,
        min: String,
    },
    /// A cap of the contract is passed. `path` is the file, the asset's id, or the path of the
    /// list or the value over its cap; `size` and `max` are bytes, or entries for a list.
    TooLarge {
        path: String,
        size: u32,
        max: u32,
    },
    /// A value is not in one of the forms the contract gives its type. `reason` never quotes
    /// the value.
    InvalidValue {
        path: String,
        reason: String,
    },
    /// A number is outside the bounds the contract gives it.
    OutOfBounds {
        path: String,
        min: serde_json::Number,
        max: serde_json::Number,
    },
    /// Wrong first bytes for its kind, an animated picture, a link, a path outside the pack, a
    /// file the manifest does not list or a listed file that is missing. `asset` is its id, or
    /// its path inside the pack when it has none.
    BadAsset {
        asset: String,
        reason: String,
    },
    /// A pair is under its floor. A pack tunes its own values; no floor is lowered for a pack.
    LowContrast {
        pair: ThemeContrastResult,
    },
    /// `touches` is not what the pack changes.
    TouchesMismatch {
        stated: Vec<ThemeTouch>,
        found: Vec<ThemeTouch>,
    },
    /// A text of the pack, its raw CSS included, looks like a credential
    /// (`definitions/secret-patterns.json`). `location` is a manifest field or a path; the
    /// refusal never repeats the text.
    SecretFound {
        location: String,
        pattern_id: String,
    },
    /// The raw CSS holds a construct that takes an address, is not well formed or is over its
    /// cap.
    RawCssInvalid {
        line: u32,
        reason: String,
    },
    /// A consent to raw CSS was sent while the developer switch is off.
    RawCssOff,
    /// Nothing in the pack is something this core can apply.
    NothingToUse,
    /// The install did not confirm the notice, or the pack changed since the notice was shown.
    /// The same holds for a raw CSS notice.
    NoticeNotConfirmed,
    /// A pack with this id is installed; send `replace` to put this one in its place.
    AlreadyInstalled {
        id: ThemePackId,
    },
    NotInstalled {
        id: ThemePackId,
    },
    TooManyPacks {
        max: u32,
    },
}

/// What the user reads and ticks before a pack's raw CSS is used (D-104). Asked per pack
/// version, and offered only while the developer switch is on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ThemeRawCssNotice {
    pub bytes: u32,
    /// Covers the pack's id, its version and the stylesheet: a new version asks again.
    pub notice_hash: Blake3Hash,
    /// The stylesheet as text, for "Show the CSS". In a preview and in
    /// `GET /api/themes/{id}`; left out of the list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub css: Option<String>,
}

/// What the user reads and confirms before a pack is installed. Every field is worked out by
/// the host from the pack's content; the words around them are the host's own.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ThemePackNotice {
    pub id: ThemePackId,
    pub name: String,
    pub version: String,
    /// The pack's author as its manifest states it. Not checked by anyone.
    pub author: String,
    /// Always false: no one at Prometheon reviews a pack.
    pub reviewed_by_prometheon: bool,
    /// What the pack changes, as the host found it.
    pub touches: Vec<ThemeTouch>,
    pub modes: Vec<ThemePackMode>,
    /// How many of its names this core does not know and will ignore.
    pub ignored: u32,
    /// The pack carries raw CSS: the block the notice adds about it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_css: Option<ThemeRawCssNotice>,
    /// Covers every file of the pack, the raw CSS and the assets included: an install confirms
    /// exactly this content.
    pub notice_hash: Blake3Hash,
}

/// A packaged asset, or a picture the compiler generated from path data (a frame, a mark, a
/// tile), as the app loads it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ThemeCompiledAsset {
    /// The asset's id in the manifest; for a generated picture, the name the compiler gave it.
    pub id: String,
    pub hash: Blake3Hash,
    pub media_type: String,
    /// Where the app loads it from, without the daemon's own address: for an installed pack
    /// `/api/themes/<id>/assets/<hash>.<ext>`. The app joins the two; `packages/ui` is handed
    /// the result.
    pub path: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub generated: bool,
}

/// What of a compiled theme a stylesheet cannot carry, read by the app's code. Each section is
/// an object keyed by the contract's names, holding only what the pack sets and this core
/// knows: the app answers the built-in value for the rest.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ThemePackRuntime {
    /// Slot name to the value the pack picks. A voice is a slot: its words are the host's own
    /// catalog keys, never the pack's (D-111).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub slots: ThemeJsonObject,
    /// The anchors of margin notes that may show. Missing: every anchor may.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub annotations: Option<Vec<String>>,
    /// The graph section as the contract shapes it (background, edges, ports, charts), every
    /// value checked.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub graph: ThemeJsonObject,
    /// The terminal section as the contract shapes it. Its colors are handed over as
    /// `#rrggbb`, the form xterm reads.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub terminal: ThemeJsonObject,
    /// Icon context to the set the host draws from.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub icons: ThemeJsonObject,
    /// Art slot to what fills it (a picture, a drawing or a sprite), each naming an entry of
    /// [`CompiledThemePack::assets`] by id.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub art: ThemeJsonObject,
    /// Sound slot to the id of its asset.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub sounds: ThemeJsonObject,
}

/// A theme as the host compiled it: the stylesheet it wrote and the runtime object. Derived on
/// read and never stored. The app keeps a first-paint copy of it, which never holds raw CSS.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct CompiledThemePack {
    pub id: ThemePackId,
    pub version: String,
    pub modes: Vec<ThemePackMode>,
    /// Changes when the pack changes and when a core update compiles it differently. The app
    /// keeps its first-paint copy under this hash.
    pub compiled_hash: Blake3Hash,
    pub stylesheet: String,
    /// Every asset the stylesheet or the runtime object names.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assets: Vec<ThemeCompiledAsset>,
    /// The ids of the fonts in `assets` to load before first paint.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub preload_fonts: Vec<String>,
    pub runtime: ThemePackRuntime,
    /// Where the daemon serves the pack's raw CSS (`/api/themes/<id>/raw/<hash>.css`). Set only
    /// while the developer switch is on and the user confirmed this version's raw CSS.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_css_path: Option<String>,
}

/// What installing a pack would bring, shown before the user confirms.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ThemePackPreview {
    pub manifest: ThemePackManifest,
    pub compatibility: ExtensionCompatibility,
    pub report: ThemePackReport,
    pub notice: ThemePackNotice,
    /// The installed pack with this id that the install would replace, when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaces_version: Option<String>,
    /// An update only: the installed pack's author, when this one's differs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub replaces_author: Option<String>,
    /// An update only: what this pack touches that the installed one does not.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub new_touches: Vec<ThemeTouch>,
    /// The installed pack with this id is exactly this content: the notice worked out from the
    /// installed files, not from their record, has this notice's hash. Installing it again
    /// would change nothing. An install damaged by hand is therefore never `unchanged`, and a
    /// second install repairs it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unchanged: bool,
    /// The theme compiled for a preview subtree, for the specimen. Its data layers only: raw
    /// CSS is never previewed. Missing when this core cannot use the pack.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compiled: Option<Box<CompiledThemePack>>,
}

/// Installs a pack the user confirmed. Refused with `NoticeNotConfirmed` when the pack no
/// longer has the hash of the notice the user saw.
///
/// Everything the request needs comes from the preview, so a client without a screen (a
/// developer's own script) can install too: preview the source, send the same source back with
/// `notice.notice_hash`, and set `replace` when the preview names a `replaces_version`.
/// Installing content that is already installed changes nothing and answers the installed pack.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct InstallThemePackRequest {
    pub source: ThemePackSource,
    pub confirmed_notice_hash: Blake3Hash,
    /// Put this pack in the place of an installed one with the same id.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub replace: bool,
    /// The consent to the pack's raw CSS: `notice.raw_css.notice_hash`, sent only when the user
    /// ticked it. Without it the pack installs and its raw CSS stays unused. Refused as
    /// `raw_css_off` while the developer switch is off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirmed_raw_css_notice_hash: Option<Blake3Hash>,
    /// The dev build's sync of a sibling folder: the pack is recorded with the origin `dev`.
    /// No request can ask for `bundled`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub dev: bool,
}

/// `PUT /api/themes/{id}/raw-css`: records or withdraws the consent to this pack version's raw
/// CSS. Refused as `raw_css_off` while the developer switch is off.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ThemeRawCssConsentRequest {
    /// Use the pack's raw CSS, or stop using it.
    #[serde(rename = "use")]
    pub use_raw_css: bool,
    /// The hash of the raw CSS notice the user confirmed. Needed to use it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirmed_notice_hash: Option<Blake3Hash>,
}

/// How a pack came to be installed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ThemePackOrigin {
    /// The user installed it from a source they picked.
    User,
    /// It came with the app and the first start installed it, through the same checks. The
    /// user can remove it.
    Bundled,
    /// The dev build installed it from a sibling folder.
    Dev,
}

/// `install.json` of a theme pack: the record every pack kind keeps and, beside it, what only
/// a theme keeps.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ThemePackInstallRecord {
    /// `content_hash` covers every file of the pack as the core wrote it.
    #[serde(flatten)]
    pub pack: PackInstallRecord,
    pub origin: ThemePackOrigin,
    /// The raw CSS notice the user confirmed for this version. Missing: its raw CSS is not
    /// used, whatever the developer switch says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirmed_raw_css_notice_hash: Option<Blake3Hash>,
}

/// One installed pack, as the list shows it. It is checked and its report computed on every
/// read against this core's contract, so both are right after a core update too.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct InstalledThemePack {
    pub manifest: ThemePackManifest,
    pub compatibility: ExtensionCompatibility,
    pub report: ThemePackReport,
    pub record: ThemePackInstallRecord,
    /// [`CompiledThemePack::compiled_hash`], so the app sees a changed pack without fetching
    /// the stylesheet. Missing when the pack cannot be used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compiled_hash: Option<Blake3Hash>,
    /// Where the daemon serves the manifest's `preview` picture, as
    /// [`ThemeCompiledAsset::path`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_path: Option<String>,
    /// The pack carries raw CSS: the notice to confirm before it is used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_css: Option<ThemeRawCssNotice>,
    /// Why the pack cannot be used although it is installed: it no longer passes the checks,
    /// after a core update or a change by hand. The app shows the built-in look.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unusable: Option<Box<ThemePackRefusal>>,
}

/// The look built into the core.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct BuiltinTheme {
    /// [`BUILTIN_THEME_ID`].
    pub id: ThemePackId,
    pub name: String,
    pub modes: Vec<ThemePackMode>,
}

/// `GET /api/themes`: the built-in look, then the installed packs by id.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ThemesListResponse {
    /// This core's version, the one a pack's `core` range is read against.
    pub core_version: String,
    /// The version of the theme contract this core reads.
    pub contract_version: u32,
    pub builtin: BuiltinTheme,
    pub installed: Vec<InstalledThemePack>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn round_trip<T: Serialize + for<'de> Deserialize<'de>>(input: &Value) -> Option<Value> {
        let parsed: T = serde_json::from_value(input.clone()).ok()?;
        serde_json::to_value(parsed).ok()
    }

    fn manifest() -> Value {
        json!({
            "schema_version": 1, "id": "phosphor", "name": "Phosphor",
            "description": "A green terminal look.", "version": "1.0.0", "author": "Ada",
            "license": "MIT", "core": { "min": "0.2.0", "max": "0.2.0" }, "contract": 1,
            "modes": ["dark"], "theme": "theme.json", "icons": "icons.json",
            "vectors": "vectors.json", "raw_css": "raw.css",
            "touches": ["tokens", "fonts", "layout", "images", "raw_css"],
            "assets": [
                { "id": "mono", "kind": "font", "file": "assets/fonts/Mono.woff2",
                  "axes": ["wght"] },
                { "id": "grid", "kind": "image", "file": "assets/images/grid.webp" }
            ],
            "preview": "grid"
        })
    }

    #[test]
    fn pack_files_round_trip_and_keep_names_the_wire_does_not_know() {
        let manifest = manifest();
        assert_eq!(
            round_trip::<ThemePackManifest>(&manifest),
            Some(manifest.clone())
        );
        // A section and a slot no contract has yet travel untouched: the engine reports them.
        let theme = json!({
            "tokens": { "dark": { "color": { "canvas": "oklch(0.12 0.02 150)" } } },
            "slots": { "nav.model": "topbar", "voice.hero": "sentence", "later.slot": 3 },
            "later_section": { "any": [1, 2.5, null] }
        });
        assert_eq!(round_trip::<ThemePackTheme>(&theme), Some(theme.clone()));
        let pack = json!({
            "manifest": manifest, "theme": theme,
            "icons": { "sets": { "default": { "grid": 24, "icons": { "home": ["M3 9l9-7"] } } } },
            "vectors": { "drawings": {} }, "raw_css": ".x { color: red }",
            "assets": { "grid": "UklGRg==", "mono": "d09GMg==" }
        });
        assert_eq!(round_trip::<ThemePackFile>(&pack), Some(pack.clone()));
        for source in [
            json!({ "kind": "folder", "path": "/packs/phosphor" }),
            json!({ "kind": "file", "path": "/packs/phosphor.prometheon-theme-pack.json" }),
            json!({ "kind": "inline", "pack": pack }),
        ] {
            assert_eq!(round_trip::<ThemePackSource>(&source), Some(source));
        }
    }

    #[test]
    fn route_shapes_round_trip() {
        let manifest = manifest();
        let raw_notice = json!({ "bytes": 17, "notice_hash": "r", "css": ".x { color: red }" });
        let pair = json!({ "mode": "dark", "color": "card-foreground", "surface": "card",
                           "part": "stat-value", "ratio": 12.4, "floor": 3 });
        let report = json!({
            "applied": [{ "layer": "tokens", "applied": 3 }, { "layer": "layout", "applied": 2 }],
            "unknown": 1, "unknown_names": ["theme.json#/slots/later.slot"],
            "aliased": 1, "aliases": [{ "path": "icons.json#/sets/default/icons/house",
                                        "name": "home" }],
            "contrast": [pair, { "mode": "dark", "color": "foreground",
                                 "surface": "theme.json#/parts/card/fill", "ratio": 13,
                                 "floor": 4.5 }],
            "assets": [{ "id": "grid", "kind": "image", "bytes": 2048 }],
            "raw_css": { "bytes": 17, "used": false }
        });
        let compiled = json!({
            "id": "phosphor", "version": "1.0.0", "modes": ["dark"], "compiled_hash": "c",
            "stylesheet": "@layer pm-guard;",
            "assets": [
                { "id": "mono", "hash": "a", "media_type": "font/woff2",
                  "path": "/api/themes/phosphor/assets/a.woff2" },
                { "id": "frame-card-dark", "hash": "b", "media_type": "image/svg+xml",
                  "path": "/api/themes/phosphor/assets/b.svg", "generated": true }
            ],
            "preload_fonts": ["mono"],
            "runtime": {
                "slots": { "nav.model": "topbar", "voice.hero": "sentence" },
                "annotations": ["home.live"],
                "graph": { "ports": "socket", "charts": { "fills": ["solid", "hatch"] } },
                "terminal": { "background": "#001a00", "cursor": "block" }
            },
            "raw_css_path": "/api/themes/phosphor/raw/r.css"
        });
        assert_eq!(
            round_trip::<CompiledThemePack>(&compiled),
            Some(compiled.clone())
        );
        let preview = json!({
            "manifest": manifest, "compatibility": { "status": "compatible" }, "report": report,
            "notice": { "id": "phosphor", "name": "Phosphor", "version": "1.0.0", "author": "Ada",
                        "reviewed_by_prometheon": false,
                        "touches": ["tokens", "fonts", "layout", "images", "raw_css"],
                        "modes": ["dark"], "ignored": 1, "raw_css": raw_notice,
                        "notice_hash": "h" },
            "replaces_version": "0.9.0", "replaces_author": "Bea", "new_touches": ["images"],
            "unchanged": true, "compiled": compiled
        });
        assert_eq!(round_trip::<ThemePackPreview>(&preview), Some(preview));
        for request in [
            json!({ "source": { "kind": "folder", "path": "/packs/phosphor" },
                    "confirmed_notice_hash": "h" }),
            json!({ "source": { "kind": "file", "path": "/packs/phosphor.json" },
                    "confirmed_notice_hash": "h", "replace": true,
                    "confirmed_raw_css_notice_hash": "r", "dev": true }),
        ] {
            assert_eq!(
                round_trip::<InstallThemePackRequest>(&request),
                Some(request)
            );
        }
        for consent in [
            json!({ "use": true, "confirmed_notice_hash": "r" }),
            json!({ "use": false }),
        ] {
            assert_eq!(
                round_trip::<ThemeRawCssConsentRequest>(&consent),
                Some(consent)
            );
        }
        let installed = json!({
            "manifest": manifest,
            "compatibility": { "status": "outdated", "core": "0.3.0", "max": "0.2.0" },
            "report": report,
            "record": { "installed_at_utc_ms": 1, "confirmed_notice_hash": "h",
                        "content_hash": "c", "origin": "bundled",
                        "confirmed_raw_css_notice_hash": "r" },
            "compiled_hash": "c", "preview_path": "/api/themes/phosphor/assets/g.webp",
            "raw_css": { "bytes": 17, "notice_hash": "r" },
            "unusable": { "code": "low_contrast", "pair": pair }
        });
        assert_eq!(
            round_trip::<InstalledThemePack>(&installed),
            Some(installed.clone())
        );
        let list = json!({
            "core_version": "0.2.0", "contract_version": 1,
            "builtin": { "id": "base", "name": "Base", "modes": ["light", "dark"] },
            "installed": [installed]
        });
        assert_eq!(round_trip::<ThemesListResponse>(&list), Some(list));
        for refusal in [
            json!({ "code": "builtin_theme", "id": "base" }),
            json!({ "code": "too_large", "path": "theme.json", "size": 600_000, "max": 524_288 }),
            json!({ "code": "out_of_bounds", "path": "theme.json#/tokens/shared/radius/lg",
                    "min": 0, "max": 32 }),
            json!({ "code": "bad_asset", "asset": "grid", "reason": "It is an animated picture." }),
            json!({ "code": "touches_mismatch", "stated": ["tokens"],
                    "found": ["tokens", "sounds"] }),
            json!({ "code": "raw_css_invalid", "line": 4, "reason": "url() takes an address." }),
            json!({ "code": "raw_css_off" }),
            json!({ "code": "already_installed", "id": "phosphor" }),
        ] {
            assert_eq!(round_trip::<ThemePackRefusal>(&refusal), Some(refusal));
        }
    }

    #[test]
    fn a_manifest_needs_only_its_required_fields() {
        let manifest = json!({
            "schema_version": 1, "id": "plain", "name": "Plain", "version": "0.1.0",
            "author": "Ada", "core": { "min": "0.1.0" }, "contract": 1,
            "modes": ["light", "dark"], "theme": "theme.json",
            "touches": ["tokens", "fonts", "layout"]
        });
        assert_eq!(
            round_trip::<ThemePackManifest>(&manifest),
            Some(manifest.clone())
        );
        // A field of a later format is read past, not refused.
        let mut later = manifest.clone();
        later["later_field"] = json!(true);
        assert_eq!(round_trip::<ThemePackManifest>(&later), Some(manifest));
    }

    #[test]
    fn a_diagnostics_report_written_before_themes_still_reads() {
        let old = json!({ "plugins": [], "language_packs": [] });
        let read: Option<crate::DiagnosticsExtensions> = serde_json::from_value(old).ok();
        assert_eq!(read, Some(crate::DiagnosticsExtensions::default()));
        let themes = json!({
            "plugins": [], "language_packs": [],
            "themes": {
                "packs": [{
                    "id": "phosphor", "name": "Phosphor", "version": "1.0.0", "author": "Ada",
                    "origin": "dev", "compatibility": { "status": "compatible" },
                    "touches": ["tokens", "raw_css"], "active": true, "raw_css_used": true
                }],
                "raw_css_enabled": true,
                "refused_bundled": [{ "id": "kiln", "refusal": { "code": "nothing_to_use" } }]
            }
        });
        assert_eq!(
            round_trip::<crate::DiagnosticsExtensions>(&themes),
            Some(themes)
        );
    }

    #[test]
    fn a_theme_install_record_reads_as_the_shared_record_too() {
        let record = json!({ "installed_at_utc_ms": 7, "confirmed_notice_hash": "h",
                             "content_hash": "c", "origin": "user" });
        assert_eq!(
            round_trip::<ThemePackInstallRecord>(&record),
            Some(record.clone())
        );
        let shared: Option<PackInstallRecord> = serde_json::from_value(record).ok();
        assert_eq!(shared.map(|r| r.content_hash), Some(Blake3Hash::from("c")));
    }
}
