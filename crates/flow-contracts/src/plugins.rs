//! Plugin platform contracts (EPC-024): the parts of manifest v2, the install record, the trust
//! review, compatibility, enablement, the surfaces the host draws from plugin data, and the
//! plugin API's requests, answers and refusals.
//!
//! Types only: no logic, no I/O. The pure checks live in `flow-engine` (`plugin_manifest`).
//!
//! Line C (D-093, D-094): the core holds no code of any plugin. What a plugin needs from the
//! host it asks for through the host API of [`crate::plugin_host`] (runs, proposals, behind
//! grants the user gives), and every screen it has is a declared view, whose parts are in
//! [`crate::plugin_views`]. `host_module` and `ui_module` are gone from host API 2.
//!
//! Zero credentials (HC2): no type here holds a secret value. Every environment entry is a
//! variable NAME that the manifest validator checks as an identifier (`[A-Za-z_][A-Za-z0-9_]*`);
//! values come from the user's own environment at run time and are never stored. The UI only
//! learns whether a variable is set ([`PluginEnvVarStatus`]). A plugin's runtime data lives only
//! in `WorkspacePaths::plugin_data_dir` (HC8).

use std::{collections::BTreeMap, fmt, path::PathBuf};

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{
    AgentId, Blake3Hash, FlowId, LibrarySourceId, NodeId, PluginCapabilityKind, PluginSettingField,
    ProjectId, PrometheonPluginManifest, RunId, impl_branded_id,
    plugin_host::{
        PluginGrantSetting, PluginGrantsView, PluginHostGrant, PluginHostListenerDef,
        PluginHostRefusal, PluginProposalStatus, PluginThirdPartyNotice,
    },
    plugin_views::{
        PluginActionCall, PluginActionPresentation, PluginActionScope, PluginBadge,
        PluginChartScale, PluginChartSeries, PluginChartType, PluginFormField, PluginFormSubmit,
        PluginGraphEdgeConfidence, PluginGraphLayout, PluginKeyValueFormat, PluginMatrixCell,
        PluginMatrixColumn, PluginMatrixFilter, PluginMatrixRow, PluginTableColumn,
        PluginTableFilter, PluginTableRow, PluginTone, PluginViewSection,
    },
};

/// The host's plugin API version. Raised only on a breaking change; a plugin declares the range
/// it supports in `PrometheonPluginManifest::host_api`.
pub const PLUGIN_HOST_API_VERSION: u32 = 2;

/// Token budget of a context provider that declares no `max_tokens`.
pub const PLUGIN_CONTEXT_DEFAULT_MAX_TOKENS: u32 = 2000;

/// A plugin's id (`PrometheonPluginManifest::plugin_id`).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct PluginId(pub String);
impl_branded_id!(PluginId);

/// The range of host plugin API versions a plugin supports, both ends included.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginHostApiRange {
    pub min: u32,
    pub max: u32,
}

/// What a plugin declares it does, shown to the user as a trust review before install.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginPermissions {
    /// Commands the plugin runs (program names, not command lines with user text).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub runs: Vec<String>,
    /// Names of environment variables it reads. Names only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reads_env: Vec<String>,
    /// Where it writes: its own data folder, or named workspace folders (relative paths).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub writes: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub network_hosts: Vec<String>,
    /// Host grants it asks for, by token: `runs.start`, `records.read` and
    /// `definitions.propose` ([`PluginHostGrant`]). Asking grants nothing: the user gives each
    /// one after install. Per-agent yes-or-no switches belong in `contributes.agent_switches`
    /// ([`PluginAgentSwitchDef`]), not host grants.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub uses_grants: Vec<String>,
    /// It starts CLI runs, which spend the user's CLI subscription quota.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub spends_quota: bool,
}

/// What a plugin adds to the host while it is on.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginContributions {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub surfaces: Vec<PluginSurfaceDef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<PluginActionDef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub context_providers: Vec<PluginContextProviderDef>,
    /// JSON files under the plugin's data folder the host may read for surfaces.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub data_globs: Vec<String>,
    /// Definition files (relative to the plugin folder) layered between the shipped
    /// definitions and the user's while the plugin is on.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub agents: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub flows: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub session_templates: Vec<String>,
    /// The tool the host calls when a run or a proposal of this plugin changes (D-093).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_listener: Option<PluginHostListenerDef>,
    /// Yes-or-no switches this plugin adds to every agent.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub agent_switches: Vec<PluginAgentSwitchDef>,
}

/// The variable that carries an agent's switch values into a plugin's server, as one JSON
/// object from switch id to `true` or `false`. Only the plugin's own switches are in it.
pub const PLUGIN_AGENT_SWITCHES_VAR: &str = "PROMETHEON_AGENT_SWITCHES_JSON";
/// The most switches one plugin may declare.
pub const PLUGIN_AGENT_SWITCHES_MAX: usize = 8;

/// A yes-or-no switch a plugin adds to every agent, so that the core knows no plugin's words.
///
/// The host draws the switch in the agent editor while the plugin is on, resolves it through
/// the same layers as any agent setting (agent, flow step, project, session), hands the result
/// to the plugin's server in [`PLUGIN_AGENT_SWITCHES_VAR`], and keeps or cuts the parts of the
/// plugin's skill texts marked with the switch's id. What the switch means is the plugin's
/// business; the host only stores and delivers a boolean.
///
/// Where the answers are kept: on each layer's change to the plugin, as
/// `PluginOverride::switches` (switch id to boolean). Older files that wrote top-level boolean
/// fields on agents or overrides are read as the switches of those ids of the plugin that
/// declares them, and written back in `PluginOverride::switches`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginAgentSwitchDef {
    /// 1 to 64 of `a-z 0-9 _`, unique in the plugin. Also the marker of the skill-text parts
    /// the switch keeps or cuts.
    pub id: String,
    /// What the agent editor writes beside the switch.
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// What holds when no layer sets it. Off when missing.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub default_on: bool,
    /// Turning it on lets an agent change something that lasts (write a note). Such a switch
    /// is held off wherever work is not real, whatever the layers say: a consult, a trial run,
    /// a run a plugin started, and a step of an imported flow the user has not approved yet.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub writes: bool,
}

