//! The project dashboard (FTR-PROJECTDASH): the numbers kept for each finished session, the
//! series a tile draws from them, and the CSV of a dashboard. Pure: the same records give the
//! same numbers, series and CSV every time.

use std::collections::BTreeMap;

use flow_contracts::{
    BoardColumn, DashboardBucket, DashboardPointRecord, DashboardSeries, DashboardSeriesPoint,
    DashboardValueKind, DiffFileStat, InvocationRecord, OutputKind, ProjectDashboardFilter,
    ProjectDashboardResponse, ProjectMeasure, ProjectTileDef, ProjectTileSource, ProjectTileView,
    Session, SessionMeasureRecord, SessionStatus, triggers::TriggerId,
};

use crate::timeline::wire_name;

const DAY_MS: i64 = 86_400_000;
/// The window when the filter gives no start: the last 30 days.
const DEFAULT_DAYS: i64 = 30;

/// The records one finished session's numbers are computed from.
pub struct MeasureSources<'a> {
    pub session: &'a Session,
    pub invocations: &'a [InvocationRecord],
    /// The diff stats of the session's work; `None` when they are not known, and then no
    /// lines-changed number is kept (never a zero that was not measured).
    pub diff: Option<&'a [DiffFileStat]>,
    /// The session's round dashboard points; each pin keeps its last round's value.
    pub pin_points: &'a [DashboardPointRecord],
    pub flow_version_id: Option<&'a str>,
    /// The trigger that started the session, if one did.
    pub trigger_id: Option<&'a TriggerId>,
    pub ended_at_utc_ms: i64,
}

/// Whether a turn of the session expects or returned an output of `kind` (its output contract).
fn has_contract(session: &Session, kind: OutputKind) -> bool {
    session.turns.iter().any(|t| {
        t.output_spec.expected_kind == Some(kind) || t.outputs.iter().any(|o| o.kind == kind)
    })
}

#[allow(clippy::cast_precision_loss)]
fn number(value: u64) -> f64 {
    value as f64
}

/// The numbers kept for one finished session: the built-in measures (card ones only with a
/// `Cards` output contract, code ones only with a `Code` one) and each pin's last value.
#[must_use]
pub fn session_measures(src: &MeasureSources<'_>) -> Vec<SessionMeasureRecord> {
    let session = src.session;
    let mut out: Vec<(ProjectMeasure, Option<&str>, f64)> = Vec::new();
    let succeeded = matches!(session.status, SessionStatus::Completed);
    out.push((
        ProjectMeasure::Succeeded,
        None,
        if succeeded { 1.0 } else { 0.0 },
    ));
    let duration: u64 = src.invocations.iter().map(|r| r.duration_ms).sum();
    out.push((ProjectMeasure::DurationMs, Some("ms"), number(duration)));
    let tokens: u64 = src
        .invocations
        .iter()
        .map(|r| r.input_tokens.saturating_add(r.output_tokens))
        .sum();
    out.push((ProjectMeasure::Tokens, Some("tokens"), number(tokens)));
    let costs: Vec<f64> = src.invocations.iter().filter_map(|r| r.cost_usd).collect();
    if !costs.is_empty() {
        out.push((
            ProjectMeasure::ReportedCostUsd,
            Some("USD"),
            costs.iter().sum(),
        ));
    }
    let moved = src.invocations.iter().filter(|r| r.moved.is_some()).count() as u64;
    out.push((ProjectMeasure::FallbackMoves, None, number(moved)));
    let stuck = src.invocations.iter().filter(|r| r.stuck.is_some()).count() as u64;
    out.push((ProjectMeasure::StuckRuns, None, number(stuck)));
    if has_contract(session, OutputKind::Cards) {
        let done: Vec<_> = session
            .cards
            .iter()
            .filter(|c| c.column == BoardColumn::Done)
            .collect();
        let back = session
            .cards
            .iter()
            .filter(|c| c.sent_back_count > 0)
            .count() as u64;
        let first_try = done.iter().filter(|c| c.passed_qa_first_try).count() as u64;
        out.push((ProjectMeasure::CardsDone, None, number(done.len() as u64)));
        out.push((ProjectMeasure::CardsSentBack, None, number(back)));
        out.push((ProjectMeasure::FirstTryQaPasses, None, number(first_try)));
    }
    if has_contract(session, OutputKind::Code) {
        let commits: u64 = session
            .cards
            .iter()
            .map(|c| u64::from(c.commits_count))
            .sum();
        out.push((ProjectMeasure::Commits, None, number(commits)));
        if let Some(diff) = src.diff {
            let lines: u64 = diff
                .iter()
                .map(|f| u64::from(f.insertions) + u64::from(f.deletions))
                .sum();
            out.push((ProjectMeasure::LinesChanged, Some("lines"), number(lines)));
        }
    }
    let record = |name: String, from_pin, kind, unit: Option<String>, value| SessionMeasureRecord {
        session_id: session.id.clone(),
        name,
        from_pin,
        value_kind: kind,
        unit,
        flow_id: session.flow_id.clone(),
        flow_version_id: src.flow_version_id.map(str::to_owned),
        trigger_id: src.trigger_id.cloned(),
        value,
        ended_at_utc_ms: src.ended_at_utc_ms,
        top_session_id: (session.child_of.as_ref()).map(|link| link.top_session_id.clone()),
    };
    let mut records: Vec<SessionMeasureRecord> = out
        .into_iter()
        .map(|(m, unit, v)| {
            record(
                wire_name(&m),
                false,
                DashboardValueKind::Number,
                unit.map(str::to_owned),
                v,
            )
        })
        .collect();
    let mut last: BTreeMap<&str, &DashboardPointRecord> = BTreeMap::new();
    for point in src.pin_points {
        let keep = last
            .get(point.pin_name.as_str())
            .is_none_or(|p| p.round <= point.round);
        if keep {
            last.insert(point.pin_name.as_str(), point);
        }
    }
    for (name, point) in last {
        if let Some(value) = pin_value(point) {
            records.push(record(
                name.to_owned(),
                true,
                point.value_kind,
                point.unit.clone(),
                value,
            ));
        }
    }
    records
}

