import { Fragment, useState } from 'react';
import type { ReactElement } from 'react';
import type { AgentId, LabArm, LabCell, LabExperimentView, LabLimitKind, LabMarkKind, LabRunRef, RunId } from '@prometheon/contracts';
import { Badge, Button, formatNumber, getLocale, translate, useI18n } from '@prometheon/ui';
import type { MessageKey, UseI18nResult } from '@prometheon/ui';
import { labDollars } from './labMoney';
import { labLabelShown } from './labLabels';

export const sameArm = (a: LabArm, b: LabArm): boolean =>
  a.kind === b.kind && (a.kind === 'baseline' || (b.kind === 'variant' && a.variant_id === b.variant_id));
export const sameRef = (a: LabRunRef, b: LabRunRef): boolean => a.case_id === b.case_id && sameArm(a.arm, b.arm);
const armKey = (arm: LabArm): string => (arm.kind === 'baseline' ? 'current' : arm.variant_id);

export interface ExperimentMatrixProps {
  readonly view: LabExperimentView;
  /** True while the experiment runs: marks wait for its end. */
  readonly disabled: boolean;
  readonly onMark: (cell: LabRunRef, mark: LabMarkKind) => void;
  readonly readOutput: (runId: RunId) => Promise<string>;
  /** The name an agent is shown by (the judge's, under a verdict). */
  readonly agentName: (agentId: AgentId) => string;
  /** Use this variant: saves its text as the prompt's new version. */
  readonly onAdopt: (variantId: string) => void;
}

const limitKey = (kind: LabLimitKind): MessageKey => `promptLab.limit.${kind}`;

function statusText(cell: LabCell, t: UseI18nResult['t']): string {
  const s = cell.status;
  switch (s.kind) {
    case 'queued': return t('promptLab.status.queued');
    case 'running': return t('promptLab.status.running');
    case 'succeeded': return t('promptLab.status.done');
    case 'failed': return t('promptLab.status.failed');
    case 'skipped': return s.reason.kind === 'limit' ? t('promptLab.status.skipped', { limit: t(limitKey(s.reason.limit)) }) : t('promptLab.status.stopped');
    default: return s satisfies never;
  }
}

function Cell(props: { readonly cell: LabCell | undefined; readonly mark: LabMarkKind | undefined; readonly cellRef: LabRunRef } & Omit<ExperimentMatrixProps, 'view' | 'agentName' | 'onAdopt'>): ReactElement {
  const { cell, mark, cellRef, disabled, onMark, readOutput } = props;
  // Kept with the run it was read from: a cell that runs again shows no earlier output.
  const [loaded, setLoaded] = useState<{ readonly runId: RunId; readonly text: string } | null>(null);
  const key = `${cellRef.case_id}-${armKey(cellRef.arm)}`;
  const { locale, t } = useI18n();
  if (cell === undefined) return <span className="text-xs text-muted-foreground">{t('promptLab.notRun')}</span>;
  const check = cell.output_check == null ? null : !cell.output_check.findings.some((f) => f.severity === 'error');
  const runId = cell.run_id ?? null;
  const output = loaded !== null && loaded.runId === runId ? loaded.text : null;
  const tokens = cell.usage == null ? null : cell.usage.input_tokens + cell.usage.output_tokens;
  return (
    <div className="space-y-1.5" data-testid={`lab-cell-${key}`}>
      <div className="flex flex-wrap items-center gap-1.5 text-xs">
        <span>{statusText(cell, t)}</span>
        {check !== null ? <Badge tone={check ? 'success' : 'danger'}>{t(check ? 'promptLab.checkPassed' : 'promptLab.checkFailed')}</Badge> : null}
      </div>
      <p className="text-xs text-muted-foreground tabular-nums" data-testid={`lab-metrics-${key}`}>
        {cell.duration_ms == null ? '–' : `${formatNumber(cell.duration_ms / 1000, locale, { minimumFractionDigits: 1, maximumFractionDigits: 1 })} s`}
        {' · '}{tokens === null ? '–' : t('promptLab.tokens', { n: formatNumber(tokens, locale) })}
        {' · '}{cell.estimated_cost_usd == null ? t('promptLab.costUnknown') : t('promptLab.costEst', { value: labDollars(cell.estimated_cost_usd, locale, 4) })}
      </p>
      <div className="flex items-center gap-1">
        {runId !== null ? (
          <Button size="xs" variant="ghost" testId={`lab-output-${key}`} onClick={(): void => {
            if (output !== null) { setLoaded(null); return; }
            readOutput(runId).then((text) => { setLoaded({ runId, text }); }, (e: unknown) => {
              setLoaded({ runId, text: e instanceof Error ? e.message : translate(getLocale(), 'promptLab.outputReadFailed') });
            });
          }}>{t(output === null ? 'promptLab.output' : 'promptLab.hideOutput')}</Button>
        ) : null}
        {(['good', 'bad'] as const).map((m) => (
          <Button key={m} size="xs" variant={mark === m ? 'secondary' : 'ghost'} ariaPressed={mark === m} disabled={disabled}
            testId={`lab-mark-${m}-${key}`} onClick={(): void => { onMark(cellRef, m); }}>{t(m === 'good' ? 'promptLab.good' : 'promptLab.bad')}</Button>
        ))}
      </div>
      {output !== null ? <pre className="max-h-48 overflow-auto whitespace-pre-wrap rounded-md bg-muted/50 p-2 text-xs">{output.length > 0 ? output : t('promptLab.noTextOutput')}</pre> : null}
    </div>
  );
}

