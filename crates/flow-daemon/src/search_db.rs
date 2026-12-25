//! The search index of one workspace store (EPC-011 FTR-SEARCH): `search_docs` rows for its
//! sessions, turns, cards, session summaries, chat messages and specifications, the FTS5
//! `search_index` over them, and the triggers that keep both in step with every write. Built
//! from the store's own rows alone, so a rebuild gives the same index (HC8). The pure parts
//! (query words, snippet marks) are at the end with their tests.

use sqlx::{Row, SqlitePool};

use crate::error::DaemonError;

/// What the session row source of [`session_rows`] is called: `NEW` in a trigger, the table in
/// a rebuild. Each arm reads `s.id`, `s.session_json` and `s.updated_at_utc_ms`.
const TRIGGER_SESSION: &str = "(SELECT NEW.id AS id, NEW.session_json AS session_json, \
                               NEW.updated_at_utc_ms AS updated_at_utc_ms)";
const TRIGGER_MESSAGE: &str = "(SELECT NEW.id AS id, NEW.chat_id AS chat_id, \
                               NEW.content AS content, NEW.created_at_utc_ms AS created_at_utc_ms)";
const TRIGGER_SPEC: &str = "(SELECT NEW.spec_id AS spec_id, NEW.markdown_body AS markdown_body, \
                            NEW.created_at_utc_ms AS created_at_utc_ms)";

const COLUMNS: &str = "INSERT INTO search_docs \
    (kind, entity_id, session_id, title, body, location, target_json, updated_at_utc_ms)";

/// The rows of the sessions in `src`: the session, each turn, each card and one summary of its
/// turns' outputs.
fn session_rows(src: &str) -> String {
    let title = "coalesce(json_extract(s.session_json, '$.title'), '')";
    format!(
        "{COLUMNS}
         SELECT 'session', s.id, s.id, {title},
                coalesce(json_extract(s.session_json, '$.brief'), ''), '',
                json_object('session_id', s.id), s.updated_at_utc_ms
         FROM {src} AS s
         UNION ALL
         SELECT 'turn', json_extract(t.value, '$.id'), s.id,
                coalesce(json_extract(t.value, '$.title'), ''),
                coalesce(json_extract(t.value, '$.requires'), ''), {title},
                json_object('session_id', s.id, 'turn_id', json_extract(t.value, '$.id')),
                s.updated_at_utc_ms
         FROM {src} AS s, json_each(s.session_json, '$.turns') AS t
         UNION ALL
         SELECT 'card', json_extract(c.value, '$.id'), s.id,
                coalesce(json_extract(c.value, '$.title'), ''),
                coalesce(json_extract(c.value, '$.brief'), '') || char(10) ||
                    coalesce(json_extract(c.value, '$.acceptance_criteria'), ''),
                {title} || ' › ' || coalesce(json_extract(c.value, '$.code'), ''),
                json_object('session_id', s.id, 'card_id', json_extract(c.value, '$.id')),
                coalesce(json_extract(c.value, '$.updated_at_utc_ms'), s.updated_at_utc_ms)
         FROM {src} AS s, json_each(s.session_json, '$.cards') AS c
         UNION ALL
         SELECT 'summary', s.id, s.id, {title},
                group_concat(json_extract(o.value, '$.label') || ': ' ||
                    json_extract(o.value, '$.summary'), char(10)),
                {title}, json_object('session_id', s.id), s.updated_at_utc_ms
         FROM {src} AS s, json_each(s.session_json, '$.turns') AS t,
              json_each(t.value, '$.outputs') AS o
         WHERE coalesce(json_extract(o.value, '$.summary'), '') <> ''
         GROUP BY s.id"
    )
}

/// The rows of the chat messages in `src`, each under its chat and session.
fn message_rows(src: &str) -> String {
    format!(
        "{COLUMNS}
         SELECT 'chat', m.id, c.session_id, c.title, m.content,
                coalesce((SELECT json_extract(x.session_json, '$.title') FROM sessions AS x
                          WHERE x.id = c.session_id), ''),
                json_object('session_id', c.session_id, 'chat_id', c.id), m.created_at_utc_ms
         FROM {src} AS m JOIN chats AS c ON c.id = m.chat_id"
    )
}

