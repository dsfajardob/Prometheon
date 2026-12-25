#![forbid(unsafe_code)]
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::wildcard_enum_match_arm
)]

//! The session summary and its shareable report (EPC-012 FTR-SUMMARY).
//!
//! `GET /api/sessions/{id}/summary` computes the summary from stored records only (the diff
//! stats come from the saved `code_diff` artifacts; a GET never runs `git`). The report is a
//! POST: it writes one self-contained HTML file into the workspace
//! (`sessions/<id>/reports/`) and returns it. Home folders, the values of the daemon's
//! environment (held in memory for one request) and key-shaped values are removed from every
//! text; web addresses are defanged so the file asks for nothing from the network.

use std::collections::BTreeMap;

use axum::{
    Json, Router,
    extract::{Path as AxumPath, State},
    http::{HeaderValue, header},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use flow_contracts::{
    ArtifactFilter, ArtifactRecord, ArtifactType, AssetStore as _, CardId, CardReviewEntry,
    DiffFileStat, DiffFileStatus, SessionId, SessionReplayResponse, SessionSummaryReport,
    SessionSummaryResponse, SessionTimelineResponse, ShareableReportPart, ShareableReportPreview,
    ShareableReportRequest, ShareableReportSection, TimelineSpanKind, now_utc_ms,
    session_runtime::CardAdvice,
};
use flow_engine::{
    SummarySources, render_summary_markdown,
    sanitize::{RedactionContext, redact_text},
    summarize_session,
};

use crate::{
    card_reviews_routes::{card_advice, card_reviews},
    error::{DaemonError, Spec002ApiError},
    invocations_routes::{InvocationScope, read_invocations},
    routes::AppState,
    session_export::find_session_ro,
    timeline_routes::{get_session_replay, get_session_timeline},
    workspace_stores::WorkspaceStore,
};

type ApiResult<T> = Result<T, Spec002ApiError>;

pub fn session_summary_router() -> Router<AppState> {
    Router::new()
        .route("/sessions/{id}/summary", get(get_summary))
        .route(
            "/sessions/{id}/shareable-report/preview",
            post(preview_report),
        )
        .route("/sessions/{id}/shareable-report", post(write_report))
}

/// What the summary and the report are made from, already redacted.
struct Gathered {
    store: std::sync::Arc<WorkspaceStore>,
    report: SessionSummaryReport,
    markdown: String,
    documents: Vec<(String, String)>,
    diffs: Vec<(String, String)>,
    images: Vec<(String, String, Vec<u8>)>,
}

fn home_dirs() -> Vec<String> {
    ["HOME", "USERPROFILE"]
        .iter()
        .filter_map(|n| std::env::var(n).ok())
        .filter(|v| !v.trim().is_empty())
        .collect()
}

/// The daemon's environment values, held for this request only (HC2).
fn env_values() -> Vec<String> {
    std::env::vars_os()
        .filter_map(|(_, v)| v.into_string().ok())
        .collect()
}

/// `text` redacted, with every web address defanged.
fn clean(text: &str, ctx: &RedactionContext<'_>) -> String {
    redact_text(text, ctx)
        .replace("https://", "https[:]//")
        .replace("http://", "http[:]//")
}

/// The files and lines one or more unified diffs change.
fn diff_stats(patches: &[String]) -> Vec<DiffFileStat> {
    let mut files: BTreeMap<String, DiffFileStat> = BTreeMap::new();
    for patch in patches {
        let mut current: Option<String> = None;
        for line in patch.lines() {
            if let Some(rest) = line.strip_prefix("diff --git ") {
                let path = rest.rsplit_once(" b/").map_or(rest, |(_, b)| b).to_owned();
                files.entry(path.clone()).or_insert(DiffFileStat {
                    path: path.clone(),
                    status: DiffFileStatus::Modified,
                    insertions: 0,
                    deletions: 0,
                });
                current = Some(path);
                continue;
            }
            let Some(file) = current.as_ref().and_then(|p| files.get_mut(p)) else {
                continue;
            };
            if line.starts_with("new file mode") {
                file.status = DiffFileStatus::Added;
            } else if line.starts_with("deleted file mode") {
                file.status = DiffFileStatus::Deleted;
            } else if line.starts_with("rename from") {
                file.status = DiffFileStatus::Renamed;
            } else if line.starts_with("+++") || line.starts_with("---") {
            } else if line.starts_with('+') {
                file.insertions = file.insertions.saturating_add(1);
            } else if line.starts_with('-') {
                file.deletions = file.deletions.saturating_add(1);
            }
        }
    }
    files.into_values().collect()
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

fn is_document(kind: ArtifactType) -> bool {
    match kind {
        ArtifactType::Document
        | ArtifactType::Plan
        | ArtifactType::Brief
        | ArtifactType::Review
        | ArtifactType::TestReport => true,
        ArtifactType::CodeDiff
        | ArtifactType::LogBundle
        | ArtifactType::Image
        | ArtifactType::StructuredOutput
        | ArtifactType::Attachment => false,
    }
}

async fn gather(state: &AppState, sid: &SessionId) -> ApiResult<Gathered> {
    let (store, session) = find_session_ro(state, sid).await?;
    let invocations = read_invocations(store.db(), InvocationScope::Session, sid.as_str()).await?;
    let (mut advice, mut reviews) = (
        BTreeMap::<CardId, Vec<CardAdvice>>::new(),
        BTreeMap::<CardId, Vec<CardReviewEntry>>::new(),
    );
    for card in &session.cards {
        let path = || AxumPath((sid.as_str().to_owned(), card.id.as_str().to_owned()));
        if let Ok(Json(list)) = card_advice(State(state.clone()), path()).await {
            advice.insert(card.id.clone(), list);
        }
        if let Ok(Json(list)) = card_reviews(State(state.clone()), path()).await {
            reviews.insert(card.id.clone(), list);
        }
    }
    let deliveries = store.db().list_session_deliveries(sid).await?;
    let filter = ArtifactFilter {
        session_id: Some(sid.clone()),
        ..ArtifactFilter::default()
    };
    let artifacts = store.db().list_artifacts(&filter).await?;
    let (homes, envs) = (home_dirs(), env_values());
    let ctx = RedactionContext {
        home_dirs: &homes,
        env_values: &envs,
    };

    // The latest saved diff of each card (or of the session), as text.
    let mut latest: BTreeMap<String, &ArtifactRecord> = BTreeMap::new();
    for a in artifacts
        .iter()
        .filter(|a| a.artifact_type == ArtifactType::CodeDiff)
    {
        let key = a
            .card_id
            .as_ref()
            .map_or_else(String::new, |c| c.as_str().to_owned());
        if latest
            .get(&key)
            .is_none_or(|b| (b.created_at_utc_ms, &b.id) < (a.created_at_utc_ms, &a.id))
        {
            latest.insert(key, a);
        }
    }
    let mut diffs = Vec::new();
    for record in latest.values() {
        if let Some(bytes) = artifact_bytes(&store, record).await {
            diffs.push((
                clean(&record.name, &ctx),
                String::from_utf8_lossy(&bytes).into_owned(),
            ));
        }
    }
    let stats = diff_stats(&diffs.iter().map(|(_, t)| t.clone()).collect::<Vec<_>>());
    let report = summarize_session(&SummarySources {
        session: &session,
        invocations: &invocations,
        advice: &advice,
        reviews: &reviews,
        diff: &stats,
        deliveries: &deliveries,
        artifacts: &artifacts,
    });
    let report: SessionSummaryReport = serde_json::from_value(flow_engine::sanitize::redact_json(
        serde_json::to_value(&report).map_err(DaemonError::from)?,
        &ctx,
    ))
    .map_err(DaemonError::from)?;
    let markdown = clean(&render_summary_markdown(&report), &ctx);

    let mut documents = Vec::new();
    for record in artifacts.iter().filter(|a| is_document(a.artifact_type)) {
        if let Some(bytes) = artifact_bytes(&store, record).await {
            documents.push((
                clean(&record.name, &ctx),
                clean(&String::from_utf8_lossy(&bytes), &ctx),
            ));
        }
    }
    let diffs = diffs
        .into_iter()
        .map(|(name, text)| (name, clean(&text, &ctx)))
        .collect();
    let mut images = Vec::new();
    for image in &report.images {
        if let Some(record) = artifacts.iter().find(|a| a.id == image.artifact_id)
            && let Some(bytes) = artifact_bytes(&store, record).await
        {
            images.push((image.name.clone(), image.mime.clone(), bytes));
        }
    }
    Ok(Gathered {
        store,
        report,
        markdown,
        documents,
        diffs,
        images,
    })
}

async fn get_summary(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Json<SessionSummaryResponse>> {
    let g = gather(&state, &SessionId::new(id)).await?;
    Ok(Json(SessionSummaryResponse {
        report: g.report,
        markdown: g.markdown,
    }))
}

/// The timeline and replay as the session's own views read them, redacted.
async fn views(
    state: &AppState,
    sid: &SessionId,
) -> ApiResult<(SessionTimelineResponse, SessionReplayResponse)> {
    let Json(timeline) =
        get_session_timeline(State(state.clone()), AxumPath(sid.as_str().to_owned())).await?;
    let Json(replay) =
        get_session_replay(State(state.clone()), AxumPath(sid.as_str().to_owned())).await?;
    Ok((timeline, replay))
}

fn sections(
    g: &Gathered,
    timeline: &SessionTimelineResponse,
    replay: &SessionReplayResponse,
) -> Vec<ShareableReportSection> {
    let text_bytes =
        |items: &[(String, String)]| items.iter().map(|(_, t)| t.len() as u64).sum::<u64>();
    let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    vec![
        ShareableReportSection {
            part: ShareableReportPart::Summary,
            items: 1,
            bytes: g.markdown.len() as u64,
        },
        ShareableReportSection {
            part: ShareableReportPart::Documents,
            items: count(g.documents.len()),
            bytes: text_bytes(&g.documents),
        },
        ShareableReportSection {
            part: ShareableReportPart::Diffs,
            items: count(g.diffs.len()),
            bytes: text_bytes(&g.diffs),
        },
        ShareableReportSection {
            part: ShareableReportPart::Timeline,
            items: count(timeline.lanes.iter().map(|l| l.spans.len()).sum()),
            bytes: 0,
        },
        ShareableReportSection {
            part: ShareableReportPart::Replay,
            items: count(replay.frames.len()),
            bytes: 0,
        },
        ShareableReportSection {
            part: ShareableReportPart::Screenshots,
            items: count(g.images.len()),
            bytes: g.images.iter().map(|(_, _, b)| b.len() as u64).sum(),
        },
    ]
}

async fn preview_report(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
) -> ApiResult<Json<ShareableReportPreview>> {
    let sid = SessionId::new(id);
    let g = gather(&state, &sid).await?;
    let (timeline, replay) = views(&state, &sid).await?;
    Ok(Json(ShareableReportPreview {
        sections: sections(&g, &timeline, &replay),
    }))
}

fn kind_name(kind: TimelineSpanKind) -> String {
    serde_json::to_value(kind)
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

fn esc(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn base64(bytes: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk.first().copied().unwrap_or(0),
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            let sextet = usize::try_from((n >> (18 - 6 * i)) & 63).unwrap_or(0);
            out.push(if i <= chunk.len() {
                char::from(ABC.get(sextet).copied().unwrap_or(b'A'))
            } else {
                '='
            });
        }
    }
    out
}

/// A mime that may sit in a `data:` address: a picture type made of letters, digits and `+.-`.
fn image_mime(mime: &str) -> Option<&str> {
    let mime = mime.trim();
    (mime.starts_with("image/")
        && mime
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "/+.-".contains(c)))
    .then_some(mime)
}

fn render_html(
    g: &Gathered,
    timeline: &SessionTimelineResponse,
    replay: &SessionReplayResponse,
    ctx: &RedactionContext<'_>,
    exclude: &[ShareableReportPart],
) -> String {
    let keep = |part: ShareableReportPart| !exclude.contains(&part);
    let mut body = String::new();
    let mut part = |title: &str, inner: String| {
        body.push_str(&format!(
            "<section><h2>{}</h2>{inner}</section>\n",
            esc(title)
        ));
    };
    if keep(ShareableReportPart::Summary) {
        part("Summary", format!("<pre>{}</pre>", esc(&g.markdown)));
    }
    if keep(ShareableReportPart::Documents) && !g.documents.is_empty() {
        part(
            "Documents",
            g.documents
                .iter()
                .map(|(n, t)| {
                    format!(
                        "<details><summary>{}</summary><pre>{}</pre></details>",
                        esc(n),
                        esc(t)
                    )
                })
                .collect(),
        );
    }
    if keep(ShareableReportPart::Diffs) && !g.diffs.is_empty() {
        part(
            "Changes",
            g.diffs
                .iter()
                .map(|(n, t)| {
                    format!(
                        "<details><summary>{}</summary><pre>{}</pre></details>",
                        esc(n),
                        esc(t)
                    )
                })
                .collect(),
        );
    }
    if keep(ShareableReportPart::Timeline) {
        let rows: String = timeline
            .lanes
            .iter()
            .flat_map(|lane| lane.spans.iter().map(move |s| (lane, s)))
            .map(|(lane, s)| {
                format!(
                    "<tr><th scope=\"row\">{}</th><td>{}</td><td>{}</td><td>{}</td></tr>",
                    esc(&clean(&lane.name, ctx)),
                    esc(&kind_name(s.kind)),
                    esc(&clean(&s.label, ctx)),
                    (s.end_utc_ms - s.start_utc_ms) / 1000
                )
            })
            .collect();
        part(
            "Timeline",
            format!(
                "<table><thead><tr><th scope=\"col\">Lane</th><th scope=\"col\">Kind</th><th scope=\"col\">What</th><th scope=\"col\">Seconds</th></tr></thead><tbody>{rows}</tbody></table>"
            ),
        );
    }
    if keep(ShareableReportPart::Replay) {
        let start = replay.frames.first().map_or(0, |f| f.at_utc_ms);
        part(
            "Replay",
            format!(
                "<ol>{}</ol>",
                replay
                    .frames
                    .iter()
                    .map(|f| format!(
                        "<li>+{} s · round {} · {}</li>",
                        (f.at_utc_ms - start) / 1000,
                        f.round,
                        esc(&clean(&f.label, ctx))
                    ))
                    .collect::<String>()
            ),
        );
    }
    if keep(ShareableReportPart::Screenshots) && !g.images.is_empty() {
        part("What it looks like", g.images.iter().filter_map(|(n, m, b)| image_mime(m).map(|m| format!("<figure><img alt=\"{}\" src=\"data:{m};base64,{}\"><figcaption>{}</figcaption></figure>", esc(n), base64(b), esc(n)))).collect());
    }
    format!(
        "<!DOCTYPE html>\n<html lang=\"en\"><head><meta charset=\"utf-8\"><meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; img-src data:; style-src 'unsafe-inline'\"><title>{}</title><style>body{{font:14px/1.5 system-ui,sans-serif;margin:2rem auto;max-width:60rem;padding:0 1rem;color:CanvasText;background:Canvas}}pre{{white-space:pre-wrap;overflow-wrap:anywhere}}table{{border-collapse:collapse}}td,th{{padding:.2rem .6rem;text-align:left}}img{{max-width:100%}}</style></head><body><h1>{}</h1>\n{body}</body></html>\n",
        esc(&g.report.title),
        esc(&g.report.title),
    )
}

async fn write_report(
    State(state): State<AppState>,
    AxumPath(id): AxumPath<String>,
    body: Option<Json<ShareableReportRequest>>,
) -> ApiResult<Response> {
    let sid = SessionId::new(id);
    let exclude = body.map(|Json(b)| b.exclude).unwrap_or_default();
    let g = gather(&state, &sid).await?;
    let (timeline, replay) = views(&state, &sid).await?;
    let (homes, envs) = (home_dirs(), env_values());
    let ctx = RedactionContext {
        home_dirs: &homes,
        env_values: &envs,
    };
    let html = render_html(&g, &timeline, &replay, &ctx, &exclude);
    let file = format!("report-{}.html", now_utc_ms());
    if let Some(dir) = g.store.paths().session_reports_dir(&sid) {
        tokio::fs::create_dir_all(&dir)
            .await
            .map_err(DaemonError::from)?;
        tokio::fs::write(dir.join(&file), html.as_bytes())
            .await
            .map_err(DaemonError::from)?;
    }
    let mut response = html.into_response();
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    if let Ok(value) = HeaderValue::from_str(&format!("attachment; filename=\"{file}\"")) {
        headers.insert(header::CONTENT_DISPOSITION, value);
    }
    Ok(response)
}
