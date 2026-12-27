import { useEffect, useState } from 'react';
import type { ReactElement, ReactNode } from 'react';
import type {
  DashboardCut, DashboardQueryParams, DashboardResponse, DashboardRow, DashboardTimePreset,
} from '@prometheon/contracts';
import { readDashboardState, writeDashboardState } from '@prometheon/domain';
import type { DashboardApiClient } from '@prometheon/domain';
import {
  AlertDialog, AlertDialogContent, AlertDialogDescription, AlertDialogFooter, AlertDialogHeader, AlertDialogTitle, Badge, Button,
  NativeSelect, PageContainer, PageHeader,
} from '@prometheon/ui';
import { BigNumbers, ConsumptionChart, Disclosures, KpiRow } from './DashboardChartsAndKpis';
import { DashboardTable } from './DashboardTable';
import { saveFile } from '../workspace/ProjectDashboardTab';

const PRESETS: readonly { readonly value: DashboardTimePreset; readonly label: string }[] = [
  { value: 'today', label: 'Today' }, { value: 'last7_days', label: 'Last 7 days' },
  { value: 'last30_days', label: 'Last 30 days' }, { value: 'last90_days', label: 'Last 90 days' },
  { value: 'this_month', label: 'This month' }, { value: 'last_month', label: 'Last month' },
  { value: 'all_time', label: 'All time' }, { value: 'custom', label: 'Pick days' },
];

/** The filters, each the field it sets and the recut whose rows are its choices. */
const FILTERS = [
  { field: 'harness_id', cut: 'cli', label: 'CLI' }, { field: 'model', cut: 'model', label: 'Model' },
  { field: 'flow_id', cut: 'flow', label: 'Flow' }, { field: 'agent_id', cut: 'agent', label: 'Agent' },
] as const satisfies readonly { readonly field: keyof DashboardQueryParams; readonly cut: DashboardCut; readonly label: string }[];

const DATE = 'h-8 rounded-md border border-border bg-background px-2 text-sm tabular-nums text-foreground';

type Crumbs = { readonly project?: string | undefined; readonly folder?: string | undefined; readonly session?: string | undefined };

export interface DashboardPageProps {
  /** `null` without a daemon: the page shows its children only. */
  readonly client: DashboardApiClient | null;
  /** Secondary actions in the header, beside the Watch link. */
  readonly actions?: ReactNode;
  /** Shown under the table: the sessions with their live states. */
  readonly children?: ReactNode;
  /** Where the Dashboard starts; the page's address when left out. */
  readonly initial?: DashboardQueryParams | undefined;
  /** Opens the Watch page on the runs going now. */
  readonly onWatch?: (() => void) | undefined;
  readonly onOpenRun?: ((runId: string) => void) | undefined;
}

