import { createContext } from 'react';
import type { Context } from 'react';
import type {
  AgentProfile, FlowNode, PlanMeterThresholds, PlanWindowLevel, PlanWindowSample, PlanWindowState, PlansOverviewResponse,
} from './bindings';

/**
 * Plan windows on screen (FTR-METER): pure rules a page, a flow node, the inspector and the start
 * dialog share. Only what a CLI printed is shown: a share never read, or one no longer true after
 * its window reset, reads "not reported", never a guess.
 */

/** How a window or CLI reads at a glance: no colour when nothing is known. */
export type MeterTone = 'calm' | 'amber' | 'red' | 'none';

export function levelTone(level: PlanWindowLevel): MeterTone {
  switch (level) {
    case 'ok': return 'calm';
    case 'warning': return 'amber';
    case 'critical':
    case 'exhausted': return 'red';
    case 'unknown': return 'none';
    default: return level satisfies never;
  }
}

/** A reading older than this is stale (`flow_engine::plan_meter::STALE_AFTER_MS`). */
export const STALE_AFTER_MS: number = 15 * 60_000;

/** A window's level at `nowUtcMs`, as the daemon works it out (`plan_meter::window_level`):
 *  exhausted before its hit's end, unknown once it reset or without a share, else by thresholds. */
export function windowLevel(
  sample: PlanWindowSample, exhaustedUntil: number | null | undefined, nowUtcMs: number, t: PlanMeterThresholds,
): PlanWindowLevel {
  if (exhaustedUntil != null && nowUtcMs < exhaustedUntil) return 'exhausted';
  if (sample.resets_at_utc_ms != null && sample.resets_at_utc_ms <= nowUtcMs) return 'unknown';
  const used = sample.used_percent;
  if (used == null) return 'unknown';
  if (used >= t.critical_percent) return 'critical';
  return used >= t.warn_percent ? 'warning' : 'ok';
}

/** `w` as it stands at `nowUtcMs`: its level, staleness and reset worked out again on the
 *  screen's own clock, without reading anything. */
export function liveWindow(w: PlanWindowState, t: PlanMeterThresholds, nowUtcMs: number): PlanWindowState {
  const resets = w.sample.resets_at_utc_ms;
  return {
    ...w,
    level: windowLevel(w.sample, w.exhausted_until_utc_ms, nowUtcMs, t),
    stale: nowUtcMs - w.read_at_utc_ms > STALE_AFTER_MS,
    reset_since: resets != null && resets <= nowUtcMs,
  };
}

/** What the app hands its flow nodes, inspector and start dialog: the windows at `nowUtcMs` and
 *  the CLIs at a limit that named no window. */
export interface PlanMeterView {
  readonly windows: readonly PlanWindowState[];
  readonly atLimit: readonly string[];
  readonly nowUtcMs: number;
}

export function planMeterView(overview: PlansOverviewResponse, nowUtcMs: number): PlanMeterView {
  return {
    windows: overview.windows.map((w) => liveWindow(w, overview.thresholds, nowUtcMs)),
    atLimit: (overview.clis ?? []).filter((c) => c.at_limit_until_utc_ms != null && nowUtcMs < c.at_limit_until_utc_ms).map((c) => c.harness_id),
    nowUtcMs,
  };
}

/** A share the CLI did not print, or one no longer true after its reset: never a guess. */
export const WINDOW_NOT_REPORTED = 'not reported';

/** The sentences the plan helpers write, by code; the UI fills them from its catalog. */
export type PlanTextCode = 'notReported' | 'underMinute' | 'spanDays' | 'spanHours' | 'spanMinutes' | 'resetAgo' | 'resetsIn' | 'readAgo'
  | 'limitReached' | 'limitReachedWindow' | 'ring' | 'ringNote';
export type PlanText = (code: PlanTextCode, params: Readonly<Record<string, string | number>>) => string;
const ENGLISH: Readonly<Record<PlanTextCode, string>> = {
  notReported: WINDOW_NOT_REPORTED, underMinute: 'under a minute', spanDays: '{d}d {h}h', spanHours: '{h}h {m}m', spanMinutes: '{m}m',
  resetAgo: 'reset {span} ago: not known until the CLI runs again', resetsIn: 'resets in {span}', readAgo: 'read {span} ago',
  limitReached: 'Plan limit reached', limitReachedWindow: 'Plan limit reached, {label} window {percent}% used',
  ring: 'Plan, {label} window: {percent}% used', ringNote: 'Plan, {label} window: {percent}% used, {note}',
};
/** English, for callers that pass no translator. */
export const PLAN_TEXT_EN: PlanText = (code, params) => ENGLISH[code].replace(/\{(\w+)\}/gu, (whole, name: string) => String(params[name] ?? whole));

