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
//!   Both POST routes take a body of [`THEME_PACK_BODY_MAX_BYTES`].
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
/// The most bytes of the body of `POST /api/themes/preview` and of `POST /api/themes`, and so
/// of a single-file pack. It has room for the largest pack the contract allows (`pack_bytes`,
/// 16 MiB, read as the sum of the pack's files) with every asset as base64, which is a third
/// more, and for the JSON around it. A larger body is refused before it is read; the engine
/// still holds each file to the contract's own caps.
pub const THEME_PACK_BODY_MAX_BYTES: usize = 24 * 1024 * 1024;
/// The grammar of a [`ThemePackId`].
pub const THEME_PACK_ID_PATTERN: &str = "^[a-z][a-z0-9_-]{1,39}$";
/// The fewest and the most characters of a [`ThemePackId`], for a check written without a
/// pattern.
pub const THEME_PACK_ID_MIN_CHARS: usize = 2;
pub const THEME_PACK_ID_MAX_CHARS: usize = 40;

/// One JSON object of a pack, or of what the compiler makes of it, whose keys are names of the
/// theme contract. The wire fixes no key: the engine checks each against the contract.
pub type ThemeJsonObject = BTreeMap<String, serde_json::Value>;

/// A theme pack's id: 2 to 40 characters, a lowercase letter first, then lowercase letters,
/// digits, `-` and `_` ([`THEME_PACK_ID_PATTERN`]), such as `kiln` or `ink_2`. It is also the
/// pack's folder name once installed, so the pure check in `flow-engine` allows nothing else.
///
/// Two kinds of id match the grammar and are refused all the same: the ids the contract
/// reserves (`reserved_ids`, answered `builtin_theme`), and the device names of Windows (`con`,
/// `prn`, `aux`, `nul`, `com0` to `com9`, `lpt0` to `lpt9`, answered `unsafe_id`).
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

/// One thing a pack changes, as the `touches` of its manifest names it. A manifest states its
/// list and the host works the list out itself: a manifest whose list differs, compared as
/// sets, is refused, so the notice is true.
///
/// The names are the contract's (`touches.names`, from contract 1.1), and so is what each one
/// counts: the engine follows the contract, and the lines below only say it in short.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type,
)]
#[serde(rename_all = "snake_case")]
pub enum ThemePackTouch {
    /// A token of any group, the custom tokens and the terminal's colors included.
    Tokens,
    /// A font token (local families, packaged faces or a reference to a role), the terminal's
    /// font, or a packaged font file.
    Fonts,
    /// An icon set.
    Icons,
    /// A part style.
    Parts,
    /// A slot, whatever it picks: the shell's arrangement, an alternative, a voice, the margin
    /// notes.
    Layout,
    /// A field of the graph section.
    Graph,
    /// A field of the terminal section. A terminal color alone is `tokens`.
    Terminal,
    /// A packaged picture, or drawings.
    Images,
    /// A packaged sound.
    Sounds,
    /// A raw CSS file.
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
///
/// A mode, a touch or an asset kind this core does not know is not read past: the manifest
/// then does not read as this type. The engine therefore reads `schema_version` and `core.min`
/// from the plain JSON first, so that a pack written for a newer core answers
/// `needs_newer_core` and not `unreadable`.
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
    pub touches: Vec<ThemePackTouch>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub assets: Vec<ThemePackAsset>,
    /// The id of a packaged picture shown in the theme list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
    /// The id of a packaged picture used as the application icon while this theme is active.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_icon: Option<String>,
}

