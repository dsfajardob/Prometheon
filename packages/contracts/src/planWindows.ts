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
  | 'limitReached' | 'limitReachedWindow' | 'ring' | 'ringNote' | 'paceFull' | 'roughMinutes' | 'roughHours' | 'roughDays';
export type PlanText = (code: PlanTextCode, params: Readonly<Record<string, string | number>>) => string;
const ENGLISH: Readonly<Record<PlanTextCode, string>> = {
  notReported: WINDOW_NOT_REPORTED, underMinute: 'under a minute', spanDays: '{d}d {h}h', spanHours: '{h}h {m}m', spanMinutes: '{m}m',
  resetAgo: 'reset {span} ago: not known until the CLI runs again', resetsIn: 'resets in {span}', readAgo: 'read {span} ago',
  limitReached: 'Plan limit reached', limitReachedWindow: 'Plan limit reached, {label} window {percent}% used',
  ring: 'Plan, {label} window: {percent}% used', ringNote: 'Plan, {label} window: {percent}% used, {note}',
  paceFull: 'At the last hour\'s pace: full in about {span}', roughMinutes: '{m} min', roughHours: '{h} h', roughDays: '{d} days',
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

/** The share shown for a window: full while a hit holds it, else none once it reset or when the CLI printed none. */
export function windowShare(w: PlanWindowState): number | null {
  if (w.level === 'exhausted') return 100;
  if (w.reset_since === true) return null;
  return w.sample.used_percent ?? null;
}

/** A window's share as one reading gave it: what the screen keeps in memory to weigh a pace. */
export interface ShareReading {
  readonly harnessId: string;
  readonly windowKey: string;
  readonly readAtUtcMs: number;
  readonly usedPercent: number;
  /** The window's reset as this reading gave it. */
  readonly resetsAtUtcMs: number | null;
}

/** A pace is the last hour's, and needs two readings at least ten minutes apart. */
export const PACE_SPAN_MS: number = 60 * 60_000;
export const PACE_MIN_GAP_MS: number = 10 * 60_000;

function shareReading(w: PlanWindowState): ShareReading | null {
  const used = w.sample.used_percent;
  return used == null ? null : {
    harnessId: w.harness_id, windowKey: w.sample.window_key, readAtUtcMs: w.read_at_utc_ms, usedPercent: used,
    resetsAtUtcMs: w.sample.resets_at_utc_ms ?? null,
  };
}

function sameReading(a: ShareReading, b: ShareReading): boolean {
  return a.harnessId === b.harnessId && a.windowKey === b.windowKey && a.readAtUtcMs === b.readAtUtcMs;
}

/** `kept` with the windows' readings it does not hold yet, less those read over an hour before
 *  `nowUtcMs`; `kept` itself when nothing changed. */
export function keepShareReadings(
  kept: readonly ShareReading[], windows: readonly PlanWindowState[], nowUtcMs: number,
): readonly ShareReading[] {
  const recent = (r: ShareReading): boolean => nowUtcMs - r.readAtUtcMs <= PACE_SPAN_MS;
  const added = windows.map(shareReading)
    .filter((r): r is ShareReading => r !== null && recent(r) && !kept.some((k) => sameReading(k, r)));
  const still = kept.filter(recent);
  return added.length === 0 && still.length === kept.length ? kept : [...still, ...added];
}

/**
 * How long until `w` is full at the pace its share rose over the last hour (its own reading and
 * the `kept` ones before it, since the window last fell); `null` without two such readings at least
 * ten minutes apart, when the share did not rise, when it is full or held at a limit, and when the
 * window resets before it would fill.
 */
export function timeToFull(kept: readonly ShareReading[], w: PlanWindowState, nowUtcMs: number): number | null {
  const last = shareReading(w);
  if (last === null || w.level === 'exhausted' || last.usedPercent >= 100) return null;
  // Readings of this window in the hour, oldest first; one whose reset came before the last
  // reading belongs to the window's previous period.
  const series = kept
    .filter((r) => r.harnessId === last.harnessId && r.windowKey === last.windowKey && r.readAtUtcMs < last.readAtUtcMs
      && nowUtcMs - r.readAtUtcMs <= PACE_SPAN_MS && (r.resetsAtUtcMs === null || r.resetsAtUtcMs > last.readAtUtcMs))
    .sort((a, b) => a.readAtUtcMs - b.readAtUtcMs);
  let first = last;
  for (let i = series.length - 1; i >= 0; i -= 1) {
    const r = series[i];
    if (r === undefined || r.usedPercent > first.usedPercent) break;
    first = r;
  }
  const span = last.readAtUtcMs - first.readAtUtcMs;
  const rise = last.usedPercent - first.usedPercent;
  if (span < PACE_MIN_GAP_MS || rise <= 0) return null;
  const fullAt = last.readAtUtcMs + ((100 - last.usedPercent) / rise) * span;
  if (last.resetsAtUtcMs !== null && last.resetsAtUtcMs <= fullAt) return null;
  return fullAt > nowUtcMs ? fullAt - nowUtcMs : null;
}

/** `25 min`, `2 h`, `3 days`: a projection is not exact to the minute. */
function roughSpan(ms: number, say: PlanText): string {
  const minutes = ms / 60_000;
  if (minutes < 57.5) return say('roughMinutes', { m: minutes < 10 ? Math.max(1, Math.round(minutes)) : Math.round(minutes / 5) * 5 });
  const hours = minutes / 60;
  return hours < 47.5 ? say('roughHours', { h: Math.round(hours) }) : say('roughDays', { d: Math.round(hours / 24) });
}

/** "At the last hour's pace: full in about 2 h" for `w`, or `null` when `timeToFull` gives no time. */
export function paceNote(kept: readonly ShareReading[], w: PlanWindowState, nowUtcMs: number, say: PlanText = PLAN_TEXT_EN): string | null {
  const ms = timeToFull(kept, w, nowUtcMs);
  return ms === null ? null : say('paceFull', { span: roughSpan(ms, say) });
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