/// One layer's answers to a plugin's agent switches, by switch id: the value of
/// `PluginOverride::switches`. A switch left out is inherited from the layer below.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct PluginAgentSwitchValues(pub BTreeMap<String, bool>);

/// A tool the user runs from a surface by an explicit click.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginActionDef {
    pub id: String,
    pub label: String,
    /// The plugin's MCP tool the action calls.
    pub tool: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Bound of one call (30 s when missing, 600 s at most).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_seconds: Option<u32>,
    /// The action's argument schema: arguments that do not fit it are refused (422) before the
    /// plugin starts, and the action form is drawn from it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub arguments: Vec<PluginSettingField>,
    /// The action takes any JSON object: the values of a declared form, or the arguments a
    /// row or a cell gives it. The host checks only their size and the secret scan; the form's
    /// own rules are checked where the form is drawn, and the plugin's tool checks the rest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open_arguments: Option<bool>,
    /// The tool answers with a view (`PluginActionAnswer::view`) that the host draws here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub presents: Option<PluginActionPresentation>,
}

/// A tool the host may call at run start to pin context into a prompt, for agents or steps that
/// opted in to it (`PluginOverride::context_providers`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginContextProviderDef {
    pub id: String,
    pub label: String,
    pub tool: String,
    /// Its output is cut to this many tokens; [`PLUGIN_CONTEXT_DEFAULT_MAX_TOKENS`] when missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u32>,
}

/// Where the host places a declared surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum PluginSlot {
    AppPage,
    ProjectSection,
    SessionViewSection,
    InspectorPanel,
    AgentSection,
}

/// The nine fixed session views, for a `SessionViewSection` surface.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum PluginSessionView {
    Summary,
    Turn,
    Board,
    Plan,
    Graph,
    Usage,
    Assets,
    Timeline,
    Replay,
}

/// The kind of view a surface draws; its data file holds a `PluginViewData` of that kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum PluginViewKind {
    Table,
    KeyValue,
    Cards,
    Text,
    Diff,
    Trace,
    Graph,
    /// Typed fields the user fills in and sends to one action.
    Form,
    /// Rows × columns of scored cells.
    Matrix,
    /// Several views under one another, each with its own heading.
    Stack,
    /// The plugin's run batches, drawn by the host from its own records.
    Runs,
    /// The plugin's definition proposals, drawn by the host from its own records.
    Proposals,
    /// Responsive SVG chart (scatter, grouped/stacked bars, sparkline).
    Chart,
}

/// A screen the host draws from data the plugin writes as JSON in its data folder. No plugin
/// UI code is ever loaded.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginSurfaceDef {
    pub id: String,
    pub title: String,
    pub slot: PluginSlot,
    pub view: PluginViewKind,
    /// File relative to the plugin's data folder, matched by one of `data_globs`. It may hold
    /// `{run_id}`, `{node_id}`, `{session_id}`, `{turn_id}` and `{agent_id}`: the host puts in
    /// the id of the place the surface is drawn in (letters, digits, `-` and `_` only), and
    /// draws nothing where that place has no such id.
    pub data_file: String,
    /// The session view the section goes in; only for `SessionViewSection`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_view: Option<PluginSessionView>,
    /// Actions (by `PluginActionDef::id`) offered on this surface.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginKeyValue {
    pub label: String,
    pub value: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PluginViewCard {
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub badges: Vec<String>,
    /// Badges with a tone, drawn after `badges`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub toned_badges: Option<Vec<PluginBadge>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tone: Option<PluginTone>,
    /// Label and value lines under the body.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entries: Option<Vec<PluginKeyValue>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actions: Option<Vec<PluginActionCall>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PluginTraceStep {
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub at_utc_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub badges: Option<Vec<PluginBadge>>,
    /// Label and value lines under the detail (who wrote it, in which session).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entries: Option<Vec<PluginKeyValue>>,
    /// Buttons of this step only ("Undo").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actions: Option<Vec<PluginActionCall>>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PluginGraphNode {
    pub id: String,
    pub label: String,
    /// A second line (a path).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    /// Which ring, tier or community cluster the node belongs to, from 0 outwards.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub badge: Option<PluginBadge>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tone: Option<PluginTone>,
    /// What a click on the node does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open: Option<PluginActionCall>,
    /// Relative importance/hub weight (`>= 0.0`, finite) used for visual node sizing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub weight: Option<f64>,
    /// Short secondary metric pill (e.g. `PR 0.14 · C=8`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metrics: Option<String>,
    /// Optional human-readable name for this node's `group` (used in cluster hulls and legend chips).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_label: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PluginGraphEdge {
    pub from: String,
    pub to: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Drawn stronger than the others (it touches the focus).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emphasis: Option<bool>,
    /// Semantic edge style hint (e.g. `imports`, `calls`, `documents`, `cycle`, `bridge`, `parent`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// Confidence tier (`extracted`, `inferred`, `ambiguous`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confidence: Option<PluginGraphEdgeConfidence>,
    /// Relative edge weight (`>= 0.0`, finite) for stroke thickness scaling.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub weight: Option<f64>,
}

