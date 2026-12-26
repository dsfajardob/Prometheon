import { useState } from 'react';
import type { ReactElement } from 'react';
import type { DashboardCut, DashboardLevel, DashboardRow } from '@prometheon/contracts';
import { formatDollars } from '@prometheon/domain';
import { Badge, Button, NativeSelect, ToggleGroup, ToggleGroupItem } from '@prometheon/ui';

/** The columns, each sortable by the daemon under its key; "tokens" (input plus output) is the default. */
const COLUMNS: readonly { readonly key: string; readonly label: string; readonly cell: (r: DashboardRow) => string }[] = [
  { key: 'runs', label: 'Runs', cell: (r) => r.runs.toLocaleString() },
  { key: 'sessions', label: 'Sessions', cell: (r) => r.sessions.toLocaleString() },
  { key: 'tokens', label: 'Tokens', cell: (r) => (r.input_tokens + r.output_tokens).toLocaleString() },
  { key: 'cached_tokens', label: 'Cached', cell: (r) => r.cached_tokens.toLocaleString() },
  { key: 'billed_usd', label: 'Billed', cell: (r) => formatDollars(r.money.billed_usd) },
  { key: 'api_equivalent_usd', label: 'API-equivalent', cell: (r) => formatDollars(r.money.plan_api_equivalent_usd) },
  {
    key: 'last_run_at_utc_ms', label: 'Last run',
    cell: (r) => (r.last_run_at_utc_ms == null ? '—' : new Date(r.last_run_at_utc_ms).toLocaleDateString()),
  },
];

const CUT_OPTIONS = [
  { value: '', label: 'No recut' }, { value: 'agent', label: 'By agent' }, { value: 'model', label: 'By model' },
  { value: 'cli', label: 'By CLI' }, { value: 'flow', label: 'By flow' },
] as const;
const CUTS: readonly DashboardCut[] = ['agent', 'model', 'cli', 'flow'];

const TITLE: Partial<Record<DashboardRow['kind'], string>> = {
  shared_work: 'Runs of a session outside any card worktree. Folder totals count card work only.',
  deleted: 'Day totals kept from deleted sessions.',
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
}

/** The level's rows: sortable by any column, recut by agent, model, CLI or flow, and saved as CSV. */
export function DashboardTable(props: DashboardTableProps): ReactElement {
  const { level, rows, cut, sort, ascending } = props;
  const [tab, setTab] = useState<'folders' | 'sessions'>('folders');
  const tabbed = level === 'project' && cut === null;
  const shown = tabbed ? rows.filter((r) => (tab === 'sessions') === (r.kind === 'session')) : rows;
  const header = (key: string, label: string, alignRight: boolean): ReactElement => {
    const active = sort === key;
    return (
      <th key={key} scope="col" aria-sort={active ? (ascending ? 'ascending' : 'descending') : 'none'} className={alignRight ? 'text-right' : 'text-left'}>
        <button type="button" className="font-medium hover:text-foreground" onClick={() => { props.onSort(key, active ? !ascending : key === 'label'); }}>
          {label}{active ? (ascending ? ' ↑' : ' ↓') : ''}
        </button>
      </th>
    );
  };
  return (
    <section className="space-y-3 rounded-lg border border-border bg-card p-4" aria-label="Rows">
      <div className="flex flex-wrap items-end justify-between gap-2">
        {tabbed ? (
          <ToggleGroup value={tab} onValueChange={(v) => { setTab(v === 'sessions' ? 'sessions' : 'folders'); }} ariaLabel="Show">
            <ToggleGroupItem value="folders">Folders</ToggleGroupItem>
            <ToggleGroupItem value="sessions">Sessions</ToggleGroupItem>
          </ToggleGroup>
        ) : <span />}
        <div className="flex items-end gap-2">
          <NativeSelect id="dashboard-cut" label="Recut" labelHidden value={cut ?? ''} options={CUT_OPTIONS}
            onChange={(v) => { props.onCut(CUTS.find((c) => c === v) ?? null); }} />
          <Button size="sm" variant="outline" onClick={props.onCsv}>Export CSV</Button>
        </div>
      </div>
      <table className="w-full text-sm tabular-nums">
        <thead className="text-xs text-muted-foreground">
          <tr>{header('label', 'Name', false)}{COLUMNS.map((c) => header(c.key, c.label, true))}</tr>
        </thead>
        <tbody>
          {shown.map((r) => (
            <tr key={`${r.kind}-${r.key}`} className="border-t border-border" title={TITLE[r.kind]}>
              <td className="py-1.5">
                {r.opens == null ? <span>{r.label}</span> : (
                  <button type="button" className="text-left text-foreground underline-offset-2 hover:underline" onClick={() => { props.onOpen(r); }}>{r.label}</button>
                )}
                {r.removed === true && r.kind !== 'deleted' ? <Badge className="ml-2" variant="outline">Removed</Badge> : null}
              </td>
              {COLUMNS.map((c) => <td key={c.key} className="text-right">{c.cell(r)}</td>)}
            </tr>
          ))}
        </tbody>
      </table>
      {shown.length === 0 ? <p className="text-sm text-muted-foreground">No runs in this period.</p> : null}
      {props.truncated ? <p className="text-xs text-muted-foreground">Showing this session's first 500 runs.</p> : null}
    </section>
  );
}