/// A pin's value as a number: numbers as they are, booleans as 1 or 0; text, lists and JSON
/// have no number and keep no record.
fn pin_value(point: &DashboardPointRecord) -> Option<f64> {
    let value: serde_json::Value = serde_json::from_str(&point.value_json).ok()?;
    match point.value_kind {
        DashboardValueKind::Number => value.as_f64(),
        DashboardValueKind::Boolean => value.as_bool().map(|b| if b { 1.0 } else { 0.0 }),
        DashboardValueKind::List | DashboardValueKind::Text | DashboardValueKind::Json => None,
    }
}

/// The bucket starts of a filter, oldest first, and their length. With no start the window is
/// the last 30 days before `now_utc_ms`; buckets are aligned to UTC days (weeks: Monday).
#[must_use]
pub fn bucket_starts(
    filter: &ProjectDashboardFilter,
    now_utc_ms: i64,
) -> (DashboardBucket, Vec<i64>) {
    let bucket = filter.bucket.unwrap_or_default();
    let size = bucket_ms(bucket);
    let to = filter.to_utc_ms.unwrap_or(now_utc_ms);
    let from = filter.from_utc_ms.unwrap_or(to - DEFAULT_DAYS * DAY_MS);
    // 1970-01-01 was a Thursday; the first Monday is day 4.
    let offset = match bucket {
        DashboardBucket::Day => 0,
        DashboardBucket::Week => 4 * DAY_MS,
    };
    let first = (from - offset).div_euclid(size) * size + offset;
    let mut starts = Vec::new();
    let mut at = first;
    while at <= to && starts.len() < 400 {
        starts.push(at);
        at += size;
    }
    (bucket, starts)
}

const fn bucket_ms(bucket: DashboardBucket) -> i64 {
    match bucket {
        DashboardBucket::Day => DAY_MS,
        DashboardBucket::Week => 7 * DAY_MS,
    }
}

/// Whether a bucket shows the sum of its sessions (a count, tokens, a cost) or their mean (a
/// share, a time, a pin).
fn summed(name: &str) -> bool {
    serde_json::from_value::<ProjectMeasure>(serde_json::Value::String(name.to_owned())).is_ok_and(
        |m| match m {
            ProjectMeasure::Succeeded | ProjectMeasure::DurationMs => false,
            ProjectMeasure::Tokens
            | ProjectMeasure::ReportedCostUsd
            | ProjectMeasure::FallbackMoves
            | ProjectMeasure::StuckRuns
            | ProjectMeasure::CardsDone
            | ProjectMeasure::CardsSentBack
            | ProjectMeasure::FirstTryQaPasses
            | ProjectMeasure::Commits
            | ProjectMeasure::LinesChanged => true,
        },
    )
}

