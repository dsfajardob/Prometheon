import { useId, useState } from 'react';
import type { ReactElement } from 'react';
import type {
  BigNumberDelta, DashboardChartMetric, DashboardKpi, DashboardResponse, OmittedRunSummary,
} from '@prometheon/contracts';
import { Button, ToggleGroup, ToggleGroupItem, formatNumber, part, translate, useI18n } from '@prometheon/ui';
import type { Locale, MessageKey } from '@prometheon/ui';
import { dollarsIn, moneyFiguresIn, tokensShownIn } from './consumptionWords';

/** What the chart can plot, one at a time: tokens, one money figure (never both together) or sessions. */
export const METRIC_LABEL: Readonly<Record<DashboardChartMetric, MessageKey>> = {
  tokens: 'dashboard.col.tokens',
  billed_usd: 'dashboard.col.billed',
  api_equivalent_usd: 'dashboard.col.apiEquivalent',
  sessions: 'dashboard.col.sessions',
};

export const METRICS: readonly DashboardChartMetric[] = ['tokens', 'billed_usd', 'api_equivalent_usd', 'sessions'];

const isMoney = (metric: DashboardChartMetric): boolean => metric === 'billed_usd' || metric === 'api_equivalent_usd';
export const formatMetric = (metric: DashboardChartMetric, n: number, locale: Locale): string =>
  isMoney(metric) ? dollarsIn(n, locale) : formatNumber(Math.round(n), locale);

function change(delta: BigNumberDelta, locale: Locale): string {
  if (delta.previous == null) return translate(locale, 'dashboard.change.nothingBefore');
  if (delta.previous === 0) return translate(locale, delta.current === 0 ? 'dashboard.change.same' : 'dashboard.change.upFromNone');
  const pct = Math.round(delta.change_percent ?? 0);
  return pct === 0
    ? translate(locale, 'dashboard.change.same')
    : translate(locale, 'dashboard.change.percent', { pct: `${pct > 0 ? '+' : '−'}${formatNumber(Math.abs(pct), locale)}` });
}

/** A big number as the tile reads it: a count no run reported "not reported", money no run priced "not priced", a part "at least". */
function tileValue(r: DashboardResponse, metric: DashboardChartMetric, current: number, locale: Locale): string {
  const runs = r.runs ?? 0;
  switch (metric) {
    case 'tokens': return r.runs == null ? formatMetric(metric, current, locale) : tokensShownIn(Math.round(current), runs, r.tokens_not_reported, locale);
    case 'billed_usd': return r.money == null ? formatMetric(metric, current, locale) : moneyFiguresIn(r.money, runs, locale).billed;
    case 'api_equivalent_usd': return r.money == null ? formatMetric(metric, current, locale) : moneyFiguresIn(r.money, runs, locale).apiEquivalent;
    case 'sessions': return formatMetric(metric, current, locale);
    default: return metric satisfies never;
  }
}

/** The four big numbers, each with how it moved on the period of the same length before (none for all time, which has no period before). */
export function BigNumbers(props: { readonly response: DashboardResponse; readonly allTime?: boolean | undefined }): ReactElement {
  const { response: r } = props;
  const { locale, t } = useI18n();
  const tiles: readonly [DashboardChartMetric, BigNumberDelta][] = [['tokens', r.tokens], ['billed_usd', r.billed_usd], ['api_equivalent_usd', r.api_equivalent_usd], ['sessions', r.sessions]];
  return (
    <dl className="grid grid-cols-1 gap-3 sm:grid-cols-2 lg:grid-cols-4">
      {tiles.map(([metric, delta]) => (
        <div key={metric} {...part('stat')} className="rounded-lg border border-border bg-card p-4" data-testid={`big-${metric}`}>
          <dt className="text-xs text-muted-foreground">{t(METRIC_LABEL[metric])}</dt>
          <dd className="mt-1 text-2xl font-semibold tabular-nums text-foreground">{tileValue(r, metric, delta.current, locale)}</dd>
          {props.allTime === true ? null : <dd className="mt-1 text-xs tabular-nums text-muted-foreground">{change(delta, locale)}</dd>}
        </div>
      ))}
    </dl>
  );
}

