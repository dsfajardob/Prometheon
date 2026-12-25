#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! `POST /api/sessions/{id}/export` (EPC-012 FTR-EXPORT): one zip that holds a session as a
//! portable, redacted record. It is a POST because writing the scoped Git bundle runs `git`, and
//! a GET never starts a process; it reads the workspace store read-only and changes nothing.
//!
//! The zip holds `session.json` (the redacted session and a manifest of what was left out),
//! `events.jsonl` (the session's stored events in order, chat and consult events included),
//! `artifacts/` (the session's stored artifacts, redacted whenever their bytes read as text,
//! whatever their mime: [`artifact_body`]) and, per linked folder,
//! `bundles/<folder>.bundle` when a scoped bundle can be written (`flow_git_cas::export_bundle`).
//! Home folders, the values of the daemon's environment (held in memory for this request only)
//! and key-shaped values are removed from every text (`flow_engine::sanitize`).

use std::{path::Path, sync::Arc};

use axum::{
    Router,
    extract::{Path as AxumPath, State},
    http::{HeaderValue, header},
    response::{IntoResponse, Response},
    routing::post,
};
use flow_contracts::{
    ArtifactFilter, ArtifactRecord, AssetStore, EventFilter, EventStore as _, Session, SessionId,
    card_branch_name, generate_prefixed_ulid, now_utc_ms, session_branch_name,
};
use flow_engine::sanitize::{RedactionContext, redact_json, redact_text};
use flow_git_cas::{
    ExportBundleOutcome, ExportBundleRequest, create_export_bundle, is_session_created_repo,
};
use serde::Serialize;
use serde_json::Value;

use crate::{
    error::{DaemonError, Spec002ApiError},
    routes::AppState,
    workspace_stores::WorkspaceStore,
};

type ApiResult<T> = Result<T, Spec002ApiError>;

/// The format name and version `session.json` declares.
const EXPORT_FORMAT: &str = "prometheon-session-export";
const EXPORT_VERSION: u32 = 1;
/// Events are read in pages of this size, up to [`MAX_EVENTS`].
const EVENT_PAGE: u32 = 1000;
const MAX_EVENTS: usize = 500_000;
/// Artifacts stop being copied past this many bytes in all; the rest are listed as skipped.
const MAX_ARTIFACT_BYTES: u64 = 256 << 20;

pub fn session_export_router() -> Router<AppState> {
    Router::new().route("/sessions/{id}/export", post(export_session))
}

/// One artifact the zip holds.
#[derive(Debug, Serialize)]
struct ArtifactEntry {
    id: String,
    name: String,
    mime: String,
    blake3_hash: String,
    size_bytes: u64,
    path: String,
    redacted: bool,
}

/// One artifact left out, and why.
#[derive(Debug, Serialize)]
struct SkippedArtifact {
    id: String,
    name: String,
    reason: &'static str,
}

/// One linked folder's Git bundle, written or omitted.
#[derive(Debug, Serialize)]
struct BundleEntry {
    folder_id: String,
    included: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    path: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    refs: Vec<String>,
    user_history_excluded: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    omitted_reason: Option<&'static str>,
}

#[derive(Debug, Serialize)]
struct ExportManifest {
    format: &'static str,
    version: u32,
    exported_at_utc_ms: i64,
    session: Value,
    events: usize,
    events_truncated: bool,
    artifacts: Vec<ArtifactEntry>,
    skipped_artifacts: Vec<SkippedArtifact>,
    bundles: Vec<BundleEntry>,
    redaction: &'static str,
}

