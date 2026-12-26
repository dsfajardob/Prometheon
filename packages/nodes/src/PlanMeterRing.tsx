import { useContext } from 'react';
import type { ReactElement } from 'react';
import { PlanWindowsContext, WINDOW_NOT_REPORTED, planRing, windowShare } from '@prometheon/contracts';
import { TriangleAlert } from 'lucide-react';

const TONE_TEXT = {
  calm: 'text-muted-foreground',
  amber: 'text-status-warning',
  red: 'text-status-error',
} as const;

/**
 * How full the plan of `harnessId` is, on a flow node, drawn like the node's limit ring: quiet
 * under the warning, with its share in amber from it, red with an icon from critical (the
 * daemon's levels, by the user's thresholds). Nothing at all when the CLI reported no share.
 */
export function PlanMeterRing(props: { readonly harnessId: string | null; readonly testId?: string | undefined }): ReactElement | null {
  const ring = planRing(useContext(PlanWindowsContext), props.harnessId);
  if (ring === null) return null;
  const text = `Plan, ${ring.label} window: ${String(ring.percent)}% used`;
  return (
    <span
      role="img" aria-label={text} title={text} data-tone={ring.tone}
      {...(props.testId !== undefined ? { 'data-testid': props.testId } : {})}
      className={`inline-flex shrink-0 items-center gap-0.5 text-[10px] font-medium leading-none tabular-nums ${TONE_TEXT[ring.tone]}`}
    >
      <svg viewBox="0 0 16 16" aria-hidden="true" className="size-2.5 shrink-0 -rotate-90">
        <circle cx="8" cy="8" r="6" fill="none" stroke="currentColor" strokeOpacity={0.25} strokeWidth={4} />
        <circle cx="8" cy="8" r="6" fill="none" stroke="currentColor" strokeWidth={4} pathLength={100} strokeDasharray={`${String(ring.percent)} 100`} />
      </svg>
      {ring.tone === 'red' ? <TriangleAlert className="size-2.5" aria-hidden="true" /> : null}
      {ring.tone === 'calm' ? null : `${String(ring.percent)}%`}
    </span>
  );
}

/** One quiet line of the plan windows of `harnessId` as its CLI printed them, or "not reported";
 *  nothing before the windows are read (no default is ever made up). */
export function PlanWindowsLine(props: { readonly harnessId: string; readonly testId?: string | undefined }): ReactElement | null {
  const windows = useContext(PlanWindowsContext);
  if (windows === null) return null;
  const own = windows.filter((w) => w.harness_id === props.harnessId);
  const parts = own.map((w) => {
    const share = windowShare(w);
    return `${w.sample.label} ${share === null ? WINDOW_NOT_REPORTED : `${String(Math.round(share))}%`}`;
  });
  return (
    <p {...(props.testId !== undefined ? { 'data-testid': props.testId } : {})} className="truncate text-[11px] tabular-nums text-muted-foreground">
      {parts.length === 0 ? `Plan windows: ${WINDOW_NOT_REPORTED}` : `Plan: ${parts.join(' · ')}`}
    </p>
  );
}
