//! Asset work: what makes a CLI agent an asset worker, templates as typed shapes, tries at one
//! asset, and pictures the person makes.
//!
//! An asset worker is an ordinary CLI agent that carries an [`AssetWorkerConfig`]; there is no
//! third kind of runtime. Nothing here holds a key, a token or an address, and nothing here
//! starts a process: the agent's own CLI makes the files.
//!
//! This module holds types, constants and constructors that refuse. The rules that read them
//! live in `flow-engine`.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    num::NonZeroU32,
};

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{
    AgentId, AssetHandle, CardId, NodeId, RunId, SessionId, TurnId, WORKSPACE_DIR_NAME,
    impl_branded_id, is_safe_relative_path,
};

/// Tries for one asset name within one run, when the agent's settings do not say.
pub const ASSET_TRIES_DEFAULT: NonZeroU32 = match NonZeroU32::new(3) {
    Some(n) => n,
    None => NonZeroU32::MIN,
};
pub const ASSET_TRIES_MAX: u32 = 10;
pub const ASSET_CANDIDATES_MAX: u8 = 4;
pub const ASSET_NAME_MAX_CHARS: u32 = 80;
pub const ASSET_FOLDER_MAX_CHARS: usize = 200;
/// One file handed in by `save_asset`.
pub const ASSET_FILE_MAX_BYTES: u64 = 50 * 1024 * 1024;
/// A picture from the person.
pub const HANDED_IN_PICTURE_MAX_BYTES: u64 = 20 * 1024 * 1024;
pub const PICTURE_PROMPT_MAX_CHARS: u32 = 4_000;
pub const PICTURE_REFERENCES_MAX: u32 = 4;
pub const PICTURE_SIDE_MIN_PX: u32 = 16;
pub const PICTURE_SIDE_MAX_PX: u32 = 4_096;
/// Pictures one run may be waiting for from the person at the same time.
pub const PICTURE_REQUESTS_PER_RUN_MAX: u32 = 8;
pub const WATCHED_FILES_LISTED_MAX: u32 = 60;
pub const ASSET_TEMPLATES_MAX: u32 = 200;
pub const ASSET_TEMPLATE_FILE_MAX_BYTES: u64 = 64 * 1024;
pub const TEMPLATE_PARAMS_MAX: u32 = 24;
pub const TEMPLATE_SHAPES_MAX: u32 = 500;
pub const TEMPLATE_GROUP_DEPTH_MAX: u32 = 4;
pub const TEMPLATE_TEXT_MAX_CHARS: u32 = 200;
pub const ASSET_TRY_ID_PREFIX: &str = "ast";
pub const PICTURE_REQUEST_ID_PREFIX: &str = "pic";

/// How an asset worker may make a file. On screen: Templates, Code, Its CLI's picture maker,
/// A tool from the Library, By hand.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type,
)]
#[serde(rename_all = "snake_case")]
pub enum AssetWay {
    Template,
    Code,
    Picture,
    Tool,
    ByHand,
}

/// The ways of one worker: at least one, each once, in the order of [`AssetWay`]. An empty list
/// is refused when it is read; a way given twice is kept once.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Type)]
#[serde(transparent)]
pub struct AssetWays(Vec<AssetWay>);

impl AssetWays {
    /// # Errors
    /// When `ways` is empty.
    pub fn new(ways: impl IntoIterator<Item = AssetWay>) -> Result<Self, String> {
        let ways: BTreeSet<AssetWay> = ways.into_iter().collect();
        if ways.is_empty() {
            return Err("Choose at least one way.".to_owned());
        }
        Ok(Self(ways.into_iter().collect()))
    }

    #[must_use]
    pub fn contains(&self, way: AssetWay) -> bool {
        self.0.contains(&way)
    }

    pub fn iter(&self) -> impl Iterator<Item = AssetWay> + '_ {
        self.0.iter().copied()
    }
}

impl<'de> Deserialize<'de> for AssetWays {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::new(Vec::<AssetWay>::deserialize(deserializer)?).map_err(serde::de::Error::custom)
    }
}

/// Candidates made for one picture: 1 to [`ASSET_CANDIDATES_MAX`], 1 by default. Any other
/// number is refused when it is read.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Type)]
#[serde(transparent)]
pub struct CandidateCount(u8);

