//! Pure round dashboard pin extraction, 20-round unpinned KPI retention, and backfill.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use flow_contracts::projects_agents::DataFieldType;
use flow_contracts::{
    DashboardPinSource, DashboardPointRecord, DashboardValueKind, FlowDefaultPinDef, NodeId,
    OutputContract, PinDashboardMetricRequest, ReportKpiToolArgs, SessionDashboardPin, SessionId,
    StepId, TokenUsage,
};
use serde_json::Value;
use thiserror::Error;

/// Built-in round pin recording total tokens spent in a completed round.
pub const ROUND_TOKENS_PIN: &str = "round.tokens";
/// Built-in round pin recording elapsed wall-clock seconds in a completed round.
pub const ROUND_SECONDS_PIN: &str = "round.seconds";
/// Number of most-recent rounds for which unpinned KPI points are kept for backfill.
pub const UNPINNED_KPI_RETENTION_ROUNDS: u32 = 20;

/// One step or node JSON output observed during a completed round.
#[derive(Clone, Debug, PartialEq)]
pub struct RoundOutputSample {
    pub step_id: Option<StepId>,
    pub node_id: Option<NodeId>,
    pub contract: Option<OutputContract>,
    pub value: Value,
}

/// Pure input bundle for extracting round dashboard points from one completed round.
#[derive(Clone, Debug, PartialEq)]
pub struct RoundExtractionInput<'a> {
    pub session_id: &'a SessionId,
    pub round: u32,
    pub flow_version_id: Option<&'a str>,
    pub recorded_at_utc_ms: i64,
    pub round_tokens: TokenUsage,
    pub round_duration_ms: u64,
    pub default_pins: &'a [FlowDefaultPinDef],
    pub outputs: &'a [RoundOutputSample],
    pub reported_kpis: &'a [ReportKpiToolArgs],
}

/// Result of applying the 20-round unpinned KPI retention rule across stored points.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RetentionResult {
    pub retained: Vec<DashboardPointRecord>,
    pub pruned: Vec<DashboardPointRecord>,
    pub min_unpinned_round: u32,
}

/// Validation failure when pinning a metric on a session's Round Dashboard.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum DashboardPinError {
    #[error("pin_name must not be empty")]
    EmptyPinName,
}

/// Result of pinning a metric and backfilling its observations from retained rounds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PinBackfillResult {
    pub pin: SessionDashboardPin,
    pub already_pinned: bool,
    pub backfilled_points: Vec<DashboardPointRecord>,
}

/// Infers a [`DashboardValueKind`] from a JSON value.
#[must_use]
pub const fn infer_value_kind(value: &Value) -> DashboardValueKind {
    match value {
        Value::Number(_) => DashboardValueKind::Number,
        Value::Array(_) => DashboardValueKind::List,
        Value::String(_) => DashboardValueKind::Text,
        Value::Bool(_) => DashboardValueKind::Boolean,
        Value::Null | Value::Object(_) => DashboardValueKind::Json,
    }
}

/// Maps a declared [`OutputContract::Data`] field type to a [`DashboardValueKind`].
#[must_use]
pub const fn value_kind_for_data_field(field_type: DataFieldType) -> DashboardValueKind {
    match field_type {
        DataFieldType::Number => DashboardValueKind::Number,
        DataFieldType::List | DataFieldType::Assets => DashboardValueKind::List,
        DataFieldType::Text | DataFieldType::DateTime => DashboardValueKind::Text,
        DataFieldType::YesNo => DashboardValueKind::Boolean,
        DataFieldType::Object => DashboardValueKind::Json,
    }
}

/// Resolves an RFC 6901 JSON pointer (`/a/b`) or dot path (`a.b`, `items.0.score`) against `root`.
#[must_use]
pub fn resolve_field_path<'a>(root: &'a Value, field_path: &str) -> Option<&'a Value> {
    let path = field_path.trim();
    if path.is_empty() {
        return None;
    }
    if path.starts_with('/') {
        return root.pointer(path);
    }
    if let Some(direct) = root.as_object().and_then(|map| map.get(path)) {
        return Some(direct);
    }
    let mut cur = root;
    for raw in path.split('.') {
        let seg = raw.trim();
        if seg.is_empty() {
            return None;
        }
        match cur {
            Value::Object(map) => cur = map.get(seg)?,
            Value::Array(items) => cur = items.get(segment_index(seg)?)?,
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => return None,
        }
    }
    Some(cur)
}

