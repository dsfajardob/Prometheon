import { useEffect } from 'react';
import type { ReactElement } from 'react';
import { levelTone, tightestWindow, windowShare } from '@prometheon/contracts';
import { useAgentRosterStore, useNavigationStore, usePlanMeterStore, useRunTelemetryStore } from '@prometheon/domain';
import type { PlanMeterClient } from '@prometheon/domain';
import { TONE_FILL } from './PlansPage';

/**
 * One thin bar per CLI that printed a plan window, at the bottom of the sidebar; a click opens
 * Plans. Read when the sidebar mounts and again whenever a run stops running: no timer of its own.
 */
export function PlanMeterStrip(props: { readonly client: PlanMeterClient | null; readonly compact: boolean }): ReactElement | null {
  const { client, compact } = props;
  const overview = usePlanMeterStore((s) => s.overview);
  const harnesses = useAgentRosterStore((s) => s.harnesses);
  const running = useRunTelemetryStore((s) => s.runStatus === 'Running');
  useEffect((): void => { if (client !== null && !running) void usePlanMeterStore.getState().load(client); }, [client, running]);
  const bars = (overview?.clis ?? []).flatMap((cli) => {
    const w = overview === null ? null : tightestWindow(overview.windows, cli.harness_id);
    const share = w === null ? null : windowShare(w);
    if (w === null || share === null) return [];
    const name = harnesses.find((h) => h.descriptor.harness_id === cli.harness_id)?.descriptor.display_name ?? cli.harness_id;
    return [{ id: cli.harness_id, share, tone: levelTone(w.level), text: `${name}: ${w.sample.label}, ${String(Math.round(share))}% used` }];
  });
  if (bars.length === 0) return null;
  return (
    <button
      type="button" data-testid="sidebar-plan-meters" aria-label={`Plans. ${bars.map((b) => b.text).join('; ')}`}
      onClick={(): void => { useNavigationStore.getState().setActivePage('plans'); }}
      className={`flex shrink-0 cursor-pointer flex-col gap-1 rounded-md transition-colors hover:bg-sidebar-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40 ${compact ? 'mx-2 px-1 py-1.5' : 'mx-2 px-2 py-1.5'}`}
    >
      {bars.map((bar) => (
        <span key={bar.id} title={bar.text} data-testid={`sidebar-plan-meter-${bar.id}`} className="block h-1 w-full overflow-hidden rounded-full bg-muted-foreground/15">
          <span className={`block h-full rounded-full ${TONE_FILL[bar.tone]}`} style={{ width: `${String(bar.share)}%` }} />
        </span>
      ))}
    </button>
  );
}
