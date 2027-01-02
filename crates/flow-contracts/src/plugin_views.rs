//! The parts of declared plugin views (D-094): everything a plugin screen can hold besides the
//! first seven view kinds of `plugins.rs`.
//!
//! No plugin code runs in the app. A plugin writes JSON in its data folder, or answers an
//! action with JSON, and the host draws it with its own components. So every type here is plain
//! data: text is drawn as text (never as HTML or markdown), a colour is a [`PluginTone`] the
//! design system maps, and anything a click does is a [`PluginActionCall`] naming an action of
//! the plugin's manifest. A plugin that needs something the host cannot draw asks for a new
//! view kind in the host; it never ships interface code.
//!
//! A plugin decides what to show by what it writes: a row action that does not apply is left
//! out of the row, a figure that is not known is left out of the cell. The host computes
//! nothing from a plugin's data except layout, formatting and form validation.
//!
//! Types only: no logic, no I/O.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{AgentId, NodeId, PluginKeyValue, PluginViewData, RunId, SessionId, TurnId};

/// The most bytes of one view (a data file, or an action's answer) the host reads.
pub const PLUGIN_VIEW_MAX_BYTES: usize = 2 * 1024 * 1024;
/// How deep a `stack` may hold other stacks.
pub const PLUGIN_VIEW_MAX_DEPTH: u32 = 3;
/// The most fields of one form, list item fields included.
pub const PLUGIN_FORM_MAX_FIELDS: usize = 64;
/// The most rows of a form's list field.
pub const PLUGIN_FORM_MAX_LIST_ITEMS: u32 = 100;
/// The most cells (rows × columns) of one matrix.
pub const PLUGIN_MATRIX_MAX_CELLS: usize = 2_000;
/// The most series of one chart.
pub const PLUGIN_CHART_MAX_SERIES: usize = 16;
/// The most total data points across all series of one chart.
pub const PLUGIN_CHART_MAX_POINTS: usize = 1_000;
/// The most bytes of the arguments one action call sends, the form's values included.
pub const PLUGIN_ACTION_ARGUMENTS_MAX_BYTES: usize = 256 * 1024;
/// The most characters of a text field's `pattern`.
pub const PLUGIN_FORM_PATTERN_MAX_CHARS: usize = 200;
/// How long the app lets one check of a `pattern` run before it gives up on it.
pub const PLUGIN_FORM_PATTERN_TIMEOUT_MS: u32 = 50;

/// What a badge, a line or a cell says about its content. The design system picks the colour.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum PluginTone {
    #[default]
    Neutral,
    Info,
    Success,
    Warning,
    Danger,
}

/// A short label with a tone.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginBadge {
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tone: Option<PluginTone>,
}

/// How the host writes a value. A number keeps its JSON type in the data; the host adds the
/// unit, the separators and the language's own form.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum PluginValueFormat {
    #[default]
    Text,
    /// Fixed-width text: an id, a path, a key.
    Mono,
    Number,
    /// A fraction from 0 to 1, written as a percentage.
    Percent,
    /// Milliseconds, written as a short span ("1.2 s").
    DurationMs,
    Tokens,
    /// US dollars. Always an estimate where a plugin computed it.
    Usd,
    /// Milliseconds since the Unix epoch, written as a date and time.
    DateTime,
}

/// One figure with its label. A figure that is not known holds no `value` and says why.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PluginMetric {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// A number or a string; drawn as a dash when missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<PluginValueFormat>,
    /// Why there is no value, shown beside the dash.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub missing_reason: Option<String>,
}

/// What the user is asked before an action runs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginConfirm {
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    /// The confirming button's words; the action's label when missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirm_label: Option<String>,
    /// The action cannot be taken back: the button is drawn as a destructive one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub destructive: bool,
}

/// One click: an action of the plugin's manifest (`PluginActionDef::id`) with the arguments this
/// row, cell or item gives it. The host runs it like any action (bounded, logged, on an explicit
/// click only) and then reads the surface's data again.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PluginActionCall {
    pub action: String,
    /// The button's words here; the action's own label when missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Fixed arguments of this call. A form's values are laid over them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arguments: Option<BTreeMap<String, serde_json::Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirm: Option<PluginConfirm>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tone: Option<PluginTone>,
    /// The button is shown and cannot be clicked; this says why.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disabled_reason: Option<String>,
}

/// Where the host draws the view an action answers with.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum PluginActionPresentation {
    /// A drawer at the side: a history, a graph around one item.
    Drawer,
    /// A dialog over the screen.
    Dialog,
    /// Below the place that was clicked: an output shown and hidden again.
    Inline,
}

