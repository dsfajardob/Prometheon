//! Global search and list pages (FTR-SEARCH): what a search finds, where each hit leads, how
//! fresh the index is, and the one page shape every long list uses (at most 50 rows, a cursor
//! for the next page). The index is rebuilt from the workspaces alone (HC8): nothing here is a
//! record of its own.

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{AgentId, CardId, ChatId, FlowId, ProjectId, SessionId, SpecId, TurnId};

/// The rows a page holds when the caller names no limit.
pub const PAGE_LIMIT_DEFAULT: u32 = 50;
/// The most rows one page holds: a larger limit is read as this one.
pub const PAGE_LIMIT_MAX: u32 = 50;

/// What a search hit is. Lessons and notes of the old knowledge screens are not searched.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Type,
)]
#[serde(rename_all = "snake_case")]
pub enum SearchEntityKind {
    Project,
    Session,
    Flow,
    Agent,
    Turn,
    Card,
    /// A document of a session or a project's specification.
    Document,
    Chat,
    /// A session's summary.
    Summary,
    /// A section of Settings, found by its words.
    Setting,
}

/// Where a hit leads: the ids a screen needs to open it. Only the ids that apply are set.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SearchTarget {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<ProjectId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<SessionId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub flow_id: Option<FlowId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<AgentId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<TurnId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_id: Option<CardId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spec_id: Option<SpecId>,
    /// A session document, relative to the session's documents folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<ChatId>,
    /// The Settings section a setting hit opens.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub setting_section: Option<String>,
}

/// A run of the snippet that matched the query, in UTF-16 code units (what a screen's string
/// indexes count), `start` included and `end` not.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SnippetMatch {
    pub start: u32,
    pub end: u32,
}

/// One thing a search found.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct SearchHit {
    pub kind: SearchEntityKind,
    /// The thing's own name: a card's title, a session's title, an agent's name.
    pub title: String,
    /// The words around the match, at most a line, with the matches in `matches`.
    pub snippet: String,
    pub matches: Vec<SnippetMatch>,
    /// Where it lives, for people: `Project › Session › Card C-7`.
    pub location_label: String,
    pub target: SearchTarget,
    /// When the thing last changed, in Unix milliseconds.
    #[specta(type = specta_typescript::Number)]
    pub updated_at_utc_ms: i64,
    /// When the thing was archived; missing when it is not. Lists hide archived things, a
    /// search finds them with this mark.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub archived_at_utc_ms: Option<i64>,
}

/// How fresh the search index is.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SearchIndexStatus {
    /// Some change is not in the index yet: hits may be missing or out of date.
    pub stale: bool,
    /// How many stored events the index has not taken in.
    #[specta(type = specta_typescript::Number)]
    pub behind_count: u64,
    /// A rebuild runs now.
    pub rebuilding: bool,
    /// When the index was last rebuilt whole; `None`: never.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub last_rebuilt_utc_ms: Option<i64>,
}

/// The query of `GET /api/search`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct SearchQuery {
    /// The words to find. Quotes, operators and other FTS syntax are read as plain words.
    pub q: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<ProjectId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<SearchEntityKind>,
    /// Only things changed at or after this time, in Unix milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub from_utc_ms: Option<i64>,
    /// Only things changed before this time, in Unix milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub to_utc_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

/// `GET /api/search`: one page of hits, the best first.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct SearchResponse {
    pub hits: Vec<SearchHit>,
    /// The cursor of the next page; `None`: this is the last.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
    pub index: SearchIndexStatus,
}

/// The page a list asks for: where to go on from and how many rows (at most
/// [`PAGE_LIMIT_MAX`]). A request that names neither gets the first page of
/// [`PAGE_LIMIT_DEFAULT`] rows.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PageParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
}

impl PageParams {
    /// The rows this page holds: the asked limit within 1..=[`PAGE_LIMIT_MAX`], else the default.
    #[must_use]
    pub fn effective_limit(&self) -> u32 {
        self.limit
            .map_or(PAGE_LIMIT_DEFAULT, |n| n.clamp(1, PAGE_LIMIT_MAX))
    }
}

/// The rows of one calendar month on a page, for a list that shows month dividers: the month
/// as `YYYY-MM` (the daemon's UTC), the first row of the page in it, and how many of its rows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct PageMonth {
    pub month: String,
    pub first_index: u32,
    pub count: u32,
}

/// One page of a long list.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct PagedResponse<T> {
    pub items: Vec<T>,
    /// The cursor of the next page; `None`: this is the last.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_cursor: Option<String>,
    /// The page's rows by month, for a list grouped by month; `None` where a list is not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub months: Option<Vec<PageMonth>>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_holds_at_most_fifty_rows_and_fifty_when_none_is_asked() {
        let page = |limit| {
            PageParams {
                cursor: None,
                limit,
            }
            .effective_limit()
        };
        assert_eq!(
            [page(None), page(Some(0)), page(Some(20)), page(Some(500))],
            [50, 1, 20, 50]
        );
    }

    #[test]
    fn an_old_caller_without_page_fields_reads_as_the_first_page() -> Result<(), serde_json::Error>
    {
        let params: PageParams = serde_json::from_str("{}")?;
        assert_eq!(params, PageParams::default());
        let page: PagedResponse<u32> = serde_json::from_str(r#"{"items":[1,2]}"#)?;
        assert_eq!(
            (page.items, page.next_cursor, page.months),
            (vec![1, 2], None, None)
        );
        Ok(())
    }
}
