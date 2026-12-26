import { createContext } from 'react';
import type { Context } from 'react';
import type { AgentProfile, FlowNode, PlanWindowLevel, PlanWindowState } from './bindings';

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

/** A share the CLI did not print, or one no longer true after its reset: never a guess. */
export const WINDOW_NOT_REPORTED = 'not reported';

/** `2d 4h`, `3h 05m`, `12m`, `under a minute`. */
export function formatSpan(ms: number): string {
  const minutes = Math.floor(Math.max(0, ms) / 60_000);
  if (minutes < 1) return 'under a minute';
  const [d, h, m] = [Math.floor(minutes / 1440), Math.floor((minutes % 1440) / 60), minutes % 60];
  if (d > 0) return `${String(d)}d ${String(h)}h`;
  if (h > 0) return `${String(h)}h ${String(m).padStart(2, '0')}m`;
  return `${String(m)}m`;
}

/** The share shown for a window: none once it reset or when the CLI printed none. */
export function windowShare(w: PlanWindowState): number | null {
  if (w.reset_since === true || (w.sample.used_percent == null && w.level !== 'exhausted')) return null;
  if (w.level === 'exhausted') return 100;
  return w.sample.used_percent ?? null;
}

/** The words under a window's bar: its reset, how old the reading is, or that it reset since. */
export function windowNotes(w: PlanWindowState, nowUtcMs: number): readonly string[] {
  const notes: string[] = [];
  const resets = w.sample.resets_at_utc_ms;
  if (w.reset_since === true && resets != null) notes.push(`reset ${formatSpan(nowUtcMs - resets)} ago: not known until the CLI runs again`);
  else if (resets != null) notes.push(`resets in ${formatSpan(resets - nowUtcMs)}`);
  if (w.stale === true) notes.push(`read ${formatSpan(nowUtcMs - w.read_at_utc_ms)} ago`);
  return notes;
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

/** The ring a flow node shows for its CLI: the tightest window with a share. */
export interface PlanRing {
  readonly tone: Exclude<MeterTone, 'none'>;
  readonly percent: number;
  readonly label: string;
}

/** Calm below the warning, amber with its number from it, red from critical or at a limit; `null` when
 *  the CLI reported no share. The levels are the daemon's, by the user's thresholds. */
export function planRing(windows: readonly PlanWindowState[] | null, harnessId: string | null): PlanRing | null {
  if (windows === null || harnessId === null) return null;
  const w = tightestWindow(windows, harnessId);
  const share = w === null ? null : windowShare(w);
  if (w === null || share === null) return null;
  const tone = levelTone(w.level);
  if (tone === 'none') return null;
  return { tone, percent: Math.round(share), label: w.sample.label };
}

/** The windows the daemon kept for every CLI, given by the app; `null` until read (or without a daemon). */
export const PlanWindowsContext: Context<readonly PlanWindowState[] | null> = createContext<readonly PlanWindowState[] | null>(null);

/** The CLI a flow node runs on: a bound node names it; an agent node's override or its agent says it. */
export function flowNodeHarnessId(node: FlowNode, agents: readonly AgentProfile[]): string | null {
  if ('Harness' in node.kind) return node.kind.Harness.harness_id ?? null;
  if (!('Agent' in node.kind)) return null;
  const { agent_id: agentId, overrides } = node.kind.Agent;
  const runtime = agents.find((a) => a.id === agentId)?.runtime;
  return node.ui_meta?.override_patch?.provider ?? overrides?.provider ?? (runtime?.runtime_kind === 'cli_harness' ? runtime.provider : null);
}