impl CandidateCount {
    /// # Errors
    /// When `count` is 0 or more than [`ASSET_CANDIDATES_MAX`].
    pub fn new(count: u8) -> Result<Self, String> {
        if (1..=ASSET_CANDIDATES_MAX).contains(&count) {
            Ok(Self(count))
        } else {
            Err(format!(
                "Candidates per picture must be between 1 and {ASSET_CANDIDATES_MAX}."
            ))
        }
    }

    #[must_use]
    pub const fn get(self) -> u8 {
        self.0
    }
}

impl Default for CandidateCount {
    fn default() -> Self {
        Self(1)
    }
}

impl<'de> Deserialize<'de> for CandidateCount {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::new(u8::deserialize(deserializer)?).map_err(serde::de::Error::custom)
    }
}

/// A folder inside the workspace: relative, with `/` between its parts (`assets`, `art/ui`).
/// Refused when it is read: nothing or `.`, more than [`ASSET_FOLDER_MAX_CHARS`] characters,
/// an absolute path, `..` and whatever else [`is_safe_relative_path`] refuses, a backslash, a
/// part that is `.git` or `.prometheon` in any letter case, and a part that ends in a dot or a
/// space (Windows drops both, so `.git.` is `.git`).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Type)]
#[serde(transparent)]
pub struct AssetFolder(String);

impl AssetFolder {
    /// # Errors
    /// When `raw` is not such a folder (including empty/dot segments, leading or trailing
    /// segment whitespace, control characters, wildcards, colons, or Windows device stems).
    pub fn new(raw: &str) -> Result<Self, String> {
        let windows_device = |part: &str| {
            let stem = part.split('.').next().unwrap_or(part);
            let folded: String = stem
                .chars()
                .map(|c| match c {
                    '\u{00b9}' => '1',
                    '\u{00b2}' => '2',
                    '\u{00b3}' => '3',
                    other => other.to_ascii_uppercase(),
                })
                .collect();
            matches!(
                folded.as_str(),
                "CON"
                    | "PRN"
                    | "AUX"
                    | "NUL"
                    | "COM0"
                    | "COM1"
                    | "COM2"
                    | "COM3"
                    | "COM4"
                    | "COM5"
                    | "COM6"
                    | "COM7"
                    | "COM8"
                    | "COM9"
                    | "LPT0"
                    | "LPT1"
                    | "LPT2"
                    | "LPT3"
                    | "LPT4"
                    | "LPT5"
                    | "LPT6"
                    | "LPT7"
                    | "LPT8"
                    | "LPT9"
            )
        };
        let bad_char =
            |c: char| c.is_control() || matches!(c, '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|');
        let outside = |part: &str| {
            part.is_empty()
                || part == "."
                || part == ".."
                || part.trim() != part
                || part.ends_with('.')
                || part.eq_ignore_ascii_case(".git")
                || part.eq_ignore_ascii_case(WORKSPACE_DIR_NAME)
                || windows_device(part)
        };
        if raw.chars().count() > ASSET_FOLDER_MAX_CHARS
            || raw.chars().any(bad_char)
            || !is_safe_relative_path(raw)
            || raw.split('/').any(outside)
        {
            return Err("Choose a folder inside the project.".to_owned());
        }
        Ok(Self(raw.to_owned()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for AssetFolder {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Self::new(&String::deserialize(deserializer)?).map_err(serde::de::Error::custom)
    }
}

fn asset_tries_default() -> NonZeroU32 {
    ASSET_TRIES_DEFAULT
}

/// What makes a CLI agent an asset worker. Holds no key, token or address: the CLI is the
/// agent's own (`provider`, `model`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AssetWorkerConfig {
    pub ways: AssetWays,
    /// Where its files go, relative to the agent's working folder.
    pub output_path: AssetFolder,
    /// Tries for one asset name within one run. 1 to [`ASSET_TRIES_MAX`].
    #[serde(default = "asset_tries_default")]
    pub max_tries: NonZeroU32,
    #[serde(default)]
    pub candidate_count: CandidateCount,
    /// By hand only: a folder of the project where the person's own picture maker writes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watch_folder: Option<AssetFolder>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct AssetTemplateId(pub String);
impl_branded_id!(AssetTemplateId);

/// One template: a definition file (`asset-templates/<id>.json`) that a pure function turns
/// into an SVG file.
///
/// A template is typed shapes, never SVG text, because SVG is a program: it can carry a script,
/// load another file and follow a link. Here the set of shapes is closed and no type has a
/// place for a script, a link, a style sheet, a font file or the name of another file, so a
/// template cannot say any of them and nothing in the app has to parse SVG to make one safe.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct AssetTemplate {
    pub schema_version: u32,
    pub id: AssetTemplateId,
    pub name: String,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sort_index: Option<u32>,
    /// The drawing's own units: every number of a shape is in them. Each 1 to 4096.
    pub view_width: u32,
    pub view_height: u32,
    /// In file order. Colours take a project's palette in this order.
    pub params: Vec<TemplateParam>,
    pub shapes: Vec<TemplateShape>,
}

/// One value a template takes. An unknown `kind` is refused when the file is read.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TemplateParam {
    /// `default` is `#RGB`, `#RRGGBB` or `#RRGGBBAA`. A colour always has one.
    Color { name: String, default: String },
    /// No `default` means the caller must give it.
    Text {
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default: Option<String>,
        max_chars: u32,
    },
    /// The width of the made file in pixels; the height follows the drawing. At most one per
    /// template.
    Size {
        name: String,
        default: u32,
        min: u32,
        max: u32,
    },
}

/// A colour of a shape: `"none"`, `{"hex":"#fff"}` or `{"param":"background"}`. Never a
/// reference to something outside the template.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum Paint {
    None,
    Hex(String),
    Param(String),
}

