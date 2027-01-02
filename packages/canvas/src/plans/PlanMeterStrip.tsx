import { useContext, useEffect, useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import { PlanWindowsContext, planMeterView, tightestWindow, uncolouredNote, windowShare, windowTone } from '@prometheon/contracts';
import type { PlanMeterView, PlanText } from '@prometheon/contracts';
import { part, useI18n } from '@prometheon/ui';
import { useAgentRosterStore, useNavigationStore, usePlanMeterStore, useSessionStore } from '@prometheon/domain';
import type { PlanMeterClient } from '@prometheon/domain';
import { TONE_FILL } from './planToneFill';

/** The one clock of the plan meter: once a minute, the windows are weighed again (a reset
 *  passes, a reading turns stale, a limit ends) without reading anything. It runs only while
 *  there is something to weigh: a window, or a CLI at its limit. */
const PLAN_CLOCK_MS = 60_000;

/** The windows the app shows everywhere, at its minute clock; `null` until read. */
export function usePlanMeterView(): PlanMeterView | null {
  const overview = usePlanMeterStore((s) => s.overview);
  const [now, setNow] = useState<number>(() => Date.now());
  const weighed = overview !== null
    && (overview.windows.length > 0 || (overview.clis ?? []).some((c) => c.at_limit_until_utc_ms != null));
  // A new overview is weighed at the time it arrives, not at the last tick (or when the app
  // started, after a time with nothing to weigh).
  useEffect(() => usePlanMeterStore.subscribe((state, previous) => {
    if (state.overview !== previous.overview) setNow(Date.now());
  }), []);
  useEffect(() => {
    if (!weighed) return undefined;
    const tick = setInterval((): void => { setNow(Date.now()); }, PLAN_CLOCK_MS);
    return (): void => { clearInterval(tick); };
  }, [weighed]);
  return useMemo(() => (overview === null ? null : planMeterView(overview, now)), [overview, now]);
}

/**
 * One thin bar per CLI that printed a plan window, at the bottom of the sidebar; a click opens
 * Plans. Read when the sidebar mounts and again when the daemon says readings or a hit were
 * saved (the global socket): no timer of its own.
 */
export function PlanMeterStrip(props: { readonly client: PlanMeterClient | null; readonly compact: boolean }): ReactElement | null {
  const { client, compact } = props;
  const stream = useSessionStore((s) => s.eventStreamClient);
  const overview = usePlanMeterStore((s) => s.overview);
  const provided = useContext(PlanWindowsContext);
  const harnesses = useAgentRosterStore((s) => s.harnesses);
  // Outside the app (no clock above it), the time it was first drawn.
  const [drawnAt] = useState<number>(() => Date.now());
  useEffect(() => (client === null ? undefined : usePlanMeterStore.getState().watch(client, stream)), [client, stream]);
  const view = provided ?? (overview === null ? null : planMeterView(overview, drawnAt));
  const { t } = useI18n();
  const say: PlanText = (code, params) => t(`plans.text.${code}`, params);
  const bars = (overview?.clis ?? []).flatMap((cli) => {
    const w = view === null ? null : tightestWindow(view.windows, cli.harness_id);
    const share = w === null ? null : windowShare(w);
    if (w === null || share === null || view === null) return [];
    const name = harnesses.find((h) => h.descriptor.harness_id === cli.harness_id)?.descriptor.display_name ?? cli.harness_id;
    const note = uncolouredNote(w, view.nowUtcMs, say);
    const text = t(note === null ? 'plans.meter' : 'plans.meterNote', { name, label: w.sample.label, percent: Math.round(share), note: note ?? '' });
    return [{ id: cli.harness_id, share, tone: windowTone(w), text }];
  });
  if (bars.length === 0) return null;
  return (
    <button
      {...part('nav-item', { variant: 'sidebar' })}
      type="button" data-testid="sidebar-plan-meters" aria-label={`${t('shell.page.plans')}. ${bars.map((b) => b.text).join('; ')}`}
      onClick={(): void => { useNavigationStore.getState().setActivePage('plans'); }}
      className={`flex min-h-6 shrink-0 cursor-pointer flex-col justify-center gap-1 rounded-md transition-colors hover:bg-sidebar-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50 ${compact ? 'mx-2 px-1 py-1.5' : 'mx-2 px-2 py-1.5'}`}
    >
      {bars.map((bar) => (
        <span key={bar.id} title={bar.text} data-testid={`sidebar-plan-meter-${bar.id}`} data-tone={bar.tone} className="block h-1 w-full overflow-hidden rounded-full bg-muted-foreground/15">
          <span className={`block h-full rounded-full ${TONE_FILL[bar.tone]}`} style={{ width: `${String(bar.share)}%` }} />
        </span>
      ))}
    </button>
  );
}
