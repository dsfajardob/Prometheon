import { useCallback, useEffect, useState } from 'react';
import type { FormEvent, ReactElement } from 'react';
import type {
  DashboardBucket,
  DashboardSeries,
  Project,
  ProjectDashboardFilter,
  ProjectDashboardResponse,
  ProjectMeasure,
  ProjectTileMode,
  ProjectTileView,
} from '@prometheon/contracts';
import { PROJECT_MEASURES } from '@prometheon/domain';
import type { Spec002ApiClient } from '@prometheon/domain';
import { Button, Icon, Input, NativeSelect, SectionHeading, getLocale, part, translate, useI18n } from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';

const tr = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);

const DAY_MS = 86_400_000;

const MODES: readonly { readonly id: ProjectTileMode; readonly label: string }[] = (['big_number', 'line', 'bars', 'table'] as const).map((id) => ({
  id,
  get label(): string { return tr(`projectDash.mode.${id}`); },
}));

/** Series are told apart by their line pattern and label, never by color alone. */
const DASHES = ['', '5 3', '1.5 3', '8 3 2 3'] as const;

export type DashboardClient = Pick<Spec002ApiClient, 'getProjectDashboard' | 'createProjectTile' | 'updateProjectTile' | 'deleteProjectTile' | 'downloadProjectDashboardCsv'>;

export interface ProjectDashboardTabProps {
  readonly project: Project;
  readonly client: DashboardClient | null;
}

function measureLabel(name: string): string {
  const found = Object.keys(PROJECT_MEASURES).find((k): k is ProjectMeasure => k === name);
  return found === undefined ? name : tr(`projectDash.measure.${found}`);
}

function seriesLabel(s: DashboardSeries, count: number): string {
  const version = count > 1 && s.flow_version_id != null ? tr('projectDash.flowVersion', { id: s.flow_version_id }) : '';
  return `${measureLabel(s.name)}${version}`;
}

function formatValue(value: number, unit: string | null | undefined): string {
  const text = Number.isInteger(value) ? String(value) : value.toFixed(2);
  return unit == null ? text : `${text} ${unit}`;
}

function bucketLabel(start: number, bucket: DashboardBucket): string {
  const date = new Date(start).toISOString().slice(0, 10);
  return bucket === 'week' ? tr('projectDash.weekOf', { date }) : date;
}

function PatternSwatch(props: { readonly index: number }): ReactElement {
  return (
    <svg aria-hidden="true" width="18" height="6" className="shrink-0 text-primary">
      <line x1="0" y1="3" x2="18" y2="3" stroke="currentColor" strokeWidth="2" strokeDasharray={DASHES[props.index % DASHES.length]} />
    </svg>
  );
}

function Legend(props: { readonly view: ProjectTileView }): ReactElement {
  const { series } = props.view;
  return (
    <ul className="flex flex-wrap gap-x-3 gap-y-1 text-2xs text-muted-foreground">
      {series.map((s, i) => (
        <li key={`${s.name}-${s.flow_version_id ?? ''}`} className="flex items-center gap-1.5">
          <PatternSwatch index={i} />
          {seriesLabel(s, series.length)}
        </li>
      ))}
    </ul>
  );
}

function scaleMax(view: ProjectTileView): number {
  const values = view.series.flatMap((s) => s.points.flatMap((p) => (p.value == null ? [] : [p.value])));
  return Math.max(1, ...values);
}