/// What an action's tool may answer, as the JSON of its result. Every field is optional: a tool
/// that answers anything else is reported as finished, and the surface is read again.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, Type)]
pub struct PluginActionAnswer {
    /// One sentence for the user ("Re-indexed 12 notes and 40 links.").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tone: Option<PluginTone>,
    /// A view to draw where the action's `presents` says. Read only for an action that declares
    /// `presents`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view: Option<Box<PluginViewData>>,
    /// The title of that drawer or dialog.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view_title: Option<String>,
    /// Offered beside the message for a short while ("Undo").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub undo: Option<PluginActionCall>,
    /// A surface of the same plugin to move to (`PluginSurfaceDef::id`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open_surface: Option<String>,
}

// ── Form ────────────────────────────────────────────────────────────────────────────────

/// One choice of a select field.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginFormOption {
    pub value: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// A field is shown, and its value sent, only while another field of the same form (or of the
/// same list row) holds one of these values.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PluginFieldCondition {
    /// The other field's key.
    pub key: String,
    pub is_one_of: Vec<serde_json::Value>,
}

/// What a field holds and how it is checked. The host checks every rule before it sends the
/// form; the plugin's tool checks again, because it is the plugin's data.
///
/// No field takes a password, a key or a token: a form's values pass the shared secret scan
/// and a credential-shaped value is refused (hard constraint 2).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PluginFormFieldKind {
    /// A line of text, or several. Its value is a string.
    Text {
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        multiline: bool,
        /// Visible rows of a multiline field.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rows: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min_length: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_length: Option<u32>,
        /// A regular expression the whole value must match: no look-around, no
        /// back-references, [`PLUGIN_FORM_PATTERN_MAX_CHARS`] at most. A view with a longer
        /// one, or one that does not compile, is not drawn.
        ///
        /// It is the one small program a view carries, and the app's engine backtracks, so the
        /// app never runs it where it could hold the screen: each check runs off the screen's
        /// thread and is cut after [`PLUGIN_FORM_PATTERN_TIMEOUT_MS`]. A check that was cut
        /// counts as no match, and the field says the rule could not be checked. It is a help
        /// to the user, never a guard: the plugin's tool checks the value again.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pattern: Option<String>,
        /// What to say when the pattern does not match.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pattern_message: Option<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        mono: bool,
        /// A text to compare with as the user types: the host draws the changed lines between
        /// it and the field's value (a draft against the current version).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        compare_to: Option<String>,
    },
    /// A number. Left empty and not required, it is sent as `null`. Bounds are kept as written.
    Number {
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        integer: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[specta(type = Option<specta_typescript::Number>)]
        min: Option<serde_json::Number>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[specta(type = Option<specta_typescript::Number>)]
        max: Option<serde_json::Number>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[specta(type = Option<specta_typescript::Number>)]
        step: Option<serde_json::Number>,
    },
    /// A switch. Its value is `true` or `false`.
    Boolean,
    /// One of the options. Its value is the option's `value`.
    Select {
        options: Vec<PluginFormOption>,
        /// Draw the options side by side (a few short ones) instead of a list.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        segmented: bool,
    },
    /// Any number of the options. Its value is an array of option values.
    MultiSelect {
        options: Vec<PluginFormOption>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min_items: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_items: Option<u32>,
    },
    /// One of the user's agents, picked in the host's own agent picker. Its value is the agent
    /// id. The plugin never needs the list.
    Agent {
        /// Only agents that run on a CLI (not custom programs).
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        cli_only: bool,
    },
    /// One setting of one agent or flow, picked in the host's own picker (an agent's system
    /// prompt, its task, the task of a flow step…). Its value is a
    /// `PluginDefinitionTarget` as JSON.
    DefinitionSetting {
        /// Only prompts and tasks (text settings); every proposable setting when false.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        prompts_only: bool,
    },
    /// One recorded invocation of this project, picked in the host's own picker (an agent's
    /// past input to run again). Its value is the invocation id. The plugin never reads the
    /// record: it names the id in a run's input and the host fills the text in.
    Invocation {
        /// The key of an `agent` field of the same form: only that agent's invocations are
        /// offered. Every agent's when missing.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent_key: Option<String>,
    },
    /// Rows the user adds and removes, each with these fields. Its value is an array of
    /// objects. A list holds no list.
    List {
        fields: Vec<PluginFormField>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        min_items: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_items: Option<u32>,
        /// The words of the button that adds a row.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        add_label: Option<String>,
    },
}

