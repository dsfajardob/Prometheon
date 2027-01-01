//! `GET /api/dashboard`, `/api/dashboard.csv` and `/api/dashboard/recent` (EPC-013
//! FTR-CONSUMPTION): what runs used, summed live from the known workspaces' stores (each read
//! read-only, never opened for writing by a GET) on the daemon's local clock. A store whose
//! read fails is left out and counted (`StoreUnavailable`); the others still answer. The rules
//! are `flow_engine::consumption`; the SQL is `consumption_db`.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use axum::{
    Json, Router,
    extract::{Query, State},
    http::header,
    response::IntoResponse,
    routing::get,
};
use flow_contracts::{
    BigNumberDelta, DashboardBucketPoint, DashboardChartMetric, DashboardCut, DashboardKpi,
    DashboardLevel, DashboardQueryParams, DashboardResponse, DashboardRow, DashboardRowKind,
    DashboardSeriesValue, DashboardTimePreset, OmittedRunReason, OmittedRunSummary, ProjectId,
    RecentConsumptionSummary, RunId, now_utc_ms,
};
use flow_engine::activity_calendar::{day_iso, day_of, parse_day_iso};
use flow_engine::consumption::{
    CHART_SERIES_SHOWN, KpiFacts, OMITTED_RUN_IDS_SHOWN, ROWS_SHOWN, RunPlace, RunScope,
    attribute_run_scope, compute_kpis, dashboard_csv, gated, omitted_summaries, price_date,
    resolve_time_window,
};
use flow_engine::time_figures::{RunSpan, TimeScope, time_figures};
use serde::Deserialize;

use crate::consumption_db::{self as db, DELETED, Group, SHARED_WORK, SOURCE, StoreQuery};
use crate::error::Spec002ApiError;
use crate::routes::AppState;
use crate::workspace_stores::WorkspaceLookup;

type ApiResult<T> = Result<T, Spec002ApiError>;

pub fn consumption_router() -> Router<AppState> {
    Router::new()
        .route("/dashboard", get(get_dashboard))
        .route("/dashboard.csv", get(get_dashboard_csv))
        .route("/dashboard/recent", get(get_recent))
}

/// A row as it is summed across stores and groups.
#[derive(Default)]
struct RowSum {
    kind: Option<DashboardRowKind>,
    label: String,
    opens: Option<DashboardLevel>,
    removed: bool,
    sessions: BTreeSet<(usize, String)>,
    g: Group,
}

fn add(into: &mut Group, g: &Group) {
    into.runs += g.runs;
    into.input_tokens += g.input_tokens;
    into.output_tokens += g.output_tokens;
    into.cached_tokens += g.cached_tokens;
    into.tokens_not_reported += g.tokens_not_reported;
    into.cached_not_reported += g.cached_not_reported;
    into.runs_checked += g.runs_checked;
    into.runs_valid += g.runs_valid;
    let (m, n) = (&mut into.money, &g.money);
    m.billed_usd += n.billed_usd;
    m.plan_api_equivalent_usd += n.plan_api_equivalent_usd;
    m.unpriced_runs += n.unpriced_runs;
    m.billed_priced_runs += n.billed_priced_runs;
    m.billed_unpriced_runs += n.billed_unpriced_runs;
    m.plan_priced_runs += n.plan_priced_runs;
    m.plan_unpriced_runs += n.plan_unpriced_runs;
    into.last_run_at_utc_ms = into.last_run_at_utc_ms.max(g.last_run_at_utc_ms);
}

/// What a level's whole period (or one bar's series) adds up to.
#[derive(Default)]
struct Totals {
    g: Group,
    sessions: BTreeSet<(usize, String)>,
}

