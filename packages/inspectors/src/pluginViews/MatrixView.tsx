import { useMemo } from 'react';
import type { ReactElement } from 'react';
import type { PluginMatrixCell, PluginMatrixNote, PluginMatrixScore, PluginViewData } from '@prometheon/contracts';
import { Badge, Button, cn, formatNumber, part, useI18n } from '@prometheon/ui';
import { Badges, CallBar, Entries, InlineSlot, Metric, TONE_TEXT, usePluginViewActions } from './viewParts';

type MatrixData = Extract<PluginViewData, { kind: 'matrix' }>;

/**
 * A score as the scorer wrote it: `4 / 5`, a word (`won`), or both. Each score is its own figure:
 * the host never adds, averages or weighs them (D-089).
 */
function ScoreFigure(props: { readonly score: PluginMatrixScore }): ReactElement {
  const { locale } = useI18n();
  const { label, value, out_of: outOf, text, tone, reason } = props.score;
  const figure = value == null ? null : outOf == null ? formatNumber(value, locale) : `${formatNumber(value, locale)} / ${formatNumber(outOf, locale)}`;
  return (
    <li className="text-xs" data-testid="plugin-matrix-score">
      <span className="text-muted-foreground">{label}</span>{' '}
      <span className={cn('font-medium tabular-nums', tone != null ? TONE_TEXT[tone] : 'text-foreground')}>
        {[figure, text].filter((piece) => piece != null).join(' ') || '—'}
      </span>
      {reason != null ? <span className="block text-muted-foreground">{reason}</span> : null}
    </li>
  );
}

function CellView(props: { readonly cell: PluginMatrixCell; readonly place: string; readonly title: string }): ReactElement {
  const { cell, place } = props;
  const ctx = usePluginViewActions();
  const { t } = useI18n();
  const scores = cell.scores ?? [];
  const metrics = cell.metrics ?? [];
  const toggles = cell.toggles ?? [];
  return (
    <div className="min-w-0 space-y-1.5" data-testid={`plugin-matrix-cell-${cell.row}-${cell.column}`}>
      {cell.status != null || cell.busy === true || (cell.badges ?? []).length > 0 ? (
        <div className="flex flex-wrap items-center gap-1">
          {cell.busy === true ? <span role="status" aria-label={t('pluginView.matrix.busy')} className="size-2 animate-pulse rounded-full bg-status-running" /> : null}
          {cell.status != null ? <Badge tone={cell.status.tone ?? 'neutral'}>{cell.status.label}</Badge> : null}
          <Badges badges={cell.badges} />
        </div>
      ) : null}
      {scores.length > 0 ? <ul className="space-y-0.5">{scores.map((s, i) => <ScoreFigure key={i} score={s} />)}</ul> : null}
      {metrics.length > 0 ? <div className="flex flex-wrap gap-x-3 gap-y-0.5">{metrics.map((m, i) => <Metric key={i} metric={m} />)}</div> : null}
      {cell.text != null ? <p className="line-clamp-4 whitespace-pre-wrap break-words text-xs text-foreground">{cell.text}</p> : null}
      {toggles.length > 0 || (cell.actions ?? []).length > 0 ? (
        <div className="flex flex-wrap items-center gap-1">
          {toggles.map((toggle, i) => (
            <Button
              key={i} variant={toggle.pressed ? 'secondary' : 'ghost'} size="xs" ariaPressed={toggle.pressed}
              disabled={ctx === null || ctx.busy || toggle.action.disabled_reason != null} title={toggle.action.disabled_reason ?? undefined}
              testId={`plugin-matrix-toggle-${cell.row}-${cell.column}-${String(i)}`}
              onClick={(): void => { if (ctx !== null) void ctx.run(toggle.action, place); }}
            >
              {toggle.label}
            </Button>
          ))}
          <CallBar calls={cell.actions} place={place} title={props.title} />
        </div>
      ) : null}
    </div>
  );
}

function Note(props: { readonly note: PluginMatrixNote }): ReactElement {
  const { note } = props;
  return (
    <div className="space-y-1 text-xs">
      <p>
        {note.title != null ? <span className={cn('mr-2 font-medium', note.tone != null ? TONE_TEXT[note.tone] : 'text-foreground')}>{note.title}</span> : null}
        <span className={cn('whitespace-pre-wrap', note.title == null && note.tone != null ? TONE_TEXT[note.tone] : 'text-foreground')}>{note.text}</span>
      </p>
      <Entries entries={note.entries} />
    </div>
  );
}