/** One line per series on one scale; a gap breaks the line, a lone point is a dot. */
function LineChart(props: { readonly view: ProjectTileView }): ReactElement {
  const { view } = props;
  const max = scaleMax(view);
  const n = Math.max(1, (view.series[0]?.points.length ?? 1) - 1);
  const x = (i: number): number => (i / n) * 300;
  const y = (v: number): number => 96 - (v / max) * 92;
  return (
    <svg role="img" aria-label={tr('projectDash.lineChart', { title: view.tile.title })} viewBox="0 0 300 100" className="h-28 w-full text-primary" preserveAspectRatio="none">
      {view.series.map((s, si) => {
        let path = '';
        let drawing = false;
        const dots: number[] = [];
        s.points.forEach((p, i) => {
          if (p.value == null) {
            drawing = false;
            return;
          }
          const lone = (s.points[i - 1]?.value ?? null) === null && (s.points[i + 1]?.value ?? null) === null;
          if (lone) dots.push(i);
          path += `${drawing ? 'L' : 'M'}${x(i).toFixed(1)} ${y(p.value).toFixed(1)} `;
          drawing = true;
        });
        return (
          <g key={`${s.name}-${s.flow_version_id ?? ''}`} data-testid={`dashboard-line-${view.tile.id}-${String(si)}`}>
            <path d={path} fill="none" stroke="currentColor" strokeWidth="1.5" strokeDasharray={DASHES[si % DASHES.length]} vectorEffect="non-scaling-stroke" />
            {dots.map((i) => <circle key={i} cx={x(i)} cy={y(s.points[i]?.value ?? 0)} r="2" fill="currentColor" />)}
          </g>
        );
      })}
    </svg>
  );
}

/** Bars per bucket, side by side per series: solid, outlined, then dashed outlines. */
function BarChart(props: { readonly view: ProjectTileView }): ReactElement {
  const { view } = props;
  const max = scaleMax(view);
  const buckets = view.series[0]?.points.length ?? 0;
  const slot = 300 / Math.max(1, buckets);
  const width = (slot * 0.8) / Math.max(1, view.series.length);
  return (
    <svg role="img" aria-label={tr('projectDash.barChart', { title: view.tile.title })} viewBox="0 0 300 100" className="h-28 w-full text-primary" preserveAspectRatio="none">
      {view.series.map((s, si) =>
        s.points.map((p, i) => {
          if (p.value == null) return null;
          const h = (p.value / max) * 92;
          return (
            <rect key={`${String(si)}-${String(i)}`} x={i * slot + slot * 0.1 + si * width} y={96 - h} width={Math.max(0.5, width - 0.5)} height={h}
              fill={si === 0 ? 'currentColor' : 'none'} stroke="currentColor" strokeWidth="1" strokeDasharray={si < 2 ? '' : DASHES[si % DASHES.length]} vectorEffect="non-scaling-stroke" />
          );
        }),
      )}
    </svg>
  );
}

function BigNumber(props: { readonly view: ProjectTileView; readonly bucket: DashboardBucket }): ReactElement {
  const { view } = props;
  return (
    <ul className="space-y-1">
      {view.series.map((s) => {
        const known = s.points.flatMap((p) => (p.value == null ? [] : [p.value]));
        const last = known.at(-1);
        const before = known.at(-2);
        const key = `${s.name}-${s.flow_version_id ?? ''}`;
        return (
          <li key={key} className="flex items-baseline gap-2">
            <span data-testid={`dashboard-number-${view.tile.id}`} className="text-2xl font-semibold tabular-nums text-foreground">
              {last === undefined ? '—' : formatValue(last, view.unit)}
            </span>
            {last !== undefined && before !== undefined ? (
              <span className="text-xs tabular-nums text-muted-foreground">{tr(props.bucket === 'week' ? 'projectDash.changeWeek' : 'projectDash.changeDay', { change: `${last - before >= 0 ? '+' : '−'}${formatValue(Math.abs(last - before), null)}` })}</span>
            ) : null}
            {view.series.length > 1 ? <span className="text-2xs text-muted-foreground">{seriesLabel(s, view.series.length)}</span> : null}
          </li>
        );
      })}
    </ul>
  );
}