fn segment_index(seg: &str) -> Option<usize> {
    seg.parse::<usize>().ok()
}

/// Extracts built-in round metrics (`round.tokens`, `round.seconds`), `OutputContract::Data`
/// fields, agent-reported KPIs, and flow `default_pins` for one completed round.
#[must_use]
pub fn extract_round_dashboard_points(
    input: &RoundExtractionInput<'_>,
) -> Vec<DashboardPointRecord> {
    let flow_ver = trim_non_empty(input.flow_version_id);
    let mut points: BTreeMap<String, DashboardPointRecord> = BTreeMap::new();
    let mut put = |name: &str, value: &Value, kind: DashboardValueKind, unit: Option<&str>| {
        if let Ok(value_json) = serde_json::to_string(value) {
            points.insert(
                name.to_owned(),
                DashboardPointRecord {
                    session_id: input.session_id.clone(),
                    round: input.round,
                    pin_name: name.to_owned(),
                    value_json,
                    value_kind: kind,
                    unit: trim_non_empty(unit),
                    flow_version_id: flow_ver.clone(),
                    recorded_at_utc_ms: input.recorded_at_utc_ms,
                },
            );
        }
    };

    let tokens = Value::from(input.round_tokens.total());
    let secs = duration_seconds_value(input.round_duration_ms);
    let num = DashboardValueKind::Number;
    put(ROUND_TOKENS_PIN, &tokens, num, Some("tokens"));
    put(ROUND_SECONDS_PIN, &secs, num, Some("s"));

    for sample in input.outputs {
        let Some(OutputContract::Data { fields, .. }) = &sample.contract else {
            continue;
        };
        if let Some(defs) = fields.as_ref().filter(|d| !d.is_empty()) {
            for def in defs {
                let name = def.name.trim();
                if let Some(val) = (!name.is_empty())
                    .then(|| resolve_field_path(&sample.value, name))
                    .flatten()
                    && !val.is_null()
                {
                    put(name, val, value_kind_for_data_field(def.field_type), None);
                }
            }
        } else if let Value::Object(map) = &sample.value {
            for (raw, val) in map {
                let name = raw.trim();
                if !name.is_empty() && !val.is_null() {
                    put(name, val, infer_value_kind(val), None);
                }
            }
        }
    }

    for kpi in input.reported_kpis {
        let name = kpi.name.trim();
        if !name.is_empty() && !kpi.value.is_null() {
            put(
                name,
                &kpi.value,
                infer_value_kind(&kpi.value),
                kpi.unit.as_deref(),
            );
        }
    }

    for pin in input.default_pins {
        let name = pin.name.trim();
        if !name.is_empty()
            && let Some((val, inferred, fallback_unit)) =
                resolve_default_pin(&pin.source, input, &tokens, &secs)
            && !val.is_null()
        {
            let unit = trim_non_empty(pin.unit.as_deref()).or(fallback_unit);
            put(
                name,
                &val,
                pin.value_kind.unwrap_or(inferred),
                unit.as_deref(),
            );
        }
    }

    points.into_values().collect()
}

/// Inclusive minimum round retained for unpinned KPIs given the latest completed round.
#[must_use]
pub const fn min_retained_unpinned_round(latest_round: u32) -> u32 {
    latest_round.saturating_sub(UNPINNED_KPI_RETENTION_ROUNDS.saturating_sub(1))
}