/** What runs used, at four levels (all projects, a project, a folder, a session), summed live from the projects' stores. */
export function DashboardPage(props: DashboardPageProps): ReactElement {
  const { client } = props;
  const [params, setParams] = useState<DashboardQueryParams>(() => props.initial ?? readDashboardState(typeof window === 'undefined' ? '' : window.location.search));
  const [crumbs, setCrumbs] = useState<Crumbs>({});
  const [response, setResponse] = useState<DashboardResponse | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [filterLists, setFilterLists] = useState<{ readonly key: string; readonly lists: Partial<Record<DashboardCut, readonly DashboardRow[]>> } | null>(null);
  const [filtersOpen, setFiltersOpen] = useState(false);
  const [forgetting, setForgetting] = useState<DashboardRow | null>(null);
  const scopeKey = [params.level, params.project_id, params.folder_id, params.session_id, params.preset, params.from_day, params.to_day].join('|');

  // A period of picked days is read once both days are there.
  const waiting = params.preset === 'custom' && (!params.from_day || !params.to_day);
  useEffect(() => {
    writeDashboardState(params);
    if (client === null || waiting) return undefined;
    let live = true;
    client.dashboard(params).then(
      (r) => { if (live) { setResponse(r); setError(null); } },
      (err: unknown) => { if (live) setError(err instanceof Error ? err.message : 'The dashboard could not be read'); },
    );
    return () => { live = false; };
  }, [client, params, waiting]);
  // A filter's choices are the rows of its recut over the same place and days, read when the filters open.
  const options = filterLists?.key === scopeKey ? filterLists.lists : null;
  const optionsRead = options !== null;
  useEffect(() => {
    let live = true;
    if (client !== null && filtersOpen && !optionsRead) {
      const scope: DashboardQueryParams = { ...params, cut: null, harness_id: null, model: null, flow_id: null, agent_id: null };
      const read = FILTERS.map((f) => client.dashboard({ ...scope, cut: f.cut }).then((r) => [f.cut, r.rows] as const));
      Promise.all(read).then(
        (lists) => { if (live) setFilterLists({ key: scopeKey, lists: Object.fromEntries(lists) }); },
        () => { if (live) setFilterLists({ key: scopeKey, lists: {} }); },
      );
    }
    return () => { live = false; };
  }, [client, filtersOpen, optionsRead, params, scopeKey]);

  const set = (patch: Partial<DashboardQueryParams>): void => { setParams((p) => ({ ...p, ...patch })); };
  const goAll = (): void => { setCrumbs({}); set({ level: 'all', project_id: null, folder_id: null, session_id: null }); };
  const goProject = (): void => { setCrumbs((c) => ({ project: c.project })); set({ level: 'project', folder_id: null, session_id: null }); };
  const goFolder = (): void => { setCrumbs((c) => ({ project: c.project, folder: c.folder })); set({ level: 'folder', session_id: null }); };
  const open = (row: DashboardRow): void => {
    if (row.opens === 'project') { setCrumbs({ project: row.label }); set({ level: 'project', project_id: row.key, folder_id: null, session_id: null }); }
    if (row.opens === 'folder') { setCrumbs((c) => ({ ...c, folder: row.label })); set({ level: 'folder', folder_id: row.key, session_id: null }); }
    if (row.opens === 'session') { setCrumbs((c) => ({ ...c, session: row.label })); set({ level: 'session', session_id: row.key }); }
  };
  const level = params.level ?? 'all';
  const trail: { readonly label: string; readonly go: () => void }[] = [{ label: 'All projects', go: goAll }];
  if (level !== 'all') trail.push({ label: crumbs.project ?? 'Project', go: goProject });
  if (level === 'folder' || (level === 'session' && params.folder_id)) trail.push({ label: crumbs.folder ?? 'Folder', go: goFolder });
  if (level === 'session') trail.push({ label: crumbs.session ?? 'Session', go: () => undefined });
  const forget = (row: DashboardRow): void => {
    setForgetting(null);
    client?.forgetProject(row.key).then(() => { setParams((p) => ({ ...p })); },
      (err: unknown) => { setError(err instanceof Error ? err.message : 'The project could not be forgotten'); });
  };
  const csv = (): void => {
    client?.dashboardCsv(params).then((blob) => { saveFile(blob, `consumption-${response?.from_day ?? ''}-${response?.to_day ?? ''}.csv`); },
      (err: unknown) => { setError(err instanceof Error ? err.message : 'The CSV could not be made'); });
  };

  return (
    <PageContainer width="wide" testId="dashboard-page">
      <PageHeader
        title="Dashboard"
        description="What your runs used, summed from each project's own records."
        eyebrow={(
          <nav aria-label="Dashboard level"><ol className="flex flex-wrap items-center gap-1 text-xs text-muted-foreground">
            {trail.map((c, i) => (
              <li key={`${c.label}-${String(i)}`} className="flex items-center gap-1">
                {i > 0 ? <span aria-hidden="true">›</span> : null}
                {i === trail.length - 1 ? <span aria-current="page" className="text-foreground">{c.label}</span>
                  : <button type="button" className="hover:text-foreground" onClick={c.go}>{c.label}</button>}
              </li>
            ))}
          </ol></nav>
        )}
        actions={(
          <>
            {response !== null && response.active_run_count > 0 ? (
              <Button size="sm" variant="outline" onClick={props.onWatch} disabled={props.onWatch === undefined}>Watch {response.active_run_count.toLocaleString()} running</Button>
            ) : null}
            {props.actions}
          </>
        )}
      />
      <div className="space-y-4">
        <div className="flex flex-wrap items-end gap-3">
          <NativeSelect id="dashboard-time" label="Days" value={params.preset ?? 'last30_days'} options={PRESETS}
            onChange={(v) => {
              const preset = PRESETS.find((p) => p.value === v)?.value;
              // Picking days starts from the days on screen.
              if (preset === 'custom') set({ preset, from_day: params.from_day ?? response?.from_day ?? null, to_day: params.to_day ?? response?.to_day ?? null });
              else if (preset) set({ preset });
            }} />
          {params.preset === 'custom' ? (
            <>
              <input type="date" aria-label="From" className={DATE} value={params.from_day ?? ''} onChange={(e) => { set({ from_day: e.currentTarget.value || null }); }} />
              <input type="date" aria-label="To" className={DATE} value={params.to_day ?? ''} onChange={(e) => { set({ to_day: e.currentTarget.value || null }); }} />
            </>
          ) : null}
          <Button size="sm" variant="ghost" aria-expanded={filtersOpen} onClick={() => { setFiltersOpen(!filtersOpen); }}>Filters</Button>
          {[...FILTERS, { field: 'trigger_id', cut: null, label: 'Trigger' } as const].map((f) => (params[f.field] ? (
            <Badge key={f.field} variant="outline">
              {f.label}: {(f.cut === null ? undefined : options?.[f.cut]?.find((r) => r.key === params[f.field])?.label) ?? params[f.field]}
              <button type="button" aria-label={`Clear the ${f.label} filter`} className="ml-1" onClick={() => { set({ [f.field]: null }); }}>×</button>
            </Badge>
          ) : null))}
          {response === null ? null : (
            <span className="text-xs tabular-nums text-muted-foreground">{response.from_day} to {response.to_day}, days by this computer&apos;s clock</span>
          )}
        </div>
        {filtersOpen ? (
          <div className="flex flex-wrap gap-3" aria-label="Filters">
            {FILTERS.map((f) => (
              <NativeSelect key={f.field} id={`dashboard-filter-${f.cut}`} label={f.label} value={params[f.field] ?? ''}
                disabled={options === null}
                options={[{ value: '', label: `Any ${f.label}` }, ...(options?.[f.cut] ?? []).map((r) => ({ value: r.key, label: r.label }))]}
                onChange={(v) => { set({ [f.field]: v || null }); }} />
            ))}
          </div>
        ) : null}
        {error === null ? null : <p role="alert" className="text-sm text-status-error">{error}</p>}
        {response === null ? (client === null ? null : <p className="text-sm text-muted-foreground">Reading the projects&apos; records…</p>) : (
          <>
            <BigNumbers response={response} allTime={params.preset === 'all_time'} />
            <Disclosures omitted={response.omitted} onOpenRun={props.onOpenRun} />
            <KpiRow kpis={response.kpis} />
            <ConsumptionChart response={response} metric={params.metric ?? 'tokens'} onMetric={(metric) => { set({ metric }); }} />
            <DashboardTable
              level={level} rows={response.rows} truncated={response.truncated === true} cut={params.cut ?? null}
              sort={params.sort ?? 'tokens'} ascending={params.ascending === true}
              onSort={(sort, ascending) => { set({ sort, ascending }); }} onCut={(cut) => { set({ cut }); }} onOpen={open} onCsv={csv}
              onForget={setForgetting}
            />
          </>
        )}
        {props.children}
      </div>
      <AlertDialog open={forgetting !== null} onOpenChange={(o) => { if (!o) setForgetting(null); }}>
        <AlertDialogContent testId="dashboard-forget-dialog">
          <AlertDialogHeader>
            <AlertDialogTitle>Forget {forgetting?.label ?? 'this project'} for good?</AlertDialogTitle>
            <AlertDialogDescription>
              Prometheon forgets this removed project, and its usage totals leave the Dashboard with it. Its folder and the files in it stay where they are.
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <Button variant="secondary" size="sm" autoFocus onClick={() => { setForgetting(null); }}>Cancel</Button>
            <Button variant="danger" size="sm" testId="dashboard-forget-confirm" onClick={() => { if (forgetting !== null) forget(forgetting); }}>Forget for good</Button>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </PageContainer>
  );
}