impl Totals {
    fn take(&mut self, store: usize, g: &Group) {
        add(&mut self.g, g);
        if let Some(s) = &g.session_id {
            self.sessions.insert((store, s.clone()));
        }
    }
    fn absorb(&mut self, other: &Self) {
        add(&mut self.g, &other.g);
        self.sessions.extend(other.sessions.iter().cloned());
    }
    fn tokens(&self) -> f64 {
        (self.g.input_tokens + self.g.output_tokens) as f64
    }
    fn plotted(&self, metric: DashboardChartMetric) -> f64 {
        match metric {
            DashboardChartMetric::Tokens => self.tokens(),
            DashboardChartMetric::BilledUsd => self.g.money.billed_usd,
            DashboardChartMetric::ApiEquivalentUsd => self.g.money.plan_api_equivalent_usd,
            DashboardChartMetric::Sessions => self.sessions.len() as f64,
        }
    }
}

fn delta(current: f64, prior: Option<(f64, u32)>) -> BigNumberDelta {
    let previous = prior.filter(|(_, runs)| *runs > 0).map(|(v, _)| v);
    let change_percent = previous
        .filter(|p| *p != 0.0)
        .map(|p| (current - p) * 100.0 / p);
    BigNumberDelta {
        current,
        previous,
        change_percent,
    }
}

fn check_level(p: &DashboardQueryParams) -> ApiResult<()> {
    let needs = match p.level {
        DashboardLevel::All => true,
        DashboardLevel::Project => p.project_id.is_some(),
        DashboardLevel::Folder => p.project_id.is_some() && p.folder_id.is_some(),
        DashboardLevel::Session => p.project_id.is_some() && p.session_id.is_some(),
    };
    needs.then_some(()).ok_or_else(|| {
        Spec002ApiError::bad_request("This level needs its project, and its folder or session")
    })
}

/// The row a group is summed in at the request's level (a cut, a project, a folder scope, the
/// runs of no session or the deleted sessions), with its label and where a click on it opens.
fn row_of(
    p: &DashboardQueryParams,
    g: &Group,
    (project, name): (&ProjectId, &str),
    folders: &BTreeMap<String, String>,
    flows: &BTreeMap<String, String>,
    agents: &BTreeMap<String, String>,
) -> (DashboardRowKind, String, String, Option<DashboardLevel>) {
    if let Some(cut) = p.cut {
        let label = match (cut, g.key.as_str()) {
            (_, "") => "Not reported".to_owned(),
            (DashboardCut::Flow, k) => flows.get(k).cloned().unwrap_or_else(|| k.to_owned()),
            (DashboardCut::Agent, k) => agents.get(k).cloned().unwrap_or_else(|| k.to_owned()),
            (DashboardCut::Model | DashboardCut::Cli, k) => k.to_owned(),
        };
        return (DashboardRowKind::Cut, g.key.clone(), label, None);
    }
    // At All a project's deleted sessions are in its own row, at Project level in their
    // folder's; below, one row per workspace.
    match p.level {
        DashboardLevel::All => (
            DashboardRowKind::Project,
            project.as_str().to_owned(),
            name.to_owned(),
            Some(DashboardLevel::Project),
        ),
        DashboardLevel::Project => {
            let place = RunPlace {
                project_id: project.as_str(),
                in_session: g.session_id.is_some(),
                folder_id: Some(g.key.as_str()).filter(|f| !f.is_empty() && g.session_id.is_some()),
            };
            match attribute_run_scope(place) {
                RunScope::Folder { folder_id, .. } => (
                    DashboardRowKind::Folder,
                    folder_id.to_owned(),
                    (folders.get(folder_id).cloned()).unwrap_or_else(|| "A removed folder".into()),
                    Some(DashboardLevel::Folder),
                ),
                RunScope::SharedWork { .. } => (
                    DashboardRowKind::SharedWork,
                    SHARED_WORK.into(),
                    "Shared work".into(),
                    Some(DashboardLevel::Folder),
                ),
                RunScope::OutsideSessions { .. } => {
                    let label = match g.key.strip_prefix(SOURCE) {
                        Some("run") => "Flow runs",
                        Some("trial") => "Agent test runs",
                        _ => "Runs outside a session",
                    };
                    (
                        DashboardRowKind::OutsideSessions,
                        g.key.clone(),
                        label.into(),
                        None,
                    )
                }
            }
        }
        DashboardLevel::Folder | DashboardLevel::Session if g.kept => (
            DashboardRowKind::Deleted,
            DELETED.into(),
            "Deleted sessions".into(),
            None,
        ),
        DashboardLevel::Folder | DashboardLevel::Session => (
            DashboardRowKind::Session,
            String::new(),
            String::new(),
            Some(DashboardLevel::Session),
        ),
    }
}