/// Typed data a surface's file holds, or an action answers with, drawn by the host. Every
/// field added since the first seven kinds is optional, so older data stays valid.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PluginViewData {
    Table {
        columns: Vec<String>,
        rows: Vec<Vec<serde_json::Value>>,
        /// How each column is written, by position.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        column_formats: Option<Vec<PluginTableColumn>>,
        /// Tone, badges, a note and buttons of each row, by position.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        row_extras: Option<Vec<PluginTableRow>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        filter: Option<PluginTableFilter>,
        /// What to say when there are no rows.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        empty_text: Option<String>,
    },
    KeyValue {
        entries: Vec<PluginKeyValue>,
        /// Draw the entries as figures side by side, or as a plain list when missing.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        format: Option<PluginKeyValueFormat>,
    },
    Cards {
        cards: Vec<PluginViewCard>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        empty_text: Option<String>,
    },
    Text {
        text: String,
        /// With a title or a tone, the text is drawn as a notice.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tone: Option<PluginTone>,
        /// Fixed-width, line breaks kept (an output, a prompt).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mono: Option<bool>,
    },
    Diff {
        before: String,
        after: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
        /// A unified diff to draw in place of the two texts.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        unified: Option<String>,
        /// Draw only the changed lines between the two texts.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        changed_lines_only: Option<bool>,
    },
    Trace {
        steps: Vec<PluginTraceStep>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        empty_text: Option<String>,
    },
    Graph {
        nodes: Vec<PluginGraphNode>,
        edges: Vec<PluginGraphEdge>,
        /// The node the graph is about; a radial layout puts it in the middle.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        focus: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        layout: Option<PluginGraphLayout>,
        /// One line above the graph ("12 notes · 30 links").
        #[serde(default, skip_serializing_if = "Option::is_none")]
        summary: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        empty_text: Option<String>,
    },
    /// Typed fields with their rules, sent to one action.
    Form {
        fields: Vec<PluginFormField>,
        submit: PluginFormSubmit,
        /// What the fields hold when the form opens, by field key.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        values: Option<BTreeMap<String, serde_json::Value>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<String>,
        /// Other buttons beside the sending one ("Remove").
        #[serde(default, skip_serializing_if = "Option::is_none")]
        secondary: Option<Vec<PluginActionCall>>,
    },
    /// Rows × columns of cells, each with its own scores, figures and buttons.
    Matrix {
        columns: Vec<PluginMatrixColumn>,
        rows: Vec<PluginMatrixRow>,
        /// At most one cell per row and column; a pair without one is an empty cell.
        cells: Vec<PluginMatrixCell>,
        /// What the row headers are ("Case").
        #[serde(default, skip_serializing_if = "Option::is_none")]
        corner_label: Option<String>,
        /// What an empty cell says ("Not run").
        #[serde(default, skip_serializing_if = "Option::is_none")]
        empty_cell_text: Option<String>,
        /// What to say when there are no rows.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        empty_text: Option<String>,
        /// Optional pure-data quick-filter pills rendered above the matrix.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        filters: Option<Vec<PluginMatrixFilter>>,
    },
    /// Responsive SVG chart drawn by the host from plain data.
    Chart {
        chart_type: PluginChartType,
        series: Vec<PluginChartSeries>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subtitle: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        x_label: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        y_label: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        x_scale: Option<PluginChartScale>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        empty_text: Option<String>,
    },
    /// Views under one another. A stack with no section hides its surface.
    Stack { sections: Vec<PluginViewSection> },
    /// The plugin's run batches, drawn by the host from its own records: the count to confirm,
    /// the progress, and the way to stop. The plugin's data only says which.
    Runs {
        /// Only batches of this group.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        group: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        empty_text: Option<String>,
    },
    /// The plugin's proposals, drawn by the host from its own records, each with its diff and
    /// the user's accept, edit, refuse and undo. The plugin's data only says which.
    Proposals {
        /// Only proposals of this group.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        group: Option<String>,
        /// Only proposals in one of these states; all of them when missing.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        statuses: Option<Vec<PluginProposalStatus>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        empty_text: Option<String>,
    },
}

/// Where the installed files of a plugin are pinned.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PluginPin {
    /// A Git plugin at this commit.
    Commit { commit: String },
    /// A local folder plugin by the BLAKE3 hash of its files.
    ContentHash { hash: Blake3Hash },
}

/// What the plugin may do according to its manifest and its scanned files. `runs` holds full
/// command lines (the MCP server's command with its args).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginTrustReview {
    pub runs: Vec<String>,
    /// Environment variable names. Names only.
    pub reads_env: Vec<String>,
    pub writes: Vec<String>,
    pub network_hosts: Vec<String>,
    pub uses_grants: Vec<String>,
    pub spends_quota: bool,
    /// Script and binary files found in the plugin folder (relative paths).
    pub script_files: Vec<String>,
    /// Permission settings with their safe value: `label` is the setting key, `value` its
    /// `default_value` as JSON.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub permission_settings: Vec<PluginKeyValue>,
    /// Each action and context provider as `<kind>:<id>-><tool>`, and the host listener as
    /// `host_listener:-><tool>`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<String>,
    /// Contributed agent, flow and session template files.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub definition_files: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub data_globs: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skill_file: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub capabilities: Vec<PluginCapabilityKind>,
}

/// How a new trust review differs from the approved one. `widens` is true when anything was
/// added or changed, or a permission setting lost its flag, which needs a new approval; a
/// removal alone is neutral.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginTrustDiff {
    pub added: PluginTrustReview,
    pub removed: PluginTrustReview,
    pub widens: bool,
}

/// Whether the user approved what the plugin may do.
#[expect(
    clippy::large_enum_variant,
    reason = "one record per installed plugin; boxing buys nothing and preserves Specta wire shape"
)]
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum PluginApproval {
    /// Installed or updated, and waiting for the user to approve the trust review.
    Pending,
    Approved {
        review: PluginTrustReview,
        /// Hash of the review the user saw and approved.
        review_hash: Blake3Hash,
        #[specta(type = specta_typescript::Number)]
        approved_at_utc_ms: i64,
    },
}