/** The sentence a disclosure reads under the big numbers. */
export function omittedSentence(o: OmittedRunSummary, locale: Locale): string {
  const n = o.runs;
  const say = (one: MessageKey, other: MessageKey): string => translate(locale, n === 1 ? one : other, { n: formatNumber(n, locale) });
  switch (o.reason) {
    case 'running': return say('dashboard.omitted.running.one', 'dashboard.omitted.running.other');
    case 'not_priced': return say('dashboard.omitted.notPriced.one', 'dashboard.omitted.notPriced.other');
    case 'tokens_not_reported': return say('dashboard.omitted.noTokens.one', 'dashboard.omitted.noTokens.other');
    case 'store_missing': return say('dashboard.omitted.storeMissing.one', 'dashboard.omitted.storeMissing.other');
    case 'store_unavailable': return say('dashboard.omitted.storeUnavailable.one', 'dashboard.omitted.storeUnavailable.other');
    default: return o.reason satisfies never;
  }
}

/** What the figures leave out, each opening the runs it names. */
export function Disclosures(props: {
  readonly omitted: readonly OmittedRunSummary[];
  readonly onOpenRun?: ((runId: string) => void) | undefined;
}): ReactElement | null {
  const [open, setOpen] = useState<string | null>(null);
  const { locale, t } = useI18n();
  if (props.omitted.length === 0) return null;
  return (
    <ul className="space-y-1 text-xs text-muted-foreground" aria-label={t('dashboard.leftOut')}>
      {props.omitted.map((o) => {
        const ids = o.run_ids ?? [];
        return (
          <li key={o.reason}>
            {ids.length === 0 ? <span className="tabular-nums">{omittedSentence(o, locale)}</span> : (
              <button {...part('link')} type="button" className="tabular-nums underline-offset-2 hover:underline" aria-expanded={open === o.reason}
                onClick={() => { setOpen(open === o.reason ? null : o.reason); }}>
                {omittedSentence(o, locale)}
              </button>
            )}
            {open === o.reason ? (
              <ul className="mt-1 flex flex-wrap gap-1">
                {ids.map((id) => (
                  <li key={id}>
                    <Button size="xs" variant="ghost" onClick={() => { props.onOpenRun?.(id); }} disabled={props.onOpenRun === undefined}>{id}</Button>
                  </li>
                ))}
                {o.runs > ids.length ? <li className="tabular-nums">{t('dashboard.andMore', { n: formatNumber(o.runs - ids.length, locale) })}</li> : null}
              </ul>
            ) : null}
          </li>
        );
      })}
    </ul>
  );
}

/** The KPI row: a figure from five items up, "too few to say" below. */
export function KpiRow(props: { readonly kpis: readonly DashboardKpi[] }): ReactElement | null {
  const { locale, t } = useI18n();
  if (props.kpis.length === 0) return null;
  return (
    <dl className="flex flex-wrap gap-x-8 gap-y-2" aria-label={t('dashboard.measures')}>
      {props.kpis.map((k) => (
        <div key={k.key} data-testid={`kpi-${k.key}`}>
          <dt className="text-xs text-muted-foreground">{k.label}</dt>
          <dd className="text-sm font-medium tabular-nums text-foreground">
            {k.value.kind === 'too_few_to_say'
              ? <span className="text-muted-foreground">{t('dashboard.tooFew', { n: formatNumber(k.value.items, locale) })}</span>
              : `${formatNumber(k.value.value, locale, { maximumFractionDigits: 2 })}${k.value.unit ? ` ${k.value.unit}` : ''}`}
          </dd>
        </div>
      ))}
    </dl>
  );
}

/** Each part's fill, told apart by its pattern as well as its shade. */
const FILLS = ['solid', 'hatch', 'dots', 'cross', 'rows', 'outline'] as const;

function Fill(props: { readonly id: string; readonly kind: (typeof FILLS)[number]; readonly shade: number }): ReactElement {
  const { id, kind, shade } = props;
  return (
    <pattern id={id} width="6" height="6" patternUnits="userSpaceOnUse">
      {kind === 'solid' ? <rect width="6" height="6" fill="currentColor" fillOpacity={shade} /> : null}
      {kind === 'hatch' ? <path d="M0 6L6 0" stroke="currentColor" strokeOpacity={shade} strokeWidth="1.5" /> : null}
      {kind === 'dots' ? <circle cx="3" cy="3" r="1.2" fill="currentColor" fillOpacity={shade} /> : null}
      {kind === 'cross' ? <path d="M0 6L6 0M0 0L6 6" stroke="currentColor" strokeOpacity={shade} strokeWidth="1" /> : null}
      {kind === 'rows' ? <path d="M0 3H6" stroke="currentColor" strokeOpacity={shade} strokeWidth="1.5" /> : null}
    </pattern>
  );
}

