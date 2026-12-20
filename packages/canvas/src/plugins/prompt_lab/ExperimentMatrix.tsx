import { Fragment, useState } from 'react';
import type { ReactElement } from 'react';
import type { AgentId, LabArm, LabCell, LabExperimentView, LabMarkKind, LabRunRef, RunId } from '@prometheon/contracts';
import { Badge, Button } from '@prometheon/ui';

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

function statusText(cell: LabCell): string {
  const s = cell.status;
  switch (s.kind) {
    case 'queued': return 'Queued';
    case 'running': return 'Running';
    case 'succeeded': return 'Done';
    case 'failed': return 'Run failed';
    case 'skipped': return s.reason.kind === 'limit' ? `Skipped: ${s.reason.limit.replace('_', ' ')} limit` : 'Stopped';
    default: return s satisfies never;
  }
}

function Cell(props: { readonly cell: LabCell | undefined; readonly mark: LabMarkKind | undefined; readonly cellRef: LabRunRef } & Omit<ExperimentMatrixProps, 'view' | 'agentName' | 'onAdopt'>): ReactElement {
  const { cell, mark, cellRef, disabled, onMark, readOutput } = props;
  // Kept with the run it was read from: a cell that runs again shows no earlier output.
  const [loaded, setLoaded] = useState<{ readonly runId: RunId; readonly text: string } | null>(null);
  const key = `${cellRef.case_id}-${armKey(cellRef.arm)}`;
  if (cell === undefined) return <span className="text-xs text-muted-foreground">Not run</span>;
  const check = cell.output_check == null ? null : !cell.output_check.findings.some((f) => f.severity === 'error');
  const runId = cell.run_id ?? null;
  const output = loaded !== null && loaded.runId === runId ? loaded.text : null;
  const tokens = cell.usage == null ? null : cell.usage.input_tokens + cell.usage.output_tokens;
  return (
    <div className="space-y-1.5" data-testid={`lab-cell-${key}`}>
      <div className="flex flex-wrap items-center gap-1.5 text-xs">
        <span>{statusText(cell)}</span>
        {check !== null ? <Badge tone={check ? 'success' : 'danger'}>{check ? 'Check passed' : 'Check failed'}</Badge> : null}
      </div>
      <p className="text-xs text-muted-foreground tabular-nums" data-testid={`lab-metrics-${key}`}>
        {cell.duration_ms == null ? '–' : `${(cell.duration_ms / 1000).toFixed(1)} s`}
        {' · '}{tokens === null ? '–' : `${tokens.toLocaleString()} tokens`}
        {' · '}{cell.estimated_cost_usd == null ? 'cost unknown' : `$${cell.estimated_cost_usd.toFixed(4)} est.`}
      </p>
      <div className="flex items-center gap-1">
        {runId !== null ? (
          <Button size="xs" variant="ghost" testId={`lab-output-${key}`} onClick={(): void => {
            if (output !== null) { setLoaded(null); return; }
            readOutput(runId).then((text) => { setLoaded({ runId, text }); }, (e: unknown) => {
              setLoaded({ runId, text: e instanceof Error ? e.message : 'The output could not be read.' });
            });
          }}>{output === null ? 'Output' : 'Hide output'}</Button>
        ) : null}
        {(['good', 'bad'] as const).map((m) => (
          <Button key={m} size="xs" variant={mark === m ? 'secondary' : 'ghost'} ariaPressed={mark === m} disabled={disabled}
            testId={`lab-mark-${m}-${key}`} onClick={(): void => { onMark(cellRef, m); }}>{m === 'good' ? 'Good' : 'Bad'}</Button>
        ))}
      </div>
      {output !== null ? <pre className="max-h-48 overflow-auto whitespace-pre-wrap rounded-md bg-muted/50 p-2 text-xs">{output.length > 0 ? output : 'No text output.'}</pre> : null}
    </div>
  );
}

/** The current version first, then each variant; one row per case, the judge's verdicts under it. */
export function ExperimentMatrix(props: ExperimentMatrixProps): ReactElement {
  const { view, agentName, onAdopt, ...rest } = props;
  const { experiment: exp, cells, marks, verdicts } = view;
  const arms: { readonly arm: LabArm; readonly label: string }[] = [
    { arm: { kind: 'baseline' }, label: 'Current version' },
    ...exp.variants.map((v) => ({ arm: { kind: 'variant', variant_id: v.variant_id } satisfies LabArm, label: v.label })),
  ];
  const armLabel = (arm: LabArm): string => arms.find((a) => sameArm(a.arm, arm))?.label ?? 'A removed variant';
  if (exp.cases.length === 0) return <p className="text-sm text-muted-foreground">Add a case to fill the matrix.</p>;
  return (
    <table className="w-full table-fixed text-left text-sm" data-testid="lab-matrix">
      <thead>
        <tr className="text-xs text-muted-foreground">
          <th className="w-40 py-2 font-medium">Case</th>
          {arms.map((a) => (
            <th key={armKey(a.arm)} className="py-2 font-medium">
              <span data-testid="lab-matrix-column">{a.label}</span>
              {a.arm.kind === 'variant' ? (
                <Button size="xs" variant="ghost" className="ml-1" disabled={rest.disabled} testId={`lab-adopt-${a.arm.variant_id}`}
                  onClick={(): void => { if (a.arm.kind === 'variant') onAdopt(a.arm.variant_id); }}>Use this variant</Button>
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
                <td className="py-2 pr-2">{c.label}</td>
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
                        <span className="font-medium">The judge&apos;s verdict</span>{' '}
                        <span className={unknownJudge ? 'font-mono text-muted-foreground' : 'text-muted-foreground'}>{judgeLabel}</span>{': '}
                        {v.outcome.kind === 'winner' ? `${armLabel(v.outcome.arm)} is better` : v.outcome.kind === 'tie' ? 'a tie' : `no verdict (${v.outcome.reason})`}
                        {` (${armLabel(v.compared[0])} against ${armLabel(v.compared[1])})`}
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