async fn export_session(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Response> {
    let sid = SessionId::new(id);
    let (store, session) = find_session_ro(&state, &sid).await?;
    let homes = home_dirs();
    let env_values = env_values();
    let ctx = RedactionContext {
        home_dirs: &homes,
        env_values: &env_values,
    };
    let mut zip = zip::ZipWriter::default();

    let (events, events_truncated) = session_events(&store, &sid, &ctx).await?;
    zip.add("events.jsonl", events.0.as_bytes());

    let (artifacts, skipped) = add_artifacts(&mut zip, &store, &sid, &ctx).await?;
    let bundles = add_bundles(&mut zip, &store, &session).await?;

    let session_json = serde_json::to_value(&session).map_err(DaemonError::from)?;
    let manifest = ExportManifest {
        format: EXPORT_FORMAT,
        version: EXPORT_VERSION,
        exported_at_utc_ms: now_utc_ms(),
        session: redact_json(session_json, &ctx),
        events: events.1,
        events_truncated,
        artifacts,
        skipped_artifacts: skipped,
        bundles,
        redaction: "Home folders, environment values and key-shaped values are removed.",
    };
    let manifest = serde_json::to_vec_pretty(&manifest).map_err(DaemonError::from)?;
    // The manifest's own texts went through the redaction above; its paths are zip paths.
    zip.add("session.json", &manifest);

    let filename = format!("session-{}.zip", safe_name(sid.as_str()));
    let disposition = format!("attachment; filename=\"{filename}\"");
    let mut response = zip.finish().into_response();
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/zip"),
    );
    if let Ok(value) = HeaderValue::from_str(&disposition) {
        headers.insert(header::CONTENT_DISPOSITION, value);
    }
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(response)
}

pub(crate) async fn find_session_ro(
    state: &AppState,
    sid: &SessionId,
) -> ApiResult<(Arc<WorkspaceStore>, Session)> {
    let found = state
        .workspaces
        .search(&state.db, false, |entry, store| {
            let sid = sid.clone();
            async move {
                let project = Some((&entry.id, entry.name.as_str()));
                Ok(store
                    .db()
                    .get_session(&sid, project)
                    .await?
                    .map(|s| (store, s)))
            }
        })
        .await?;
    found.into_write_result(format!("Session '{sid}' not found"))
}

/// The session's events as redacted JSON lines, oldest first, and their count.
async fn session_events(
    store: &WorkspaceStore,
    sid: &SessionId,
    ctx: &RedactionContext<'_>,
) -> Result<((String, usize), bool), DaemonError> {
    let filter = EventFilter {
        session_id: Some(sid.clone()),
        run_id: None,
    };
    let events = store.db().event_store();
    let (mut out, mut count, mut since) = (String::new(), 0_usize, 0_u64);
    loop {
        let page = events.replay(&filter, since, EVENT_PAGE).await?;
        let Some(last) = page.last() else { break };
        since = last.seq;
        let full = page.len() == usize::try_from(EVENT_PAGE).unwrap_or(usize::MAX);
        for event in page {
            if count >= MAX_EVENTS {
                return Ok(((out, count), true));
            }
            let value = serde_json::to_value(&event).map_err(DaemonError::from)?;
            out.push_str(&redact_json(value, ctx).to_string());
            out.push('\n');
            count += 1;
        }
        if !full {
            break;
        }
    }
    Ok(((out, count), false))
}

