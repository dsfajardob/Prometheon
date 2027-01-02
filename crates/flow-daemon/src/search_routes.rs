//! `GET /api/search` and `POST /api/search/rebuild` (EPC-011 FTR-SEARCH).
//!
//! A search reads each known workspace's own index (`search_db`) read-only, with no lock, and
//! matches the global flows and agents and the project names in memory; the hits of all of
//! them are merged by rank, 50 to a page behind an offset cursor. A workspace whose store is
//! older than the search step is not searched and makes the answer stale. A rebuild opens each
//! store for writing and builds its index again from its rows.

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

/// The wire word of a kind, as the index stores it.
fn kind_word(kind: SearchEntityKind) -> Option<String> {
    serde_json::to_value(kind).ok()?.as_str().map(str::to_owned)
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
    words.iter().try_fold(0.0, |score, w| {
        (title.contains(w.as_str()) || body.contains(w.as_str())).then(|| {
            score
                - if title.contains(w.as_str()) {
                    10.0
                } else {
                    1.0
                }
        })
    })
}

/// The first [`SNIPPET_CHARS`] of `text` with the words marked, in UTF-16 units (left unmarked
/// where lowercasing changes the length).
fn mark_words(text: &str, words: &[String]) -> (String, Vec<SnippetMatch>) {
    let clipped: String = text.chars().take(SNIPPET_CHARS).collect();
    let lower = clipped.to_lowercase();
    let units = |byte: usize| {
        u32::try_from(clipped.get(..byte).map_or(0, |s| s.encode_utf16().count())).unwrap_or(0)
    };
    let mut marks: Vec<SnippetMatch> = Vec::new();
    if lower.len() == clipped.len() {
        for word in words {
            let found = lower.match_indices(word.as_str());
            marks.extend(found.map(|(at, w)| SnippetMatch {
                start: units(at),
                end: units(at + w.len()),
            }));
        }
    }
    marks.sort_by_key(|m| (m.start, m.end));
    marks.dedup_by(|b, a| b.start < a.end);
    (clipped, marks)
}

/// One thing matched in memory: its kind, title, body, place, target, time and archive mark.
type Candidate = (
    SearchEntityKind,
    String,
    String,
    String,
    SearchTarget,
    i64,
    Option<i64>,
);

fn memory_hit(
    words: &[String],
    (kind, title, body, location, target, at, archived_at_utc_ms): Candidate,
) -> Option<Ranked> {
    let rank = memory_rank(words, &title, &body)?;
    let (snippet, matches) = mark_words(
        if body.trim().is_empty() {
            &title
        } else {
            &body
        },
        words,
    );
    let location_label = location;
    Some(Ranked {
        rank,
        hit: SearchHit {
            kind,
            title,
            snippet,
            matches,
            location_label,
            target,
            updated_at_utc_ms: at,
            archived_at_utc_ms,
        },
    })
}

/// The global flows and agents and the projects, as things to match in memory.
async fn candidates(state: &AppState, q: &SearchQuery) -> Result<Vec<Candidate>, Spec002ApiError> {
    let wants = |k: SearchEntityKind| q.kind.is_none_or(|w| w == k);
    let mut out: Vec<Candidate> = Vec::new();
    if q.project_id.is_none() && wants(SearchEntityKind::Flow) {
        for f in state.db.list_flows().await? {
            let target = SearchTarget {
                flow_id: Some(f.id),
                ..SearchTarget::default()
            };
            let at = i64::try_from(f.updated_at_ms).unwrap_or(i64::MAX);
            out.push((
                SearchEntityKind::Flow,
                f.name,
                f.description,
                "Flows".to_owned(),
                target,
                at,
                f.archived_at_utc_ms,
            ));
        }
    }
    if q.project_id.is_none() && wants(SearchEntityKind::Agent) {
        for a in state.db.list_agents().await? {
            let target = SearchTarget {
                agent_id: Some(a.id),
                ..SearchTarget::default()
            };
            out.push((
                SearchEntityKind::Agent,
                a.name,
                a.role,
                "Agents".to_owned(),
                target,
                a.updated_at_utc_ms,
                a.archived_at_utc_ms,
            ));
        }
    }
    if wants(SearchEntityKind::Project) {
        for e in state.db.list_workspaces().await? {
            if q.project_id.as_ref().is_none_or(|p| *p == e.id) {
                let target = SearchTarget {
                    project_id: Some(e.id),
                    ..SearchTarget::default()
                };
                let root = e.root_path.display().to_string();
                let archived = crate::retention::project_archived_at(state, &e.root_path).await;
                out.push((
                    SearchEntityKind::Project,
                    e.name,
                    root,
                    "Projects".to_owned(),
                    target,
                    e.updated_at_utc_ms,
                    archived,
                ));
            }
        }
    }
    Ok(out)
}

/// The older of two rebuild times: the index is as fresh as its least fresh store.
fn oldest(a: Option<i64>, b: Option<i64>) -> Option<i64> {
    a.zip(b).map(|(a, b)| a.min(b)).or(a).or(b)
}

