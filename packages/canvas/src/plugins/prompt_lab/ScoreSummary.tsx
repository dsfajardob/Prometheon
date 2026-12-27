import type { ReactElement } from 'react';
import type { LabRubric, LabScoreCaution, PromptVariant, VariantScore } from '@prometheon/contracts';
import { SectionHeading, formatNumber, translate, useI18n } from '@prometheon/ui';
import type { Locale } from '@prometheon/ui';
import { labDollars } from './labMoney';
import { labLabelShown } from './labLabels';

export interface ScoreSummaryProps {
  /** `score_experiment`'s rows: one per arm, each kind of evidence its own column (D-089). */
  readonly scores: readonly VariantScore[];
  readonly variants: readonly PromptVariant[];
  readonly rubric: LabRubric | null;
  readonly loading?: boolean | undefined;
  readonly error?: string | null | undefined;
}

/** The caution in words, shown beside the row it concerns. */
export function cautionText(c: LabScoreCaution, locale: Locale): string {
  const n = (v: number): string => formatNumber(v, locale);
  switch (c.kind) {
    case 'few_cases': return translate(locale, 'promptLab.caution.fewCases', { cases: n(c.cases), needed: n(c.needed) });
    case 'judge_disagrees_with_user': return translate(locale, 'promptLab.caution.judgeDisagrees', { disagreed: n(c.disagreed), compared: n(c.compared) });
    default: return c satisfies never;
  }
}

/** A figure, or an em dash whose title says why it is missing. */
function Figure(props: { readonly value: string | null; readonly why: string }): ReactElement {
  return props.value === null ? <span title={props.why} className="text-muted-foreground">—</span> : <>{props.value}</>;
}


/**
 * Each version's evidence side by side, the current version first. It never ranks the rows,
 * highlights one or names a winner: reading the columns is the user's call.
 */
export function ScoreSummary(props: ScoreSummaryProps): ReactElement {
  const { variants, rubric, loading = false, error = null } = props;
  const rows = [...props.scores].sort((a, b) => Number(b.arm.kind === 'baseline') - Number(a.arm.kind === 'baseline'));
  const criteria = rubric?.criteria ?? [];
  const { locale, t } = useI18n();
  const n = (v: number): string => formatNumber(v, locale);
  const fixed = (v: number, digits: number): string => formatNumber(v, locale, { minimumFractionDigits: digits, maximumFractionDigits: digits });
  const usd = (v: number | null | undefined): string | null => (v == null ? null : labDollars(v, locale, 4));
  const noCost = (s: VariantScore): string => t(s.cases === 0 ? 'promptLab.why.noRuns' : 'promptLab.why.noCost');
  const variantLabel = (s: VariantScore): string | undefined => variants.find((v) => s.arm.kind === 'variant' && v.variant_id === s.arm.variant_id)?.label;
  const label = (s: VariantScore): string => {
    if (s.arm.kind === 'baseline') return t('promptLab.currentVersion');
    const saved = variantLabel(s);
    return saved === undefined ? t('promptLab.removedVariant') : labLabelShown(saved, locale);
  };
  const head = [t('promptLab.col.version'), t('promptLab.col.cases'), t('promptLab.col.checks'), t('promptLab.col.rubricMean'), ...criteria.map((c) => c.label || c.criterion_id),
    t('promptLab.col.judge'), t('promptLab.col.marks'), t('promptLab.col.duration'), t('promptLab.col.tokens'), t('promptLab.col.cost'), t('promptLab.col.costPerPass')];
  return (
    <section className="space-y-3">
      <SectionHeading title={t('promptLab.scores')} />
      <p className="text-xs text-muted-foreground">{t('promptLab.scoresHint')}</p>
      {error !== null ? (
        <p role="alert" className="text-sm text-status-error" data-testid="lab-scores-error">{t('promptLab.scoresError', { error })}</p>
      ) : loading && rows.length === 0 ? (
        <p role="status" className="text-sm text-muted-foreground" data-testid="lab-scores-loading">{t('promptLab.scoresLoading')}</p>
      ) : rows.length === 0 ? <p className="text-sm text-muted-foreground">{t('promptLab.noScores')}</p> : (
        <table className="w-full text-left text-sm" data-testid="lab-scores">
          <thead>
            <tr className="text-xs text-muted-foreground">{head.map((h) => <th key={h} className="py-2 pr-3 font-medium">{h}</th>)}</tr>
          </thead>
          <tbody>
            {rows.map((s) => (
              <tr key={s.arm.kind === 'baseline' ? 'current' : s.arm.variant_id} className="border-t border-border align-top tabular-nums" data-testid="lab-score-row">
                <td className="py-2 pr-3">
                  <span className="font-medium">{label(s)}</span>
                  {s.cautions.map((c) => <p key={c.kind} className="text-xs text-status-warning" data-testid="lab-score-caution">{cautionText(c, locale)}</p>)}
                </td>
                <td className="py-2 pr-3">{n(s.cases)}</td>
                <td className="py-2 pr-3"><Figure value={s.checks_run === 0 ? null : t('promptLab.nOfM', { n: n(s.checks_passed), m: n(s.checks_run) })} why={t('promptLab.why.noChecks')} /></td>
                <td className="py-2 pr-3"><Figure value={s.rubric_mean == null ? null : `${fixed(s.rubric_mean, 2)} / 5`} why={t('promptLab.why.noRubric')} /></td>
                {criteria.map((c) => {
                  const m = s.rubric_criteria.find((x) => x.criterion_id === c.criterion_id);
                  const failed = m !== undefined && m.failed_must_pass > 0 ? t('promptLab.failedSuffix', { n: n(m.failed_must_pass) }) : '';
                  return <td key={c.criterion_id} className="py-2 pr-3"><Figure value={m?.mean == null ? null : `${fixed(m.mean, 2)} (${t('promptLab.scored', { n: n(m.scored) })}${failed})`} why={t('promptLab.why.noCriterion')} /></td>;
                })}
                <td className="py-2 pr-3"><Figure value={s.judge_wins + s.judge_losses + s.judge_ties === 0 ? null : `${n(s.judge_wins)} / ${n(s.judge_losses)} / ${n(s.judge_ties)}`} why={t('promptLab.why.noJudge')} /></td>
                <td className="py-2 pr-3"><Figure value={s.marks_good + s.marks_bad === 0 ? null : `${n(s.marks_good)} / ${n(s.marks_bad)}`} why={t('promptLab.why.noMarks')} /></td>
                <td className="py-2 pr-3"><Figure value={s.mean_duration_ms == null ? null : `${fixed(s.mean_duration_ms / 1000, 1)} s`} why={t('promptLab.why.noRuns')} /></td>
                <td className="py-2 pr-3"><Figure value={s.tokens.input_tokens === 0 && s.tokens.output_tokens === 0 ? null : `${n(s.tokens.input_tokens)} / ${n(s.tokens.output_tokens)}`} why={t('promptLab.why.noTokens')} /></td>
                <td className="py-2 pr-3"><Figure value={usd(s.estimated_cost_usd)} why={noCost(s)} /></td>
                <td className="py-2 pr-3"><Figure value={usd(s.cost_per_passing_output_usd)} why={s.cases === 0 ? noCost(s) : t('promptLab.why.noPassing')} /></td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
    </section>
  );
}