/// Copies the session's artifacts, each through [`artifact_body`], up to [`MAX_ARTIFACT_BYTES`].
async fn add_artifacts(
    zip: &mut zip::ZipWriter,
    store: &WorkspaceStore,
    sid: &SessionId,
    ctx: &RedactionContext<'_>,
) -> Result<(Vec<ArtifactEntry>, Vec<SkippedArtifact>), DaemonError> {
    let filter = ArtifactFilter {
        session_id: Some(sid.clone()),
        ..ArtifactFilter::default()
    };
    let (mut kept, mut skipped, mut total) = (Vec::new(), Vec::new(), 0_u64);
    for record in store.db().list_artifacts(&filter).await? {
        let skip = |reason| SkippedArtifact {
            id: record.id.clone(),
            name: redact_text(&record.name, ctx).into_owned(),
            reason,
        };
        if total.saturating_add(record.size_bytes) > MAX_ARTIFACT_BYTES {
            skipped.push(skip("The export holds at most 256 MB of artifacts."));
            continue;
        }
        let Some(bytes) = artifact_bytes(store, &record).await else {
            skipped.push(skip("The artifact's stored content could not be read."));
            continue;
        };
        let (body, redacted) = match artifact_body(bytes, &record.mime, ctx) {
            Ok(kept) => kept,
            Err(reason) => {
                skipped.push(skip(reason));
                continue;
            }
        };
        total = total.saturating_add(record.size_bytes);
        let path = format!(
            "artifacts/{}-{}",
            record
                .blake3_hash
                .0
                .get(..12)
                .unwrap_or(&record.blake3_hash.0),
            safe_name(&redact_text(&record.name, ctx))
        );
        zip.add(&path, &body);
        kept.push(ArtifactEntry {
            id: record.id.clone(),
            name: redact_text(&record.name, ctx).into_owned(),
            mime: record.mime.clone(),
            blake3_hash: record.blake3_hash.0.clone(),
            size_bytes: record.size_bytes,
            path,
            redacted,
        });
    }
    Ok((kept, skipped))
}

async fn artifact_bytes(store: &WorkspaceStore, record: &ArtifactRecord) -> Option<Vec<u8>> {
    let stored = store.db().get_artifact(&record.id).await.ok()??;
    if stored.offloaded {
        let path = store.asset_store().blob_path(&record.blake3_hash).ok()?;
        tokio::fs::read(path).await.ok()
    } else {
        Some(stored.content_text.into_bytes())
    }
}

/// What the zip holds for an artifact's stored bytes, and whether the redaction changed them,
/// whatever the mime says (a chat attachment of an unknown kind is `application/octet-stream`).
/// Bytes that read as UTF-8 are redacted. Other bytes are read lossily: when nothing is found to
/// remove they are kept as stored; else they go as the redacted text when they look like text (a
/// text mime, or no NUL byte), and a binary is left out with the reason, never mangled.
fn artifact_body(
    bytes: Vec<u8>,
    mime: &str,
    ctx: &RedactionContext<'_>,
) -> Result<(Vec<u8>, bool), &'static str> {
    let bytes = match String::from_utf8(bytes) {
        Ok(text) => {
            let clean = redact_text(&text, ctx);
            let changed = clean != text;
            return Ok((clean.into_owned().into_bytes(), changed));
        }
        Err(not_utf8) => not_utf8.into_bytes(),
    };
    let cleaned = {
        let lossy = String::from_utf8_lossy(&bytes);
        let clean = redact_text(&lossy, ctx);
        (clean != lossy).then(|| clean.into_owned())
    };
    match cleaned {
        None => Ok((bytes, false)),
        Some(clean) if is_text_mime(mime) || !bytes.contains(&0) => Ok((clean.into_bytes(), true)),
        Some(_) => Err(
            "The artifact is binary and holds a home folder, an environment value or a key-shaped value.",
        ),
    }
}

/// One bundle per linked folder of the session, written or omitted with its reason.
async fn add_bundles(
    zip: &mut zip::ZipWriter,
    store: &WorkspaceStore,
    session: &Session,
) -> Result<Vec<BundleEntry>, DaemonError> {
    let bindings = session.folder_bindings.as_deref().unwrap_or_default();
    let folders = store
        .db()
        .list_linked_folders()
        .await
        .map_err(|e| DaemonError::Database(e.to_string()))?;
    let mut refs = vec![session_branch_name(&session.id)];
    refs.extend(
        session
            .cards
            .iter()
            .filter_map(|c| card_branch_name(&session.id, &c.code)),
    );
    let mut out = Vec::new();
    for folder in folders
        .iter()
        .filter(|f| bindings.is_empty() || bindings.iter().any(|b| b.folder_id == f.id))
    {
        let tmp = std::env::temp_dir().join(format!("{}.bundle", generate_prefixed_ulid("exp")));
        let created = is_session_created_repo(&folder.path, session.created_at_utc_ms).await;
        let outcome = create_export_bundle(ExportBundleRequest {
            repo: &folder.path,
            session_refs: &refs,
            session_created_repo: created,
            out_file: &tmp,
        })
        .await;
        let entry = bundle_entry(zip, &folder.id, &tmp, outcome).await;
        let _ = tokio::fs::remove_file(&tmp).await;
        out.push(entry);
    }
    Ok(out)
}

