import { useContext, useEffect, useState } from 'react';
import type { ReactElement } from 'react';
import {
  PlanWindowsContext,
  WINDOW_NOT_REPORTED,
  tightestWindow,
  windowShare,
} from '@prometheon/contracts';
import type { AppetiteChoice, PreRunEstimateResponse } from '@prometheon/contracts';
import { useAgentRosterStore } from '@prometheon/domain';
import type { EstimateApiClient } from '@prometheon/domain';
import { ToggleGroup, ToggleGroupItem, useI18n } from '@prometheon/ui';
import { EstimateRanges } from '../EstimateRanges';
import { APPETITE_SIZES, appetiteLabel, appetiteMinutes, formatAppetiteMinutes } from '../estimateFormat';
import { LABEL_CLASS } from './newSessionHelpers';

/** Four `text-xs` lines (1rem each) with their 0.125rem gaps. */
const ESTIMATE_BLOCK_CLASS = 'min-h-17.5 space-y-0.5';

/**
 * The plans of the session's CLIs before it starts: each CLI's tightest window as it printed it,
 * or "not reported" for one that printed windows without a share now. A CLI that never printed a
 * window is left out; nothing before the windows are read.
 */
export function PlanPreviewLine(props: { readonly harnessIds: readonly string[] }): ReactElement | null {
  const windows = useContext(PlanWindowsContext)?.windows ?? [];
  const harnesses = useAgentRosterStore((s) => s.harnesses);
  const parts = props.harnessIds.flatMap((id) => {
    if (!windows.some((w) => w.harness_id === id)) return [];
    const name = harnesses.find((h) => h.descriptor.harness_id === id)?.descriptor.display_name ?? id;
    const w = tightestWindow(windows, id);
    const share = w === null ? null : windowShare(w);
    return [w === null || share === null ? `${name} ${WINDOW_NOT_REPORTED}` : `${name} ${w.sample.label} ${String(Math.round(share))}% used`];
  });
  if (parts.length === 0) return null;
  return (
    <span data-testid="new-session-plan-preview" className="text-2xs tabular-nums text-muted-foreground">
      {`Plans: ${parts.join(' · ')}`}
    </span>
  );
}

export type PreRunRead = PreRunEstimateResponse | 'loading' | 'failed';

/**
 * The pre-run estimate of `flowId` for `projectId`, read once per pair; null when there is
 * nothing to read (no client, no flow or no project).
 */
export function usePreRunEstimate(client: EstimateApiClient | undefined, flowId: string | null, projectId: string | null): PreRunRead | null {
  const key = client !== undefined && flowId !== null && projectId !== null ? `${flowId}:${projectId}` : null;
  const [loaded, setLoaded] = useState<{ readonly key: string; readonly read: PreRunEstimateResponse | 'failed' } | null>(null);
  useEffect(() => {
    if (key === null || client === undefined || flowId === null || projectId === null) return undefined;
    let live = true;
    void client.preRun(flowId, projectId).then((res) => { if (live) setLoaded({ key, read: res }); }, () => { if (live) setLoaded({ key, read: 'failed' }); });
    return () => { live = false; };
  }, [key, client, flowId, projectId]);
  if (key === null) return null;
  return loaded?.key === key ? loaded.read : 'loading';
}

/**
 * The size a session is held to: Auto first and chosen by default, then Small, Medium and Large
 * with the minutes of the flow's own policy from the pre-run read. Their width is held while the
 * read is out, so nothing moves when the minutes arrive.
 */
export function AppetiteChoiceField(props: { readonly value: AppetiteChoice; readonly onChange: (next: AppetiteChoice) => void; readonly preRun: PreRunRead | null }): ReactElement {
  const { value, onChange, preRun } = props;
  const policy = typeof preRun === 'object' && preRun !== null ? preRun.appetite_policy ?? null : null;
  const { t: tr } = useI18n();
  return (
    <div>
      <span className={`block ${LABEL_CLASS}`}>{tr('newSession.appetite')}</span>
      <ToggleGroup
        value={value}
        onValueChange={(next) => { onChange(next === 'small' || next === 'medium' || next === 'large' ? next : 'auto'); }}
        ariaLabel={tr('newSession.appetite')}
        testId="new-session-appetite"
        className="mt-1 flex w-fit"
      >
        <ToggleGroupItem value="auto" testId="new-session-appetite-auto">{tr('newSession.appetiteAuto')}</ToggleGroupItem>
        {APPETITE_SIZES.map((size) => (
          <ToggleGroupItem key={size} value={size} testId={`new-session-appetite-${size}`}>
            {appetiteLabel(size)}
            <span className="ml-1.5 inline-block min-w-12 text-left tabular-nums text-muted-foreground">
              {policy !== null ? formatAppetiteMinutes(appetiteMinutes(policy, size)) : ''}
            </span>
          </ToggleGroupItem>
        ))}
      </ToggleGroup>
    </div>
  );
}

/**
 * The S, M and L ranges of the chosen flow before a session starts, and that its cards are known
 * after Planning. Their lines' height is held while the read is out, so the dialog does not
 * shift; a failed read, and a flow with no sizes (it never has cards), show nothing.
 */
export function PreRunEstimate(props: { readonly answer: PreRunRead }): ReactElement | null {
  const { answer } = props;
  const { t: tr } = useI18n();
  if (answer === 'failed') return null;
  if (answer === 'loading') return <div data-testid="new-session-estimate-loading" aria-busy="true" className={ESTIMATE_BLOCK_CLASS} />;
  if (answer.sizes.length === 0) return null;
  return (
    <div data-testid="new-session-estimate" className={ESTIMATE_BLOCK_CLASS}>
      {answer.sizes.map((e) => (
        <p key={e.size} className="text-xs">
          <span className="mr-2 font-medium text-muted-foreground">{e.size}</span>
          <EstimateRanges estimate={e} />
        </p>
      ))}
      <p className="text-xs text-muted-foreground">{tr('newSession.cardsAfterPlanning')}</p>
    </div>
  );
}
