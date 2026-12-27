import { useId, useState } from 'react';
import type { ReactElement } from 'react';
import type {
  BigNumberDelta, DashboardChartMetric, DashboardKpi, DashboardResponse, OmittedRunSummary,
} from '@prometheon/contracts';
import { formatDollars, moneyFigures, tokensShown } from '@prometheon/domain';
import { Button, ToggleGroup, ToggleGroupItem } from '@prometheon/ui';

/** What the chart can plot, one at a time: tokens, one money figure (never both together) or sessions. */
export const METRIC_LABEL: Readonly<Record<DashboardChartMetric, string>> = {
  tokens: 'Tokens',
  billed_usd: 'Billed',
  api_equivalent_usd: 'API-equivalent',
  sessions: 'Sessions',
};

export const METRICS: readonly DashboardChartMetric[] = ['tokens', 'billed_usd', 'api_equivalent_usd', 'sessions'];

const isMoney = (metric: DashboardChartMetric): boolean => metric === 'billed_usd' || metric === 'api_equivalent_usd';
export const formatMetric = (metric: DashboardChartMetric, n: number): string =>
  isMoney(metric) ? formatDollars(n) : Math.round(n).toLocaleString();

function change(delta: BigNumberDelta): string {
  if (delta.previous == null) return 'Nothing in the period before';
  if (delta.previous === 0) return delta.current === 0 ? 'Same as the period before' : 'Up from none in the period before';
  const pct = Math.round(delta.change_percent ?? 0);
  return pct === 0 ? 'Same as the period before' : `${pct > 0 ? '+' : '−'}${String(Math.abs(pct))}% on the period before`;
}

/** A big number as the tile reads it: a count no run reported "not reported", money no run priced "not priced", a part "at least". */
function tileValue(r: DashboardResponse, metric: DashboardChartMetric, current: number): string {
  const runs = r.runs ?? 0;
  switch (metric) {
    case 'tokens': return r.runs == null ? formatMetric(metric, current) : tokensShown(Math.round(current), runs, r.tokens_not_reported);
    case 'billed_usd': return r.money == null ? formatMetric(metric, current) : moneyFigures(r.money, runs).billed;
    case 'api_equivalent_usd': return r.money == null ? formatMetric(metric, current) : moneyFigures(r.money, runs).apiEquivalent;
    case 'sessions': return formatMetric(metric, current);
    default: return metric satisfies never;
  }
}

/** The four big numbers, each with how it moved on the period of the same length before (none for all time, which has no period before). */
export function BigNumbers(props: { readonly response: DashboardResponse; readonly allTime?: boolean | undefined }): ReactElement {
  const { response: r } = props;
  const tiles: readonly [DashboardChartMetric, BigNumberDelta][] = [['tokens', r.tokens], ['billed_usd', r.billed_usd], ['api_equivalent_usd', r.api_equivalent_usd], ['sessions', r.sessions]];
  return (
    <dl className="grid grid-cols-4 gap-3">
      {tiles.map(([metric, delta]) => (
        <div key={metric} className="rounded-lg border border-border bg-card p-4" data-testid={`big-${metric}`}>
          <dt className="text-xs text-muted-foreground">{METRIC_LABEL[metric]}</dt>
          <dd className="mt-1 text-2xl font-semibold tabular-nums text-foreground">{tileValue(r, metric, delta.current)}</dd>
          {props.allTime === true ? null : <dd className="mt-1 text-xs tabular-nums text-muted-foreground">{change(delta)}</dd>}
        </div>
      ))}
    </dl>
  );
}

/** The sentence a disclosure reads under the big numbers. */
export function omittedSentence(o: OmittedRunSummary): string {
  const n = o.runs;
  const s = n === 1 ? '' : 's';
  switch (o.reason) {
    case 'running': return `${String(n)} run${s} still going: counted once ${n === 1 ? 'it finishes' : 'they finish'}.`;
    case 'not_priced': return `${String(n)} run${s} with no price for ${n === 1 ? 'its' : 'their'} model: in the tokens, not in the dollars.`;
    case 'tokens_not_reported': return `${String(n)} run${s} whose CLI reported no tokens: in the run count only.`;
    case 'store_missing': return `${String(n)} removed project${s} ${n === 1 ? 'is' : 'are'} no longer on disk and not counted.`;
    case 'store_unavailable': return `${String(n)} project${s} could not be read; ${n === 1 ? 'its' : 'their'} usage is not in these totals.`;
    default: return o.reason satisfies never;
  }
}

