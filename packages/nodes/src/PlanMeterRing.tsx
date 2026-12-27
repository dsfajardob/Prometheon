import { useContext } from 'react';
import type { ReactElement } from 'react';
import { PlanWindowsContext, planRing, windowShare } from '@prometheon/contracts';
import type { PlanText } from '@prometheon/contracts';
import { useI18n } from '@prometheon/ui';
import { TriangleAlert } from 'lucide-react';

const TONE_TEXT = {
  calm: 'text-muted-foreground',
  amber: 'text-status-warning',
  red: 'text-status-error',
  none: 'text-muted-foreground/70',
} as const;

/**
 * How full the plan of `harnessId` is, on a flow node, drawn like the node's limit ring: quiet
 * under the warning, with its share in amber from it, red with an icon from critical or at a
 * limit, without colour for a stale reading that gave no reset. Nothing when the CLI reported
 * nothing.
 */
export function PlanMeterRing(props: { readonly harnessId: string | null; readonly testId?: string | undefined }): ReactElement | null {
  const { t } = useI18n();
  const say: PlanText = (code, params) => t(`plans.text.${code}`, params);
  const ring = planRing(useContext(PlanWindowsContext), props.harnessId, say);
  if (ring === null) return null;
  const shown = ring.tone === 'amber' || ring.tone === 'red' ? ring.percent : null;
  return (
    <span
      role="img" aria-label={ring.text} title={ring.text} data-tone={ring.tone}
      {...(props.testId !== undefined ? { 'data-testid': props.testId } : {})}
      className={`inline-flex shrink-0 items-center gap-0.5 text-[10px] font-medium leading-none tabular-nums ${TONE_TEXT[ring.tone]}`}
    >
      <svg viewBox="0 0 16 16" aria-hidden="true" className="size-2.5 shrink-0 -rotate-90">
        <circle cx="8" cy="8" r="6" fill="none" stroke="currentColor" strokeOpacity={0.25} strokeWidth={4} />
        <circle cx="8" cy="8" r="6" fill="none" stroke="currentColor" strokeWidth={4} pathLength={100} strokeDasharray={`${String(ring.percent ?? 100)} 100`} />
      </svg>
      {ring.tone === 'red' ? <TriangleAlert className="size-2.5" aria-hidden="true" /> : null}
      {shown === null ? null : `${String(shown)}%`}
    </span>
  );
}

/** One quiet line of the plan windows of `harnessId` as its CLI printed them, a window without a
 *  share reading "not reported"; nothing for a CLI that never printed one, or before they are read. */
export function PlanWindowsLine(props: { readonly harnessId: string; readonly testId?: string | undefined }): ReactElement | null {
  const view = useContext(PlanWindowsContext);
  const own = (view?.windows ?? []).filter((w) => w.harness_id === props.harnessId);
  const { t } = useI18n();
  if (own.length === 0) return null;
  const parts = own.map((w) => {
    const share = windowShare(w);
    return `${w.sample.label} ${share === null ? t('plans.text.notReported') : `${String(Math.round(share))}%`}`;
  });
  return (
    <p {...(props.testId !== undefined ? { 'data-testid': props.testId } : {})} className="truncate text-[11px] tabular-nums text-muted-foreground">
      {t('plans.line', { parts: parts.join(' · ') })}
    </p>
  );
}