fn sort_rows(rows: &mut [DashboardRow], sort: Option<&str>, ascending: bool) {
    let tokens = |r: &DashboardRow| (r.input_tokens + r.output_tokens) as f64;
    let value = |r: &DashboardRow| -> f64 {
        match sort.unwrap_or("tokens") {
            "runs" => f64::from(r.runs),
            "sessions" => f64::from(r.sessions),
            "input_tokens" => r.input_tokens as f64,
            "output_tokens" => r.output_tokens as f64,
            "cached_tokens" => r.cached_tokens as f64,
            "billed_usd" => r.money.billed_usd,
            "api_equivalent_usd" => r.money.plan_api_equivalent_usd,
            "last_run_at_utc_ms" => r.last_run_at_utc_ms.unwrap_or(0) as f64,
            _ => tokens(r),
        }
    };
    // The level's own rows (projects, folders, Shared work) come before its sessions, and the
    // deleted sessions' totals last.
    let group = |r: &DashboardRow| match r.kind {
        DashboardRowKind::Session => 1,
        DashboardRowKind::Deleted => 2,
        DashboardRowKind::Project
        | DashboardRowKind::Folder
        | DashboardRowKind::SharedWork
        | DashboardRowKind::OutsideSessions
        | DashboardRowKind::Run
        | DashboardRowKind::Cut => 0,
    };
    rows.sort_by(|a, b| {
        let by = if sort == Some("label") {
            a.label.cmp(&b.label)
        } else {
            value(a).total_cmp(&value(b))
        };
        group(a)
            .cmp(&group(b))
            .then(if ascending { by } else { by.reverse() })
            .then(a.key.cmp(&b.key))
    });
}

const fn kind_index(kind: DashboardRowKind) -> u8 {
    match kind {
        DashboardRowKind::Project => 0,
        DashboardRowKind::Folder => 1,
        DashboardRowKind::SharedWork => 2,
        DashboardRowKind::OutsideSessions => 3,
        DashboardRowKind::Session => 4,
        DashboardRowKind::Run => 5,
        DashboardRowKind::Deleted => 6,
        DashboardRowKind::Cut => 7,
    }
}

fn to_row(key: String, s: RowSum) -> DashboardRow {
    DashboardRow {
        key,
        label: s.label,
        kind: s.kind.unwrap_or(DashboardRowKind::Cut),
        opens: s.opens,
        runs: s.g.runs,
        sessions: u32::try_from(s.sessions.len()).unwrap_or(u32::MAX),
        input_tokens: s.g.input_tokens,
        output_tokens: s.g.output_tokens,
        cached_tokens: s.g.cached_tokens,
        tokens_not_reported: Some(s.g.tokens_not_reported),
        cached_not_reported: Some(s.g.cached_not_reported),
        money: s.g.money,
        last_run_at_utc_ms: s.g.last_run_at_utc_ms,
        removed: s.removed,
    }
}

/// The key and label of the chart's one series past the largest [`CHART_SERIES_SHOWN`].
const OTHER: (&str, &str) = ("__other", "Other");