function SeriesTable(props: { readonly view: ProjectTileView; readonly bucket: DashboardBucket }): ReactElement {
  const { view, bucket } = props;
  const rows = view.series[0]?.points.map((p) => p.bucket_start_utc_ms) ?? [];
  return (
    <table data-testid={`dashboard-table-${view.tile.id}`} className="w-full text-left text-xs">
      <caption className="sr-only">{view.tile.title}</caption>
      <thead>
        <tr className="text-muted-foreground">
          <th scope="col" className="py-1 font-medium">{bucket === 'week' ? tr('projectDash.week') : tr('projectDash.day')}</th>
          {view.series.map((s) => <th key={`${s.name}-${s.flow_version_id ?? ''}`} scope="col" className="py-1 font-medium">{seriesLabel(s, view.series.length)}</th>)}
        </tr>
      </thead>
      <tbody>
        {rows.map((start, i) => (
          <tr key={start} className="border-t border-border">
            <th scope="row" className="py-1 font-normal tabular-nums text-muted-foreground">{bucketLabel(start, bucket)}</th>
            {view.series.map((s) => {
              const value = s.points[i]?.value ?? null;
              return (
                <td key={`${s.name}-${s.flow_version_id ?? ''}`} className="py-1 tabular-nums text-foreground">
                  {value === null ? <span aria-label={tr('projectDash.noSession')}>—</span> : formatValue(value, view.unit)}
                </td>
              );
            })}
          </tr>
        ))}
      </tbody>
    </table>
  );
}

function TileBody(props: { readonly view: ProjectTileView; readonly bucket: DashboardBucket }): ReactElement {
  const { view, bucket } = props;
  if (view.series.length === 0) return <p className="text-xs text-muted-foreground">{tr('projectDash.noFinished')}</p>;
  switch (view.tile.mode) {
    case 'big_number':
      return <BigNumber view={view} bucket={bucket} />;
    case 'line':
      return <LineChart view={view} />;
    case 'bars':
      return <BarChart view={view} />;
    case 'table':
      return <SeriesTable view={view} bucket={bucket} />;
    default:
      return view.tile.mode satisfies never;
  }
}

function Tile(props: {
  readonly view: ProjectTileView;
  readonly bucket: DashboardBucket;
  readonly onMode: (mode: ProjectTileMode) => void;
  readonly onRemove: () => void;
}): ReactElement {
  const { view } = props;
  const id = view.tile.id;
  return (
    <section {...part('card')} data-testid={`dashboard-tile-${id}`} aria-label={view.tile.title} className="space-y-3 rounded-lg border border-border bg-card p-4 shadow-card">
      <div className="flex items-start justify-between gap-2">
        <h3 className="text-mid font-medium text-foreground">{view.tile.title}</h3>
        <div className="flex items-center gap-0.5">
          {MODES.map((m) => (
            <Button key={m.id} variant="ghost" size="sm" testId={`dashboard-mode-${id}-${m.id}`} ariaPressed={view.tile.mode === m.id} onClick={() => { props.onMode(m.id); }}>
              {m.label}
            </Button>
          ))}
          <Button variant="ghost" size="sm" testId={`dashboard-remove-${id}`} ariaLabel={tr('projectDash.remove', { title: view.tile.title })} onClick={props.onRemove}><Icon name="trash-2" /></Button>
        </div>
      </div>
      <TileBody view={view} bucket={props.bucket} />
      {view.series.length > 0 && view.tile.mode !== 'table' ? <Legend view={view} /> : null}
      {(view.other_units ?? []).length > 0 ? (
        <p data-testid={`dashboard-other-units-${id}`} className="text-2xs text-muted-foreground">
          {tr('projectDash.otherUnits', { units: (view.other_units ?? []).join(', ') })}
        </p>
      ) : null}
    </section>
  );
}