/// `theme.json`: the theme as its author wrote it, one object per section. The sections named
/// today are `tokens`, `parts` (an effect is a property of a part's style block), `slots` (a
/// voice and the margin-note switch are slots), `graph`, `terminal`, `art` (what fills each art
/// slot), `sprites`, `annotations` and `sounds`. Whatever a theme leaves out keeps the built-in
/// value.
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
/// catalog of packs. A local path is absolute; a relative one is refused as `unreadable`. No zip
/// and no tar: a pack passed around as one file is the single-file form.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ThemePackSource {
    /// A folder on this computer holding the manifest and the files it names.
    Folder { path: PathBuf },
    /// A single-file pack on this computer.
    File { path: PathBuf },
    /// A single-file pack the app read itself (a file picked in the browser).
    Inline { pack: Box<ThemePackFile> },
    /// A GitHub repository URL (`https://github.com/<owner>/<repo>[/tree/<ref>[/<subpath>]]`,
    /// `github.com/<owner>/<repo>`, or `<owner>/<repo>`) or direct HTTPS raw/release pack URL
    /// (`https://raw.githubusercontent.com/...` or `https://github.com/.../releases/download/.../*.prometheon-theme-pack.json`).
    #[serde(rename = "github")]
    GitHub {
        url: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        git_ref: Option<String>,
    },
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
    pub layer: ThemePackTouch,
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
    /// Entries checked and left out because this core never draws them (a guarded surface, a
    /// token block for a mode the pack does not have), as JSON paths in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ignored: Vec<String>,
    pub aliased: u32,
    pub aliases: Vec<ThemeAliasUse>,
    /// The pairs measured, lowest ratio first. Each meets its floor: one that does not is a
    /// refusal.
    pub contrast: Vec<ThemeContrastResult>,
    /// The advisory pairs of the contract (`contrast_advisories`: the terminal's ANSI colors on
    /// its background) that are under their floor, lowest ratio first. Warnings, each with its
    /// ratio and its floor: an advisory never refuses a pack and fails no check.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub advisories: Vec<ThemeContrastResult>,
    /// The assets and their sizes, by id.
    pub assets: Vec<ThemeAssetReport>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_css: Option<ThemeRawCssReport>,
}

/// What the two numbers of a `too_large` refusal count.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ThemeSizeUnit {
    /// The size of a file, of the pack as a whole, of the compiled stylesheet or of one text
    /// value.
    Bytes,
    /// How many of something a pack holds: assets, fonts, drawings.
    Entries,
    /// The longer side of a picture.
    Pixels,
    /// The length of a sound, rounded up to a whole second.
    Seconds,
}

/// Why an asset is refused. Closed, so that the app words each cause in its own language.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ThemeBadAssetCause {
    /// Its first bytes are not those of a format its kind allows.
    WrongFormat,
    /// A picture that moves.
    Animated,
    /// A link, not a file.
    Link,
    /// Its path leads outside the pack.
    OutsidePack,
    /// A file in the pack that the manifest does not list.
    Unlisted,
    /// The manifest lists it and the pack does not hold it.
    Missing,
}

/// Why a pack's raw CSS is refused. Closed, as [`ThemeBadAssetCause`] is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ThemeRawCssCause {
    /// A construct that takes an address: `url()`, `src()`, a string inside `image-set()` or
    /// `image()`, `@import`, `@font-face`, `@namespace`.
    TakesAddress,
    /// An unclosed block, string or comment.
    Malformed,
}