/// The words of a text shape: `{"literal":"OK"}` or `{"param":"label"}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum TemplateText {
    Literal(String),
    Param(String),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum TextAnchor {
    #[default]
    Start,
    Middle,
    End,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum TextWeight {
    #[default]
    Normal,
    Bold,
}

/// How a shape is painted: these four values and nothing else. It is not a style sheet.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, Type)]
pub struct ShapeStyle {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill: Option<Paint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stroke: Option<Paint>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub stroke_width: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub opacity: Option<f64>,
}

/// One thing a template draws. The set is closed (see [`AssetTemplate`]): an unknown `shape` is
/// refused when the file is read.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
#[serde(tag = "shape", rename_all = "snake_case")]
pub enum TemplateShape {
    Rect {
        #[specta(type = specta_typescript::Number)]
        x: f64,
        #[specta(type = specta_typescript::Number)]
        y: f64,
        #[specta(type = specta_typescript::Number)]
        width: f64,
        #[specta(type = specta_typescript::Number)]
        height: f64,
        #[serde(default)]
        #[specta(type = specta_typescript::Number)]
        radius: f64,
        #[serde(default)]
        style: ShapeStyle,
    },
    Circle {
        #[specta(type = specta_typescript::Number)]
        cx: f64,
        #[specta(type = specta_typescript::Number)]
        cy: f64,
        #[specta(type = specta_typescript::Number)]
        r: f64,
        #[serde(default)]
        style: ShapeStyle,
    },
    Ellipse {
        #[specta(type = specta_typescript::Number)]
        cx: f64,
        #[specta(type = specta_typescript::Number)]
        cy: f64,
        #[specta(type = specta_typescript::Number)]
        rx: f64,
        #[specta(type = specta_typescript::Number)]
        ry: f64,
        #[serde(default)]
        style: ShapeStyle,
    },
    Line {
        #[specta(type = specta_typescript::Number)]
        x1: f64,
        #[specta(type = specta_typescript::Number)]
        y1: f64,
        #[specta(type = specta_typescript::Number)]
        x2: f64,
        #[specta(type = specta_typescript::Number)]
        y2: f64,
        #[serde(default)]
        style: ShapeStyle,
    },
    Polygon {
        #[specta(type = Vec<[specta_typescript::Number; 2]>)]
        points: Vec<[f64; 2]>,
        #[serde(default)]
        style: ShapeStyle,
    },
    /// `d` holds path letters, digits, spaces and `. , + - e E` only.
    Path {
        d: String,
        #[serde(default)]
        style: ShapeStyle,
    },
    Text {
        #[specta(type = specta_typescript::Number)]
        x: f64,
        #[specta(type = specta_typescript::Number)]
        y: f64,
        #[specta(type = specta_typescript::Number)]
        size: f64,
        text: TemplateText,
        #[serde(default)]
        anchor: TextAnchor,
        #[serde(default)]
        weight: TextWeight,
        #[serde(default)]
        style: ShapeStyle,
    },
    Group {
        #[serde(default)]
        #[specta(type = specta_typescript::Number)]
        dx: f64,
        #[serde(default)]
        #[specta(type = specta_typescript::Number)]
        dy: f64,
        shapes: Vec<TemplateShape>,
    },
}

/// A template as it is listed, without its shapes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AssetTemplateSummary {
    pub id: AssetTemplateId,
    pub name: String,
    pub description: String,
    pub params: Vec<TemplateParam>,
    /// The size of the made file when every value is its default.
    pub width_px: u32,
    pub height_px: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AssetTemplatesResponse {
    pub templates: Vec<AssetTemplateSummary>,
}

/// The size asked for a picture. Each side [`PICTURE_SIDE_MIN_PX`] to [`PICTURE_SIDE_MAX_PX`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
pub struct PictureSize {
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct AssetTryId(pub String);
impl_branded_id!(AssetTryId);

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type)]
#[serde(transparent)]
pub struct PictureRequestId(pub String);
impl_branded_id!(PictureRequestId);