/**
 * Rows × columns of cells (docs/PLUGINS.md §8.4): cases against versions, inputs against models.
 * A pair without a cell is drawn as `empty_cell_text`; what a cell's action answers inline is
 * drawn under its row.
 */
export function MatrixView(props: { readonly data: MatrixData; readonly place: string }): ReactElement {
  const { data, place } = props;
  const { t } = useI18n();
  const byRowAndColumn = useMemo((): ReadonlyMap<string, ReadonlyMap<string, PluginMatrixCell>> => {
    const rows = new Map<string, Map<string, PluginMatrixCell>>();
    for (const cell of data.cells) {
      let cols = rows.get(cell.row);
      if (cols === undefined) {
        cols = new Map<string, PluginMatrixCell>();
        rows.set(cell.row, cols);
      }
      cols.set(cell.column, cell);
    }
    return rows;
  }, [data.cells]);
  if (data.rows.length === 0 || data.columns.length === 0) {
    return <p className="text-sm text-muted-foreground" data-testid="plugin-view-matrix">{data.empty_text ?? t('pluginView.empty')}</p>;
  }
  const span = data.columns.length + 1;
  return (
    <div className="space-y-2" data-testid="plugin-view-matrix">
      <div className="overflow-x-auto">
        <table {...part('table')} className="w-full border-collapse text-left text-sm">
          <thead>
            <tr {...part('table-row')}>
              <th scope="col" {...part('table-cell', { variant: 'head' })} className="px-2 py-2 align-bottom text-xs font-medium text-muted-foreground">{data.corner_label ?? ''}</th>
              {data.columns.map((c) => (
                <th key={c.id} scope="col" {...part('table-cell', { variant: 'head' })} className="min-w-48 px-2 py-2 align-bottom font-medium text-foreground">
                  <div className="flex items-start justify-between gap-2">
                    <div className="min-w-0 space-y-0.5">
                      <p className="break-words">{c.label}</p>
                      {c.description != null ? <p className="text-xs font-normal text-muted-foreground">{c.description}</p> : null}
                      <Badges badges={c.badges} />
                    </div>
                    <CallBar calls={c.actions} place={`${place}/column:${c.id}`} title={c.label} />
                  </div>
                </th>
              ))}
            </tr>
          </thead>
          <tbody>
            {data.rows.flatMap((r) => {
              const rowCells = byRowAndColumn.get(r.id);
              return [
              <tr key={r.id} {...part('table-row')} className="border-t border-border align-top">
                <th scope="row" {...part('table-cell', { variant: 'head' })} className="min-w-40 px-2 py-2 text-left font-medium text-foreground">
                  <p className="break-words">{r.label}</p>
                  {r.description != null ? <p className="text-xs font-normal text-muted-foreground">{r.description}</p> : null}
                  <div className="mt-1"><CallBar calls={r.actions} place={`${place}/row:${r.id}`} title={r.label} /></div>
                </th>
                {data.columns.map((c) => {
                  const cell = rowCells?.get(c.id);
                  return (
                    <td key={c.id} {...part('matrix-cell', cell?.status?.tone != null ? { tone: cell.status.tone } : undefined)} className="px-2 py-2">
                      {cell !== undefined ? (
                        <CellView cell={cell} place={`${place}/cell:${r.id}/${c.id}`} title={`${r.label} · ${c.label}`} />
                      ) : (
                        <span className="text-xs text-muted-foreground">{data.empty_cell_text ?? '—'}</span>
                      )}
                    </td>
                  );
                })}
              </tr>,
              ...(r.notes ?? []).map((note, i) => (
                <tr key={`${r.id}-note-${String(i)}`} {...part('table-row')}><td colSpan={span} {...part('table-cell', { variant: 'body' })} className="px-2 pb-2"><Note note={note} /></td></tr>
              )),
              <InlineSlot key={`${r.id}-answer`} colSpan={span} places={[`${place}/row:${r.id}`, ...data.columns.map((c) => `${place}/cell:${r.id}/${c.id}`)]} />,
              ];
            })}
          </tbody>
        </table>
      </div>
      <InlineSlot places={data.columns.map((c) => `${place}/column:${c.id}`)} />
    </div>
  );
}