async fn bundle_entry(
    zip: &mut zip::ZipWriter,
    folder_id: &str,
    file: &Path,
    outcome: flow_contracts::ContractResult<ExportBundleOutcome>,
) -> BundleEntry {
    let omitted = |reason| BundleEntry {
        folder_id: folder_id.to_owned(),
        included: false,
        path: None,
        refs: Vec::new(),
        user_history_excluded: false,
        omitted_reason: Some(reason),
    };
    match outcome {
        Ok(ExportBundleOutcome::Bundled {
            refs,
            user_history_excluded,
        }) => match tokio::fs::read(file).await {
            Ok(bytes) => {
                let path = format!("bundles/{}.bundle", safe_name(folder_id));
                zip.add(&path, &bytes);
                BundleEntry {
                    folder_id: folder_id.to_owned(),
                    included: true,
                    path: Some(path),
                    refs,
                    user_history_excluded,
                    omitted_reason: None,
                }
            }
            Err(_) => omitted("The bundle could not be read back."),
        },
        Ok(ExportBundleOutcome::Omitted(reason)) => omitted(reason.message()),
        Err(_) => omitted("Git could not write the bundle."),
    }
}

/// The host's home folders, from the environment only; read for this request and dropped.
fn home_dirs() -> Vec<String> {
    ["HOME", "USERPROFILE"]
        .iter()
        .filter_map(|name| std::env::var(name).ok())
        .filter(|v| !v.trim().is_empty())
        .collect()
}

/// The values of the daemon's environment, which the runs inherit from: held in memory for this
/// request only, never stored or logged (HC2). Short values are ignored by the redaction.
fn env_values() -> Vec<String> {
    std::env::vars_os()
        .filter_map(|(_, value)| value.into_string().ok())
        .collect()
}

fn is_text_mime(mime: &str) -> bool {
    let mime = mime.to_ascii_lowercase();
    mime.starts_with("text/")
        || [
            "json",
            "xml",
            "yaml",
            "javascript",
            "x-sh",
            "toml",
            "csv",
            "markdown",
            "diff",
            "patch",
        ]
        .iter()
        .any(|kind| mime.contains(kind))
}

/// A file name safe in a zip path and a header: ASCII letters, digits, `.`, `-`, `_`.
fn safe_name(name: &str) -> String {
    let safe: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let safe = safe.trim_start_matches('.');
    if safe.is_empty() {
        "file".to_owned()
    } else {
        safe.chars().take(120).collect()
    }
}

/// A minimal zip writer: stored (uncompressed) entries, UTF-8 names, no zip64 (the export stays
/// far below 4 GiB). Deterministic: every entry carries 1980-01-01 00:00.
mod zip {
    const CRC_TABLE: [u32; 256] = crc_table();

    const fn crc_table() -> [u32; 256] {
        let mut table = [0_u32; 256];
        let mut i = 0;
        while i < 256 {
            let mut c = i as u32;
            let mut k = 0;
            while k < 8 {
                c = if c & 1 == 1 {
                    0xEDB8_8320 ^ (c >> 1)
                } else {
                    c >> 1
                };
                k += 1;
            }
            table[i] = c;
            i += 1;
        }
        table
    }

    pub(super) fn crc32(bytes: &[u8]) -> u32 {
        !bytes.iter().fold(!0_u32, |c, b| {
            CRC_TABLE[usize::from((c as u8) ^ b)] ^ (c >> 8)
        })
    }