/// The rows of the specification versions in `src`, under their specification's title.
fn spec_rows(src: &str) -> String {
    format!(
        "{COLUMNS}
         SELECT 'document', v.spec_id, NULL, ps.title, v.markdown_body, 'Specification',
                json_object('spec_id', v.spec_id), v.created_at_utc_ms
         FROM {src} AS v JOIN project_specs AS ps ON ps.id = v.spec_id"
    )
}

/// The triggers that keep `search_docs` and `search_index` in step with each write.
fn triggers() -> Vec<String> {
    let fts = "INSERT INTO search_index (search_index, rowid, title, body) \
               VALUES ('delete', OLD.rowid, OLD.title, OLD.body);";
    vec![
        "CREATE TRIGGER IF NOT EXISTS search_docs_ai AFTER INSERT ON search_docs BEGIN \
         INSERT INTO search_index (rowid, title, body) VALUES (NEW.rowid, NEW.title, NEW.body); END"
            .to_owned(),
        format!(
            "CREATE TRIGGER IF NOT EXISTS search_docs_ad AFTER DELETE ON search_docs BEGIN {fts} END"
        ),
        format!(
            "CREATE TRIGGER IF NOT EXISTS search_sessions_ai AFTER INSERT ON sessions BEGIN {}; END",
            session_rows(TRIGGER_SESSION)
        ),
        format!(
            "CREATE TRIGGER IF NOT EXISTS search_sessions_au AFTER UPDATE OF session_json ON sessions \
             BEGIN DELETE FROM search_docs WHERE session_id = OLD.id \
             AND kind IN ('session', 'turn', 'card', 'summary'); {}; END",
            session_rows(TRIGGER_SESSION)
        ),
        "CREATE TRIGGER IF NOT EXISTS search_sessions_ad AFTER DELETE ON sessions BEGIN \
         DELETE FROM search_docs WHERE session_id = OLD.id; END"
            .to_owned(),
        format!(
            "CREATE TRIGGER IF NOT EXISTS search_messages_ai AFTER INSERT ON chat_messages BEGIN {}; END",
            message_rows(TRIGGER_MESSAGE)
        ),
        format!(
            "CREATE TRIGGER IF NOT EXISTS search_messages_au AFTER UPDATE OF content ON chat_messages \
             BEGIN DELETE FROM search_docs WHERE kind = 'chat' AND entity_id = OLD.id; {}; END",
            message_rows(TRIGGER_MESSAGE)
        ),
        "CREATE TRIGGER IF NOT EXISTS search_messages_ad AFTER DELETE ON chat_messages BEGIN \
         DELETE FROM search_docs WHERE kind = 'chat' AND entity_id = OLD.id; END"
            .to_owned(),
        format!(
            "CREATE TRIGGER IF NOT EXISTS search_specs_ai AFTER INSERT ON project_spec_versions \
             WHEN NEW.version = (SELECT current_version FROM project_specs WHERE id = NEW.spec_id) \
             BEGIN DELETE FROM search_docs WHERE kind = 'document' AND entity_id = NEW.spec_id; {}; END",
            spec_rows(TRIGGER_SPEC)
        ),
        format!(
            "CREATE TRIGGER IF NOT EXISTS search_specs_au AFTER UPDATE OF title, current_version \
             ON project_specs BEGIN \
             DELETE FROM search_docs WHERE kind = 'document' AND entity_id = OLD.id; {}; END",
            spec_rows(
                "(SELECT v.* FROM project_spec_versions AS v \
                 WHERE v.spec_id = NEW.id AND v.version = NEW.current_version)"
            )
        ),
        "CREATE TRIGGER IF NOT EXISTS search_specs_ad AFTER DELETE ON project_specs BEGIN \
         DELETE FROM search_docs WHERE kind = 'document' AND entity_id = OLD.id; END"
            .to_owned(),
        "CREATE TRIGGER IF NOT EXISTS search_events_ai AFTER INSERT ON events BEGIN \
         UPDATE search_index_meta SET indexed_seq = NEW.seq WHERE singleton = 1; END"
            .to_owned(),
    ]
}