/// Everything one store adds to a request, read in one fallible step: a store whose read fails
/// adds nothing, not a part.
struct StoreRead {
    groups: Vec<Group>,
    prior: Vec<Group>,
    waits: Vec<i64>,
    folders: BTreeMap<String, String>,
    titles: BTreeMap<String, String>,
    /// The Session level's runs, their labels and whether more exist.
    runs: (Vec<Group>, Vec<String>, bool),
    kpis: Vec<DashboardKpi>,
    active: Vec<String>,
    left_out: db::LeftOutRuns,
    /// The period's finished runs as spans of time, read only for the times.
    spans: Vec<RunSpan>,
}

async fn read_store(
    pool: &sqlx::SqlitePool,
    q: &StoreQuery<'_>,
    prior: Option<&StoreQuery<'_>>,
) -> Result<StoreRead, sqlx::Error> {
    let spans = if q.params.with_times {
        db::run_spans(pool, q).await?
    } else {
        Vec::new()
    };
    let p = q.params;
    // The store's two connections read the period's groups and its waits side by side.
    let (mut groups, waits) =
        tokio::try_join!(db::record_groups(pool, q), db::first_output_waits(pool, q))?;
    groups.extend(db::kept_groups(pool, q).await?);
    let mut prior_groups = Vec::new();
    if let Some(qp) = prior {
        prior_groups = db::record_groups(pool, qp).await?;
        prior_groups.extend(db::kept_groups(pool, qp).await?);
    }
    let (folders, titles) = db::labels(pool).await?;
    let runs = if p.level == DashboardLevel::Session {
        db::session_runs(pool, q).await?
    } else {
        (Vec::new(), Vec::new(), false)
    };
    let mut kpis = Vec::new();
    if p.level != DashboardLevel::All {
        for (label, mean, unit, n) in db::custom_agent_kpis(pool, q).await? {
            kpis.push(DashboardKpi {
                key: format!("custom:{label}"),
                label,
                value: gated(mean, unit.as_deref().unwrap_or(""), n),
            });
        }
        let scoped: Option<Vec<String>> = (p.level != DashboardLevel::Project).then(|| {
            let ids: BTreeSet<&String> = groups
                .iter()
                .filter_map(|g| g.session_id.as_ref())
                .collect();
            ids.into_iter().cloned().collect()
        });
        for (name, mean, unit, n) in
            db::pinned_measures(pool, q.range_ms, scoped.as_deref()).await?
        {
            kpis.push(DashboardKpi {
                key: format!("pin:{name}"),
                label: name,
                value: gated(mean, unit.as_deref().unwrap_or(""), n),
            });
        }
    }
    Ok(StoreRead {
        groups,
        prior: prior_groups,
        waits,
        folders: folders.into_iter().collect(),
        titles: titles.into_iter().collect(),
        runs,
        kpis,
        active: db::active_runs(pool, p).await?,
        left_out: db::unpriced_and_unreported_runs(pool, q, OMITTED_RUN_IDS_SHOWN).await?,
        spans,
    })
}