/// One installed plugin, kept in `{FLOW_DATA_DIR}/library-sources.json`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct InstalledPluginRecord {
    pub plugin_id: PluginId,
    pub source_id: LibrarySourceId,
    pub version: String,
    pub pin: PluginPin,
    pub approval: PluginApproval,
    /// Turned on for the whole app. Installed plugins are off until a layer turns them on.
    pub app_enabled: bool,
    /// The pin before the last update, kept for rollback.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_pin: Option<PluginPin>,
    /// The manifest the user reviewed, kept to list the plugin when its files are not on this
    /// machine (a Git plugin no workspace fetched yet).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest: Option<PrometheonPluginManifest>,
    /// The hash of the package files the user approved (the root `.git` aside). A Git plugin's
    /// workspace copy must match both its commit and this hash to stay approved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_hash: Option<Blake3Hash>,
    /// The hash of the third-party notice the user confirmed at install or at the last update
    /// that changed it. A plugin installed before the notice existed has none and is listed
    /// as needing approval until the user confirms it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirmed_notice_hash: Option<Blake3Hash>,
    /// The confirmed notice hash of the version at `previous_pin`, kept for a roll back: that
    /// version's notice counts as confirmed again only when it is this hash. None when that
    /// version's notice was never confirmed (installed before the notice existed).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous_confirmed_notice_hash: Option<Blake3Hash>,
    /// The user's answers to the plugin's host grants for the whole app
    /// (`PUT /api/plugins/{id}/grants`, app scope). Installing gives none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grants: Option<Vec<PluginGrantSetting>>,
    /// The user's answers for single projects, by project id (the same route, project scope).
    /// A project's answer wins over the app's. Kept here and not in the project's folder, so
    /// that no file of a workspace can give a grant and every answer ends with the uninstall;
    /// the answers of a project the app forgets are dropped with it.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub project_grants: BTreeMap<ProjectId, Vec<PluginGrantSetting>>,
}

/// Why a plugin cannot be turned on in this host.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum PluginIncompatibility {
    UnsupportedSchemaVersion {
        schema_version: u32,
    },
    HostApiOutOfRange {
        min: u32,
        max: u32,
        host: u32,
    },
    /// A manifest field this host no longer supports (such as `host_module` or `ui_module`).
    UnsupportedManifestField {
        field: String,
    },
    /// A capability this host does not know, read from the raw manifest.
    UnknownCapability {
        capability: String,
    },
    /// The package cannot be read or is refused (a symlink, a nested `.git`, a special file, a
    /// secret, a file over the caps, a manifest that does not validate); `detail` says which.
    PackageUnreadable {
        detail: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum PluginCompatibility {
    Compatible,
    Incompatible { reason: PluginIncompatibility },
}

/// A plugin's state as the plugin list shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum PluginState {
    NeedsApproval,
    Incompatible,
    Off,
    On,
}

/// Where a plugin can be turned on or off, from the least to the most specific.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type,
)]
#[serde(rename_all = "snake_case")]
pub enum PluginLayer {
    App,
    Project,
    Agent,
    FlowNode,
    Session,
}

/// Where a plugin setting can be changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum PluginSettingScope {
    App,
    Project,
    Agent,
}

/// One layer's change to one plugin. A field left out is inherited from the layer below;
/// settings merge key by key.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginOverride {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings: Option<BTreeMap<String, serde_json::Value>>,
    /// Context providers (by `PluginContextProviderDef::id`) this layer opts in to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_providers: Option<Vec<String>>,
    /// This layer's answers to the plugin's declared agent switches (`contributes.agent_switches`),
    /// by switch id. A switch left out is inherited from the layer below.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub switches: Option<PluginAgentSwitchValues>,
}

/// A plugin with every layer applied, for one run or screen.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct EffectivePlugin {
    pub plugin_id: PluginId,
    pub enabled: bool,
    /// The layer that decided `enabled`; `None` when no layer set it (off).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deciding_layer: Option<PluginLayer>,
    pub settings: BTreeMap<String, serde_json::Value>,
    /// Settings no layer set, so they hold the manifest's default.
    pub defaulted_keys: Vec<String>,
    /// Permission settings forced to their safe value (consult and trial runs).
    pub forced_safe_keys: Vec<String>,
    /// Resolved values for this plugin's declared `agent_switches`, by switch id.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub switches: BTreeMap<String, bool>,
    /// Switch ids with `writes: true` forced to `false` (consult, trial, plugin-started run, or
    /// unapproved imported definition).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub forced_safe_switches: Vec<String>,
}

/// What kind of run a plugin's settings are resolved for: permission settings are forced safe
/// on consult and trial runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum PluginRunKind {
    Work,
    Consult,
    Trial,
}

/// Why the host called a plugin tool. The host calls a plugin only in these cases.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum PluginCallReason {
    Action,
    ContextProvider,
    ToolRelay,
    /// The host told the plugin about its runs or proposals (`contributes.host_listener`).
    HostEvent,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum PluginToolOutcome {
    /// The tool answered; `is_error` is the MCP tool result's own error flag.
    Ok {
        content: serde_json::Value,
        is_error: bool,
    },
    Failed {
        message: String,
    },
    TimedOut,
    Cancelled,
    OutputTooLarge,
}

/// The environment one plugin server starts with, from the host's one builder
/// (`flow_engine::library_inject::plugin_server_env`): the same for an MCP-wired server, a helper
/// call, an action and a context provider. Never serialized: values exist only in memory.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PluginServerEnv {
    /// `PROMETHEON_*` variables the host sets, with their values.
    pub set: BTreeMap<String, String>,
    /// `PROMETHEON_*` names this start leaves unset (removed, so a stale value never leaks).
    pub unset: Vec<String>,
    /// Host variable NAMES whose values pass through: the OS baseline, the manifest's
    /// `env_names` and `permissions.reads_env`.
    pub passed_names: Vec<String>,
}