/// One field of a form.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PluginFormField {
    /// The key its value is sent under: 1 to 64 of `A-Z a-z 0-9 _`, unique in its form or row.
    pub key: String,
    pub label: String,
    pub field: PluginFormFieldKind,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub required: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub help: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    /// The value a new form, or a new list row, starts with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_value: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visible_when: Option<PluginFieldCondition>,
    /// Shown and not editable; still sent.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub read_only: bool,
}

/// What a form does when the user sends it: one action, called with the form's values.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PluginFormSubmit {
    /// `PluginActionDef::id`. The action must declare `open_arguments` or list every field key
    /// in its `arguments`.
    pub action: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Fixed arguments sent with the values (the id of what is being edited).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arguments: Option<BTreeMap<String, serde_json::Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirm: Option<PluginConfirm>,
}

// ── Matrix ──────────────────────────────────────────────────────────────────────────────

/// One column of a matrix (a variant, a model, a version).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PluginMatrixColumn {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub badges: Vec<PluginBadge>,
    /// Offered in the column's header ("Propose this variant").
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<PluginActionCall>,
}

/// A line the full width of the matrix under one row (a judge's verdict on that case).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginMatrixNote {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tone: Option<PluginTone>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub entries: Vec<PluginKeyValue>,
}

/// One row of a matrix (a case, an input).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PluginMatrixRow {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<PluginMatrixNote>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<PluginActionCall>,
}

/// One score of a cell, kept as its own figure. A cell may hold several; the host never blends
/// them into one number.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PluginMatrixScore {
    /// What is scored ("Accuracy", "Judge").
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub value: Option<f64>,
    /// The top of the scale ("4 / 5").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub out_of: Option<f64>,
    /// A score in words in place of a number ("won", "tie").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tone: Option<PluginTone>,
    /// Why, in the scorer's words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// A two-state button of a cell (the user's own "Good" or "Bad" mark). A click runs `action`;
/// the plugin writes the new state.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PluginMatrixToggle {
    pub label: String,
    pub pressed: bool,
    pub action: PluginActionCall,
}

/// Inline progress/ratio meter rendered inside a matrix cell.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PluginMatrixMeter {
    #[specta(type = specta_typescript::Number)]
    pub value: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub max: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tone: Option<PluginTone>,
}

/// Compact delta chip rendered inside a matrix cell (e.g. `+12%`, `-140 ms`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginMatrixDelta {
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tone: Option<PluginTone>,
}

/// Pure-data quick-filter pill declared by a plugin for a matrix view.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginMatrixFilter {
    pub id: String,
    pub label: String,
    pub row_ids: Vec<String>,
}

/// What stands where one row meets one column. A pair without a cell is drawn as the matrix's
/// `empty_cell_text`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PluginMatrixCell {
    /// `PluginMatrixRow::id`.
    pub row: String,
    /// `PluginMatrixColumn::id`.
    pub column: String,
    /// Where the cell is ("Queued", "Running", "Done", "Run failed").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<PluginBadge>,
    /// Work on this cell is going on now.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub busy: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scores: Vec<PluginMatrixScore>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub badges: Vec<PluginBadge>,
    /// Duration, tokens, estimated cost and the like, one after the other.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub metrics: Vec<PluginMetric>,
    /// A short excerpt. A long output is an action that presents a view.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub toggles: Vec<PluginMatrixToggle>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<PluginActionCall>,
    /// Score or intensity tint (`0.0..=1.0`) rendered as subtle OKLCH cell tinting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub heat: Option<f64>,
    /// Optional inline progress meter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meter: Option<PluginMatrixMeter>,
    /// Optional compact delta chip (relative to a baseline or previous run).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delta: Option<PluginMatrixDelta>,
}

// ── Charts ──────────────────────────────────────────────────────────────────────────────

/// Visual chart family drawn by the host from plain data.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum PluginChartType {
    Scatter,
    GroupedBar,
    StackedBar,
    Sparkline,
}

/// Horizontal axis scale for numeric charts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum PluginChartScale {
    #[default]
    Linear,
    Log,
}

/// One data point or bar segment of a chart series.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PluginChartPoint {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub label: String,
    #[specta(type = specta_typescript::Number)]
    pub x: f64,
    #[specta(type = specta_typescript::Number)]
    pub y: f64,
    /// Optional relative size weight (`>= 0`, finite) for scatter point sizing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub size: Option<f64>,
    /// Optional categorical grouping key (e.g. shared bar category across series).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub badge: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tone: Option<PluginTone>,
    /// Secondary detail line shown in the point's tooltip.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// What a click on the point or bar does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open: Option<PluginActionCall>,
}