/** Stacked bars on one scale, a bar per day or week (an empty one kept as a gap), with its table. */
export function ConsumptionChart(props: {
  readonly response: DashboardResponse;
  readonly metric: DashboardChartMetric;
  readonly onMetric: (metric: DashboardChartMetric) => void;
}): ReactElement {
  const { response: r, metric } = props;
  const uid = useId().replace(/:/g, '');
  const { locale, t } = useI18n();
  const totals = new Map<string, { label: string; sum: number }>();
  for (const item of r.chart.flatMap((p) => p.parts)) totals.set(item.key, { label: item.label, sum: (totals.get(item.key)?.sum ?? 0) + item.value });
  const series = [...totals.entries()].sort((a, b) => b[1].sum - a[1].sum);
  const max = Math.max(1, ...r.chart.map((p) => p.parts.reduce((s, item) => s + item.value, 0)));
  const slot = 300 / Math.max(1, r.chart.length);
  const fillOf = (key: string): string => `url(#${uid}-${String(series.findIndex(([k]) => k === key))})`;
  return (
    <section {...part('card')} className="space-y-3 rounded-lg border border-border bg-card p-4" aria-label={t('dashboard.chart')}>
      <div className="flex items-center justify-between gap-2">
        <h3 className="text-sm font-medium text-foreground">{t(r.bucket === 'day' ? 'dashboard.byDay' : 'dashboard.byWeek')}</h3>
        <ToggleGroup value={metric} onValueChange={(v) => { const m = METRICS.find((k) => k === v); if (m) props.onMetric(m); }} ariaLabel={t('dashboard.plot')}>
          {METRICS.map((m) => <ToggleGroupItem key={m} value={m}>{t(METRIC_LABEL[m])}</ToggleGroupItem>)}
        </ToggleGroup>
      </div>
      <svg role="img" aria-label={t(r.bucket === 'day' ? 'dashboard.chartLabel.day' : 'dashboard.chartLabel.week', { metric: t(METRIC_LABEL[metric]) })} viewBox="0 0 300 100" preserveAspectRatio="none" className="h-40 w-full text-primary">
        <defs>{series.map(([key], i) => <Fill key={key} id={`${uid}-${String(i)}`} kind={FILLS[i % FILLS.length] ?? 'solid'} shade={1 - Math.floor(i / FILLS.length) * 0.3} />)}</defs>
        {r.chart.map((p, i) => {
          let y = 98;
          return (
            <g key={p.start_day}>
              {p.parts.map((item) => {
                const h = (item.value / max) * 94;
                y -= h;
                return <rect key={item.key} x={i * slot + slot * 0.15} y={y} width={Math.max(0.5, slot * 0.7)} height={h} fill={fillOf(item.key)} stroke="currentColor" strokeWidth="0.5" vectorEffect="non-scaling-stroke" />;
              })}
            </g>
          );
        })}
      </svg>
      <ul className="flex flex-wrap gap-x-4 gap-y-1 text-xs text-muted-foreground" aria-label={t('dashboard.legend')}>
        {series.map(([key, item], i) => (
          <li key={key} className="flex items-center gap-1.5">
            <svg aria-hidden="true" width="12" height="12" className="text-primary"><rect width="12" height="12" fill={`url(#${uid}-${String(i)})`} stroke="currentColor" strokeWidth="1" /></svg>
            {item.label}
          </li>
        ))}
      </ul>
      <details className="text-xs">
        <summary {...part('button', { variant: 'ghost' })} className="cursor-pointer text-muted-foreground">{t('dashboard.showTable')}</summary>
        <table className="mt-2 w-full tabular-nums">
          <thead><tr><th className="text-left font-medium">{t(r.bucket === 'day' ? 'dashboard.day' : 'dashboard.weekOf')}</th>{series.map(([key, item]) => <th key={key} className="text-right font-medium">{item.label}</th>)}</tr></thead>
          <tbody>
            {r.chart.map((p) => (
              <tr key={p.start_day}>
                <td>{p.start_day}</td>
                {series.map(([key]) => <td key={key} className="text-right">{formatMetric(metric, p.parts.find((item) => item.key === key)?.value ?? 0, locale)}</td>)}
              </tr>
            ))}
          </tbody>
        </table>
      </details>
    </section>
  );
}