/// The recorded result of one bounded host-to-plugin call.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PluginToolResult {
    pub plugin_id: PluginId,
    pub tool: String,
    pub reason: PluginCallReason,
    #[serde(flatten)]
    pub outcome: PluginToolOutcome,
    #[specta(type = specta_typescript::Number)]
    pub duration_ms: u64,
}

/// One action the user ran, as the action log keeps it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PluginActionLogEntry {
    pub action_id: String,
    pub arguments: serde_json::Value,
    #[specta(type = specta_typescript::Number)]
    pub at_utc_ms: i64,
    pub result: PluginToolResult,
}

/// Whether a variable the plugin reads is set. Never its value.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginEnvVarStatus {
    pub name: String,
    pub is_set: bool,
}

/// One plugin in the plugin list, installed or available.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginListEntry {
    pub manifest: PrometheonPluginManifest,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub record: Option<InstalledPluginRecord>,
    pub state: PluginState,
    pub compatibility: PluginCompatibility,
    pub trust_review: PluginTrustReview,
    pub review_hash: Blake3Hash,
    pub env: Vec<PluginEnvVarStatus>,
    /// The version an update would bring, when one is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update_available: Option<String>,
    /// Why the plugin needs approval or is incompatible, in words (files changed since approved,
    /// a package that cannot be read).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state_reason: Option<String>,
    /// After an update or a roll back: the projects where the plugin is on whose copy of a Git
    /// plugin's files could not be moved to the new pin (the plugin is not effective there until
    /// it is).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy_failures: Option<Vec<PluginCopyFailure>>,
    /// The values saved for the whole app (`PUT /api/plugins/{id}/settings`, app scope), so a
    /// settings form opens from them; absent when none were saved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_settings: Option<BTreeMap<String, serde_json::Value>>,
    /// The third-party notice of the plugin as it is on disk now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice: Option<PluginThirdPartyNotice>,
    /// The host grants it asks for and the user's answers for the whole app; absent when it
    /// asks for none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grants: Option<PluginGrantsView>,
}

/// The answer of an app-level turn-on that could not make a Git plugin's copy everywhere (`200`;
/// a turn-on with nothing to report answers `204` with no body).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginEnablementResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy_failures: Option<Vec<PluginCopyFailure>>,
}

/// A project whose copy of a Git plugin's files could not be fetched or moved to its pin.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginCopyFailure {
    pub workspace: PathBuf,
    pub detail: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginsListResponse {
    pub installed: Vec<PluginListEntry>,
    pub available: Vec<PluginListEntry>,
}

/// Where a plugin to preview or install comes from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PluginSourceRequest {
    LocalFolder {
        path: PathBuf,
    },
    Git {
        url: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        git_ref: Option<String>,
    },
}

/// What installing a plugin would bring, shown before the user approves it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginPreview {
    pub manifest: PrometheonPluginManifest,
    pub compatibility: PluginCompatibility,
    pub trust_review: PluginTrustReview,
    pub review_hash: Blake3Hash,
    /// What an install would pin: the hash of the folder's files or the Git commit. Absent when
    /// the plugin cannot be installed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pin: Option<PluginPin>,
    /// What the user must read and confirm before the install: the plugin is a third party's
    /// program. Absent only when the plugin cannot be installed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice: Option<PluginThirdPartyNotice>,
}

/// Install a plugin. Refused with `ReviewChanged` when the review no longer has this hash, and
/// with `NoticeNotConfirmed` when the third-party notice was not confirmed.
///
/// Every value comes from the preview (`review_hash`, `pin`, `notice.notice_hash`), so a client
/// without a screen (a developer's own script) can install too. An id that is already installed
/// answers `DuplicatePlugin`: it is brought up to date through the update request instead.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct InstallPluginRequest {
    pub source: PluginSourceRequest,
    pub approved_review_hash: Blake3Hash,
    /// The pin the preview showed. Required: install refuses with `ReviewChanged` when it is
    /// absent or the files changed since.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_pin: Option<PluginPin>,
    /// The hash of the third-party notice the user confirmed (`PluginPreview::notice`).
    /// Required: install refuses with `NoticeNotConfirmed` when it is absent or the notice
    /// changed since. Nothing is installed before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirmed_notice_hash: Option<Blake3Hash>,
}

/// Check for an update, or apply it with the review hash and pin its preview showed.
///
/// It also re-approves a local folder whose files changed. A check (`apply: false`) whose
/// `from_pin` equals its `to_pin` found nothing new; otherwise applying sends back the check's
/// `review_hash`, `to_pin` and, when it shows a notice, that notice's hash. No screen is needed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct UpdatePluginRequest {
    pub apply: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved_review_hash: Option<Blake3Hash>,
    /// The pin the update preview showed (`to_pin`). Required to apply: refused with
    /// `ReviewChanged` when absent or the files changed since.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_pin: Option<PluginPin>,
    /// The hash of the new version's third-party notice, when the update preview showed one
    /// (`PluginUpdatePreview::notice`). Required to apply then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirmed_notice_hash: Option<Blake3Hash>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginUpdatePreview {
    pub from_version: String,
    pub to_version: String,
    pub from_pin: PluginPin,
    pub to_pin: PluginPin,
    pub diff: PluginTrustDiff,
    pub compatibility: PluginCompatibility,
    /// The new version's review hash: applying an update that widens the review needs it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_hash: Option<Blake3Hash>,
    /// The new version's third-party notice, when it differs from the one the user confirmed
    /// (another author, other programs, other grants): it must be confirmed again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice: Option<PluginThirdPartyNotice>,
}

/// How much data a plugin keeps in one workspace, shown before it is deleted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginDataUsage {
    pub workspace: PathBuf,
    #[specta(type = specta_typescript::Number)]
    pub bytes: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PluginEnablementScope {
    App,
    Project { workspace: PathBuf },
}