/// One named series of a chart view.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PluginChartSeries {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tone: Option<PluginTone>,
    /// For scatter charts: draw a stepped frontier polyline across this series' points.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub frontier: bool,
    pub points: Vec<PluginChartPoint>,
}

// ── Table, graph and stack parts ────────────────────────────────────────────────────────

/// How one column of a table is written; by position, like `columns`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginTableColumn {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<PluginValueFormat>,
    /// What the column means, shown with its header.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Cut a long value to one line; the whole value stays readable on demand.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncate: bool,
    /// The user may sort the table by this column.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sortable: bool,
}

/// What one row of a table carries besides its cells; by position, like `rows`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, Type)]
pub struct PluginTableRow {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tone: Option<PluginTone>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub badges: Vec<PluginBadge>,
    /// A line under the row (a caution about its figures).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Buttons of this row only. The plugin leaves out what does not apply to it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<PluginActionCall>,
    /// What a click on the row itself does (usually an action that presents a view).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open: Option<PluginActionCall>,
}

/// A text filter over one column of a table, applied by the host as the user types.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginTableFilter {
    /// The column's position in `columns`.
    pub column: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    /// Match from the start of the value; anywhere in it when false.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub prefix: bool,
}

/// How a `key_value` view is drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum PluginKeyValueFormat {
    /// Label and value lines.
    #[default]
    List,
    /// Figures side by side, each over its label.
    Tiles,
}

/// How the host lays a graph out. It never asks the plugin for positions.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum PluginGraphLayout {
    /// The host chooses.
    #[default]
    Auto,
    /// Rings around the `focus` node, one ring per `group`.
    Radial,
    /// Topological layers along the edges.
    Layered,
    /// Grouped community clusters with soft cluster hulls.
    Clustered,
}

/// Confidence tier of a graph edge, styled generically via stroke opacity and dash pattern.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum PluginGraphEdgeConfidence {
    Extracted,
    Inferred,
    Ambiguous,
}

/// The place a surface is drawn in, by the ids that place has: a session view has a session
/// and a turn, an inspector panel a run and a node, an agent section an agent. The host fills
/// the same ids into a surface's `data_file` placeholders and hands them to an action clicked
/// there, so a plugin knows what the user was looking at without reading any host record.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PluginActionScope {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run_id: Option<RunId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_id: Option<NodeId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<SessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<TurnId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<AgentId>,
}