/// Keeps pinned values across all rounds permanently while pruning unpinned KPIs older than
/// the latest [`UNPINNED_KPI_RETENTION_ROUNDS`] rounds.
#[must_use]
pub fn prune_unpinned_points(
    points: &[DashboardPointRecord],
    active_pins: &[SessionDashboardPin],
    latest_round: u32,
) -> RetentionResult {
    let effective_latest = points.iter().map(|p| p.round).fold(latest_round, u32::max);
    let min_unpinned_round = min_retained_unpinned_round(effective_latest);
    let pinned = pinned_name_set(active_pins);
    let (mut retained, mut pruned) = (Vec::with_capacity(points.len()), Vec::new());
    for point in points {
        if pinned.contains(point.pin_name.trim()) || point.round >= min_unpinned_round {
            retained.push(point.clone());
        } else {
            pruned.push(point.clone());
        }
    }
    RetentionResult {
        retained,
        pruned,
        min_unpinned_round,
    }
}

/// Lists sorted, distinct unpinned KPI names still present in `retained_points`.
#[must_use]
pub fn available_unpinned_kpis(
    retained_points: &[DashboardPointRecord],
    active_pins: &[SessionDashboardPin],
) -> Vec<String> {
    let pinned = pinned_name_set(active_pins);
    retained_points
        .iter()
        .map(|p| p.pin_name.trim())
        .filter(|name| !name.is_empty() && !pinned.contains(*name))
        .map(str::to_owned)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// Pins a metric and backfills its points from retained rounds in ascending round order.
///
/// # Errors
/// Returns [`DashboardPinError::EmptyPinName`] if `request.pin_name` is blank after trimming.
pub fn pin_metric_with_backfill(
    request: &PinDashboardMetricRequest,
    existing_pins: &[SessionDashboardPin],
    retained_points: &[DashboardPointRecord],
    pinned_at_utc_ms: i64,
) -> Result<PinBackfillResult, DashboardPinError> {
    let pin_name = request.pin_name.trim();
    if pin_name.is_empty() {
        return Err(DashboardPinError::EmptyPinName);
    }
    let req_label = trim_non_empty(request.label.as_deref());
    let req_unit = trim_non_empty(request.unit.as_deref());
    let existing = existing_pins.iter().find(|p| p.pin_name.trim() == pin_name);

    let mut by_round: BTreeMap<u32, DashboardPointRecord> = BTreeMap::new();
    for point in retained_points
        .iter()
        .filter(|p| p.pin_name.trim() == pin_name)
    {
        if by_round
            .get(&point.round)
            .is_none_or(|prev| point.recorded_at_utc_ms >= prev.recorded_at_utc_ms)
        {
            let mut normalized = point.clone();
            pin_name.clone_into(&mut normalized.pin_name);
            normalized.unit = trim_non_empty(normalized.unit.as_deref());
            by_round.insert(point.round, normalized);
        }
    }

    let latest_unit = by_round
        .values()
        .rev()
        .find_map(|p| trim_non_empty(p.unit.as_deref()));
    let effective_unit = req_unit
        .clone()
        .or_else(|| existing.and_then(|p| trim_non_empty(p.unit.as_deref())))
        .or(latest_unit);
    let effective_label =
        req_label.or_else(|| existing.and_then(|p| trim_non_empty(p.label.as_deref())));

    let mut backfilled_points: Vec<DashboardPointRecord> = by_round.into_values().collect();
    for point in &mut backfilled_points {
        if req_unit.is_some() {
            point.unit.clone_from(&req_unit);
        } else if point.unit.is_none() {
            point.unit.clone_from(&effective_unit);
        }
    }

    let pin = SessionDashboardPin {
        pin_name: pin_name.to_owned(),
        label: effective_label,
        unit: effective_unit,
        is_default: existing.is_some_and(|prev| prev.is_default),
        pinned_at_utc_ms: existing.map_or(pinned_at_utc_ms, |prev| prev.pinned_at_utc_ms),
    };
    Ok(PinBackfillResult {
        pin,
        already_pinned: existing.is_some(),
        backfilled_points,
    })
}

fn resolve_default_pin(
    source: &DashboardPinSource,
    input: &RoundExtractionInput<'_>,
    tokens_val: &Value,
    seconds_val: &Value,
) -> Option<(Value, DashboardValueKind, Option<String>)> {
    let num = DashboardValueKind::Number;
    match source {
        DashboardPinSource::Kpi { kpi_name } => {
            let key = kpi_name.trim();
            if key.is_empty() {
                return None;
            }
            if let Some(kpi) = input
                .reported_kpis
                .iter()
                .rev()
                .find(|k| k.name.trim() == key && !k.value.is_null())
            {
                return Some((
                    kpi.value.clone(),
                    infer_value_kind(&kpi.value),
                    trim_non_empty(kpi.unit.as_deref()),
                ));
            }
            match key {
                ROUND_TOKENS_PIN => Some((tokens_val.clone(), num, Some("tokens".to_owned()))),
                ROUND_SECONDS_PIN => Some((seconds_val.clone(), num, Some("s".to_owned()))),
                _ => None,
            }
        }
        DashboardPinSource::StepOutput {
            step_id,
            field_path,
        } => find_output_field(input.outputs, field_path, |s| {
            s.step_id
                .as_ref()
                .is_some_and(|id| id.as_str().trim() == step_id.as_str().trim())
        }),
        DashboardPinSource::NodeOutput {
            node_id,
            field_path,
        } => find_output_field(input.outputs, field_path, |s| {
            s.node_id
                .as_ref()
                .is_some_and(|id| id.as_str().trim() == node_id.as_str().trim())
        }),
    }
}

fn find_output_field(
    outputs: &[RoundOutputSample],
    field_path: &str,
    matches_owner: impl Fn(&RoundOutputSample) -> bool,
) -> Option<(Value, DashboardValueKind, Option<String>)> {
    let path = field_path.trim();
    if path.is_empty() {
        return None;
    }
    outputs.iter().rev().find_map(|sample| {
        if !matches_owner(sample) {
            return None;
        }
        let val = resolve_field_path(&sample.value, path)?;
        let kind = if let Some(OutputContract::Data {
            fields: Some(defs), ..
        }) = &sample.contract
        {
            let target = path.trim_start_matches('/');
            defs.iter()
                .find(|d| d.name.trim() == target)
                .map(|d| value_kind_for_data_field(d.field_type))
        } else {
            None
        }
        .unwrap_or_else(|| infer_value_kind(val));
        Some((val.clone(), kind, None))
    })
}

fn pinned_name_set(active_pins: &[SessionDashboardPin]) -> HashSet<&str> {
    active_pins
        .iter()
        .map(|p| p.pin_name.trim())
        .filter(|n| !n.is_empty())
        .collect()
}

fn duration_seconds_value(duration_ms: u64) -> Value {
    if duration_ms.is_multiple_of(1000) {
        Value::from(duration_ms / 1000)
    } else {
        #[allow(clippy::cast_precision_loss)]
        let secs = (duration_ms as f64) / 1000.0;
        serde_json::Number::from_f64(secs)
            .map_or_else(|| Value::from(duration_ms / 1000), Value::Number)
    }
}

fn trim_non_empty(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use DashboardPinSource as Src;
    use DashboardValueKind as VK;
    use DataFieldType as FT;
    use flow_contracts::projects_agents::DataFieldDef;
    use serde_json::json;

    use super::*;

    fn pt(round: u32, name: &str, val: &str, unit: Option<&str>) -> DashboardPointRecord {
        DashboardPointRecord {
            session_id: SessionId::new("ses_1"),
            round,
            pin_name: name.into(),
            value_json: val.into(),
            value_kind: VK::Number,
            unit: unit.map(str::to_owned),
            flow_version_id: Some("fv_1".into()),
            recorded_at_utc_ms: i64::from(round),
        }
    }

    fn pin(name: &str, is_default: bool, unit: Option<&str>) -> SessionDashboardPin {
        SessionDashboardPin {
            pin_name: name.into(),
            label: None,
            unit: unit.map(str::to_owned),
            is_default,
            pinned_at_utc_ms: 100,
        }
    }

    fn dpin(
        name: &str,
        source: Src,
        value_kind: Option<VK>,
        unit: Option<&str>,
    ) -> FlowDefaultPinDef {
        FlowDefaultPinDef {
            name: name.into(),
            label: None,
            source,
            value_kind,
            unit: unit.map(str::to_owned),
        }
    }

    fn fld(name: &str, field_type: FT) -> DataFieldDef {
        DataFieldDef {
            name: name.into(),
            field_type,
            required: false,
            description: None,
        }
    }

    fn kpi(name: &str, value: Value, unit: Option<&str>) -> ReportKpiToolArgs {
        ReportKpiToolArgs {
            name: name.into(),
            value,
            unit: unit.map(str::to_owned),
        }
    }

    #[test]
    fn extracts_data_contract_fields_kpis_default_pins_and_round_metrics() {
        let sid = SessionId::new("ses_42");
        let default_pins = [
            dpin(
                " coverage ",
                Src::StepOutput {
                    step_id: " qa ".into(),
                    field_path: " coverage ".into(),
                },
                Some(VK::Number),
                Some(" % "),
            ),
            dpin(
                "p99_ms",
                Src::NodeOutput {
                    node_id: " bench ".into(),
                    field_path: " /latency/p99 ".into(),
                },
                None,
                Some("ms"),
            ),
            dpin(
                "pass_rate",
                Src::Kpi {
                    kpi_name: " pass_rate ".into(),
                },
                None,
                Some("%"),
            ),
        ];
        let outputs = [
            RoundOutputSample {
                step_id: Some("qa".into()),
                node_id: Some("qa_node".into()),
                contract: Some(OutputContract::Data {
                    json_schema: None,
                    fields: Some(vec![
                        fld("coverage", FT::Number),
                        fld("risks", FT::List),
                        fld("passed", FT::YesNo),
                    ]),
                }),
                value: json!({ "coverage": 91.5, "risks": ["flake", "drift"], "passed": true }),
            },
            RoundOutputSample {
                step_id: Some("perf".into()),
                node_id: Some("bench".into()),
                contract: Some(OutputContract::Data {
                    json_schema: None,
                    fields: None,
                }),
                value: json!({ "latency": { "p99": 124 }, "note": "steady" }),
            },
        ];
        let kpis = [
            kpi("pass_rate", json!(80.0), None),
            kpi(" pass_rate ", json!(96.5), Some("pct")),
            kpi(" flaky_tests ", json!(2), Some(" count ")),
        ];
        let extracted = extract_round_dashboard_points(&RoundExtractionInput {
            session_id: &sid,
            round: 3,
            flow_version_id: Some(" fv_9 "),
            recorded_at_utc_ms: 1_700_000_003_000,
            round_tokens: TokenUsage {
                input_tokens: 1_200,
                output_tokens: 350,
            },
            round_duration_ms: 12_500,
            default_pins: &default_pins,
            outputs: &outputs,
            reported_kpis: &kpis,
        });
        let by_name: BTreeMap<_, _> = extracted.iter().map(|p| (p.pin_name.as_str(), p)).collect();
        for (name, val, kind, unit) in [
            ("coverage", "91.5", VK::Number, Some("%")),
            ("risks", r#"["flake","drift"]"#, VK::List, None),
            ("passed", "true", VK::Boolean, None),
            ("p99_ms", "124", VK::Number, Some("ms")),
            ("note", r#""steady""#, VK::Text, None),
            ("pass_rate", "96.5", VK::Number, Some("%")),
            ("flaky_tests", "2", VK::Number, Some("count")),
            (ROUND_TOKENS_PIN, "1550", VK::Number, Some("tokens")),
            (ROUND_SECONDS_PIN, "12.5", VK::Number, Some("s")),
        ] {
            let rec = by_name.get(name).copied();
            assert!(rec.is_some(), "missing {name}");
            if let Some(r) = rec {
                assert_eq!(
                    (r.value_json.as_str(), r.value_kind, r.unit.as_deref()),
                    (val, kind, unit),
                    "{name}"
                );
                assert_eq!(
                    (r.flow_version_id.as_deref(), r.round),
                    (Some("fv_9"), 3),
                    "{name}"
                );
            }
        }
    }

    #[test]
    fn retains_pinned_points_permanently_and_prunes_unpinned_older_than_20_rounds() {
        let active = [pin(" coverage ", true, Some("%"))];
        let all: Vec<_> = (1..=25)
            .flat_map(|r| {
                [
                    pt(r, "coverage", "90", Some("%")),
                    pt(r, "build_secs", "5", Some("s")),
                ]
            })
            .collect();
        for (latest, min_unpinned, pruned) in [(20, 1, 0), (21, 2, 1), (25, 6, 5)] {
            let subset: Vec<_> = all.iter().filter(|p| p.round <= latest).cloned().collect();
            let res = prune_unpinned_points(&subset, &active, latest);
            assert_eq!(
                (res.min_unpinned_round, res.pruned.len()),
                (min_unpinned, pruned)
            );
            assert!(res.pruned.iter().all(|p| p.pin_name == "build_secs"));
            let rounds = |n: &str| -> Vec<u32> {
                res.retained
                    .iter()
                    .filter(|p| p.pin_name == n)
                    .map(|p| p.round)
                    .collect()
            };
            assert_eq!(rounds("coverage"), (1..=latest).collect::<Vec<_>>());
            assert_eq!(
                rounds("build_secs"),
                (min_unpinned..=latest).collect::<Vec<_>>()
            );
        }
    }

    #[test]
    fn pinning_unpinned_kpi_backfills_from_retained_rounds_and_protects_future_pruning() {
        let mut active = vec![pin("coverage", true, Some("%"))];
        let all: Vec<_> = (1..=25)
            .flat_map(|r| {
                [
                    pt(r, "coverage", "90", Some("%")),
                    pt(r, " build_secs ", &r.to_string(), Some("s")),
                    pt(r, "temp_kpi", "1", None),
                ]
            })
            .collect();
        let retained = prune_unpinned_points(&all, &active, 25).retained;
        assert_eq!(
            available_unpinned_kpis(&retained, &active),
            vec!["build_secs", "temp_kpi"]
        );
        let blank = PinDashboardMetricRequest {
            pin_name: "  ".into(),
            label: None,
            unit: None,
        };
        assert_eq!(
            pin_metric_with_backfill(&blank, &active, &retained, 500),
            Err(DashboardPinError::EmptyPinName)
        );
        let req = PinDashboardMetricRequest {
            pin_name: " build_secs ".into(),
            label: Some(" Build Time ".into()),
            unit: None,
        };
        let res = pin_metric_with_backfill(&req, &active, &retained, 500);
        assert!(res.is_ok());
        if let Ok(res) = res {
            assert!(!res.already_pinned && !res.pin.is_default);
            assert_eq!(
                (
                    res.pin.pin_name.as_str(),
                    res.pin.label.as_deref(),
                    res.pin.unit.as_deref()
                ),
                ("build_secs", Some("Build Time"), Some("s"))
            );
            assert_eq!(
                res.backfilled_points
                    .iter()
                    .map(|p| p.round)
                    .collect::<Vec<_>>(),
                (6..=25).collect::<Vec<_>>()
            );
            active.push(res.pin);
            let mut next = retained;
            next.extend([
                pt(26, "build_secs", "26", Some("s")),
                pt(26, "temp_kpi", "1", None),
            ]);
            let after_26 = prune_unpinned_points(&next, &active, 26);
            let rounds = |n: &str| -> Vec<u32> {
                after_26
                    .retained
                    .iter()
                    .filter(|p| p.pin_name.trim() == n)
                    .map(|p| p.round)
                    .collect()
            };
            assert_eq!(rounds("build_secs"), (6..=26).collect::<Vec<_>>());
            assert_eq!(rounds("temp_kpi"), (7..=26).collect::<Vec<_>>());
            assert_eq!(
                available_unpinned_kpis(&after_26.retained, &active),
                vec!["temp_kpi"]
            );
        }
    }
}
