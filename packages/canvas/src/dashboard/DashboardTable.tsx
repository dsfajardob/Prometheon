import { useState } from 'react';
import type { ReactElement } from 'react';
import type { DashboardCut, DashboardLevel, DashboardRow } from '@prometheon/contracts';
import { Badge, Button, NativeSelect, ToggleGroup, ToggleGroupItem, formatDate, formatNumber, part, useI18n } from '@prometheon/ui';
import type { Locale, MessageKey } from '@prometheon/ui';
import { moneyFiguresIn, tokensShownIn } from './consumptionWords';

/**
 * The columns, each sortable by the daemon under its key; "tokens" (input plus output) is the default. A count no run
 * of the row reported reads "not reported" and money no run priced "not priced", never 0; a part reads "at least".
 */
const COLUMNS: readonly { readonly key: string; readonly label: MessageKey; readonly cell: (r: DashboardRow, locale: Locale) => string }[] = [
  { key: 'runs', label: 'dashboard.col.runs', cell: (r, locale) => formatNumber(r.runs, locale) },
  { key: 'sessions', label: 'dashboard.col.sessions', cell: (r, locale) => formatNumber(r.sessions, locale) },
  { key: 'tokens', label: 'dashboard.col.tokens', cell: (r, locale) => tokensShownIn(r.input_tokens + r.output_tokens, r.runs, r.tokens_not_reported, locale) },
  { key: 'cached_tokens', label: 'dashboard.col.cached', cell: (r, locale) => tokensShownIn(r.cached_tokens, r.runs, Math.max(r.cached_not_reported ?? 0, r.tokens_not_reported ?? 0), locale) },
  { key: 'billed_usd', label: 'dashboard.col.billed', cell: (r, locale) => moneyFiguresIn(r.money, r.runs, locale).billed },
  { key: 'api_equivalent_usd', label: 'dashboard.col.apiEquivalent', cell: (r, locale) => moneyFiguresIn(r.money, r.runs, locale).apiEquivalent },
  {
    key: 'last_run_at_utc_ms', label: 'dashboard.col.lastRun',
    cell: (r, locale) => (r.last_run_at_utc_ms == null ? '—' : formatDate(r.last_run_at_utc_ms, locale)),
  },
];

const CUT_OPTIONS: readonly { readonly value: string; readonly label: MessageKey }[] = [
  { value: '', label: 'dashboard.cut.none' }, { value: 'agent', label: 'dashboard.cut.agent' }, { value: 'model', label: 'dashboard.cut.model' },
  { value: 'cli', label: 'dashboard.cut.cli' }, { value: 'flow', label: 'dashboard.cut.flow' },
];
const CUTS: readonly DashboardCut[] = ['agent', 'model', 'cli', 'flow'];

const TITLE: Partial<Record<DashboardRow['kind'], MessageKey>> = {
  shared_work: 'dashboard.row.sharedWork',
  deleted: 'dashboard.row.deleted',
};

export interface DashboardTableProps {
  readonly level: DashboardLevel;
  readonly rows: readonly DashboardRow[];
  readonly truncated: boolean;
  readonly cut: DashboardCut | null;
  readonly sort: string;
  readonly ascending: boolean;
  readonly onSort: (key: string, ascending: boolean) => void;
  readonly onCut: (cut: DashboardCut | null) => void;
  readonly onOpen: (row: DashboardRow) => void;
  readonly onCsv: () => void;
  /** Asks to forget a removed project for good (its row's secondary action). */
  readonly onForget?: ((row: DashboardRow) => void) | undefined;
}

/** The level's rows: sortable by any column, recut by agent, model, CLI or flow, and saved as CSV. */
export function DashboardTable(props: DashboardTableProps): ReactElement {
  const { level, rows, cut, sort, ascending } = props;
  const [tab, setTab] = useState<'folders' | 'sessions'>('folders');
  const { locale, t } = useI18n();
  const rowTitle = (kind: DashboardRow['kind']): string | undefined => {
    const titleKey = TITLE[kind];
    return titleKey === undefined ? undefined : t(titleKey);
  };
  const tabbed = level === 'project' && cut === null;
  const shown = tabbed ? rows.filter((r) => (tab === 'sessions') === (r.kind === 'session')) : rows;
  const header = (key: string, label: string, alignRight: boolean): ReactElement => {
    const active = sort === key;
    return (
      <th key={key} scope="col" aria-sort={active ? (ascending ? 'ascending' : 'descending') : 'none'} className={alignRight ? 'text-right' : 'text-left'}>
        <button {...part('button', { variant: 'ghost' })} type="button" className="font-medium hover:text-foreground" onClick={() => { props.onSort(key, active ? !ascending : key === 'label'); }}>
          {label}{active ? (ascending ? ' ↑' : ' ↓') : ''}
        </button>
      </th>
    );
  };
  return (
    <section {...part('card')} className="space-y-3 rounded-lg border border-border bg-card p-4" aria-label={t('dashboard.rows')}>
      <div className="flex flex-wrap items-end justify-between gap-2">
        {tabbed ? (
          <ToggleGroup value={tab} onValueChange={(v) => { setTab(v === 'sessions' ? 'sessions' : 'folders'); }} ariaLabel={t('dashboard.show')}>
            <ToggleGroupItem value="folders">{t('dashboard.folders')}</ToggleGroupItem>
            <ToggleGroupItem value="sessions">{t('dashboard.col.sessions')}</ToggleGroupItem>
          </ToggleGroup>
        ) : <span />}
        <div className="flex items-end gap-2">
          <NativeSelect id="dashboard-cut" label={t('dashboard.recut')} labelHidden value={cut ?? ''} options={CUT_OPTIONS.map((o) => ({ value: o.value, label: t(o.label) }))}
            onChange={(v) => { props.onCut(CUTS.find((c) => c === v) ?? null); }} />
          <Button size="sm" variant="outline" onClick={props.onCsv}>{t('dashboard.exportCsv')}</Button>
        </div>
      </div>
      <table className="w-full text-sm tabular-nums">
        <thead className="text-xs text-muted-foreground">
          <tr>{header('label', t('dashboard.col.name'), false)}{COLUMNS.map((c) => header(c.key, t(c.label), true))}</tr>
        </thead>
        <tbody>
          {shown.map((r) => (
            <tr key={`${r.kind}-${r.key}`} className="border-t border-border" title={rowTitle(r.kind)}>
              <td className="py-1.5">
                {r.opens == null ? <span>{r.label}</span> : (
                  <button {...part('link')} type="button" className="text-left text-foreground underline-offset-2 hover:underline" onClick={() => { props.onOpen(r); }}>{r.label}</button>
                )}
                {r.removed === true && r.kind !== 'deleted' ? <Badge className="ml-2" variant="outline">{t('dashboard.removed')}</Badge> : null}
                {r.removed === true && r.kind === 'project' && props.onForget !== undefined ? (
                  <Button size="xs" variant="ghost" className="ml-1" onClick={() => { props.onForget?.(r); }}>{t('dashboard.forgetForGood')}</Button>
                ) : null}
              </td>
              {COLUMNS.map((c) => <td key={c.key} className="text-right">{c.cell(r, locale)}</td>)}
            </tr>
          ))}
        </tbody>
      </table>
      {shown.length === 0 ? <p className="text-sm text-muted-foreground">{t('dashboard.noRuns')}</p> : null}
      {props.truncated ? (
        <p className="text-xs text-muted-foreground">
          {t(level === 'session' ? 'dashboard.truncatedSession' : 'dashboard.truncatedRows')}
        </p>
      ) : null}
    </section>
  );
}