/// Whether `r`, a number of a session inside a tree, is left out: its outcome and its pins are
/// its own; its other numbers (tokens, time, cost, counts of work) add into the totals.
fn left_out_inside(r: &SessionMeasureRecord) -> bool {
    r.top_session_id.is_some() && (r.from_pin || r.name == wire_name(&ProjectMeasure::Succeeded))
}

/// The series of `name` (a pin's when `from_pin`, else a built-in measure's) over the buckets:
/// one per (value kind, unit, flow version), with a `null` point for every bucket that had no
/// session. A session inside a tree is no session of a point: its number adds into the sum.
#[must_use]
pub fn split_series(
    records: &[SessionMeasureRecord],
    name: &str,
    from_pin: bool,
    starts: &[i64],
    bucket: DashboardBucket,
) -> Vec<DashboardSeries> {
    type Key = (String, Option<String>, Option<String>);
    /// A bucket's sum, its count of top sessions, and whether any session ended in it.
    type Slot = (f64, u32, bool);
    let size = bucket_ms(bucket);
    let mut groups: BTreeMap<Key, (DashboardValueKind, Vec<Slot>)> = BTreeMap::new();
    for r in records
        .iter()
        .filter(|r| r.name == name && r.from_pin == from_pin && !left_out_inside(r))
    {
        let Some(first) = starts.first() else { break };
        let index = (r.ended_at_utc_ms - first).div_euclid(size);
        let Ok(index) = usize::try_from(index) else {
            continue;
        };
        if index >= starts.len() {
            continue;
        }
        let key = (
            wire_name(&r.value_kind),
            r.unit.clone(),
            r.flow_version_id.clone(),
        );
        let (_, sums) = groups
            .entry(key)
            .or_insert_with(|| (r.value_kind, vec![(0.0, 0, false); starts.len()]));
        if let Some(slot) = sums.get_mut(index) {
            slot.0 += r.value;
            slot.1 += u32::from(r.top_session_id.is_none());
            slot.2 = true;
        }
    }
    let mean = from_pin || !summed(name);
    groups
        .into_iter()
        .map(|((_, unit, version), (kind, sums))| DashboardSeries {
            name: name.to_owned(),
            value_kind: kind,
            unit,
            flow_version_id: version,
            points: starts
                .iter()
                .zip(sums)
                .map(|(start, (sum, n, any))| DashboardSeriesPoint {
                    bucket_start_utc_ms: *start,
                    value: if mean {
                        (n > 0).then(|| sum / f64::from(n))
                    } else {
                        any.then_some(sum)
                    },
                    sessions: n,
                })
                .collect(),
        })
        .collect()
}

/// A tile with its series on one scale: the unit with the most points is drawn; series in other
/// units are named in `other_units` and left out.
#[must_use]
pub fn tile_view(
    tile: ProjectTileDef,
    records: &[SessionMeasureRecord],
    starts: &[i64],
    bucket: DashboardBucket,
) -> ProjectTileView {
    let (name, from_pin) = match &tile.source {
        ProjectTileSource::Measure { measure } => (wire_name(measure), false),
        ProjectTileSource::Pin { pin_name } => (pin_name.clone(), true),
    };
    let all = split_series(records, &name, from_pin, starts, bucket);
    let mut by_unit: BTreeMap<Option<String>, u32> = BTreeMap::new();
    for s in &all {
        let points: u32 = s.points.iter().map(|p| p.sessions).sum();
        *by_unit.entry(s.unit.clone()).or_default() += points;
    }
    // The most points wins; a tie goes to the first unit in order, so the choice is stable.
    let unit = by_unit
        .iter()
        .fold(None::<(&Option<String>, u32)>, |best, (u, n)| match best {
            Some((_, m)) if m >= *n => best,
            Some(_) | None => Some((u, *n)),
        })
        .and_then(|(u, _)| u.clone());
    let (series, other): (Vec<_>, Vec<_>) = all.into_iter().partition(|s| s.unit == unit);
    let mut other_units: Vec<String> = other.into_iter().filter_map(|s| s.unit).collect();
    other_units.dedup();
    ProjectTileView {
        tile,
        unit,
        series,
        other_units,
    }
}