/// Installs the triggers of a store that has the search tables, and fills an index that was
/// never built (a store upgraded to this step). Run by the schema upgrade.
pub async fn install(pool: &SqlitePool) -> Result<(), DaemonError> {
    for trigger in triggers() {
        sqlx::query(sqlx::AssertSqlSafe(trigger))
            .execute(pool)
            .await?;
    }
    sqlx::query("INSERT OR IGNORE INTO search_index_meta (singleton, indexed_seq) VALUES (1, 0)")
        .execute(pool)
        .await?;
    let built: Option<i64> =
        sqlx::query_scalar("SELECT last_rebuilt_utc_ms FROM search_index_meta WHERE singleton = 1")
            .fetch_one(pool)
            .await?;
    if built.is_none() {
        rebuild(pool).await?;
    }
    Ok(())
}

/// Builds the whole index again from the store's rows, in one transaction: the same rows the
/// triggers write, so running it twice gives the same index.
pub async fn rebuild(pool: &SqlitePool) -> Result<(), DaemonError> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    sqlx::query("DELETE FROM search_docs")
        .execute(&mut *tx)
        .await?;
    let latest = "(SELECT v.* FROM project_spec_versions AS v JOIN project_specs AS p \
                  ON p.id = v.spec_id AND p.current_version = v.version)";
    for fill in [
        session_rows("sessions"),
        message_rows("chat_messages"),
        spec_rows(latest),
    ] {
        sqlx::query(sqlx::AssertSqlSafe(fill))
            .execute(&mut *tx)
            .await?;
    }
    sqlx::query("INSERT INTO search_index (search_index) VALUES ('rebuild')")
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "UPDATE search_index_meta SET last_rebuilt_utc_ms = ?1,
             indexed_seq = (SELECT coalesce(max(seq), 0) FROM events) WHERE singleton = 1",
    )
    .bind(flow_contracts::now_utc_ms())
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// One hit of a store's index, before it is placed among the others.
#[derive(Debug, Clone)]
pub struct StoreHit {
    pub kind: String,
    pub title: String,
    pub location: String,
    pub target_json: String,
    pub updated_at_utc_ms: i64,
    pub snippet: String,
    pub rank: f64,
}

/// The filters of one search over a store.
pub struct StoreSearch<'a> {
    pub fts_query: &'a str,
    pub kind: Option<&'a str>,
    pub from_utc_ms: Option<i64>,
    pub to_utc_ms: Option<i64>,
    pub limit: u32,
}

/// The best `limit` hits of a store, the best first (a title match weighs ten times a body one).
pub async fn search(pool: &SqlitePool, q: &StoreSearch<'_>) -> Result<Vec<StoreHit>, DaemonError> {
    let rows = sqlx::query(
        "SELECT d.kind, d.title, d.location, d.target_json, d.updated_at_utc_ms,
                snippet(search_index, -1, char(2), char(3), '…', 16) AS snip,
                bm25(search_index, 10.0, 1.0) AS rank
         FROM search_index JOIN search_docs AS d ON d.rowid = search_index.rowid
         WHERE search_index MATCH ?1
           AND (?2 IS NULL OR d.kind = ?2)
           AND (?3 IS NULL OR d.updated_at_utc_ms >= ?3)
           AND (?4 IS NULL OR d.updated_at_utc_ms < ?4)
         ORDER BY rank, d.updated_at_utc_ms DESC, d.rowid
         LIMIT ?5",
    )
    .bind(q.fts_query)
    .bind(q.kind)
    .bind(q.from_utc_ms)
    .bind(q.to_utc_ms)
    .bind(i64::from(q.limit))
    .fetch_all(pool)
    .await?;
    rows.iter()
        .map(|row| {
            Ok(StoreHit {
                kind: row.try_get("kind")?,
                title: row.try_get("title")?,
                location: row.try_get("location")?,
                target_json: row.try_get("target_json")?,
                updated_at_utc_ms: row.try_get("updated_at_utc_ms")?,
                snippet: row.try_get("snip")?,
                rank: row.try_get("rank")?,
            })
        })
        .collect::<Result<_, sqlx::Error>>()
        .map_err(DaemonError::from)
}