async fn get_search(
    State(state): State<AppState>,
    Query(q): Query<SearchQuery>,
) -> Result<Json<SearchResponse>, Spec002ApiError> {
    let words = search_db::query_words(&q.q);
    let limit = PageParams {
        cursor: None,
        limit: q.limit,
    }
    .effective_limit();
    let offset = q
        .cursor
        .as_deref()
        .and_then(|c| c.parse::<u32>().ok())
        .unwrap_or(0)
        .min(MAX_OFFSET);
    let mut index = SearchIndexStatus::default();
    let Some(fts) = search_db::fts_query(&words) else {
        return Ok(Json(SearchResponse {
            hits: Vec::new(),
            next_cursor: None,
            index,
        }));
    };
    let in_range =
        |at: i64| q.from_utc_ms.is_none_or(|f| at >= f) && q.to_utc_ms.is_none_or(|t| at < t);
    let mut ranked: Vec<Ranked> = (candidates(&state, &q).await?.into_iter())
        .filter(|c| in_range(c.5))
        .filter_map(|c| memory_hit(&words, c))
        .collect();
    let kind = q.kind.filter(|k| stored_kind(*k)).and_then(kind_word);
    for entry in state.db.list_workspaces().await? {
        if q.kind.is_some_and(|k| !stored_kind(k))
            || q.project_id.as_ref().is_some_and(|p| *p != entry.id)
        {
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
        index.last_rebuilt_utc_ms = oldest(index.last_rebuilt_utc_ms, built);
        let wanted = offset.saturating_add(limit).saturating_add(1);
        let filters = StoreSearch {
            fts_query: &fts,
            kind: kind.as_deref(),
            from_utc_ms: q.from_utc_ms,
            to_utc_ms: q.to_utc_ms,
            limit: wanted,
        };
        let marks = store.db().session_marks().await?;
        for (kind, title, location, target_json, at, marked, rank) in
            search_db::search(pool, &filters).await?
        {
            let Ok(kind) = serde_json::from_value(serde_json::Value::String(kind)) else {
                continue;
            };
            let mut target: SearchTarget = serde_json::from_str(&target_json).unwrap_or_default();
            target.project_id = Some(entry.id.clone());
            // A deleted session is found by nothing; an archived one is found with its mark.
            let sid = target
                .session_id
                .as_ref()
                .map(flow_contracts::SessionId::as_str);
            let (archived_at_utc_ms, deleted) = sid.and_then(|s| marks.get(s)).copied().unzip();
            if deleted.flatten().is_some() {
                continue;
            }
            let (snippet, matches) = search_db::read_snippet(&marked);
            let location_label = if location.is_empty() {
                entry.name.clone()
            } else {
                format!("{} › {location}", entry.name)
            };
            let hit = SearchHit {
                kind,
                title,
                snippet,
                matches,
                location_label,
                target,
                updated_at_utc_ms: at,
                archived_at_utc_ms: archived_at_utc_ms.flatten(),
            };
            ranked.push(Ranked { rank, hit });
        }
    }
    index.stale = index.stale || index.behind_count > 0;
    // Stable: hits of equal rank keep each store's own order, so a page is a prefix of the next.
    ranked.sort_by(|a, b| {
        a.rank
            .total_cmp(&b.rank)
            .then(b.hit.updated_at_utc_ms.cmp(&a.hit.updated_at_utc_ms))
    });
    let (start, take) = (offset as usize, limit as usize);
    let more = ranked.len() > start + take && offset + limit <= MAX_OFFSET;
    let hits = ranked
        .into_iter()
        .skip(start)
        .take(take)
        .map(|r| r.hit)
        .collect();
    let next_cursor = more.then(|| (offset + limit).to_string());
    Ok(Json(SearchResponse {
        hits,
        next_cursor,
        index,
    }))
}

/// Builds each store's index again from its rows; a folder with no store is left alone.
async fn post_rebuild(
    State(state): State<AppState>,
) -> Result<Json<SearchIndexStatus>, Spec002ApiError> {
    let mut status = SearchIndexStatus::default();
    for entry in state.db.list_workspaces().await? {
        let lookup = state.workspaces.lookup(&entry.root_path).await?;
        if matches!(
            lookup,
            WorkspaceLookup::Open(_) | WorkspaceLookup::Outdated(_)
        ) {
            let started = flow_contracts::now_utc_ms();
            let store = state.workspaces.open(&entry.root_path).await?;
            // An outdated store's upgrade has just built its index: once is enough.
            let (_, built) = search_db::status(store.db().pool()).await?;
            if built.is_none_or(|at| at < started) {
                search_db::rebuild(store.db().pool()).await?;
            }
            let (_, built) = search_db::status(store.db().pool()).await?;
            status.last_rebuilt_utc_ms = oldest(status.last_rebuilt_utc_ms, built);
        }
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
        assert_eq!(kind_word(SearchEntityKind::Card).as_deref(), Some("card"));
    }
}
