//! SEARCH-02: `GET /api/search` finds cards, documents, chat messages and summaries in each
//! workspace's own index, holds to a project, a kind and a time range, follows every write and
//! rebuilds the same index from the store's rows.

#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

mod support;

use std::path::Path;

use axum::{
    body::{Body, to_bytes},
    http::{Method, Request, StatusCode, header},
};
use flow_contracts::{SearchEntityKind, SearchIndexStatus, SearchResponse};
use flow_daemon::{DaemonConfig, RunningDaemon};
use serde_json::{Value, json};
use sqlx::SqlitePool;
use tempfile::TempDir;
use tower::ServiceExt;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

async fn send(
    d: &RunningDaemon,
    method: Method,
    uri: &str,
    body: Value,
) -> TestResult<(StatusCode, Value)> {
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header(header::HOST, d.addr().to_string())
        .header(header::ORIGIN, d.origin())
        .header(header::CONTENT_TYPE, "application/json")
        .body(if body.is_null() {
            Body::empty()
        } else {
            Body::from(serde_json::to_vec(&body)?)
        })?;
    let resp = d.router().oneshot(req).await?;
    let status = resp.status();
    let bytes = to_bytes(resp.into_body(), 4 << 20).await?;
    Ok((
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    ))
}

async fn search(d: &RunningDaemon, query: &str) -> TestResult<SearchResponse> {
    let (status, body) = send(d, Method::GET, &format!("/api/search?{query}"), Value::Null).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    Ok(serde_json::from_value(body)?)
}

/// The kind and title of each hit, in order.
fn found(r: &SearchResponse) -> Vec<(SearchEntityKind, String)> {
    r.hits.iter().map(|h| (h.kind, h.title.clone())).collect()
}

async fn project(d: &RunningDaemon, name: &str, root: &Path) -> TestResult<String> {
    let body = json!({"name": name, "description": "", "root_path": root});
    let (status, project) = send(d, Method::POST, "/api/projects", body).await?;
    assert_eq!(status, StatusCode::CREATED, "{project}");
    Ok(project["id"].as_str().ok_or("no project id")?.to_owned())
}

/// A session row as the store keeps it; written straight to the table, the triggers index it.
async fn put_session(pool: &SqlitePool, id: &str, json: &Value, at: i64) -> TestResult {
    sqlx::query(
        "INSERT INTO sessions (id, status, session_json, created_at_utc_ms, updated_at_utc_ms)
         VALUES (?1, 'Draft', ?2, ?3, ?3)
         ON CONFLICT(id) DO UPDATE SET session_json = excluded.session_json,
             updated_at_utc_ms = excluded.updated_at_utc_ms",
    )
    .bind(id)
    .bind(json.to_string())
    .bind(at)
    .execute(pool)
    .await?;
    Ok(())
}

fn session_json(id: &str, card_title: &str) -> Value {
    json!({
        "id": id, "title": "Checkout revamp", "brief": "Make paying quick",
        "turns": [{"id": "trn_1", "title": "Plan the work", "requires": "A short plan",
            "outputs": [{"id": "out_1", "label": "plan", "summary": "Split the payment form into steps"}]}],
        "cards": [{"id": "crd_1", "code": "C-1", "title": card_title, "brief": "Validate the card number",
            "acceptance_criteria": "Luhn check passes"}],
    })
}