/// How far the store's index lags its log: `(behind_count, last_rebuilt_utc_ms)`.
pub async fn status(pool: &SqlitePool) -> Result<(u64, Option<i64>), DaemonError> {
    let row = sqlx::query(
        "SELECT (SELECT coalesce(max(seq), 0) FROM events) AS head, indexed_seq, last_rebuilt_utc_ms
         FROM search_index_meta WHERE singleton = 1",
    )
    .fetch_optional(pool)
    .await?;
    let Some(row) = row else {
        let head: i64 = sqlx::query_scalar("SELECT coalesce(max(seq), 0) FROM events")
            .fetch_one(pool)
            .await?;
        return Ok((u64::try_from(head).unwrap_or(0), None));
    };
    let (head, seen): (i64, i64) = (row.try_get("head")?, row.try_get("indexed_seq")?);
    Ok((
        u64::try_from(head.saturating_sub(seen)).unwrap_or(0),
        row.try_get("last_rebuilt_utc_ms")?,
    ))
}

/// The words of a query, lowercased, in order: anything but letters and digits splits them, so
/// quotes, operators and column names of FTS syntax are plain words. At most 16.
#[must_use]
pub fn query_words(q: &str) -> Vec<String> {
    q.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .take(16)
        .map(str::to_lowercase)
        .collect()
}

/// The FTS5 query of `words`: every word must be there, the last one as a prefix (the person may
/// still be typing it). `None` for no words.
#[must_use]
pub fn fts_query(words: &[String]) -> Option<String> {
    let (last, rest) = words.split_last()?;
    let mut parts: Vec<String> = rest.iter().map(|w| format!("\"{w}\"")).collect();
    parts.push(format!("\"{last}\"*"));
    Some(parts.join(" "))
}

/// A snippet with its match marks (`\u{2}` opens, `\u{3}` closes) taken out, and the marked runs
/// in UTF-16 code units.
#[must_use]
pub fn read_snippet(marked: &str) -> (String, Vec<flow_contracts::SnippetMatch>) {
    let (mut text, mut matches, mut at, mut open) = (String::new(), Vec::new(), 0u32, None);
    for c in marked.chars() {
        match c {
            '\u{2}' => open = Some(at),
            '\u{3}' => {
                if let Some(start) = open.take() {
                    matches.push(flow_contracts::SnippetMatch { start, end: at });
                }
            }
            other => {
                text.push(other);
                at = at.saturating_add(u32::try_from(other.len_utf16()).unwrap_or(0));
            }
        }
    }
    (text, matches)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fts_syntax_in_a_query_is_read_as_plain_words() {
        let words = query_words(r#"title:"login" OR -bug* NEAR(x)"#);
        assert_eq!(words, ["title", "login", "or", "bug", "near", "x"]);
        assert_eq!(
            fts_query(&query_words("wire log")).as_deref(),
            Some(r#""wire" "log"*"#)
        );
        assert_eq!(fts_query(&query_words(" \"' ")), None);
    }

    #[test]
    fn snippet_marks_become_utf16_ranges() {
        let (text, matches) = read_snippet("A \u{1F600} \u{2}login\u{3} fix");
        assert_eq!(text, "A \u{1F600} login fix");
        assert_eq!(
            matches,
            [flow_contracts::SnippetMatch { start: 5, end: 10 }]
        );
    }
}