/// One CSV field (RFC 4180): quoted when it holds a comma, a quote or a line break. A field
/// a spreadsheet would read as a formula (starting with `=`, `+`, `-`, `@`, a tab or a carriage
/// return) is kept as text: prefixed with `'` and quoted.
fn csv_field(text: &str) -> String {
    let formula = text.starts_with(['=', '+', '-', '@', '\t', '\r']);
    if formula {
        format!("\"'{}\"", text.replace('"', "\"\""))
    } else if text.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text.to_owned()
    }
}

/// The dashboard as RFC 4180 CSV: one row per tile, series and bucket, CRLF line ends, a gap
/// as an empty value.
#[must_use]
pub fn dashboard_csv(dashboard: &ProjectDashboardResponse) -> String {
    let mut out =
        String::from("tile,series,unit,flow_version,bucket_start_utc_ms,value,sessions\r\n");
    for view in &dashboard.tiles {
        for s in &view.series {
            for p in &s.points {
                let row = [
                    csv_field(&view.tile.title),
                    csv_field(&s.name),
                    csv_field(s.unit.as_deref().unwrap_or("")),
                    csv_field(s.flow_version_id.as_deref().unwrap_or("")),
                    p.bucket_start_utc_ms.to_string(),
                    p.value.map(|v| v.to_string()).unwrap_or_default(),
                    p.sessions.to_string(),
                ];
                out.push_str(&row.join(","));
                out.push_str("\r\n");
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use flow_contracts::{ProjectId, ProjectTileId, ProjectTileMode, SessionId};

    fn rec(
        session: &str,
        unit: Option<&str>,
        version: &str,
        day: i64,
        value: f64,
    ) -> SessionMeasureRecord {
        SessionMeasureRecord {
            session_id: SessionId::new(session),
            name: "coverage".to_owned(),
            from_pin: true,
            value_kind: DashboardValueKind::Number,
            unit: unit.map(str::to_owned),
            flow_id: None,
            flow_version_id: Some(version.to_owned()),
            trigger_id: None,
            value,
            ended_at_utc_ms: day * DAY_MS + 1_000,
            top_session_id: None,
        }
    }

    fn tile(title: &str) -> ProjectTileDef {
        ProjectTileDef {
            id: ProjectTileId::new("tile_1"),
            project_id: ProjectId::new("prj_1"),
            title: title.to_owned(),
            source: ProjectTileSource::Pin {
                pin_name: "coverage".to_owned(),
            },
            mode: ProjectTileMode::Line,
            position: 0,
        }
    }

    #[test]
    fn five_sessions_split_by_version_and_unit_with_gaps_and_one_scale() {
        let filter = ProjectDashboardFilter {
            from_utc_ms: Some(0),
            to_utc_ms: Some(4 * DAY_MS),
            ..ProjectDashboardFilter::default()
        };
        let (bucket, starts) = bucket_starts(&filter, 0);
        assert_eq!(starts, [0, DAY_MS, 2 * DAY_MS, 3 * DAY_MS, 4 * DAY_MS]);
        let records = [
            rec("s1", Some("%"), "v1", 0, 60.0),
            rec("s2", Some("%"), "v1", 0, 80.0),
            rec("s3", Some("%"), "v2", 2, 90.0),
            rec("s4", Some("lines"), "v2", 3, 1200.0),
            rec("s5", Some("%"), "v2", 4, 70.0),
        ];
        let series = split_series(&records, "coverage", true, &starts, bucket);
        let keys: Vec<_> = series
            .iter()
            .map(|s| (s.unit.as_deref(), s.flow_version_id.as_deref()))
            .collect();
        assert_eq!(
            keys,
            [
                (Some("%"), Some("v1")),
                (Some("%"), Some("v2")),
                (Some("lines"), Some("v2"))
            ]
        );
        let v1: Vec<_> = series[0].points.iter().map(|p| p.value).collect();
        assert_eq!(
            v1,
            [Some(70.0), None, None, None, None],
            "a pin bucket is the mean; a missing day is a gap"
        );

        let view = tile_view(tile("Coverage"), &records, &starts, bucket);
        assert_eq!(view.unit.as_deref(), Some("%"));
        assert_eq!(view.series.len(), 2);
        assert_eq!(view.other_units, ["lines"]);
        assert_eq!(
            serde_json::to_value(&view.series[1].points[1])
                .ok()
                .map(|v| v["value"].is_null()),
            Some(true)
        );
    }

    #[test]
    fn counts_are_summed_and_the_csv_quotes_and_leaves_gaps_empty() {
        let mut a = rec("s1", None, "v1", 0, 2.0);
        a.name = "cards_done".to_owned();
        a.from_pin = false;
        let mut pin = a.clone();
        pin.from_pin = true;
        pin.value = 100.0;
        let mut b = a.clone();
        b.session_id = SessionId::new("s2");
        b.value = 3.0;
        let (bucket, starts) = bucket_starts(
            &ProjectDashboardFilter {
                from_utc_ms: Some(0),
                to_utc_ms: Some(DAY_MS),
                ..ProjectDashboardFilter::default()
            },
            0,
        );
        let series = split_series(&[a, b, pin], "cards_done", false, &starts, bucket);
        assert_eq!(
            series[0].points.iter().map(|p| p.value).collect::<Vec<_>>(),
            [Some(5.0), None]
        );

        let mut view = tile_view(tile("Done, \"cards\""), &[], &starts, bucket);
        view.series = series;
        let dashboard = ProjectDashboardResponse {
            project_id: ProjectId::new("prj_1"),
            filter: ProjectDashboardFilter::default(),
            bucket,
            bucket_starts_utc_ms: starts,
            tiles: vec![view],
            flows: vec![],
            triggers: vec![],
        };
        let csv = dashboard_csv(&dashboard);
        let lines: Vec<_> = csv.split("\r\n").collect();
        assert_eq!(lines[1], "\"Done, \"\"cards\"\"\",cards_done,,v1,0,5,2");
        assert_eq!(
            lines[2],
            format!("\"Done, \"\"cards\"\"\",cards_done,,v1,{DAY_MS},,0")
        );
    }

    #[test]
    fn weeks_start_on_monday() {
        let filter = ProjectDashboardFilter {
            from_utc_ms: Some(0),
            to_utc_ms: Some(10 * DAY_MS),
            bucket: Some(DashboardBucket::Week),
            ..ProjectDashboardFilter::default()
        };
        let (_, starts) = bucket_starts(&filter, 0);
        assert_eq!(starts, [-3 * DAY_MS, 4 * DAY_MS], "1970-01-05 was a Monday");
    }

    fn session(expected: Option<&str>) -> Result<Session, serde_json::Error> {
        let card = |id: &str, column: &str, commits: u32, first_try: bool, back: u32| {
            serde_json::json!({ "id": id, "session_id": "ses_1", "code": id, "title": "t",
            "brief": "", "column": column, "tags": [], "depends_on_codes": [], "author_name": "you", "round": 1, "iteration": 1,
            "max_iterations": 3, "size": "M", "commits_count": commits, "passed_qa_first_try": first_try, "sent_back_count": back,
            "total_tokens": 0, "updated_at_utc_ms": 1 })
        };
        serde_json::from_value(serde_json::json!({
            "id": "ses_1", "project_name": "p", "title": "s", "brief": "", "status": "Completed", "yolo_enabled": false,
            "delivered_round": 0, "current_round": 1, "delivery_policy": "Manual", "commit_author_mode": "KeepAgentName",
            "turns": [{ "id": "trn_1", "session_id": "ses_1", "order_index": 1, "round": 1, "title": "t", "requires": "",
                "output_spec": { "requirement": "Optional", "expected_kind": expected, "description": "" }, "human_gate": false,
                "loop_label": null, "status": "Done", "started_at_utc_ms": 1, "ended_at_utc_ms": 2, "duration_ms": 1,
                "tokens": { "input_tokens": 0, "output_tokens": 0 }, "agents": [], "outputs": [], "conversation": [], "activity": [] }],
            "cards": [card("crd_1", "Done", 2, true, 0), card("crd_2", "Done", 1, false, 1), card("crd_3", "InProgress", 0, false, 0)],
            "timeline": [], "assets": [], "created_at_utc_ms": 0, "updated_at_utc_ms": 10,
        }))
    }

    #[test]
    fn card_and_code_measures_come_only_from_output_contracts() -> Result<(), serde_json::Error> {
        let diff: Vec<DiffFileStat> = serde_json::from_value(
            serde_json::json!([{ "path": "a", "status": "modified", "insertions": 4, "deletions": 1 }]),
        )?;
        let pins: Vec<DashboardPointRecord> = serde_json::from_value(serde_json::json!([
            { "session_id": "ses_1", "round": 2, "pin_name": "ok", "value_json": "true", "value_kind": "boolean", "recorded_at_utc_ms": 2 },
            { "session_id": "ses_1", "round": 1, "pin_name": "ok", "value_json": "false", "value_kind": "boolean", "recorded_at_utc_ms": 1 }]))?;
        let measures = |s: &Session| {
            let src = MeasureSources {
                session: s,
                invocations: &[],
                diff: Some(&diff),
                pin_points: &pins,
                flow_version_id: None,
                trigger_id: None,
                ended_at_utc_ms: 9,
            };
            session_measures(&src)
                .into_iter()
                .map(|r| (r.name, r.value))
                .collect::<BTreeMap<_, _>>()
        };
        let plain = measures(&session(None)?);
        assert!(!plain.contains_key("cards_done") && !plain.contains_key("commits"));
        assert_eq!(plain.get("succeeded"), Some(&1.0));
        assert_eq!(
            plain.get("ok"),
            Some(&1.0),
            "a pin keeps its last round's value"
        );
        let cards = measures(&session(Some("Cards"))?);
        assert_eq!(
            [
                cards.get("cards_done"),
                cards.get("cards_sent_back"),
                cards.get("first_try_qa_passes")
            ],
            [Some(&2.0), Some(&1.0), Some(&1.0)]
        );
        assert!(!cards.contains_key("commits"));
        let code = measures(&session(Some("Code"))?);
        assert_eq!(
            [code.get("commits"), code.get("lines_changed")],
            [Some(&3.0), Some(&5.0)]
        );
        Ok(())
    }

    #[test]
    fn a_csv_cell_a_spreadsheet_would_run_is_kept_as_text() {
        for (cell, kept) in [
            ("=HYPERLINK(\"x\")", "\"'=HYPERLINK(\"\"x\"\")\""),
            ("+1", "\"'+1\""),
            ("-2", "\"'-2\""),
            ("@SUM(A1)", "\"'@SUM(A1)\""),
            ("\tx", "\"'\tx\""),
            ("plain", "plain"),
            ("a,b", "\"a,b\""),
        ] {
            assert_eq!(csv_field(cell), kept, "{cell:?}");
        }
    }

    /// A session inside a tree counts as no session: its tokens and time add into its bucket,
    /// its outcome and its pins are left out; a bucket with only its tokens still shows them.
    #[test]
    fn a_session_inside_adds_its_work_and_counts_no_session() {
        let one = |session: &str, name: &str, from_pin: bool, day: i64, value: f64| {
            let inside = (session != "ses_top").then(|| SessionId::new("ses_top"));
            SessionMeasureRecord {
                name: name.to_owned(),
                from_pin,
                unit: None,
                flow_version_id: None,
                top_session_id: inside,
                ..rec(session, None, "v1", day, value)
            }
        };
        let records = [
            one("ses_top", "succeeded", false, 0, 1.0),
            one("ses_top", "tokens", false, 0, 10.0),
            one("ses_top", "duration_ms", false, 0, 100.0),
            one("ses_kid", "succeeded", false, 0, 0.0),
            one("ses_kid", "tokens", false, 0, 5.0),
            one("ses_kid", "duration_ms", false, 0, 50.0),
            one("ses_kid", "coverage", true, 0, 99.0),
            one("ses_late", "tokens", false, 1, 3.0),
        ];
        let starts = [0, DAY_MS];
        let point = |name: &str, from_pin: bool| {
            let series = split_series(&records, name, from_pin, &starts, DashboardBucket::Day);
            let points = series.into_iter().flat_map(|s| s.points);
            points.map(|p| (p.value, p.sessions)).collect::<Vec<_>>()
        };
        assert_eq!(point("succeeded", false), [(Some(1.0), 1), (None, 0)]);
        assert_eq!(point("tokens", false), [(Some(15.0), 1), (Some(3.0), 0)]);
        assert_eq!(point("duration_ms", false), [(Some(150.0), 1), (None, 0)]);
        assert!(
            point("coverage", true).is_empty(),
            "a pin inside is its own"
        );
    }
}
