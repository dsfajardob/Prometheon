//! What each source put into one invocation's prompts, in tokens (SEEN). The parts' texts are
//! [`crate::PromptPartRecord`]s; these records count them and say how.

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{PromptPartOrigin, PromptSection, SessionId};

/// Counts the tokens of a text as one model's tokenizer does. Registered by id; a model names
/// the one it uses in its harness definition (`HarnessModelDef::tokenizer`), never in code.
pub trait PromptTokenizer: Send + Sync {
    /// The id a harness definition names.
    fn id(&self) -> &str;
    /// The tokens `text` is to the model.
    fn count_tokens(&self, text: &str) -> u64;
}

/// Where a prompt part came from, as the user knows the source.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type,
)]
#[serde(rename_all = "snake_case")]
pub enum PromptPartSourceCategory {
    /// The flow step's task for the agent.
    Flow,
    /// The agent's own system prompt.
    Agent,
    /// The project's instruction, folders and art direction.
    Project,
    /// A project file pinned as context.
    PinnedFile,
    /// A skill or rule from the library.
    LibrarySkill,
    /// A plugin's skill text; its item is the plugin.
    PluginSkill,
    /// Text a plugin's context provider returned; its item is the plugin.
    PluginContext,
    /// What an earlier agent handed over, or a peer asked.
    Handoff,
    /// The card the agent works on.
    Card,
    /// What the run adds about itself (the runtime footer).
    RuntimeContext,
}

/// Whether a part's tokens were counted by the model's tokenizer or estimated.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum TokenCountMethod {
    Counted,
    Estimated,
}

/// One part of an invocation's prompts with its tokens, in the order of its prompt part records.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct RecordedPromptPart {
    pub section: PromptSection,
    pub origin: PromptPartOrigin,
    pub category: PromptPartSourceCategory,
    /// The originating item: the plugin for the two plugin sources, else the part's own label
    /// (skill or file name). None: the source has no items.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<String>,
    #[specta(type = specta_typescript::Number)]
    pub tokens: u64,
    pub method: TokenCountMethod,
}

/// One source's part of the prompts' tokens.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PromptSourceShare {
    pub category: PromptPartSourceCategory,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<String>,
    #[specta(type = specta_typescript::Number)]
    pub tokens: u64,
    pub parts: u32,
    /// Its share of all the tokens, 0 to 100; 0 when there are none.
    pub percent: f64,
    /// True when any of its parts was estimated.
    pub estimated: bool,
}

/// `GET /api/invocations/{id}/prompt-parts`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct InvocationPromptPartsResponse {
    pub invocation_id: String,
    /// False for a run from before prompt parts were counted.
    pub recorded: bool,
    pub parts: Vec<RecordedPromptPart>,
    pub shares: Vec<PromptSourceShare>,
    #[specta(type = specta_typescript::Number)]
    pub total_tokens: u64,
    /// The tokenizer that counted, when one did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokenizer: Option<String>,
}

/// Prompts by source over many runs (`GET /api/prompt-parts/summary`): a session's, for the
/// compact breakdown on its Usage view, or an agent's or a project's.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PromptSourceBreakdownResponse {
    /// The session asked for, when one was.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<SessionId>,
    /// Its runs whose prompt parts were counted.
    pub invocations: u32,
    pub shares: Vec<PromptSourceShare>,
    #[specta(type = specta_typescript::Number)]
    pub total_tokens: u64,
}
