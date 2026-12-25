//! `GET /api/search` and `POST /api/search/rebuild` (EPC-011 FTR-SEARCH).
//!
//! A search reads each known workspace's own index (`search_db`) read-only, with no lock, and
//! matches the global flows and agents and the project names in memory; the hits of all of
//! them are merged by rank, 50 to a page behind an offset cursor. A workspace whose store is
//! older than the search step is not searched and makes the answer stale. A rebuild opens each
//! store for writing and builds its index again from its rows.

use std::sync::atomic::{AtomicBool, Ordering};

use axum::{
    Json, Router,
    extract::{Query, State},
    routing::{get, post},
};
use flow_contracts::{
    PageParams, SearchEntityKind, SearchHit, SearchIndexStatus, SearchQuery, SearchResponse,
    SearchTarget, SnippetMatch,
};

use crate::{
    error::Spec002ApiError,
    routes::AppState,
    search_db::{self, StoreSearch},
    workspace_stores::WorkspaceLookup,
};

/// The deepest a cursor reaches: past it a search asks for narrower words.
const MAX_OFFSET: u32 = 1_000;
/// The longest snippet of an in-memory match, in characters.
const SNIPPET_CHARS: usize = 160;

static REBUILDING: AtomicBool = AtomicBool::new(false);

pub fn search_router() -> Router<AppState> {
    Router::new()
        .route("/search", get(get_search))
        .route("/search/rebuild", post(post_rebuild))
}

/// A hit before the merge: the rank orders it among every source (lower is better).
struct Ranked {
    rank: f64,
    hit: SearchHit,
}

fn kind_word(kind: SearchEntityKind) -> &'static str {
    match kind {
        SearchEntityKind::Project => "project",
        SearchEntityKind::Session => "session",
        SearchEntityKind::Flow => "flow",
        SearchEntityKind::Agent => "agent",
        SearchEntityKind::Turn => "turn",
        SearchEntityKind::Card => "card",
        SearchEntityKind::Document => "document",
        SearchEntityKind::Chat => "chat",
        SearchEntityKind::Summary => "summary",
        SearchEntityKind::Setting => "setting",
    }
}

fn kind_of(word: &str) -> Option<SearchEntityKind> {
    serde_json::from_value(serde_json::Value::String(word.to_owned())).ok()
}

/// Whether a kind is kept in the workspace stores' own index (the rest are matched in memory).
const fn stored_kind(kind: SearchEntityKind) -> bool {
    match kind {
        SearchEntityKind::Session
        | SearchEntityKind::Turn
        | SearchEntityKind::Card
        | SearchEntityKind::Document
        | SearchEntityKind::Chat
        | SearchEntityKind::Summary => true,
        SearchEntityKind::Project
        | SearchEntityKind::Flow
        | SearchEntityKind::Agent
        | SearchEntityKind::Setting => false,
    }
}

/// The rank of an in-memory match, weighted like the index (a title word ten times a body one):
/// `None` when a word is missing from both.
fn memory_rank(words: &[String], title: &str, body: &str) -> Option<f64> {
    let (title, body) = (title.to_lowercase(), body.to_lowercase());
    let mut score = 0.0;
    for word in words {
        match (title.contains(word.as_str()), body.contains(word.as_str())) {
            (true, _) => score -= 10.0,
            (false, true) => score -= 1.0,
            (false, false) => return None,
        }
    }
    Some(score)
}

/// The first [`SNIPPET_CHARS`] of `text` with the words marked, in UTF-16 units.
fn mark_words(text: &str, words: &[String]) -> (String, Vec<SnippetMatch>) {
    let clipped: String = text.chars().take(SNIPPET_CHARS).collect();
    let lower: Vec<char> = clipped.chars().flat_map(char::to_lowercase).collect();
    let chars: Vec<char> = clipped.chars().collect();
    // Lowercasing that changes the length (rare scripts) leaves the text unmarked.
    if lower.len() != chars.len() {
        return (clipped, Vec::new());
    }
    let units: Vec<u32> = chars
        .iter()
        .scan(0_u32, |at, c| {
            let start = *at;
            *at = at.saturating_add(u32::try_from(c.len_utf16()).unwrap_or(0));
            Some(start)
        })
        .collect();
    let end_of = |i: usize| -> u32 {
        units
            .get(i)
            .copied()
            .unwrap_or_else(|| u32::try_from(clipped.encode_utf16().count()).unwrap_or(u32::MAX))
    };
    let mut marks: Vec<SnippetMatch> = Vec::new();
    for word in words {
        let needle: Vec<char> = word.chars().collect();
        if needle.is_empty() {
            continue;
        }
        for start in 0..lower.len().saturating_sub(needle.len() - 1) {
            if lower.get(start..start + needle.len()) == Some(needle.as_slice()) {
                marks.push(SnippetMatch {
                    start: end_of(start),
                    end: end_of(start + needle.len()),
                });
            }
        }
    }
    marks.sort_by_key(|m| (m.start, m.end));
    marks.dedup_by(|b, a| b.start < a.end);
    (clipped, marks)
}