/// How a try was asked for. The way is read from it ([`AssetSource::way`]), never stored twice.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "from", rename_all = "snake_case")]
pub enum AssetSource {
    Template {
        template_id: AssetTemplateId,
        values: BTreeMap<String, String>,
    },
    Picture {
        prompt: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size: Option<PictureSize>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seed: Option<String>,
        #[serde(default)]
        references: Vec<AssetHandle>,
    },
    ByHand {
        request_id: PictureRequestId,
    },
    Code,
    Tool,
}

impl AssetSource {
    #[must_use]
    pub const fn way(&self) -> AssetWay {
        match self {
            Self::Template { .. } => AssetWay::Template,
            Self::Picture { .. } => AssetWay::Picture,
            Self::ByHand { .. } => AssetWay::ByHand,
            Self::Code => AssetWay::Code,
            Self::Tool => AssetWay::Tool,
        }
    }
}

/// What came out of a try. `candidates` holds every file handed in, the taken one included.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AssetTaken {
    /// Where the taken file is, relative to the agent's working folder.
    pub relative_path: String,
    pub candidates: Vec<AssetHandle>,
    /// Which of `candidates` was taken, from 0.
    pub taken_index: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notice: Option<String>,
    #[specta(type = specta_typescript::Number)]
    pub at_utc_ms: i64,
    /// The agent's one line about the file, as it was kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// The file the asset was exported from (a `.blend`, an `.aseprite`), relative to the
    /// agent's working folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_path: Option<String>,
    /// A picture that shows the asset where its own file cannot be shown, as it was kept.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_file: Option<AssetHandle>,
}

/// One try at one asset. Open while `taken` is none. Kept in the workspace store.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AssetTry {
    pub id: AssetTryId,
    pub session_id: Option<SessionId>,
    pub turn_id: Option<TurnId>,
    pub card_id: Option<CardId>,
    pub run_id: RunId,
    pub node_id: NodeId,
    pub invocation_id: String,
    pub agent_id: AgentId,
    pub name: String,
    /// From 1, per asset name within one run.
    pub try_number: u32,
    pub source: AssetSource,
    pub taken: Option<AssetTaken>,
    #[specta(type = specta_typescript::Number)]
    pub started_at_utc_ms: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum PictureHandedInBy {
    Upload,
    WatchedFolder,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum PictureRequestState {
    Pending,
    Fulfilled {
        file: AssetHandle,
        by: PictureHandedInBy,
        /// The name the file came with. A label only, never a path.
        original_name: String,
        #[specta(type = specta_typescript::Number)]
        at_utc_ms: i64,
    },
}

/// "The person makes this picture." It ends with a file or with its session. Kept in the
/// workspace store.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PictureRequest {
    pub id: PictureRequestId,
    pub session_id: SessionId,
    pub turn_id: TurnId,
    pub card_id: Option<CardId>,
    pub run_id: RunId,
    pub node_id: NodeId,
    pub invocation_id: String,
    pub agent_id: AgentId,
    pub try_id: AssetTryId,
    pub name: String,
    pub prompt: String,
    pub size: Option<PictureSize>,
    pub references: Vec<AssetHandle>,
    pub watch_folder: Option<AssetFolder>,
    /// Where the file will be put, without its ending: the ending follows the file's real type.
    pub target_stem: String,
    #[specta(type = specta_typescript::Number)]
    pub asked_at_utc_ms: i64,
    pub state: PictureRequestState,
}