/// Turn a plugin on or off at one scope; `None` clears the scope's choice.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SetPluginEnablementRequest {
    pub scope: PluginEnablementScope,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
}

/// Replace a plugin's settings at one scope; each value is checked against the manifest's
/// settings schema and the secret scan.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SetPluginSettingsRequest {
    pub scope: PluginEnablementScope,
    pub settings: BTreeMap<String, serde_json::Value>,
}

/// A session that still uses a plugin's contributed agent or flow (titles are not unique).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginSessionUse {
    pub workspace: PathBuf,
    pub session_id: crate::SessionId,
    pub title: String,
}

/// Why a plugin route refused a request, carried in `ApiErrorEnvelope::plugin_refusal`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "code", rename_all = "snake_case")]
pub enum PluginRefusal {
    ReviewChanged,
    Incompatible {
        reason: PluginIncompatibility,
    },
    DuplicatePlugin,
    InUse {
        agents: Vec<AgentId>,
        flows: Vec<FlowId>,
        /// Unfinished sessions that name the plugin's contributed agents or flows (boxed so
        /// every API error stays small).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sessions: Option<Box<Vec<PluginSessionUse>>>,
        /// Session templates (ids) of the user or of another plugin that name the plugin's
        /// contributed agents or flows.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        session_templates: Option<Box<Vec<String>>>,
    },
    PluginNotEnabled,
    NotApproved,
    UnknownAction,
    InvalidArguments {
        field: String,
    },
    DataPathRefused,
    /// A declared data file is over the 2 MiB the host reads.
    DataFileTooLarge,
    /// A run, a plugin call or a session hook is using the plugin right now.
    RunInProgress,
    /// The plugin is being uninstalled right now and accepts no new work.
    PluginUninstalling,
    /// A known project's store cannot be opened, so the change cannot be made there.
    ProjectUnavailable {
        workspace: PathBuf,
    },
    /// There is no earlier version to roll back to.
    NoEarlierVersion,
    /// A workspace's `.prometheon` folder, or a folder inside it, is a symlink: nothing is
    /// deleted through it.
    SymlinkedWorkspaceFolder,
    /// The third-party notice was not confirmed, or it changed since the user saw it. Nothing
    /// was installed or updated.
    NoticeNotConfirmed,
    /// The manifest does not ask for this grant, so it cannot be given.
    GrantNotRequested {
        grant: PluginHostGrant,
    },
    /// A request about a run batch or a proposal was refused (D-093).
    Host {
        refusal: PluginHostRefusal,
    },
}

/// `POST /api/plugins/{id}/actions/{action}`: run a declared action once in a project. The
/// answer is the call's [`PluginToolResult`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PluginActionRequest {
    pub project_id: ProjectId,
    #[serde(default)]
    pub arguments: BTreeMap<String, serde_json::Value>,
    /// Where the action was clicked. Each id is checked to belong to the project and reaches
    /// the plugin's server as `PROMETHEON_RUN_ID`, `PROMETHEON_NODE_ID`,
    /// `PROMETHEON_SESSION_ID`, `PROMETHEON_TURN_ID` or `PROMETHEON_AGENT_ID`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<PluginActionScope>,
}

/// The project a plugin read is for (`GET /api/plugins/{id}/data/{path}`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginProjectQuery {
    pub project_id: ProjectId,
}

/// `GET /api/plugins/{id}/traces`: a project, optionally one run and one node (the trace's
/// top-level `run_id` and `node_id` keys).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginTraceQuery {
    pub project_id: ProjectId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<RunId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_id: Option<NodeId>,
}

/// One trace file, by its path relative to the plugin's data folder.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PluginTraceFile {
    pub path: String,
    pub content: serde_json::Value,
}

/// The trace files, by path; `truncated` when a cap stopped the read or a file was too large.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PluginTraceList {
    pub traces: Vec<PluginTraceFile>,
    pub truncated: bool,
}

/// `GET /api/plugins/scopes`: the project whose plugin layers to read and, optionally, one agent
/// whose own layers apply on top.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginScopesQuery {
    pub project_id: ProjectId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<AgentId>,
}

/// One installed plugin as a project (and an agent) sees it outside a run: each layer's own
/// change, absent when that layer sets nothing, and the result of the resolver over them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PluginScopeEntry {
    pub plugin_id: PluginId,
    /// The app layer, the project's settings and its change to every agent and, with an agent,
    /// that agent's layers (docs/PLUGINS.md §6.4 "Effective outside a run").
    pub effective: EffectivePlugin,
    /// The app layer: `enabled` only when it is on for the app, and the app's settings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<PluginOverride>,
    /// The project's settings file (`ProjectSettingsFile::plugins`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project: Option<PluginOverride>,
    /// The project's change to every agent (`__all__`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_all_agents: Option<PluginOverride>,
    /// The project's change to this agent (a user layer); only with `agent_id`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<PluginOverride>,
    /// The agent profile's own `ui_meta.plugins` (a definition layer: it can turn a plugin off
    /// but never on, as in a run); only with `agent_id`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_file: Option<PluginOverride>,
}