/** What the figures leave out, each opening the runs it names. */
export function Disclosures(props: {
  readonly omitted: readonly OmittedRunSummary[];
  readonly onOpenRun?: ((runId: string) => void) | undefined;
}): ReactElement | null {
  const [open, setOpen] = useState<string | null>(null);
  if (props.omitted.length === 0) return null;
  return (
    <ul className="space-y-1 text-xs text-muted-foreground" aria-label="Left out of these figures">
      {props.omitted.map((o) => {
        const ids = o.run_ids ?? [];
        return (
          <li key={o.reason}>
            {ids.length === 0 ? <span className="tabular-nums">{omittedSentence(o)}</span> : (
              <button type="button" className="tabular-nums underline-offset-2 hover:underline" aria-expanded={open === o.reason}
                onClick={() => { setOpen(open === o.reason ? null : o.reason); }}>
                {omittedSentence(o)}
              </button>
            )}
            {open === o.reason ? (
              <ul className="mt-1 flex flex-wrap gap-1">
                {ids.map((id) => (
                  <li key={id}>
                    <Button size="xs" variant="ghost" onClick={() => { props.onOpenRun?.(id); }} disabled={props.onOpenRun === undefined}>{id}</Button>
                  </li>
                ))}
                {o.runs > ids.length ? <li className="tabular-nums">and {(o.runs - ids.length).toLocaleString()} more</li> : null}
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
  if (props.kpis.length === 0) return null;
  return (
    <dl className="flex flex-wrap gap-x-8 gap-y-2" aria-label="Measures">
      {props.kpis.map((k) => (
        <div key={k.key} data-testid={`kpi-${k.key}`}>
          <dt className="text-xs text-muted-foreground">{k.label}</dt>
          <dd className="text-sm font-medium tabular-nums text-foreground">
            {k.value.kind === 'too_few_to_say'
              ? <span className="text-muted-foreground">Too few to say ({k.value.items.toLocaleString()})</span>
              : `${k.value.value.toLocaleString(undefined, { maximumFractionDigits: 2 })}${k.value.unit ? ` ${k.value.unit}` : ''}`}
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
  const totals = new Map<string, { label: string; sum: number }>();
  for (const part of r.chart.flatMap((p) => p.parts)) totals.set(part.key, { label: part.label, sum: (totals.get(part.key)?.sum ?? 0) + part.value });
  const series = [...totals.entries()].sort((a, b) => b[1].sum - a[1].sum);
  const max = Math.max(1, ...r.chart.map((p) => p.parts.reduce((s, part) => s + part.value, 0)));
  const slot = 300 / Math.max(1, r.chart.length);
  const fillOf = (key: string): string => `url(#${uid}-${String(series.findIndex(([k]) => k === key))})`;
  return (
    <section className="space-y-3 rounded-lg border border-border bg-card p-4" aria-label="Consumption chart">
      <div className="flex items-center justify-between gap-2">
        <h3 className="text-sm font-medium text-foreground">By {r.bucket === 'day' ? 'day' : 'week'}</h3>
        <ToggleGroup value={metric} onValueChange={(v) => { const m = METRICS.find((k) => k === v); if (m) props.onMetric(m); }} ariaLabel="Plot">
          {METRICS.map((m) => <ToggleGroupItem key={m} value={m}>{METRIC_LABEL[m]}</ToggleGroupItem>)}
        </ToggleGroup>
      </div>
      <svg role="img" aria-label={`${METRIC_LABEL[metric]} by ${r.bucket}, stacked`} viewBox="0 0 300 100" preserveAspectRatio="none" className="h-40 w-full text-primary">
        <defs>{series.map(([key], i) => <Fill key={key} id={`${uid}-${String(i)}`} kind={FILLS[i % FILLS.length] ?? 'solid'} shade={1 - Math.floor(i / FILLS.length) * 0.3} />)}</defs>
        {r.chart.map((p, i) => {
          let y = 98;
          return (
            <g key={p.start_day}>
              {p.parts.map((part) => {
                const h = (part.value / max) * 94;
                y -= h;
                return <rect key={part.key} x={i * slot + slot * 0.15} y={y} width={Math.max(0.5, slot * 0.7)} height={h} fill={fillOf(part.key)} stroke="currentColor" strokeWidth="0.5" vectorEffect="non-scaling-stroke" />;
              })}
            </g>
          );
        })}
      </svg>
      <ul className="flex flex-wrap gap-x-4 gap-y-1 text-xs text-muted-foreground" aria-label="Legend">
        {series.map(([key, t], i) => (
          <li key={key} className="flex items-center gap-1.5">
            <svg aria-hidden="true" width="12" height="12" className="text-primary"><rect width="12" height="12" fill={`url(#${uid}-${String(i)})`} stroke="currentColor" strokeWidth="1" /></svg>
            {t.label}
          </li>
        ))}
      </ul>
      <details className="text-xs">
        <summary className="cursor-pointer text-muted-foreground">Show as a table</summary>
        <table className="mt-2 w-full tabular-nums">
          <thead><tr><th className="text-left font-medium">{r.bucket === 'day' ? 'Day' : 'Week of'}</th>{series.map(([key, t]) => <th key={key} className="text-right font-medium">{t.label}</th>)}</tr></thead>
          <tbody>
            {r.chart.map((p) => (
              <tr key={p.start_day}>
                <td>{p.start_day}</td>
                {series.map(([key]) => <td key={key} className="text-right">{formatMetric(metric, p.parts.find((part) => part.key === key)?.value ?? 0)}</td>)}
              </tr>
            ))}
          </tbody>
        </table>
      </details>
    </section>
  );
}
