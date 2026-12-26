import type {
  DashboardChartMetric, DashboardCut, DashboardLevel, DashboardQueryParams, DashboardTimePreset,
} from '@prometheon/contracts';

/**
 * The Dashboard's place and filters as the page's address holds them (EPC-013 CONSUMPTION): a
 * link to it opens the same view. Defaults are left out of the address.
 */
const LEVELS: readonly DashboardLevel[] = ['all', 'project', 'folder', 'session'];
const PRESETS: readonly DashboardTimePreset[] = ['today', 'last7_days', 'last30_days', 'last90_days', 'this_month', 'last_month', 'all_time', 'custom'];
const CUTS: readonly DashboardCut[] = ['agent', 'model', 'cli', 'flow'];
const METRICS: readonly DashboardChartMetric[] = ['tokens', 'billed_usd', 'api_equivalent_usd', 'sessions'];
const TEXT_KEYS = ['project_id', 'folder_id', 'session_id', 'from_day', 'to_day', 'harness_id', 'model', 'flow_id', 'agent_id', 'trigger_id', 'sort'] as const;
/** The address keys the Dashboard owns; others (the page's own) are kept as they are. */
const OWNED: readonly string[] = ['level', 'preset', 'cut', 'metric', 'ascending', ...TEXT_KEYS];

function oneOf<T extends string>(raw: string | null, allowed: readonly T[]): T | undefined {
  return allowed.find((value) => value === raw);
}

/** The Dashboard's place and filters read from an address's query (`?level=project&…`). */
export function readDashboardState(search: string): DashboardQueryParams {
  const q = new URLSearchParams(search);
  const state: DashboardQueryParams = {
    level: oneOf(q.get('level'), LEVELS) ?? 'all',
    preset: oneOf(q.get('preset'), PRESETS) ?? 'last30_days',
    metric: oneOf(q.get('metric'), METRICS) ?? 'tokens',
    ascending: q.get('ascending') === 'true',
  };
  const cut = oneOf(q.get('cut'), CUTS);
  if (cut !== undefined) state.cut = cut;
  for (const key of TEXT_KEYS) {
    const value = q.get(key)?.trim();
    if (value) state[key] = value;
  }
  return state;
}

/** The query for `state`: its set fields only, defaults left out, in a fixed order. */
export function consumptionQuery(state: DashboardQueryParams): string {
  const q = new URLSearchParams();
  if (state.level !== undefined && state.level !== 'all') q.set('level', state.level);
  if (state.preset !== undefined && state.preset !== 'last30_days') q.set('preset', state.preset);
  if (state.metric !== undefined && state.metric !== 'tokens') q.set('metric', state.metric);
  if (state.cut != null) q.set('cut', state.cut);
  if (state.ascending === true) q.set('ascending', 'true');
  for (const key of TEXT_KEYS) {
    const value = state[key];
    if (value != null && value !== '') q.set(key, value);
  }
  const text = q.toString();
  return text === '' ? '' : `?${text}`;
}

/** Writes `state` into the page's address without a new history entry, keeping its other keys. */
export function writeDashboardState(state: DashboardQueryParams): void {
  if (typeof window === 'undefined') return;
  try {
    const url = new URL(window.location.href);
    for (const key of OWNED) url.searchParams.delete(key);
    for (const [key, value] of new URLSearchParams(consumptionQuery(state))) url.searchParams.set(key, value);
    window.history.replaceState(window.history.state, '', url);
  } catch {
    // An address that cannot change keeps the view in the page only.
  }
}

/** Calls `onChange` with the address's state when the browser goes back or forward; returns the unsubscribe. */
export function watchDashboardState(onChange: (state: DashboardQueryParams) => void): () => void {
  if (typeof window === 'undefined') return () => undefined;
  const listener = (): void => { onChange(readDashboardState(window.location.search)); };
  window.addEventListener('popstate', listener);
  return () => { window.removeEventListener('popstate', listener); };
}