/** The current version first, then each variant; one row per case, the judge's verdicts under it. */
export function ExperimentMatrix(props: ExperimentMatrixProps): ReactElement {
  const { view, agentName, onAdopt, ...rest } = props;
  const { experiment: exp, cells, marks, verdicts } = view;
  const { locale, t } = useI18n();
  const arms: { readonly arm: LabArm; readonly label: string }[] = [
    { arm: { kind: 'baseline' }, label: t('promptLab.currentVersion') },
    ...exp.variants.map((v) => ({ arm: { kind: 'variant', variant_id: v.variant_id } satisfies LabArm, label: labLabelShown(v.label, locale) })),
  ];
  const armLabel = (arm: LabArm): string => arms.find((a) => sameArm(a.arm, arm))?.label ?? t('promptLab.removedVariant');
  if (exp.cases.length === 0) return <p className="text-sm text-muted-foreground">{t('promptLab.matrixEmpty')}</p>;
  return (
    <table className="w-full table-fixed text-left text-sm" data-testid="lab-matrix">
      <thead>
        <tr className="text-xs text-muted-foreground">
          <th className="w-40 py-2 font-medium">{t('promptLab.case')}</th>
          {arms.map((a) => (
            <th key={armKey(a.arm)} className="py-2 font-medium">
              <span data-testid="lab-matrix-column">{a.label}</span>
              {a.arm.kind === 'variant' ? (
                <Button size="xs" variant="ghost" className="ml-1" disabled={rest.disabled} testId={`lab-adopt-${a.arm.variant_id}`}
                  onClick={(): void => { if (a.arm.kind === 'variant') onAdopt(a.arm.variant_id); }}>{t('promptLab.useVariant')}</Button>
              ) : null}
            </th>
          ))}
        </tr>
      </thead>
      <tbody>
        {exp.cases.map((c) => {
          const said = verdicts.filter((v) => v.case_id === c.case_id);
          return (
            <Fragment key={c.case_id}>
              <tr className="border-t border-border align-top">
                <td className="py-2 pr-2">{labLabelShown(c.label, locale)}</td>
                {arms.map((a) => {
                  const ref: LabRunRef = { experiment_id: exp.experiment_id, case_id: c.case_id, arm: a.arm };
                  return (
                    <td key={armKey(a.arm)} className="py-2 pr-2">
                      <Cell cellRef={ref} cell={cells.find((x) => sameRef(x.cell, ref))} mark={marks.find((m) => sameRef(m.cell, ref))?.mark} {...rest} />
                    </td>
                  );
                })}
              </tr>
              {said.length > 0 ? (
                <tr><td colSpan={arms.length + 1} className="pb-3">
                  {said.map((v) => {
                    const judgeLabel = agentName(v.judge_agent_id);
                    const unknownJudge = judgeLabel === v.judge_agent_id;
                    return (
                    <div key={v.judge_run_id} className="space-y-1 rounded-md bg-muted/50 p-2 text-xs" data-testid="lab-verdict">
                      <p>
                        <span className="font-medium">{t('promptLab.verdict')}</span>{' '}
                        <span className={unknownJudge ? 'font-mono text-muted-foreground' : 'text-muted-foreground'}>{judgeLabel}</span>{': '}
                        {v.outcome.kind === 'winner' ? t('promptLab.isBetter', { arm: armLabel(v.outcome.arm) }) : v.outcome.kind === 'tie' ? t('promptLab.tie') : t('promptLab.noVerdict', { reason: v.outcome.reason })}
                        {` (${t('promptLab.against', { a: armLabel(v.compared[0]), b: armLabel(v.compared[1]) })})`}
                      </p>
                      {v.summary.length > 0 ? <p className="text-muted-foreground">{v.summary}</p> : null}
                      {(v.scores ?? []).flatMap((s) => s.criteria.map((k) => (
                        <p key={`${armKey(s.arm)}-${k.criterion}`} className="tabular-nums">
                          {armLabel(s.arm)} · {k.criterion}: {k.score} / {k.out_of} <span className="text-muted-foreground">{k.reason}</span>
                        </p>
                      )))}
                    </div>
                    );
                  })}
                </td></tr>
              ) : null}
            </Fragment>
          );
        })}
      </tbody>
    </table>
  );
}