/// One part of a `stack`: a view with its own heading and buttons.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PluginViewSection {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub badge: Option<PluginBadge>,
    pub view: PluginViewData,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<PluginActionCall>,
    /// Drawn folded until the user opens it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub collapsed: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn round_trip<T: Serialize + for<'de> Deserialize<'de>>(input: &Value) -> Option<Value> {
        let parsed: T = serde_json::from_value(input.clone()).ok()?;
        serde_json::to_value(parsed).ok()
    }

    #[test]
    fn every_form_field_kind_round_trips() {
        let fields = json!([
            { "key": "label", "label": "Label", "field": { "type": "text" }, "required": true },
            { "key": "draft", "label": "Draft", "field": { "type": "text", "multiline": true,
              "rows": 7, "max_length": 20000, "compare_to": "the current text" } },
            { "key": "name", "label": "Name", "field": { "type": "text", "mono": true,
              "pattern": "^[a-z0-9_]+(?:\\.[a-z0-9_]+){0,4}$", "pattern_message": "Lower case." } },
            { "key": "max_runs", "label": "Most runs", "default_value": 12,
              "field": { "type": "number", "integer": true, "min": 1, "max": 200 } },
            { "key": "weight", "label": "Weight", "field": { "type": "number", "min": 0.5, "step": 0.5 } },
            { "key": "must_pass", "label": "Must pass", "field": { "type": "boolean" } },
            { "key": "mode", "label": "Mode", "field": { "type": "select", "segmented": true,
              "options": [{ "value": "written", "label": "Write" },
                          { "value": "recorded", "label": "Recorded run" }] } },
            { "key": "tags", "label": "Tags", "field": { "type": "multi_select", "max_items": 3,
              "options": [{ "value": "a", "label": "A", "description": "First" }] } },
            { "key": "judge", "label": "Judge", "field": { "type": "agent", "cli_only": true } },
            { "key": "target", "label": "Prompt to vary",
              "field": { "type": "definition_setting", "prompts_only": true } },
            { "key": "case", "label": "Recorded run",
              "field": { "type": "invocation", "agent_key": "judge" } },
            { "key": "text", "label": "Input", "field": { "type": "text", "multiline": true },
              "visible_when": { "key": "mode", "is_one_of": ["written"] } },
            { "key": "criteria", "label": "Criteria", "field": { "type": "list", "max_items": 12,
              "add_label": "Add criterion", "fields": [
                { "key": "label", "label": "Criterion", "field": { "type": "text" },
                  "required": true, "placeholder": "What the judge scores, from 1 to 5" }] } }
        ]);
        assert_eq!(round_trip::<Vec<PluginFormField>>(&fields), Some(fields));
    }

    #[test]
    fn calls_answers_and_cells_round_trip() {
        let call = json!({ "action": "brain_undo", "label": "Undo", "arguments": { "seq": 4 },
            "confirm": { "title": "Undo this write?", "destructive": true }, "tone": "danger" });
        let answer = json!({ "message": "Done.", "tone": "success",
            "view": { "kind": "text", "text": "the output" }, "view_title": "Output",
            "undo": { "action": "restore" }, "open_surface": "knowledge_path" });
        let cell = json!({ "row": "c_1", "column": "baseline",
            "status": { "label": "Done", "tone": "success" },
            "scores": [{ "label": "Accuracy", "value": 4.0, "out_of": 5.0, "reason": "Close." },
                       { "label": "Judge", "text": "won", "tone": "success" }],
            "badges": [{ "label": "Check passed", "tone": "success" }],
            "metrics": [{ "label": "Time", "value": 1200, "format": "duration_ms" },
                        { "label": "Cost", "format": "usd", "missing_reason": "No price." }],
            "toggles": [{ "label": "Good", "pressed": true, "action": { "action": "mark" } }],
            "actions": [{ "action": "output", "arguments": { "cell": "c_1/baseline" } }] });
        assert_eq!(round_trip::<PluginActionCall>(&call), Some(call));
        assert_eq!(round_trip::<PluginActionAnswer>(&answer), Some(answer));
        assert_eq!(round_trip::<PluginMatrixCell>(&cell), Some(cell));
        assert_eq!(
            round_trip::<PluginActionAnswer>(&json!({})),
            Some(json!({}))
        );
        let scope = json!({ "session_id": "ses_1", "turn_id": "trn_1" });
        assert_eq!(round_trip::<PluginActionScope>(&scope), Some(scope));
    }

    #[test]
    fn additive_matrix_chart_and_graph_parts_round_trip() {
        let rich_cell = json!({
            "row": "c_1", "column": "v_1",
            "heat": 0.85,
            "meter": { "value": 4.0, "max": 5.0, "label": "4 / 5", "tone": "success" },
            "delta": { "label": "+12%", "tone": "success" }
        });
        assert_eq!(round_trip::<PluginMatrixCell>(&rich_cell), Some(rich_cell));
        let filter =
            json!({ "id": "regressed", "label": "Regressions", "row_ids": ["c_1", "c_3"] });
        assert_eq!(round_trip::<PluginMatrixFilter>(&filter), Some(filter));

        let series = json!({
            "id": "pareto", "label": "Frontier", "tone": "success", "frontier": true,
            "points": [{
                "id": "p1", "label": "Variant A", "x": 1200.0, "y": 0.92,
                "size": 1.5, "group": "accuracy", "badge": "Pareto", "tone": "success",
                "detail": "1,200 tokens · 92% pass",
                "open": { "action": "inspect_variant", "arguments": { "id": "v1" } }
            }]
        });
        assert_eq!(round_trip::<PluginChartSeries>(&series), Some(series));
        assert_eq!(
            round_trip::<PluginGraphLayout>(&json!("clustered")),
            Some(json!("clustered"))
        );
        for confidence in ["extracted", "inferred", "ambiguous"] {
            assert_eq!(
                round_trip::<PluginGraphEdgeConfidence>(&json!(confidence)),
                Some(json!(confidence))
            );
        }
        for chart_type in ["scatter", "grouped_bar", "stacked_bar", "sparkline"] {
            assert_eq!(
                round_trip::<PluginChartType>(&json!(chart_type)),
                Some(json!(chart_type))
            );
        }
        for scale in ["linear", "log"] {
            assert_eq!(
                round_trip::<PluginChartScale>(&json!(scale)),
                Some(json!(scale))
            );
        }
    }
}
