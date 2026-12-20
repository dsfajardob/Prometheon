import type { ReactElement } from 'react';
import type { LabRubric, LabScoreCaution, PromptVariant, VariantScore } from '@prometheon/contracts';
import { SectionHeading } from '@prometheon/ui';

export interface ScoreSummaryProps {
  /** `score_experiment`'s rows: one per arm, each kind of evidence its own column (D-089). */
  readonly scores: readonly VariantScore[];
  readonly variants: readonly PromptVariant[];
  readonly rubric: LabRubric | null;
  readonly loading?: boolean | undefined;
  readonly error?: string | null | undefined;
}

/** The caution in words, shown beside the row it concerns. */
export function cautionText(c: LabScoreCaution): string {
  switch (c.kind) {
    case 'few_cases': return `Only ${String(c.cases)} of the ${String(c.needed)} cases needed finished: too few to trust yet.`;
    case 'judge_disagrees_with_user': return `The judge disagrees with your marks on ${String(c.disagreed)} of ${String(c.compared)} cases.`;
    default: return c satisfies never;
  }
}

/** A figure, or an em dash whose title says why it is missing. */
function Figure(props: { readonly value: string | null; readonly why: string }): ReactElement {
  return props.value === null ? <span title={props.why} className="text-muted-foreground">—</span> : <>{props.value}</>;
}

const usd = (v: number | null | undefined): string | null => (v == null ? null : `$${v.toFixed(4)}`);
const noCost = (s: VariantScore): string => (s.cases === 0 ? 'No runs finished yet' : 'Usage or a catalog price is missing for a run');

/**
 * Each version's evidence side by side, the current version first. It never ranks the rows,
 * highlights one or names a winner: reading the columns is the user's call.
 */
export function ScoreSummary(props: ScoreSummaryProps): ReactElement {
  const { variants, rubric, loading = false, error = null } = props;
  const rows = [...props.scores].sort((a, b) => Number(b.arm.kind === 'baseline') - Number(a.arm.kind === 'baseline'));
  const criteria = rubric?.criteria ?? [];
  const label = (s: VariantScore): string => (s.arm.kind === 'baseline' ? 'Current version'
    : variants.find((v) => s.arm.kind === 'variant' && v.variant_id === s.arm.variant_id)?.label ?? 'A removed variant');
  const head = ['Version', 'Cases', 'Checks passed', 'Rubric mean', ...criteria.map((c) => c.label || c.criterion_id),
    'Judge won / lost / tied', 'Your marks good / bad', 'Mean duration', 'Tokens in / out', 'Estimated cost', 'Cost per passing output'];
  return (
    <section className="space-y-3">
      <SectionHeading title="Scores" />
      <p className="text-xs text-muted-foreground">Each kind of evidence is its own column; none is blended into one number. To score by judge, use Ask the judge: it shows the runs it adds before it starts.</p>
      {error !== null ? (
        <p role="alert" className="text-sm text-status-error" data-testid="lab-scores-error">{`Could not load scores: ${error}`}</p>
      ) : loading && rows.length === 0 ? (
        <p role="status" className="text-sm text-muted-foreground" data-testid="lab-scores-loading">Loading scores…</p>
      ) : rows.length === 0 ? <p className="text-sm text-muted-foreground">No scores yet: run the experiment first.</p> : (
        <table className="w-full text-left text-sm" data-testid="lab-scores">
          <thead>
            <tr className="text-xs text-muted-foreground">{head.map((h) => <th key={h} className="py-2 pr-3 font-medium">{h}</th>)}</tr>
          </thead>
          <tbody>
            {rows.map((s) => (
              <tr key={s.arm.kind === 'baseline' ? 'current' : s.arm.variant_id} className="border-t border-border align-top tabular-nums" data-testid="lab-score-row">
                <td className="py-2 pr-3">
                  <span className="font-medium">{label(s)}</span>
                  {s.cautions.map((c) => <p key={c.kind} className="text-xs text-status-warning" data-testid="lab-score-caution">{cautionText(c)}</p>)}
                </td>
                <td className="py-2 pr-3">{s.cases}</td>
                <td className="py-2 pr-3"><Figure value={s.checks_run === 0 ? null : `${String(s.checks_passed)} of ${String(s.checks_run)}`} why="No finished run has an output check" /></td>
                <td className="py-2 pr-3"><Figure value={s.rubric_mean == null ? null : `${s.rubric_mean.toFixed(2)} / 5`} why="No judge scored the rubric yet" /></td>
                {criteria.map((c) => {
                  const m = s.rubric_criteria.find((x) => x.criterion_id === c.criterion_id);
                  const failed = m !== undefined && m.failed_must_pass > 0 ? `, ${String(m.failed_must_pass)} failed` : '';
                  return <td key={c.criterion_id} className="py-2 pr-3"><Figure value={m?.mean == null ? null : `${m.mean.toFixed(2)} (${String(m.scored)} scored${failed})`} why="No judge scored this criterion yet" /></td>;
                })}
                <td className="py-2 pr-3"><Figure value={s.judge_wins + s.judge_losses + s.judge_ties === 0 ? null : `${String(s.judge_wins)} / ${String(s.judge_losses)} / ${String(s.judge_ties)}`} why="No judge compared this version yet" /></td>
                <td className="py-2 pr-3"><Figure value={s.marks_good + s.marks_bad === 0 ? null : `${String(s.marks_good)} / ${String(s.marks_bad)}`} why="No outputs marked yet" /></td>
                <td className="py-2 pr-3"><Figure value={s.mean_duration_ms == null ? null : `${(s.mean_duration_ms / 1000).toFixed(1)} s`} why="No runs finished yet" /></td>
                <td className="py-2 pr-3"><Figure value={s.tokens.input_tokens === 0 && s.tokens.output_tokens === 0 ? null : `${s.tokens.input_tokens.toLocaleString()} / ${s.tokens.output_tokens.toLocaleString()}`} why="No token usage recorded yet" /></td>
                <td className="py-2 pr-3"><Figure value={usd(s.estimated_cost_usd)} why={noCost(s)} /></td>
                <td className="py-2 pr-3"><Figure value={usd(s.cost_per_passing_output_usd)} why={s.cases === 0 ? noCost(s) : 'No passing output, or usage is missing'} /></td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
    </section>
  );
}