#[tokio::test]
async fn search_finds_every_kind_follows_writes_filters_and_rebuilds() -> TestResult {
    let (data, ws_a, ws_b) = (TempDir::new()?, TempDir::new()?, TempDir::new()?);
    let config = DaemonConfig {
        data_dir: data.path().to_path_buf(),
        port: 0,
        ..DaemonConfig::default()
    };
    let d = support::start_daemon_without_clis(support::accepted(config)).await?;
    let pid_a = project(&d, "Shop", ws_a.path()).await?;
    let pid_b = project(&d, "Blog", ws_b.path()).await?;

    let store = d.state().workspaces.open(ws_a.path()).await?;
    let pool = store.db().pool();
    put_session(pool, "ses_1", &session_json("ses_1", "Payment form"), 1_000).await?;
    sqlx::query("INSERT INTO chats (id, session_id, title, is_default, created_at_utc_ms) VALUES ('cht_1', 'ses_1', 'Main', 1, 1)")
        .execute(pool)
        .await?;
    sqlx::query(
        "INSERT INTO chat_messages (id, chat_id, role, content, attachment_ids, created_at_utc_ms)
         VALUES ('msg_1', 'cht_1', 'user', 'Can the payment page remember the address?', '[]', 2000)",
    )
    .execute(pool)
    .await?;
    let spec = json!({"title": "Payment rules", "markdown_body": "Refunds within thirty days"});
    let (status, body) = send(
        &d,
        Method::POST,
        &format!("/api/projects/{pid_a}/specs"),
        spec,
    )
    .await?;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let spec_id = body["spec"]["id"].as_str().ok_or("no spec id")?.to_owned();
    let other = store_b_session(&d, ws_b.path()).await?;
    assert_eq!(other, 1);

    // Every kind is found, with its place and a snippet whose marks fall on the words.
    let r = search(&d, "q=payment").await?;
    let kinds: Vec<SearchEntityKind> = r.hits.iter().map(|h| h.kind).collect();
    for kind in [
        SearchEntityKind::Card,
        SearchEntityKind::Chat,
        SearchEntityKind::Document,
        SearchEntityKind::Summary,
    ] {
        assert!(
            kinds.contains(&kind),
            "{kind:?} missing from {:?}",
            found(&r)
        );
    }
    let card = r
        .hits
        .iter()
        .find(|h| h.kind == SearchEntityKind::Card)
        .ok_or("no card")?;
    assert_eq!(card.title, "Payment form");
    assert_eq!(card.location_label, "Shop › Checkout revamp › C-1");
    assert_eq!(
        card.target
            .card_id
            .as_ref()
            .map(flow_contracts::CardId::as_str),
        Some("crd_1")
    );
    assert_eq!(
        card.target
            .project_id
            .as_ref()
            .map(flow_contracts::ProjectId::as_str),
        Some(pid_a.as_str())
    );
    let chat = r
        .hits
        .iter()
        .find(|h| h.kind == SearchEntityKind::Chat)
        .ok_or("no chat")?;
    let mark = chat.matches.first().ok_or("no mark")?;
    let marked: String = String::from_utf16(
        &chat.snippet.encode_utf16().collect::<Vec<_>>()[mark.start as usize..mark.end as usize],
    )?;
    assert_eq!(marked.to_lowercase(), "payment");
    let doc = r
        .hits
        .iter()
        .find(|h| h.kind == SearchEntityKind::Document)
        .ok_or("no document")?;
    assert_eq!(
        doc.target
            .spec_id
            .as_ref()
            .map(flow_contracts::SpecId::as_str),
        Some(spec_id.as_str())
    );
    assert!(!r.index.stale, "{:?}", r.index);
    // The last word is a prefix; FTS syntax in a query is plain words.
    assert_eq!(
        found(&search(&d, "q=refund").await?),
        [(SearchEntityKind::Document, "Payment rules".to_owned())]
    );
    assert!(
        search(&d, "q=%22luhn%22%20(-check*")
            .await?
            .hits
            .iter()
            .any(|h| h.kind == SearchEntityKind::Card)
    );

    // Project, kind and time filters.
    assert!(
        search(&d, &format!("q=payment&project_id={pid_b}"))
            .await?
            .hits
            .is_empty()
    );
    assert_eq!(
        found(&search(&d, "q=payment&kind=card").await?),
        [(SearchEntityKind::Card, "Payment form".to_owned())]
    );
    let late = search(&d, "q=payment&from_utc_ms=1500").await?;
    assert!(
        late.hits.iter().all(|h| h.updated_at_utc_ms >= 1_500),
        "{:?}",
        found(&late)
    );
    assert!(late.hits.iter().any(|h| h.kind == SearchEntityKind::Chat));
    assert!(!late.hits.iter().any(|h| h.kind == SearchEntityKind::Card));
    assert_eq!(
        found(&search(&d, "q=blog&kind=project").await?),
        [(SearchEntityKind::Project, "Blog".to_owned())]
    );

    // Writes keep the index current: a renamed card, a changed message, a deleted session.
    put_session(pool, "ses_1", &session_json("ses_1", "Billing form"), 3_000).await?;
    assert_eq!(
        found(&search(&d, "q=billing").await?),
        [(SearchEntityKind::Card, "Billing form".to_owned())]
    );
    assert!(
        !found(&search(&d, "q=payment&kind=card").await?)
            .iter()
            .any(|(_, t)| t == "Payment form")
    );
    sqlx::query(
        "UPDATE chat_messages SET content = 'Remember the shipping address' WHERE id = 'msg_1'",
    )
    .execute(pool)
    .await?;
    assert!(search(&d, "q=payment&kind=chat").await?.hits.is_empty());
    assert_eq!(search(&d, "q=shipping").await?.hits.len(), 1);
    let renamed = json!({"title": "Refund rules"});
    let (status, body) = send(&d, Method::PATCH, &format!("/api/specs/{spec_id}"), renamed).await?;
    assert!(status.is_success(), "{status} {body}");
    assert_eq!(
        found(&search(&d, "q=refund&kind=document").await?),
        [(SearchEntityKind::Document, "Refund rules".to_owned())]
    );

    // A rebuild gives the same answers, twice over.
    let before = found(&search(&d, "q=refund").await?);
    sqlx::query("UPDATE search_index_meta SET indexed_seq = indexed_seq - 3")
        .execute(pool)
        .await?;
    let behind = search(&d, "q=refund").await?.index;
    assert!(behind.stale && behind.behind_count == 3, "{behind:?}");
    // A session whose JSON cannot be read, with a chat: the rebuild still runs (review 3).
    for statement in [
        "INSERT INTO sessions (id, status, session_json, created_at_utc_ms, updated_at_utc_ms)
         VALUES ('ses_bad', 'Draft', 'not json', 1, 1)",
        "INSERT INTO chats (id, session_id, title, is_default, created_at_utc_ms)
         VALUES ('cht_bad', 'ses_bad', 'Main', 1, 1)",
        "INSERT INTO chat_messages (id, chat_id, role, content, attachment_ids, created_at_utc_ms)
         VALUES ('msg_bad', 'cht_bad', 'user', 'unrelated words', '[]', 3)",
    ] {
        sqlx::query(statement).execute(pool).await?;
    }
    for _ in 0..2 {
        let (status, body) = send(&d, Method::POST, "/api/search/rebuild", Value::Null).await?;
        assert_eq!(status, StatusCode::OK, "{body}");
        let index: SearchIndexStatus = serde_json::from_value(body)?;
        assert!(index.last_rebuilt_utc_ms.is_some() && !index.rebuilding);
        assert_eq!(found(&search(&d, "q=refund").await?), before);
    }
    assert!(!search(&d, "q=refund").await?.index.stale);
    sqlx::query("DELETE FROM sessions WHERE id = 'ses_1'")
        .execute(pool)
        .await?;
    let gone = search(&d, "q=billing%20shipping%20plan").await?;
    assert!(gone.hits.is_empty(), "{:?}", found(&gone));
    Ok(())
}