fn memory_hit(
    words: &[String],
    kind: SearchEntityKind,
    (title, body): (&str, &str),
    location: &str,
    target: SearchTarget,
    updated_at_utc_ms: i64,
) -> Option<Ranked> {
    let rank = memory_rank(words, title, body)?;
    let shown = if body.trim().is_empty() { title } else { body };
    let (snippet, matches) = mark_words(shown, words);
    Some(Ranked {
        rank,
        hit: SearchHit {
            kind,
            title: title.to_owned(),
            snippet,
            matches,
            location_label: location.to_owned(),
            target,
            updated_at_utc_ms,
        },
    })
}

fn in_range(q: &SearchQuery, at: i64) -> bool {
    q.from_utc_ms.is_none_or(|from| at >= from) && q.to_utc_ms.is_none_or(|to| at < to)
}

/// The global flows and agents that match, unless the search is held to one project.
async fn global_hits(
    state: &AppState,
    q: &SearchQuery,
    words: &[String],
) -> Result<Vec<Ranked>, Spec002ApiError> {
    let mut out = Vec::new();
    if q.project_id.is_some() {
        return Ok(out);
    }
    if q.kind.is_none_or(|k| k == SearchEntityKind::Flow) {
        for flow in state.db.list_flows().await? {
            let at = i64::try_from(flow.updated_at_ms).unwrap_or(i64::MAX);
            let target = SearchTarget {
                flow_id: Some(flow.id.clone()),
                ..SearchTarget::default()
            };
            let text = (flow.name.as_str(), flow.description.as_str());
            out.extend(memory_hit(
                words,
                SearchEntityKind::Flow,
                text,
                "Flows",
                target,
                at,
            ));
        }
    }
    if q.kind.is_none_or(|k| k == SearchEntityKind::Agent) {
        for agent in state.db.list_agents().await? {
            let target = SearchTarget {
                agent_id: Some(agent.id.clone()),
                ..SearchTarget::default()
            };
            let text = (agent.name.as_str(), agent.role.as_str());
            let at = agent.updated_at_utc_ms;
            out.extend(memory_hit(
                words,
                SearchEntityKind::Agent,
                text,
                "Agents",
                target,
                at,
            ));
        }
    }
    out.retain(|r| in_range(q, r.hit.updated_at_utc_ms));
    Ok(out)
}

