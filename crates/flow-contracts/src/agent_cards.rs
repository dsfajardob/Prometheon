//! Agent performance card contracts: level tiers, 5-run gated metrics, and tightest plan health.

use serde::{Deserialize, Serialize};
use specta::Type;

use crate::{AgentCategory, AgentId, OutputKind};

/// One tier on an agent's transparent, purely informational run-count scale.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AgentLevelTier {
    pub level: u32,
    pub title: String,
    pub min_runs: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_runs: Option<u32>,
}

/// Level progress and full tier scale for an agent's performance card back.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AgentLevelInfo {
    pub level: u32,
    pub title: String,
    pub completed_real_runs: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_level_at_runs: Option<u32>,
    /// Full tier scale printed directly on the card back so levels are 100% transparent & purely informational.
    pub scale_tiers: Vec<AgentLevelTier>,
}

/// A summary metric paired with the number of real samples that contributed to it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct SampledMetric {
    #[specta(type = specta_typescript::Number)]
    pub value: f64,
    pub sample_count: u32,
}

/// Performance record computed strictly from non-demo runs and gated by `min_runs_threshold` (5).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct AgentPerformanceRecord {
    pub total_real_runs: u32,
    pub excluded_demo_runs: u32,
    /// Must be `false` whenever `total_real_runs < 5`, withholding median/rate stats!
    pub threshold_met: bool,
    pub min_runs_threshold: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub success_rate_pct: Option<SampledMetric>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub median_duration_ms: Option<SampledMetric>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub median_total_tokens: Option<SampledMetric>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub median_cost_usd: Option<SampledMetric>,
}

/// Tightest active quota window reported by the backing CLI provider, or `reported: false` when absent.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct TightestPlanHealth {
    /// `false` whenever no live provider quota window is recorded (never fabricate percentages!).
    pub reported: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(type = Option<specta_typescript::Number>)]
    pub remaining_percent: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at_label: Option<String>,
}

/// One capability entry ("move") displayed on an agent card.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct AgentCardMove {
    pub id: String,
    pub label: String,
    /// Capability kind such as `"tool"`, `"skill"`, `"mcp"`, `"plugin"`, or `"command"`.
    pub kind: String,
}

/// Complete payload for rendering an agent performance card.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Type)]
pub struct AgentPerformanceCardPayload {
    pub agent_id: AgentId,
    pub name: String,
    pub role: String,
    pub category: AgentCategory,
    pub provider_label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort_label: Option<String>,
    pub output_kind: OutputKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_glyph: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_color: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_file: Option<String>,
    pub level_info: AgentLevelInfo,
    pub record: AgentPerformanceRecord,
    pub plan_health: TightestPlanHealth,
    pub moves: Vec<AgentCardMove>,
    pub fallback_models: Vec<String>,
}