function AddTileForm(props: { readonly onAdd: (title: string, source: string, pin: string, mode: ProjectTileMode) => Promise<boolean> }): ReactElement {
  const [title, setTitle] = useState('');
  const [source, setSource] = useState<string>('succeeded');
  const [pin, setPin] = useState('');
  const [mode, setMode] = useState<ProjectTileMode>('line');
  const submit = (event: FormEvent): void => {
    event.preventDefault();
    void props.onAdd(title, source, pin, mode).then((ok) => { if (ok) { setTitle(''); setPin(''); } });
  };
  const options = [...Object.keys(PROJECT_MEASURES).map((k) => ({ value: k, label: measureLabel(k) })), { value: 'pin', label: tr('projectDash.pinned') }];
  return (
    <form {...part('panel')} data-testid="dashboard-add-form" onSubmit={submit} className="grid grid-cols-1 items-end gap-3 rounded-lg border border-border bg-card p-4 md:grid-cols-5">
      <label className="space-y-1 text-xs text-muted-foreground">
        {tr('projectDash.title')}
        <Input testId="dashboard-add-title" value={title} onChange={(e) => { setTitle(e.currentTarget.value); }} placeholder={tr('projectDash.titlePlaceholder')} />
      </label>
      <NativeSelect id="dashboard-add-source" label={tr('projectDash.shows')} testId="dashboard-add-source" value={source} onChange={setSource} options={options} />
      {source === 'pin' ? (
        <label className="space-y-1 text-xs text-muted-foreground">
          {tr('projectDash.pinName')}
          <Input testId="dashboard-add-pin" value={pin} onChange={(e) => { setPin(e.currentTarget.value); }} placeholder="coverage" />
        </label>
      ) : <span />}
      <NativeSelect id="dashboard-add-mode" label={tr('projectDash.drawnAs')} testId="dashboard-add-mode" value={mode} onChange={(v) => { const m = MODES.find((x) => x.id === v); if (m !== undefined) setMode(m.id); }} options={MODES.map((m) => ({ value: m.id, label: m.label }))} />
      <Button type="submit" testId="dashboard-add-submit" disabled={title.trim().length === 0 || (source === 'pin' && pin.trim().length === 0)}><Icon name="plus" />{tr('projectDash.addTile')}</Button>
    </form>
  );
}

const RANGES: readonly { readonly value: string; readonly label: string }[] = (['7', '30', '90'] as const).map((value) => ({
  value,
  get label(): string { return tr(`projectDash.range.${value}`); },
}));