async fn get_search(
    State(state): State<AppState>,
    Query(q): Query<SearchQuery>,
) -> Result<Json<SearchResponse>, Spec002ApiError> {
    let words = search_db::query_words(&q.q);
    let page = PageParams {
        cursor: q.cursor.clone(),
        limit: q.limit,
    };
    let limit = page.effective_limit();
    let offset = q
        .cursor
        .as_deref()
        .and_then(|c| c.parse::<u32>().ok())
        .unwrap_or(0)
        .min(MAX_OFFSET);
    let wanted = offset.saturating_add(limit).saturating_add(1);
    let mut index = SearchIndexStatus {
        rebuilding: REBUILDING.load(Ordering::Relaxed),
        ..SearchIndexStatus::default()
    };
    let Some(fts) = search_db::fts_query(&words) else {
        return Ok(Json(SearchResponse {
            hits: Vec::new(),
            next_cursor: None,
            index,
        }));
    };
    let mut ranked = global_hits(&state, &q, &words).await?;
    let kind = q.kind.filter(|k| stored_kind(*k)).map(kind_word);
    let search_stores = q.kind.is_none_or(stored_kind);
    for entry in state.db.list_workspaces().await? {
        if q.project_id.as_ref().is_some_and(|p| *p != entry.id) {
            continue;
        }
        if q.kind.is_none_or(|k| k == SearchEntityKind::Project) {
            let target = SearchTarget {
                project_id: Some(entry.id.clone()),
                ..SearchTarget::default()
            };
            let root = entry.root_path.display().to_string();
            let text = (entry.name.as_str(), root.as_str());
            let at = entry.updated_at_utc_ms;
            let hit = memory_hit(
                &words,
                SearchEntityKind::Project,
                text,
                "Projects",
                target,
                at,
            );
            ranked.extend(hit.filter(|r| in_range(&q, r.hit.updated_at_utc_ms)));
        }
        if !search_stores {
            continue;
        }
        let store = match state.workspaces.lookup(&entry.root_path).await? {
            WorkspaceLookup::Open(store) => store,
            // An older store has no index yet: its next write builds it.
            WorkspaceLookup::Outdated(_) => {
                index.stale = true;
                continue;
            }
            WorkspaceLookup::Unavailable(_) | WorkspaceLookup::Uninitialized(_) => continue,
        };
        let pool = store.db().pool();
        let (behind, built) = search_db::status(pool).await?;
        index.behind_count = index.behind_count.saturating_add(behind);
        index.last_rebuilt_utc_ms = match (index.last_rebuilt_utc_ms, built) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        let filters = StoreSearch {
            fts_query: &fts,
            kind,
            from_utc_ms: q.from_utc_ms,
            to_utc_ms: q.to_utc_ms,
            limit: wanted,
        };
        for found in search_db::search(pool, &filters).await? {
            let Some(kind) = kind_of(&found.kind) else {
                continue;
            };
            let mut target: SearchTarget =
                serde_json::from_str(&found.target_json).unwrap_or_default();
            target.project_id = Some(entry.id.clone());
            let (snippet, matches) = search_db::read_snippet(&found.snippet);
            let location = if found.location.is_empty() {
                entry.name.clone()
            } else {
                format!("{} › {}", entry.name, found.location)
            };
            ranked.push(Ranked {
                rank: found.rank,
                hit: SearchHit {
                    kind,
                    title: found.title,
                    snippet,
                    matches,
                    location_label: location,
                    target,
                    updated_at_utc_ms: found.updated_at_utc_ms,
                },
            });
        }
    }
    index.stale = index.stale || index.behind_count > 0;
    // Stable: hits of equal rank keep each store's own order, so a page is a prefix of the next.
    ranked.sort_by(|a, b| {
        a.rank
            .total_cmp(&b.rank)
            .then(b.hit.updated_at_utc_ms.cmp(&a.hit.updated_at_utc_ms))
    });
    let start = usize::try_from(offset).unwrap_or(usize::MAX);
    let take = usize::try_from(limit).unwrap_or(usize::MAX);
    let more =
        ranked.len() > start.saturating_add(take) && offset.saturating_add(limit) <= MAX_OFFSET;
    let hits: Vec<SearchHit> = ranked
        .into_iter()
        .skip(start)
        .take(take)
        .map(|r| r.hit)
        .collect();
    Ok(Json(SearchResponse {
        hits,
        next_cursor: more.then(|| offset.saturating_add(limit).to_string()),
        index,
    }))
}

/// Clears the rebuilding flag when the rebuild ends, also on an error.
struct RebuildGuard;

impl Drop for RebuildGuard {
    fn drop(&mut self) {
        REBUILDING.store(false, Ordering::Relaxed);
    }
}

async fn post_rebuild(
    State(state): State<AppState>,
) -> Result<Json<SearchIndexStatus>, Spec002ApiError> {
    if REBUILDING.swap(true, Ordering::Relaxed) {
        return Err(Spec002ApiError::conflict(
            "The search index is being rebuilt already.",
            Vec::new(),
        ));
    }
    let _guard = RebuildGuard;
    let mut status = SearchIndexStatus::default();
    for entry in state.db.list_workspaces().await? {
        // Only a folder that is still there and holds a store: a rebuild creates none.
        if !matches!(
            state.workspaces.lookup(&entry.root_path).await?,
            WorkspaceLookup::Open(_) | WorkspaceLookup::Outdated(_)
        ) {
            continue;
        }
        let store = state.workspaces.open(&entry.root_path).await?;
        search_db::rebuild(store.db().pool()).await?;
        let (_, built) = search_db::status(store.db().pool()).await?;
        status.last_rebuilt_utc_ms = match (status.last_rebuilt_utc_ms, built) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
    }
    Ok(Json(status))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn in_memory_matches_need_every_word_and_mark_them_in_utf16() {
        let words = search_db::query_words("log wire");
        assert_eq!(memory_rank(&words, "Wire login", ""), Some(-20.0));
        assert_eq!(memory_rank(&words, "Wire", "a login page"), Some(-11.0));
        assert_eq!(memory_rank(&words, "Wire", "nothing"), None);
        let (text, marks) = mark_words("\u{1F600} Login wire", &words);
        assert_eq!(text, "\u{1F600} Login wire");
        assert_eq!(
            marks,
            [
                SnippetMatch { start: 3, end: 6 },
                SnippetMatch { start: 9, end: 13 }
            ]
        );
        for kind in [SearchEntityKind::Card, SearchEntityKind::Setting] {
            assert_eq!(kind_of(kind_word(kind)), Some(kind));
        }
    }
}