async fn build(
    state: &AppState,
    p: &DashboardQueryParams,
) -> ApiResult<(DashboardResponse, Group)> {
    check_level(p)?;
    let now = now_utc_ms();
    let offset = crate::triggers_service::utc_offset_minutes(state, now).await;
    // A removed project is still summed, read-only, until it is forgotten for good.
    let removed = state.db.list_removed_workspaces().await?;
    let removed_ids: HashSet<_> = removed.iter().map(|e| e.id.clone()).collect();
    let entries = state.db.list_workspaces().await?;
    let entries: Vec<_> = (entries.into_iter().chain(removed))
        .filter(|e| p.level == DashboardLevel::All || p.project_id.as_ref() == Some(&e.id))
        .collect();
    if entries.is_empty() && p.level != DashboardLevel::All {
        return Err(Spec002ApiError::not_found("That project is not known"));
    }
    // A store that cannot be read is counted, never dropped quietly: a removed project whose
    // folder or store is gone as missing, any other store that cannot be read as unavailable.
    // A live folder with no store yet has nothing to sum.
    let (mut stores, mut missing, mut unavailable) = (Vec::new(), 0_u32, 0_u32);
    for e in entries {
        let was_removed = removed_ids.contains(&e.id);
        if was_removed && !tokio::fs::try_exists(&e.root_path).await.unwrap_or(false) {
            missing += 1;
            continue;
        }
        match state.workspaces.lookup(&e.root_path).await {
            Ok(WorkspaceLookup::Open(store)) => stores.push((e, store)),
            Ok(WorkspaceLookup::Uninitialized(_)) if was_removed => missing += 1,
            Ok(WorkspaceLookup::Uninitialized(_)) => {}
            Ok(WorkspaceLookup::Outdated(_) | WorkspaceLookup::Unavailable(_)) | Err(_) => {
                unavailable += 1;
            }
        }
    }
    let mut first = None::<i64>;
    if p.preset == DashboardTimePreset::AllTime {
        let mut readable = Vec::with_capacity(stores.len());
        for (e, store) in stores {
            match db::first_record_at(store.db().pool()).await {
                Ok((at, kept_day)) => {
                    // The earlier of the first record left and the first kept day.
                    let days = [
                        at.map(|at| day_of(at, offset)),
                        kept_day.as_deref().and_then(parse_day_iso),
                    ];
                    for d in days.into_iter().flatten() {
                        first = Some(first.map_or(d, |f| f.min(d)));
                    }
                    readable.push((e, store));
                }
                Err(err) => {
                    tracing::warn!(workspace = %e.root_path.display(), error = %err, "dashboard could not read a store");
                    unavailable += 1;
                }
            }
        }
        stores = readable;
    }
    let window = resolve_time_window(p.preset, (p.from_day, p.to_day), now, offset, first)
        .map_err(|e| Spec002ApiError::bad_request(e.to_string()))?;
    let step = match window.bucket {
        flow_contracts::DashboardBucket::Day => 1,
        flow_contracts::DashboardBucket::Week => 7,
    };
    let offset_ms = i64::from(offset) * 60_000;
    let query = |r: flow_engine::consumption::DayRange| StoreQuery {
        params: p,
        range_ms: r.utc_ms(offset),
        days: (day_iso(r.from_day), day_iso(r.to_day)),
        bars: (r.from_day, step, offset_ms),
    };
    let flows: BTreeMap<String, String> = (state.db.list_flows().await?.into_iter())
        .map(|f| (f.id.as_str().to_owned(), f.name))
        .collect();
    // The agents' names, for the Agent cut's rows and the time figures' agents.
    let mut agents: BTreeMap<String, String> = BTreeMap::new();
    if p.cut == Some(DashboardCut::Agent) || p.with_times {
        for agent in state.db.list_agents().await? {
            agents.insert(agent.id.as_str().to_owned(), agent.name);
        }
        for (entry, store) in &stores {
            if let Ok(project_agents) = store.db().list_project_agents(&entry.id).await {
                for agent in project_agents {
                    agents.insert(agent.id.as_str().to_owned(), agent.name);
                }
            }
        }
    }
    let (mut rows, mut bars) = (BTreeMap::<(u8, String), RowSum>::new(), BTreeMap::new());
    let (mut now_t, mut prior_t) = (Totals::default(), Totals::default());
    let (mut waits, mut kpis, mut active, mut truncated) =
        (Vec::new(), Vec::new(), Vec::new(), false);
    let (mut unpriced, mut unreported) = ((0_u32, Vec::new()), (0_u32, Vec::new()));
    let mut spans: Vec<RunSpan> = Vec::new();
    let (q, qp) = (query(window.range), window.prior.map(query));
    for (i, (entry, store)) in stores.iter().enumerate() {
        let read = match read_store(store.db().pool(), &q, qp.as_ref()).await {
            Ok(read) => read,
            Err(err) => {
                tracing::warn!(workspace = %entry.root_path.display(), error = %err, "dashboard could not read a store");
                unavailable += 1;
                continue;
            }
        };
        waits.extend(read.waits);
        for g in &read.prior {
            prior_t.take(i, g);
        }
        let project = (&entry.id, entry.name.as_str());
        for g in &read.groups {
            now_t.take(i, g);
            // Deleted sessions keep run counts, not run ids: their left-out runs are added as kept.
            if g.kept {
                unpriced.0 += g.money.unpriced_runs;
                unreported.0 += g.tokens_not_reported;
            }
            let (kind, key, label, opens) = row_of(p, g, project, &read.folders, &flows, &agents);
            if p.level == DashboardLevel::Session {
                let bar = bars
                    .entry((g.bar, String::from("session")))
                    .or_insert_with(|| ("This session".to_owned(), Totals::default()));
                bar.1.take(i, g);
            } else if kind != DashboardRowKind::Session {
                let sum = rows
                    .entry((kind_index(kind), key.clone()))
                    .or_insert_with(|| RowSum {
                        kind: Some(kind),
                        label: label.clone(),
                        opens,
                        removed: kind == DashboardRowKind::Deleted
                            || (kind == DashboardRowKind::Project
                                && p.level == DashboardLevel::All
                                && removed_ids.contains(&entry.id)),
                        ..RowSum::default()
                    });
                add(&mut sum.g, g);
                sum.sessions.extend(g.session_id.clone().map(|s| (i, s)));
                let bar: &mut (String, Totals) = bars
                    .entry((g.bar, key))
                    .or_insert_with(|| (label, Totals::default()));
                bar.1.take(i, g);
            }
            // A session's own row, below the level's (Project: beside its folders; Folder: its
            // rows). A deleted session's kept totals are never listed as a session.
            let listed = matches!(p.level, DashboardLevel::Project | DashboardLevel::Folder)
                && p.cut.is_none();
            if let (true, Some(sid), false) = (listed, &g.session_id, g.kept) {
                let sum = rows
                    .entry((kind_index(DashboardRowKind::Session), sid.clone()))
                    .or_insert_with(|| RowSum {
                        kind: Some(DashboardRowKind::Session),
                        label: read.titles.get(sid).cloned().unwrap_or_else(|| sid.clone()),
                        opens: Some(DashboardLevel::Session),
                        ..RowSum::default()
                    });
                add(&mut sum.g, g);
                sum.sessions.insert((i, sid.clone()));
                if p.level == DashboardLevel::Folder {
                    let bar = bars
                        .entry((g.bar, sid.clone()))
                        .or_insert_with(|| (sum.label.clone(), Totals::default()));
                    bar.1.take(i, g);
                }
            }
        }
        let (runs, labels, more) = read.runs;
        truncated |= more;
        for (g, label) in runs.into_iter().zip(labels) {
            let sessions = g.session_id.clone().map(|s| (i, s)).into_iter().collect();
            let sum = RowSum {
                kind: Some(DashboardRowKind::Run),
                label,
                sessions,
                g,
                ..RowSum::default()
            };
            rows.insert((kind_index(DashboardRowKind::Run), sum.g.key.clone()), sum);
        }
        kpis.extend(read.kpis);
        active.extend(read.active);
        spans.extend(read.spans);
        let left = read.left_out;
        unpriced.0 += left.unpriced.0;
        unpriced.1.extend(left.unpriced.1);
        unreported.0 += left.unreported.0;
        unreported.1.extend(left.unreported.1);
    }
    let facts = KpiFacts {
        runs_checked: now_t.g.runs_checked,
        runs_valid: now_t.g.runs_valid,
        first_output_ms: waits,
        sessions: u32::try_from(now_t.sessions.len()).unwrap_or(u32::MAX),
        tokens: now_t.g.input_tokens + now_t.g.output_tokens,
    };
    let mut all_kpis = compute_kpis(&facts);
    all_kpis.extend(kpis);
    let running: Vec<(OmittedRunReason, RunId)> = active
        .iter()
        .map(|id| (OmittedRunReason::Running, RunId(id.clone())))
        .collect();
    let mut omitted = omitted_summaries(&running, (missing, unavailable));
    let at = usize::from(!running.is_empty());
    let left = |reason, (runs, ids): (u32, Vec<String>)| {
        (runs > 0).then(|| OmittedRunSummary {
            reason,
            runs,
            run_ids: ids
                .into_iter()
                .take(OMITTED_RUN_IDS_SHOWN)
                .map(RunId)
                .collect(),
        })
    };
    let more = [
        left(OmittedRunReason::NotPriced, unpriced),
        left(OmittedRunReason::TokensNotReported, unreported),
    ];
    for (n, s) in more.into_iter().flatten().enumerate() {
        omitted.insert(at + n, s);
    }
    let chart = chart_of(&window, bars, p.metric);
    let times = p.with_times.then(|| {
        let mut times = time_figures(&spans, &[], TimeScope::AcrossSessions, now);
        for agent in &mut times.agents {
            agent.label = agents.get(agent.agent_id.as_str()).cloned();
        }
        times
    });
    let mut rows: Vec<DashboardRow> = rows
        .into_iter()
        .map(|((_, key), s)| to_row(key, s))
        .collect();
    sort_rows(&mut rows, p.sort.as_deref(), p.ascending);
    let prior = |v: fn(&Totals) -> f64| window.prior.map(|_| (v(&prior_t), prior_t.g.runs));
    let totals = now_t.g.clone();
    let response = DashboardResponse {
        level: p.level,
        from_day: day(window.range.from_day),
        to_day: day(window.range.to_day),
        bucket: window.bucket,
        tokens: delta(now_t.tokens(), prior(Totals::tokens)),
        billed_usd: delta(now_t.g.money.billed_usd, prior(|t| t.g.money.billed_usd)),
        api_equivalent_usd: delta(
            now_t.g.money.plan_api_equivalent_usd,
            prior(|t| t.g.money.plan_api_equivalent_usd),
        ),
        sessions: delta(
            now_t.sessions.len() as f64,
            prior(|t| t.sessions.len() as f64),
        ),
        kpis: all_kpis,
        chart,
        rows,
        omitted,
        active_run_count: u32::try_from(active.len()).unwrap_or(u32::MAX),
        truncated,
        money: Some(totals.money.clone()),
        runs: Some(totals.runs),
        tokens_not_reported: Some(totals.tokens_not_reported),
        times,
    };
    Ok((response, totals))
}

