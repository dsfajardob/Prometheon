//! Wire types of the diagnostics report (`doctor --json` and the in-app
//! Diagnostics page). The report names what was checked and how to fix it; it
//! never carries a credential, a token or the value of an environment variable.

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{
    ExtensionCompatibility, LanguageTag, LibrarySourceKind, PluginHostGrant, PluginId, PluginState,
    ThemePackId, ThemePackOrigin, ThemePackRefusal, ThemePackTouch,
};

/// Which prerequisite one diagnostics item checks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticCheckId {
    /// Git is installed and is 2.38 or newer.
    Git,
    /// One CLI harness is installed and signed in.
    Harness,
    /// A local port Prometheon listens on is free or already its own.
    Port,
    /// The app's data folder can be written.
    DataDir,
    /// The local server answers its health check.
    Server,
}

/// How bad one finding is. Ordered: the report's overall status is the worst item.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticSeverity {
    Ok,
    /// Prometheon runs, but something is missing or degraded.
    Warning,
    /// Prometheon cannot work until this is fixed.
    Error,
}

/// One checked prerequisite.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DiagnosticCheckItem {
    pub id: DiagnosticCheckId,
    /// What the item is about when a check repeats: a harness id, a port number
    /// or the data folder's path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    pub severity: DiagnosticSeverity,
    /// One plain sentence: what was found.
    pub summary: String,
    /// What the user can do about it; absent when the item is `ok`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remediation: Option<String>,
}

/// The whole diagnostics answer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DiagnosticsReport {
    /// The worst severity among `checks`.
    pub overall: DiagnosticSeverity,
    pub checks: Vec<DiagnosticCheckItem>,
    /// Every distinct remediation, errors before warnings.
    pub remediation_steps: Vec<String>,
    /// What is installed that Prometheon did not write: plugins, language packs and theme
    /// packs. A problem report shows with it when outside code, text or a look is involved.
    /// Never a check: it changes neither `overall` nor `checks`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extensions: Option<DiagnosticsExtensions>,
}

/// One installed plugin, as a problem report names it. No path and no URL: where it came from
/// is said by kind only.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DiagnosticPluginEntry {
    pub plugin_id: PluginId,
    pub name: String,
    pub version: String,
    /// The author as the manifest states it. Not checked by anyone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    /// A folder on this computer or a Git repository.
    pub source: LibrarySourceKind,
    pub state: PluginState,
    /// Turned on for the whole app.
    pub app_enabled: bool,
    /// How many projects turn it on themselves.
    pub projects_enabled: u32,
    /// The host grants it asks for.
    pub requested_grants: Vec<PluginHostGrant>,
    /// The host grants the user gave it for the whole app.
    pub granted: Vec<PluginHostGrant>,
    /// How many projects hold an answer of their own to one of its grants, yes or no.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub projects_with_own_grants: Option<u32>,
}

/// One installed language pack, as a problem report names it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DiagnosticLanguagePackEntry {
    pub language: LanguageTag,
    pub name: String,
    pub version: String,
    /// The author as the manifest states it. Not checked by anyone.
    pub author: String,
    pub compatibility: ExtensionCompatibility,
    /// Keys the pack translates in a form the core uses, of `english_keys`.
    pub translated: u32,
    pub english_keys: u32,
    /// It is the language the app is set to.
    pub active: bool,
}

/// One installed theme pack, as a problem report names it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DiagnosticThemePackEntry {
    pub id: ThemePackId,
    pub name: String,
    pub version: String,
    /// The author as the manifest states it. Not checked by anyone.
    pub author: String,
    pub origin: ThemePackOrigin,
    pub compatibility: ExtensionCompatibility,
    /// What it changes, as the host found it.
    pub touches: Vec<ThemePackTouch>,
    /// It is the look the app wears.
    pub active: bool,
    /// Its raw CSS is loaded: the look on screen is then not one Prometheon checked.
    pub raw_css_used: bool,
    /// Why it cannot be used although it is installed. Like everything in a problem report it
    /// holds no path of this computer and no URL: a refusal's free text is left out where it
    /// could hold one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unusable: Option<Box<ThemePackRefusal>>,
}

/// A pack that came with the app and that the first start did not install, with the reason,
/// which holds no path of this computer either.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DiagnosticRefusedThemePack {
    pub id: ThemePackId,
    pub refusal: ThemePackRefusal,
}

/// The theme packs of this install and what decides whether the look on screen is
/// Prometheon's. Whether the safe theme is on is a fact of one window, which the Diagnostics
/// page adds itself.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DiagnosticsThemes {
    pub packs: Vec<DiagnosticThemePackEntry>,
    /// The developer switch `appearance.raw_theme_css` is on.
    pub raw_css_enabled: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refused_bundled: Vec<DiagnosticRefusedThemePack>,
}

/// Everything installed that Prometheon did not write, by id and by tag. A kind added later
/// joins with a serde default, as `themes` did, so an older report still reads.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct DiagnosticsExtensions {
    pub plugins: Vec<DiagnosticPluginEntry>,
    pub language_packs: Vec<DiagnosticLanguagePackEntry>,
    #[serde(default)]
    pub themes: DiagnosticsThemes,
}