/** The project's Dashboard: tiles the person keeps, read from the daemon's stored session numbers. */
export function ProjectDashboardTab(props: ProjectDashboardTabProps): ReactElement {
  const { project, client } = props;
  useI18n();
  const [filter, setFilter] = useState<ProjectDashboardFilter>({});
  const [range, setRange] = useState<string>('30');
  const [dashboard, setDashboard] = useState<ProjectDashboardResponse | null>(null);
  const [error, setError] = useState<string | null>(null);
  const load = client?.getProjectDashboard;

  const reload = useCallback((): void => {
    if (load === undefined) return;
    load(project.id, filter).then(
      (next) => { setDashboard(next); setError(null); },
      () => { setError(tr('projectDash.readFailed')); },
    );
  }, [load, project.id, filter]);
  useEffect(() => { reload(); }, [reload]);

  if (client === null || load === undefined) {
    return <p className="text-xs text-muted-foreground">{tr('projectDash.needsDaemon')}</p>;
  }
  const act = (call: Promise<unknown> | undefined): Promise<boolean> =>
    (call ?? Promise.resolve()).then(() => { reload(); return true; }, () => { setError(tr('projectDash.saveFailed')); return false; });
  const pickRange = (value: string): void => {
    setRange(value);
    setFilter((f) => {
      const { from_utc_ms: _drop, ...rest } = f;
      return value === '30' ? rest : { ...rest, from_utc_ms: Date.now() - Number(value) * DAY_MS };
    });
  };
  const flowOptions = [{ value: '', label: tr('projectDash.everyFlow') }, ...(dashboard?.flows ?? []).map((f) => ({ value: f.id, label: f.label }))];
  const triggerOptions = [{ value: '', label: tr('projectDash.anyStart') }, ...(dashboard?.triggers ?? []).map((t) => ({ value: t.id, label: t.label }))];
  const bucket = dashboard?.bucket ?? 'day';
  const download = client.downloadProjectDashboardCsv;
  const downloadCsv = (): void => {
    if (download === undefined) return;
    download(project.id, filter).then((blob) => { saveFile(blob, 'dashboard.csv'); }, () => { setError(tr('projectDash.csvFailed')); });
  };

  return (
    <div data-testid="project-dashboard" className="space-y-4">
      <div className="flex flex-wrap items-end justify-between gap-3">
        <SectionHeading title={tr('projectDash.heading')} count={dashboard?.tiles.length ?? 0} />
        <div className="flex flex-wrap items-end gap-3">
          <NativeSelect id="dashboard-flow" label={tr('projectDash.flow')} testId="dashboard-filter-flow" value={filter.flow_id ?? ''} options={flowOptions}
            onChange={(v) => { setFilter((f) => { const { flow_id: _drop, ...rest } = f; return v === '' ? rest : { ...rest, flow_id: v }; }); }} />
          <NativeSelect id="dashboard-trigger" label={tr('projectDash.startedBy')} testId="dashboard-filter-trigger" value={filter.trigger_id ?? ''} options={triggerOptions}
            onChange={(v) => { setFilter((f) => { const { trigger_id: _drop, ...rest } = f; return v === '' ? rest : { ...rest, trigger_id: v }; }); }} />
          <NativeSelect id="dashboard-range" label={tr('projectDash.time')} testId="dashboard-filter-range" value={range} options={RANGES} onChange={pickRange} />
          <NativeSelect id="dashboard-bucket" label={tr('projectDash.by')} testId="dashboard-filter-bucket" value={filter.bucket ?? 'day'} options={[{ value: 'day', label: tr('projectDash.day') }, { value: 'week', label: tr('projectDash.week') }]}
            onChange={(v) => { setFilter((f) => ({ ...f, bucket: v === 'week' ? 'week' : 'day' })); }} />
          {download !== undefined ? (
            <Button type="button" variant="ghost" size="sm" testId="dashboard-csv" onClick={downloadCsv}>
              <Icon name="download" className="size-3.5" aria-hidden="true" />CSV
            </Button>
          ) : null}
        </div>
      </div>
      {error !== null ? <p role="alert" data-testid="dashboard-error" className="text-xs text-status-error">{error}</p> : null}
      <AddTileForm
        onAdd={(title, source, pin, mode) => {
          const measure = Object.keys(PROJECT_MEASURES).find((k): k is ProjectMeasure => k === source);
          const tileSource = measure === undefined ? { kind: 'pin' as const, pin_name: pin.trim() } : { kind: 'measure' as const, measure };
          return act(client.createProjectTile?.(project.id, { title: title.trim(), source: tileSource, mode }));
        }}
      />
      {dashboard !== null && dashboard.tiles.length === 0 ? (
        <p className="text-xs text-muted-foreground">{tr('projectDash.noTiles')}</p>
      ) : null}
      <div className="grid grid-cols-1 gap-3 lg:grid-cols-2">
        {(dashboard?.tiles ?? []).map((view) => (
          <Tile
            key={view.tile.id}
            view={view}
            bucket={bucket}
            onMode={(mode) => { void act(client.updateProjectTile?.(project.id, view.tile.id, { mode })); }}
            onRemove={() => { void act(client.deleteProjectTile?.(project.id, view.tile.id)); }}
          />
        ))}
      </div>
    </div>
  );
}

/** Saves a file the daemon made; a window that cannot download files saves nothing. */
export function saveFile(blob: Blob, name: string): void {
  if (typeof document === 'undefined' || typeof URL.createObjectURL !== 'function') return;
  const url = URL.createObjectURL(blob);
  const anchor = document.createElement('a');
  anchor.href = url;
  anchor.download = name;
  document.body.appendChild(anchor);
  try {
    anchor.click();
  } finally {
    anchor.remove();
    URL.revokeObjectURL(url);
  }
}