/// The bars of the period, each series of the plotted metric one part: the largest
/// [`CHART_SERIES_SHOWN`] over the period by name, the rest summed as one "Other".
fn chart_of(
    window: &flow_engine::consumption::TimeWindow,
    bars: BTreeMap<(i64, String), (String, Totals)>,
    metric: DashboardChartMetric,
) -> Vec<DashboardBucketPoint> {
    let mut by_key = BTreeMap::<&str, f64>::new();
    for ((_, key), (_, t)) in &bars {
        *by_key.entry(key.as_str()).or_default() += t.plotted(metric);
    }
    let mut ranked: Vec<(&str, f64)> = by_key.into_iter().collect();
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(b.0)));
    let shown: HashSet<String> = if ranked.len() > CHART_SERIES_SHOWN {
        (ranked.iter().take(CHART_SERIES_SHOWN))
            .map(|(k, _)| (*k).to_owned())
            .collect()
    } else {
        ranked.iter().map(|(k, _)| (*k).to_owned()).collect()
    };
    let mut capped = BTreeMap::<(i64, String), (String, Totals)>::new();
    for ((bar, key), (label, t)) in bars {
        let (key, label) = if shown.contains(&key) {
            (key, label)
        } else {
            (OTHER.0.to_owned(), OTHER.1.to_owned())
        };
        capped
            .entry((bar, key))
            .or_insert_with(|| (label, Totals::default()))
            .1
            .absorb(&t);
    }
    window
        .bar_starts()
        .iter()
        .enumerate()
        .map(|(n, start)| DashboardBucketPoint {
            start_day: day(*start),
            parts: (capped.iter())
                .filter(|((bar, _), _)| *bar == i64::try_from(n).unwrap_or(i64::MAX))
                .map(|((_, key), (label, t))| DashboardSeriesValue {
                    key: key.clone(),
                    label: label.clone(),
                    value: t.plotted(metric),
                })
                .filter(|part| part.value != 0.0)
                .collect(),
        })
        .collect()
}