/// Why a pack is refused. Nothing is written when one is answered.
///
/// Every cause the app has to word is a code, a unit or a member of a closed list, never
/// English text. The two `reason` fields that stay text (`invalid_manifest`, `invalid_value`)
/// are details for the pack's author, shown as written, as for language packs.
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
    /// A cap of the contract is passed (`assets.limits`, `assets.kinds`, the most drawings).
    /// `path` is the file, the asset's id, or the path of what is over its cap; `size` is what
    /// was found and `max` the limit, both counted in `unit`. Raw CSS over its cap answers this
    /// code, in bytes.
    ///
    /// The count of a list that is a value (a dash, the layers of a shadow, the paths of an
    /// icon: whatever the contract bounds with `min_items` and `max_items`) is not answered
    /// here: it answers `out_of_bounds` with `items`, which can also say too few.
    TooLarge {
        path: String,
        size: u32,
        max: u32,
        unit: ThemeSizeUnit,
    },
    /// A value is not in one of the forms the contract gives its type. `reason` never quotes
    /// the value.
    InvalidValue {
        path: String,
        reason: String,
    },
    /// A number is outside the bounds the contract gives it. With `items`, the number is how
    /// many items a list holds, and the bounds are the fewest and the most it may hold.
    OutOfBounds {
        path: String,
        min: serde_json::Number,
        max: serde_json::Number,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        items: bool,
    },
    /// An asset cannot be used. `asset` is its id, or its path inside the pack when it has
    /// none. One over a cap of its kind (bytes, pixels, seconds) answers `too_large`.
    BadAsset {
        asset: String,
        cause: ThemeBadAssetCause,
    },
    /// A pair is under its floor. A pack tunes its own values; no floor is lowered for a pack.
    LowContrast {
        pair: ThemeContrastResult,
    },
    /// `touches` is not what the pack changes.
    TouchesMismatch {
        stated: Vec<ThemePackTouch>,
        found: Vec<ThemePackTouch>,
    },
    /// A text of the pack, its raw CSS included, looks like a credential
    /// (`definitions/secret-patterns.json`). `location` is a manifest field or a path; the
    /// refusal never repeats the text.
    SecretFound {
        location: String,
        pattern_id: String,
    },
    /// The raw CSS holds a construct that takes an address or is not well formed, at `line`.
    RawCssInvalid {
        line: u32,
        cause: ThemeRawCssCause,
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
    pub touches: Vec<ThemePackTouch>,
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
    /// Where the app loads it from, in one of two forms.
    ///
    /// - An installed pack: a path on the daemon that starts with `/`
    ///   (`/api/themes/<id>/assets/<hash>.<ext>`). The app puts the daemon's address before it.
    /// - A preview, where nothing is installed and no route serves the pack: a whole `data:`
    ///   URL. The app uses it as it is and never puts an address before it.
    ///
    /// `packages/ui` is handed the result of either.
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
    /// keeps its first-paint copy under this hash. It never covers the raw CSS: whether that
    /// is in use is read from `report.raw_css.used`.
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
    /// Where the daemon serves the manifest's `app_icon` picture, or a `data:` URL in a preview.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_icon_path: Option<String>,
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
    pub new_touches: Vec<ThemePackTouch>,
    /// The installed pack with this id is exactly this content: the notice worked out from the
    /// installed files, not from their record, has this notice's hash. Installing it again
    /// would change nothing. An install damaged by hand is therefore never `unchanged`, and a
    /// second install repairs it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unchanged: bool,
    /// The theme compiled for a preview subtree, for the specimen. Its data layers only: raw
    /// CSS is never previewed. Its assets are `data:` URLs ([`ThemeCompiledAsset::path`]), so a
    /// preview may weigh a third more than the pack. Missing when this core cannot use the
    /// pack.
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
    /// The dev build's sync of a sibling folder: the pack is recorded with the origin `dev`,
    /// which tells that sync which packs are its own to refresh. It is a label and grants
    /// nothing: the notice hash, every check and the raw CSS consent hold as for any install.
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
    /// The hash of the raw CSS notice the user confirmed. Needed to use it: without it, or
    /// with another hash than the pack's, the answer is `notice_not_confirmed`.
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
    /// The raw CSS notice the user confirmed for this version. The raw CSS is used only while
    /// this equals the hash of the pack's raw CSS notice as it is now, and the developer switch
    /// is on. Missing: not used.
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
    /// Where the daemon serves the manifest's `preview` picture: a path on the daemon, the
    /// first form of [`ThemeCompiledAsset::path`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_path: Option<String>,
    /// Where the daemon serves the manifest's `app_icon` picture: a path on the daemon, the
    /// first form of [`ThemeCompiledAsset::path`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_icon_path: Option<String>,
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
    /// Its name in English. The app words the built-in look from its own catalog.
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
    /// The pack the configuration names as the default (`definitions/bundled-themes.json`,
    /// D-108), installed or not, so that the list can mark it. The app wears it while
    /// `AppearancePreferences::theme_pack` was never set and the pack is installed and usable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_pack: Option<ThemePackId>,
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
                { "id": "grid", "kind": "image", "file": "assets/images/grid.webp" },
                { "id": "badge", "kind": "image", "file": "assets/images/badge.png" }
            ],
            "preview": "grid",
            "app_icon": "badge"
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
            json!({ "kind": "github", "url": "https://github.com/prometheon-ai/kiln" }),
            json!({ "kind": "github", "url": "prometheon-ai/kiln", "git_ref": "v1.0.0" }),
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
            "ignored": ["theme.json#/slots/question.layout"],
            "aliased": 1, "aliases": [{ "path": "icons.json#/sets/default/icons/house",
                                        "name": "home" }],
            "contrast": [pair, { "mode": "dark", "color": "foreground",
                                 "surface": "theme.json#/parts/card/fill", "ratio": 13,
                                 "floor": 4.5 }],
            "advisories": [{ "mode": "dark", "color": "term-ansi-4",
                             "surface": "term-background", "ratio": 2.1, "floor": 3 }],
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
            "raw_css_path": "/api/themes/phosphor/raw/r.css",
            "app_icon_path": "/api/themes/phosphor/assets/i.png"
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
            "app_icon_path": "/api/themes/phosphor/assets/i.png",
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
            "default_pack": "kiln", "installed": [installed]
        });
        assert_eq!(round_trip::<ThemesListResponse>(&list), Some(list));
        for refusal in [
            json!({ "code": "builtin_theme", "id": "base" }),
            json!({ "code": "too_large", "path": "theme.json", "size": 600_000, "max": 524_288,
                    "unit": "bytes" }),
            json!({ "code": "too_large", "path": "prometheon-theme.json#/assets", "size": 70,
                    "max": 64, "unit": "entries" }),
            json!({ "code": "too_large", "path": "grid", "size": 5000, "max": 4096,
                    "unit": "pixels" }),
            json!({ "code": "too_large", "path": "blip", "size": 6, "max": 5, "unit": "seconds" }),
            json!({ "code": "out_of_bounds", "path": "theme.json#/tokens/shared/radius/lg",
                    "min": 0, "max": 32 }),
            json!({ "code": "out_of_bounds", "path": "theme.json#/graph/edges/talk/dash",
                    "min": 0, "max": 4, "items": true }),
            json!({ "code": "bad_asset", "asset": "grid", "cause": "animated" }),
            json!({ "code": "bad_asset", "asset": "assets/images/extra.png", "cause": "unlisted" }),
            json!({ "code": "touches_mismatch", "stated": ["tokens"],
                    "found": ["tokens", "sounds"] }),
            json!({ "code": "raw_css_invalid", "line": 4, "cause": "takes_address" }),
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
    fn the_body_cap_and_the_id_lengths_follow_what_they_are_sized_for()
    -> Result<(), serde_json::Error> {
        let contract: Value =
            serde_json::from_str(include_str!("../../../definitions/theme-contract.json"))?;
        let limits = &contract["assets"]["limits"];
        // Every byte of the pack as base64, and each raw CSS byte as a JSON escape of six.
        let room = limits["pack_bytes"]
            .as_u64()
            .zip(limits["raw_css_bytes"].as_u64())
            .map(|(pack, css)| pack / 3 * 4 + css * 6);
        let cap = u64::try_from(THEME_PACK_BODY_MAX_BYTES).ok();
        assert!(
            room.zip(cap).is_some_and(|(room, cap)| room < cap),
            "{room:?}"
        );
        assert_eq!(
            THEME_PACK_ID_PATTERN,
            format!(
                "^[a-z][a-z0-9_-]{{{},{}}}$",
                THEME_PACK_ID_MIN_CHARS - 1,
                THEME_PACK_ID_MAX_CHARS - 1
            )
        );
        Ok(())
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