/// The other project holds one session too, so a project filter has something to leave out.
async fn store_b_session(d: &RunningDaemon, root: &Path) -> TestResult<usize> {
    let store = d.state().workspaces.open(root).await?;
    put_session(
        store.db().pool(),
        "ses_b",
        &json!({"id": "ses_b", "title": "Blog posts", "brief": "", "turns": [], "cards": []}),
        1_000,
    )
    .await?;
    Ok(search(d, "q=posts").await?.hits.len())
}

#[tokio::test]
async fn search_pages_by_fifty_behind_a_cursor() -> TestResult {
    let (data, ws) = (TempDir::new()?, TempDir::new()?);
    let config = DaemonConfig {
        data_dir: data.path().to_path_buf(),
        port: 0,
        ..DaemonConfig::default()
    };
    let d = support::start_daemon_without_clis(support::accepted(config)).await?;
    project(&d, "P", ws.path()).await?;
    let store = d.state().workspaces.open(ws.path()).await?;
    let cards: Vec<Value> = (0..70)
        .map(|i| json!({"id": format!("crd_{i}"), "code": format!("C-{i}"), "title": format!("Widget {i}"), "brief": ""}))
        .collect();
    let session = json!({"id": "ses_1", "title": "S", "brief": "", "turns": [], "cards": cards});
    put_session(store.db().pool(), "ses_1", &session, 1).await?;
    let first = search(&d, "q=widget&kind=card").await?;
    assert_eq!(first.hits.len(), 50);
    let cursor = first.next_cursor.ok_or("no next page")?;
    let second = search(&d, &format!("q=widget&kind=card&cursor={cursor}")).await?;
    assert_eq!((second.hits.len(), second.next_cursor), (20, None));
    let mut all: Vec<String> = first
        .hits
        .into_iter()
        .chain(second.hits)
        .map(|h| h.title)
        .collect();
    all.sort();
    all.dedup();
    assert_eq!(all.len(), 70);
    Ok(())
}