/// The `PriceDate` of a day number; the epoch for one out of its years (never in a period).
fn day(d: i64) -> flow_contracts::PriceDate {
    price_date(d)
        .or_else(|| flow_contracts::PriceDate::parse("1970-01-01"))
        .unwrap_or_else(|| day(0))
}

/// The level's rows, at most [`ROWS_SHOWN`] of them in the order asked (`truncated` says so).
async fn get_dashboard(
    State(state): State<AppState>,
    Query(p): Query<DashboardQueryParams>,
) -> ApiResult<Json<DashboardResponse>> {
    let mut response = build(&state, &p).await?.0;
    if response.rows.len() > ROWS_SHOWN {
        response.rows.truncate(ROWS_SHOWN);
        response.truncated = true;
    }
    Ok(Json(response))
}

/// The same rows as `GET /api/dashboard`, filtered and sorted alike, as RFC 4180 CSV: every
/// row of the level (the Session level: its newest 500 runs, as its table).
async fn get_dashboard_csv(
    State(state): State<AppState>,
    Query(p): Query<DashboardQueryParams>,
) -> ApiResult<impl IntoResponse> {
    let p = DashboardQueryParams {
        with_times: false,
        ..p
    };
    let csv = dashboard_csv(&build(&state, &p).await?.0.rows);
    Ok((
        [
            (header::CONTENT_TYPE, "text/csv; charset=utf-8"),
            (
                header::CONTENT_DISPOSITION,
                "attachment; filename=\"consumption.csv\"",
            ),
        ],
        csv,
    ))
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RecentQuery {
    #[serde(default)]
    days: Option<u32>,
    #[serde(default)]
    project_id: Option<ProjectId>,
    #[serde(default)]
    folder_id: Option<String>,
}

/// The last `days` days (30 by default, at most 366) for Home, a project or a folder.
async fn get_recent(
    State(state): State<AppState>,
    Query(r): Query<RecentQuery>,
) -> ApiResult<Json<RecentConsumptionSummary>> {
    let days = r.days.unwrap_or(30).clamp(1, 366);
    let today = day_of(
        now_utc_ms(),
        crate::triggers_service::utc_offset_minutes(&state, now_utc_ms()).await,
    );
    let level = match (&r.project_id, &r.folder_id) {
        (None, _) => DashboardLevel::All,
        (Some(_), None) => DashboardLevel::Project,
        (Some(_), Some(_)) => DashboardLevel::Folder,
    };
    let p = DashboardQueryParams {
        level,
        project_id: r.project_id,
        folder_id: r.folder_id,
        preset: DashboardTimePreset::Custom,
        from_day: price_date(today - i64::from(days) + 1),
        to_day: price_date(today),
        ..DashboardQueryParams::default()
    };
    let (resp, totals) = build(&state, &p).await?;
    Ok(Json(RecentConsumptionSummary {
        days,
        tokens: totals.input_tokens + totals.output_tokens,
        money: totals.money,
        sessions: u32::try_from(resp.sessions.current as u64).unwrap_or(u32::MAX),
        runs: totals.runs,
        tokens_not_reported: Some(totals.tokens_not_reported),
    }))
}