/// `GET /api/plugins/scopes`: one entry per installed plugin, by plugin id.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PluginScopesResponse {
    pub project_id: ProjectId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<AgentId>,
    pub plugins: Vec<PluginScopeEntry>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AgentConfigFile, AgentOverride, LibrarySourcesConfigFile, ProjectSettingsFile};
    use serde_json::{Value, json};

    fn round_trip<T: Serialize + for<'de> Deserialize<'de>>(input: &Value) -> Option<Value> {
        let parsed: T = serde_json::from_value(input.clone()).ok()?;
        serde_json::to_value(parsed).ok()
    }

    #[test]
    fn manifests_v1_and_v2_round_trip_unchanged() {
        let v1 = json!({
            "schema_version": 1, "plugin_id": "sample", "name": "Sample", "version": "1.0.0",
            "description": "D", "capabilities": ["mcp_tools", "skill", "inspector_trace"],
            "env_names": [], "settings_schema": [], "skill_file": "SKILL.md",
            "mcp_server": { "command": "node", "args": ["server.mjs"], "transport": "stdio" },
            "inspector_trace": { "label": "Lookup trace", "relative_glob": "paths/*.json" }
        });
        let mut v2 = v1.clone();
        if let Some(m) = v2.as_object_mut() {
            m.insert("schema_version".into(), json!(2));
            m.insert("host_api".into(), json!({ "min": 2, "max": 2 }));
            m.insert(
                "settings_schema".into(),
                json!([
                    { "key": "k", "label": "K", "field_type": "number", "default_value": 0.5,
                      "min": 0.25, "max": 1, "scopes": ["app", "project", "agent"] },
                    { "key": "m", "label": "M", "field_type": "enum", "default_value": "a",
                      "options": ["a", "b"], "permission": true }
                ]),
            );
            m.insert(
                "permissions".into(),
                json!({ "runs": ["node"], "reads_env": ["HOME"], "writes": ["docs"],
                        "network_hosts": ["example.org"], "uses_grants": ["runs.start"],
                        "spends_quota": true }),
            );
            m.insert(
                "contributes".into(),
                json!({
                    "surfaces": [{ "id": "s", "title": "S", "slot": "session_view_section",
                                   "view": "graph", "data_file": "g.json",
                                   "session_view": "plan", "actions": ["a"] }],
                    "actions": [{ "id": "a", "label": "A", "tool": "t", "timeout_seconds": 30,
                                  "arguments": [{ "key": "q", "label": "Q",
                                                  "field_type": "string" }] },
                                { "id": "save", "label": "Save", "tool": "save",
                                  "open_arguments": true, "presents": "drawer" }],
                    "host_listener": { "tool": "on_host_event", "timeout_seconds": 60 },
                    "agent_switches": [
                        { "id": "save_notes", "label": "Write notes", "writes": true },
                        { "id": "use_notes", "label": "Use project notes",
                          "description": "Pinned notes open the prompt.", "default_on": true }],
                    "context_providers": [{ "id": "c", "label": "C", "tool": "t" }],
                    "data_globs": ["*.json"], "agents": ["agents/a.json"],
                    "flows": ["flows/f.json"], "session_templates": ["sessions/s.json"]
                }),
            );
        }
        for manifest in [v1, v2] {
            assert!(manifest.is_object());
            assert_eq!(
                round_trip::<PrometheonPluginManifest>(&manifest),
                Some(manifest)
            );
        }
    }

    #[test]
    fn plugin_records_answers_and_view_data_round_trip() {
        let review = json!({ "runs": ["node"], "reads_env": ["HOME"], "writes": [],
                             "network_hosts": [], "uses_grants": [], "spends_quota": false,
                             "script_files": ["server.mjs"] });
        let record = json!({
            "plugin_id": "p", "source_id": "src", "version": "1.0.0",
            "pin": { "kind": "commit", "commit": "abc" },
            "approval": { "status": "approved", "review": review, "review_hash": "h",
                          "approved_at_utc_ms": 1 },
            "app_enabled": false,
            "previous_pin": { "kind": "content_hash", "hash": "h" }
        });
        let incompatible = json!({ "status": "incompatible",
            "reason": { "reason": "unknown_capability", "capability": "hooks" } });
        let effective = json!({ "plugin_id": "p", "enabled": true, "deciding_layer": "flow_node",
            "settings": { "k": 1 }, "defaulted_keys": ["m"], "forced_safe_keys": ["allow_write"],
            "switches": { "save_notes": false, "use_notes": true },
            "forced_safe_switches": ["save_notes"] });
        let result = json!({ "plugin_id": "p", "tool": "t", "reason": "action",
            "outcome": "ok", "content": { "n": 1 }, "is_error": false, "duration_ms": 12 });
        let log = json!({ "action_id": "a", "arguments": {}, "at_utc_ms": 5,
            "result": { "plugin_id": "p", "tool": "t", "reason": "tool_relay",
                        "outcome": "cancelled", "duration_ms": 1 } });
        let refusal = json!({ "status": 409, "detail": "in use", "fields": [],
            "plugin_refusal": { "code": "in_use", "agents": ["a"], "flows": ["f"] } });
        let install = json!({ "source": { "kind": "git", "url": "https://x/y.git" },
                              "approved_review_hash": "h" });
        let enable = json!({ "scope": { "kind": "project", "workspace": "/w" }, "enabled": false });
        assert_eq!(round_trip::<InstalledPluginRecord>(&record), Some(record));
        assert_eq!(
            round_trip::<PluginCompatibility>(&incompatible),
            Some(incompatible)
        );
        assert_eq!(round_trip::<EffectivePlugin>(&effective), Some(effective));
        assert_eq!(round_trip::<PluginToolResult>(&result), Some(result));
        assert_eq!(round_trip::<PluginActionLogEntry>(&log), Some(log));
        assert_eq!(
            round_trip::<crate::ApiErrorEnvelope>(&refusal),
            Some(refusal)
        );
        assert_eq!(round_trip::<InstallPluginRequest>(&install), Some(install));
        assert_eq!(
            round_trip::<SetPluginEnablementRequest>(&enable),
            Some(enable)
        );
        for data in [
            json!({ "kind": "table", "columns": ["a"], "rows": [[1]] }),
            json!({ "kind": "key_value", "entries": [{ "label": "a", "value": "b" }] }),
            json!({ "kind": "cards", "cards": [{ "title": "t" }] }),
            json!({ "kind": "text", "text": "x" }),
            json!({ "kind": "diff", "before": "a", "after": "b" }),
            json!({ "kind": "trace", "steps": [{ "label": "s", "at_utc_ms": 3 }] }),
            json!({ "kind": "graph", "nodes": [{ "id": "n", "label": "N" }],
                    "edges": [{ "from": "n", "to": "n" }] }),
            // D-094: the same kinds with their optional parts, and the new kinds.
            json!({ "kind": "table", "columns": ["Name", "Updated"], "rows": [["a", 5]],
                    "column_formats": [{ "format": "mono", "truncate": true },
                                       { "format": "date_time", "sortable": true }],
                    "row_extras": [{ "badges": [{ "label": "Active", "tone": "success" }],
                                     "actions": [{ "action": "undo", "arguments": { "seq": 1 } }],
                                     "open": { "action": "history" } }],
                    "filter": { "column": 0, "prefix": true }, "empty_text": "Nothing yet." }),
            json!({ "kind": "key_value", "entries": [{ "label": "Notes", "value": "12" }],
                    "format": "tiles" }),
            json!({ "kind": "cards", "cards": [{ "title": "t", "tone": "warning",
                    "toned_badges": [{ "label": "Stale" }],
                    "entries": [{ "label": "a", "value": "b" }],
                    "actions": [{ "action": "open" }] }] }),
            json!({ "kind": "text", "text": "x", "title": "Vectors unavailable",
                    "tone": "warning", "mono": true }),
            json!({ "kind": "diff", "before": "", "after": "", "unified": "@@ -1 +1 @@" }),
            json!({ "kind": "trace", "steps": [{ "label": "#4",
                    "badges": [{ "label": "Undone", "tone": "warning" }],
                    "entries": [{ "label": "Agent", "value": "writer" }],
                    "actions": [{ "action": "undo" }] }], "empty_text": "No writes." }),
            json!({ "kind": "graph", "focus": "n", "layout": "clustered", "summary": "1 note",
                    "nodes": [{ "id": "n", "label": "N", "subtitle": "n.md", "group": 0,
                                "group_label": "Core", "weight": 0.9, "metrics": "PR 0.14 · C=8",
                                "badge": { "label": "Center", "tone": "info" },
                                "open": { "action": "graph", "arguments": { "note": "n" } } }],
                    "edges": [{ "from": "n", "to": "n", "emphasis": true, "kind": "cycle",
                                "confidence": "extracted", "weight": 2.0 }] }),
            json!({ "kind": "chart", "chart_type": "scatter", "title": "Quality vs Tokens",
                    "subtitle": "Lower-right is dominated", "x_label": "Tokens", "y_label": "Pass rate",
                    "x_scale": "log", "empty_text": "No points.",
                    "series": [{ "id": "s1", "label": "Frontier", "tone": "success", "frontier": true,
                                 "points": [{ "id": "p1", "label": "V1", "x": 1000.0, "y": 0.95,
                                              "size": 1.2, "group": "g1", "badge": "Best", "tone": "success",
                                              "detail": "95% pass", "open": { "action": "open" } }] }] }),
            json!({ "kind": "form",
                    "fields": [{ "key": "label", "label": "Label", "field": { "type": "text" } }],
                    "submit": { "action": "save_variant", "label": "Save variant",
                                "arguments": { "experiment_id": "lab_1" } },
                    "values": { "label": "Variant 1" },
                    "secondary": [{ "action": "remove_variant", "tone": "danger" }] }),
            json!({ "kind": "matrix", "corner_label": "Case", "empty_cell_text": "Not run",
                    "filters": [{ "id": "failing", "label": "Failing", "row_ids": ["c_1"] }],
                    "columns": [{ "id": "baseline", "label": "Current version" }],
                    "rows": [{ "id": "c_1", "label": "Greeting",
                               "notes": [{ "title": "The judge's verdict", "text": "A tie." }] }],
                    "cells": [{ "row": "c_1", "column": "baseline",
                                "status": { "label": "Done", "tone": "success" },
                                "heat": 0.8,
                                "meter": { "value": 4.0, "max": 5.0, "label": "4 / 5", "tone": "success" },
                                "delta": { "label": "+10%", "tone": "success" } }] }),
            json!({ "kind": "stack", "sections": [
                    { "title": "Runs", "view": { "kind": "runs", "group": "lab_1" } },
                    { "title": "Proposals", "collapsed": true,
                      "view": { "kind": "proposals", "statuses": ["pending"] } }] }),
        ] {
            assert_eq!(round_trip::<PluginViewData>(&data), Some(data));
        }
    }

    #[test]
    fn existing_files_gain_optional_plugin_fields() {
        let plugins = json!({ "p": { "enabled": false, "settings": { "k": 2 },
                                     "context_providers": ["c"],
                                     "switches": { "save_notes": true } } });
        let sources = json!({ "schema_version": 1, "sources": [], "local_mcp_servers": [],
                              "plugin_settings": {} });
        let mut sources_v2 = sources.clone();
        sources_v2["installed_plugins"] = json!([]);
        let agent: Value = serde_json::from_str(include_str!(
            "../../../definitions/agents/agt_cli_claude.json"
        ))
        .unwrap_or(Value::Null);
        let mut agent_v2 = agent.clone();
        agent_v2["plugins"] = plugins.clone();
        let rt_override = |v: Value| round_trip::<AgentOverride>(&v) == Some(v);
        let rt_project = |v: Value| round_trip::<ProjectSettingsFile>(&v) == Some(v);
        let rt_sources = |v: Value| round_trip::<LibrarySourcesConfigFile>(&v) == Some(v);
        let rt_agent = |v: Value| round_trip::<AgentConfigFile>(&v) == Some(v);
        assert!(rt_override(json!({})));
        assert!(rt_override(json!({ "plugins": plugins })));
        assert!(rt_project(
            json!({ "plugins": plugins, "enabled_plugins": ["p"] })
        ));
        assert!(rt_sources(sources) && rt_sources(sources_v2));
        assert!(agent.is_object() && rt_agent(agent) && rt_agent(agent_v2));
    }
}