/// One picture in the watched folder.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct WatchedFile {
    pub name: String,
    pub mime: String,
    #[specta(type = specta_typescript::Number)]
    pub size_bytes: u64,
    #[specta(type = specta_typescript::Number)]
    pub modified_at_utc_ms: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SessionPictureRequestsResponse {
    pub requests: Vec<PictureRequest>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PictureRequestDetail {
    pub request: PictureRequest,
    pub watched_files: Vec<WatchedFile>,
}

/// Takes one picture of the watched folder: one plain file name, no folder.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PickWatchedFileRequest {
    pub name: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        AskForPictureToolArgs, FillTemplateToolArgs, MakePictureToolArgs, SaveAssetToolArgs,
    };

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// What reading `json` as a `T` answers when it is refused.
    fn refusal<T: serde::de::DeserializeOwned>(json: &str) -> String {
        (serde_json::from_str::<T>(json).err()).map_or_else(String::new, |err| err.to_string())
    }

    #[test]
    fn ways_refuse_an_empty_list_and_keep_each_way_once() -> TestResult {
        let sentence = "Choose at least one way.";
        assert_eq!(AssetWays::new(Vec::new()), Err(sentence.to_owned()));
        assert!(refusal::<AssetWays>("[]").starts_with(sentence));
        let ways: AssetWays = serde_json::from_str(r#"["by_hand","template","by_hand","code"]"#)?;
        assert_eq!(
            ways.iter().collect::<Vec<_>>(),
            [AssetWay::Template, AssetWay::Code, AssetWay::ByHand]
        );
        assert!(ways.contains(AssetWay::Code) && !ways.contains(AssetWay::Picture));
        assert_eq!(
            serde_json::to_string(&ways)?,
            r#"["template","code","by_hand"]"#
        );
        assert!(serde_json::from_str::<AssetWays>(r#"["paint"]"#).is_err());
        Ok(())
    }

    #[test]
    fn candidates_are_one_to_four_and_one_when_not_said() -> TestResult {
        let sentence = "Candidates per picture must be between 1 and 4.";
        for bad in [0, 5] {
            assert_eq!(CandidateCount::new(bad), Err(sentence.to_owned()));
            assert!(refusal::<CandidateCount>(&bad.to_string()).starts_with(sentence));
        }
        assert_eq!(CandidateCount::default().get(), 1);
        assert_eq!(serde_json::from_str::<CandidateCount>("4")?.get(), 4);
        Ok(())
    }

    #[test]
    fn a_folder_that_is_not_inside_the_project_is_refused() -> TestResult {
        let sentence = "Choose a folder inside the project.";
        let long = "a".repeat(ASSET_FOLDER_MAX_CHARS + 1);
        let refused = [
            "",
            ".",
            "/abs",
            "C:/art",
            "../art",
            "art/..",
            ".git",
            "art/.GIT/hooks",
            ".Prometheon",
            "art/.prometheon/assets",
            "art./ui",
            "art /ui",
            "art/ ui",
            "art/ui.",
            "art\\.git",
            " .git",
            ".git\n",
            ".git\t",
            " .prometheon",
            ".prometheon\r",
            "art/\t.git",
            "art\n/ui",
            "assets/",
            "art//ui",
            "art/./ui",
            "NUL",
            "art/CON",
            "nul.assets",
            "com\u{00b9}",
            "**/*",
            "assets:stream",
            "art/C:foo",
            long.as_str(),
        ];
        for raw in refused {
            assert_eq!(AssetFolder::new(raw), Err(sentence.to_owned()), "{raw:?}");
            let read = refusal::<AssetFolder>(&serde_json::to_string(raw)?);
            assert!(read.starts_with(sentence), "{raw:?}: {read}");
        }
        for raw in ["assets", "art/ui", ".github/art", &long[1..]] {
            assert_eq!(AssetFolder::new(raw)?.as_str(), raw);
        }
        Ok(())
    }

    #[test]
    fn worker_settings_take_their_defaults_and_keep_their_json() -> TestResult {
        let short: AssetWorkerConfig =
            serde_json::from_str(r#"{"ways":["template"],"output_path":"assets"}"#)?;
        assert_eq!(ASSET_TRIES_DEFAULT.get(), 3);
        assert_eq!(
            (
                short.max_tries,
                short.candidate_count.get(),
                short.watch_folder
            ),
            (ASSET_TRIES_DEFAULT, 1, None)
        );
        let full = r#"{"ways":["picture","by_hand"],"output_path":"art/ui","max_tries":5,"candidate_count":4,"watch_folder":"inbox"}"#;
        let read: AssetWorkerConfig = serde_json::from_str(full)?;
        assert_eq!(serde_json::to_string(&read)?, full);
        for bad in [
            r#"{"ways":[],"output_path":"assets"}"#,
            r#"{"ways":["code"],"output_path":".git"}"#,
            r#"{"ways":["code"],"output_path":"a","max_tries":0}"#,
            r#"{"ways":["code"],"output_path":"a","candidate_count":5}"#,
            r#"{"ways":["code"],"output_path":"a","watch_folder":"/tmp"}"#,
        ] {
            assert!(
                serde_json::from_str::<AssetWorkerConfig>(bad).is_err(),
                "{bad}"
            );
        }
        Ok(())
    }

    /// Nothing an asset worker is set up with, and nothing its tools are called with, is a place
    /// for a key, a token, a password or an address.
    #[test]
    fn asset_settings_and_tool_arguments_have_no_field_for_a_secret() -> TestResult {
        let size = Some(PictureSize {
            width: 64,
            height: 64,
        });
        let worker: AssetWorkerConfig = serde_json::from_str(
            r#"{"ways":["code"],"output_path":"assets","watch_folder":"inbox"}"#,
        )?;
        let values = [
            serde_json::to_value(worker)?,
            serde_json::to_value(FillTemplateToolArgs {
                template_id: "icon".into(),
                name: "logo".to_owned(),
                values: BTreeMap::new(),
                folder: None,
                description: None,
            })?,
            serde_json::to_value(MakePictureToolArgs {
                name: "logo".to_owned(),
                prompt: "a fox".to_owned(),
                size,
                seed: Some("7".to_owned()),
                references: Vec::new(),
                folder: None,
            })?,
            serde_json::to_value(AskForPictureToolArgs {
                name: "logo".to_owned(),
                prompt: "a fox".to_owned(),
                size,
                references: Vec::new(),
                folder: None,
            })?,
            serde_json::to_value(SaveAssetToolArgs {
                name: "logo".to_owned(),
                files: Vec::new(),
                take: Some(0),
                way: Some(AssetWay::Code),
                folder: None,
                description: None,
                source_path: None,
                preview_file: None,
            })?,
        ];
        let fields: Vec<Vec<&str>> = (values.iter())
            .map(|value| value.as_object().into_iter().flatten())
            .map(|object| object.map(|(key, _)| key.as_str()).collect())
            .collect();
        let expected: [&[&str]; 5] = [
            &[
                "candidate_count",
                "max_tries",
                "output_path",
                "watch_folder",
                "ways",
            ],
            &["name", "template_id", "values"],
            &["name", "prompt", "references", "seed", "size"],
            &["name", "prompt", "references", "size"],
            &["files", "name", "take", "way"],
        ];
        assert_eq!(fields, expected);
        for name in fields.iter().flatten() {
            for word in [
                "key", "token", "password", "secret", "address", "url", "host",
            ] {
                assert!(!name.contains(word), "{name}");
            }
        }
        Ok(())
    }

    #[test]
    fn a_template_reads_every_shape_param_paint_and_text_and_refuses_the_unknown() -> TestResult {
        let raw = r##"{
            "schema_version": 1, "id": "badge", "name": "Badge", "description": "A badge.",
            "view_width": 64, "view_height": 32,
            "params": [
                {"kind": "color", "name": "background", "default": "#1A2B3C"},
                {"kind": "text", "name": "label", "max_chars": 12},
                {"kind": "size", "name": "width", "default": 256, "min": 16, "max": 1024}
            ],
            "shapes": [
                {"shape": "rect", "x": 0, "y": 0, "width": 64, "height": 32, "radius": 4,
                 "style": {"fill": {"param": "background"}, "stroke": "none"}},
                {"shape": "circle", "cx": 8, "cy": 8, "r": 4,
                 "style": {"fill": {"hex": "#fff"}, "opacity": 0.5}},
                {"shape": "ellipse", "cx": 8, "cy": 8, "rx": 4, "ry": 2},
                {"shape": "line", "x1": 0, "y1": 0, "x2": 64, "y2": 32, "style": {"stroke_width": 1.5}},
                {"shape": "polygon", "points": [[0, 0], [8, 0], [4, 8]]},
                {"shape": "path", "d": "M0 0 L8 8 Z"},
                {"shape": "text", "x": 32, "y": 30, "size": 6, "text": {"literal": "v1"}},
                {"shape": "group", "dx": 4, "shapes": [
                    {"shape": "text", "x": 32, "y": 20, "size": 12, "text": {"param": "label"},
                     "anchor": "middle", "weight": "bold"}
                ]}
            ]
        }"##;
        let template: AssetTemplate = serde_json::from_str(raw)?;
        let kinds = |value: &serde_json::Value, tag: &str| -> BTreeSet<String> {
            (value.as_array().into_iter().flatten())
                .filter_map(|item| item.get(tag)?.as_str().map(str::to_owned))
                .collect()
        };
        let written = serde_json::to_value(&template)?;
        assert_eq!(kinds(&written["params"], "kind").len(), 3);
        assert_eq!(kinds(&written["shapes"], "shape").len(), 8);
        assert_eq!(serde_json::from_value::<AssetTemplate>(written)?, template);

        let label = TemplateShape::Text {
            x: 32.0,
            y: 20.0,
            size: 12.0,
            text: TemplateText::Param("label".to_owned()),
            anchor: TextAnchor::Middle,
            weight: TextWeight::Bold,
            style: ShapeStyle::default(),
        };
        match template.shapes.as_slice() {
            [
                TemplateShape::Rect { style: rect, .. },
                TemplateShape::Circle { style: circle, .. },
                ..,
                TemplateShape::Text { text, anchor, .. },
                TemplateShape::Group { dx, dy, shapes },
            ] => {
                let background = Paint::Param("background".to_owned());
                assert_eq!(
                    (&rect.fill, &rect.stroke),
                    (&Some(background), &Some(Paint::None))
                );
                assert_eq!(circle.fill, Some(Paint::Hex("#fff".to_owned())));
                assert_eq!(text, &TemplateText::Literal("v1".to_owned()));
                assert_eq!((*anchor, *dx, *dy), (TextAnchor::Start, 4.0, 0.0));
                assert_eq!(shapes, &[label]);
            }
            other => return Err(format!("unexpected shapes: {other:?}").into()),
        }

        assert!(refusal::<TemplateShape>(r#"{"shape":"script","d":"x"}"#).contains("script"));
        assert!(refusal::<TemplateShape>(r#"{"shape":"image","href":"x"}"#).contains("image"));
        assert!(refusal::<TemplateParam>(r#"{"kind":"font","name":"f"}"#).contains("font"));
        assert!(refusal::<Paint>(r##"{"url":"#x"}"##).contains("url"));
        assert!(refusal::<TemplateText>(r#"{"href":"x"}"#).contains("href"));
        Ok(())
    }

    #[test]
    fn a_source_keeps_its_json_and_names_its_way() -> TestResult {
        let sources = [
            (
                r#"{"from":"template","template_id":"icon","values":{"label":"OK"}}"#,
                AssetWay::Template,
            ),
            (
                r#"{"from":"picture","prompt":"a fox","size":{"width":512,"height":512},"seed":"7","references":[]}"#,
                AssetWay::Picture,
            ),
            (
                r#"{"from":"by_hand","request_id":"pic_1"}"#,
                AssetWay::ByHand,
            ),
            (r#"{"from":"code"}"#, AssetWay::Code),
            (r#"{"from":"tool"}"#, AssetWay::Tool),
        ];
        for (raw, way) in sources {
            let source: AssetSource = serde_json::from_str(raw)?;
            assert_eq!(source.way(), way);
            assert_eq!(serde_json::to_string(&source)?, raw);
        }
        Ok(())
    }
}