    const DOS_DATE_1980_01_01: u16 = 0x0021;
    const FLAGS_UTF8: u16 = 0x0800;
    const VERSION: u16 = 20;

    #[derive(Default)]
    pub(super) struct ZipWriter {
        body: Vec<u8>,
        central: Vec<u8>,
        entries: u16,
    }

    fn u16le(out: &mut Vec<u8>, v: u16) {
        out.extend_from_slice(&v.to_le_bytes());
    }
    fn u32le(out: &mut Vec<u8>, v: u32) {
        out.extend_from_slice(&v.to_le_bytes());
    }
    fn clamp32(v: usize) -> u32 {
        u32::try_from(v).unwrap_or(u32::MAX)
    }

    impl ZipWriter {
        /// Adds one file. Names are zip paths with `/`; the caller keeps them safe.
        pub(super) fn add(&mut self, name: &str, data: &[u8]) {
            let (crc, size, offset) = (crc32(data), clamp32(data.len()), clamp32(self.body.len()));
            let name_len = u16::try_from(name.len()).unwrap_or(u16::MAX);
            let name = &name.as_bytes()[..usize::from(name_len)];
            let b = &mut self.body;
            u32le(b, 0x0403_4b50);
            for v in [VERSION, FLAGS_UTF8, 0, 0, DOS_DATE_1980_01_01] {
                u16le(b, v);
            }
            for v in [crc, size, size] {
                u32le(b, v);
            }
            u16le(b, name_len);
            u16le(b, 0);
            b.extend_from_slice(name);
            b.extend_from_slice(data);

            let c = &mut self.central;
            u32le(c, 0x0201_4b50);
            for v in [VERSION, VERSION, FLAGS_UTF8, 0, 0, DOS_DATE_1980_01_01] {
                u16le(c, v);
            }
            for v in [crc, size, size] {
                u32le(c, v);
            }
            for v in [name_len, 0, 0, 0, 0] {
                u16le(c, v);
            }
            u32le(c, 0);
            u32le(c, offset);
            c.extend_from_slice(name);
            self.entries = self.entries.saturating_add(1);
        }

        /// The whole archive: entries, central directory, end record.
        pub(super) fn finish(self) -> Vec<u8> {
            let Self {
                mut body,
                central,
                entries,
            } = self;
            let (cd_offset, cd_size) = (clamp32(body.len()), clamp32(central.len()));
            body.extend_from_slice(&central);
            u32le(&mut body, 0x0605_4b50);
            for v in [0, 0, entries, entries] {
                u16le(&mut body, v);
            }
            u32le(&mut body, cd_size);
            u32le(&mut body, cd_offset);
            u16le(&mut body, 0);
            body
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc32_matches_the_reference_value() {
        assert_eq!(zip::crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(zip::crc32(b""), 0);
    }

    #[test]
    fn zip_writer_lays_out_entries_directory_and_end_record() {
        let mut z = zip::ZipWriter::default();
        z.add("a.txt", b"hello");
        z.add("dir/b.json", b"{}");
        let bytes = z.finish();
        assert_eq!(bytes.get(..4), Some(&[0x50, 0x4b, 0x03, 0x04][..]));
        let end = bytes.len() - 22;
        assert_eq!(bytes.get(end..end + 4), Some(&[0x50, 0x4b, 0x05, 0x06][..]));
        assert_eq!(bytes.get(end + 10..end + 12), Some(&[2, 0][..]));
    }

    #[test]
    fn safe_names_and_text_mimes() {
        assert_eq!(safe_name("../../etc/passwd"), "_.._etc_passwd");
        assert_eq!(safe_name(""), "file");
        assert!(is_text_mime("text/markdown") && is_text_mime("application/json"));
        assert!(!is_text_mime("image/png"));
    }
}