/** `2d 4h`, `3h 05m`, `12m`, `under a minute`. */
export function formatSpan(ms: number, say: PlanText = PLAN_TEXT_EN): string {
  const minutes = Math.floor(Math.max(0, ms) / 60_000);
  if (minutes < 1) return say('underMinute', {});
  const [d, h, m] = [Math.floor(minutes / 1440), Math.floor((minutes % 1440) / 60), minutes % 60];
  if (d > 0) return say('spanDays', { d, h });
  if (h > 0) return say('spanHours', { h, m: String(m).padStart(2, '0') });
  return say('spanMinutes', { m });
}

/** The share shown for a window: none once it reset or when the CLI printed none. */
export function windowShare(w: PlanWindowState): number | null {
  if (w.reset_since === true || (w.sample.used_percent == null && w.level !== 'exhausted')) return null;
  if (w.level === 'exhausted') return 100;
  return w.sample.used_percent ?? null;
}

/** The words under a window's bar: its reset, how old the reading is, or that it reset since. */
export function windowNotes(w: PlanWindowState, nowUtcMs: number, say: PlanText = PLAN_TEXT_EN): readonly string[] {
  const notes: string[] = [];
  const resets = w.sample.resets_at_utc_ms;
  if (w.reset_since === true && resets != null) notes.push(say('resetAgo', { span: formatSpan(nowUtcMs - resets, say) }));
  else if (resets != null) notes.push(say('resetsIn', { span: formatSpan(resets - nowUtcMs, say) }));
  if (w.stale === true) notes.push(say('readAgo', { span: formatSpan(nowUtcMs - w.read_at_utc_ms, say) }));
  return notes;
}

/** How a window with a share is drawn: no colour for a stale reading that gave no reset time
 *  (nothing says it still holds), else by its level. */
export function windowTone(w: PlanWindowState): MeterTone {
  if (windowShare(w) === null) return 'none';
  if (w.stale === true && w.sample.resets_at_utc_ms == null && w.level !== 'exhausted') return 'none';
  return levelTone(w.level);
}

/** "read N ago" for a reading drawn without colour, else `null`. */
export function uncolouredNote(w: PlanWindowState, nowUtcMs: number, say: PlanText = PLAN_TEXT_EN): string | null {
  return windowShare(w) !== null && windowTone(w) === 'none' ? say('readAgo', { span: formatSpan(nowUtcMs - w.read_at_utc_ms, say) }) : null;
}

/** The tightest window of one CLI that has a share, for its sidebar bar; `null` without one. */
export function tightestWindow(windows: readonly PlanWindowState[], harnessId: string): PlanWindowState | null {
  let best: PlanWindowState | null = null;
  for (const w of windows) {
    const share = w.harness_id === harnessId ? windowShare(w) : null;
    if (share === null) continue;
    if (best === null || share > (windowShare(best) ?? -1)) best = w;
  }
  return best;
}

/** The ring a flow node shows for its CLI: its tightest window with a share, or the CLI at a limit. */
export interface PlanRing {
  readonly tone: MeterTone;
  /** `null`: at a limit that named no window, with no share printed. */
  readonly percent: number | null;
  readonly text: string;
}

/** Calm below the warning, amber with its number from it, red from critical or at a limit, no
 *  colour for a stale reading without a reset; `null` when the CLI reported nothing. */
export function planRing(view: PlanMeterView | null, harnessId: string | null, say: PlanText = PLAN_TEXT_EN): PlanRing | null {
  if (view === null || harnessId === null) return null;
  const w = tightestWindow(view.windows, harnessId);
  const share = w === null ? null : windowShare(w);
  const percent = share === null ? null : Math.round(share);
  if (view.atLimit.includes(harnessId)) {
    return { tone: 'red', percent, text: percent === null ? say('limitReached', {}) : say('limitReachedWindow', { label: w?.sample.label ?? '', percent }) };
  }
  if (w === null || percent === null) return null;
  const note = uncolouredNote(w, view.nowUtcMs, say);
  const text = note === null ? say('ring', { label: w.sample.label, percent }) : say('ringNote', { label: w.sample.label, percent, note });
  return { tone: windowTone(w), percent, text };
}

/** The plan windows the app read, at its clock; `null` until read (or without a daemon). */
export const PlanWindowsContext: Context<PlanMeterView | null> = createContext<PlanMeterView | null>(null);

/** The CLI a flow node runs on: a bound node names it; an agent node's override or its agent says it. */
export function flowNodeHarnessId(node: FlowNode, agents: readonly AgentProfile[]): string | null {
  if ('Harness' in node.kind) return node.kind.Harness.harness_id ?? null;
  if (!('Agent' in node.kind)) return null;
  const { agent_id: agentId, overrides } = node.kind.Agent;
  const runtime = agents.find((a) => a.id === agentId)?.runtime;
  return node.ui_meta?.override_patch?.provider ?? overrides?.provider ?? (runtime?.runtime_kind === 'cli_harness' ? runtime.provider : null);
}
