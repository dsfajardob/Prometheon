import { useEffect, useId, useMemo, useRef, useState } from 'react';
import type { ReactElement, ReactNode } from 'react';
import { PLUGIN_ACTION_ARGUMENTS_MAX_BYTES, PluginViewUnreadable, parsePluginActionAnswer, utf8ByteLength } from '@prometheon/contracts';
import type {
  PluginActionAnswer, PluginActionCall, PluginActionDef, PluginConfirm, PluginFormField, PluginGraphEdge, PluginHostApi, PluginSettingField,
  PluginSurfaceDef, PluginSurfaceScope, PluginTone, PluginToolResult, PluginViewData, Value,
} from '@prometheon/contracts';
import {
  ActionMenu, Alert, AlertDescription, AlertDialog, AlertDialogContent, AlertDialogDescription, AlertDialogFooter, AlertDialogHeader,
  AlertDialogTitle, AlertTitle, Badge, Button, Card, CardDescription, CardHeader, CardTitle, Dialog, DialogContent, DialogDescription, DialogHeader,
  DialogTitle, DrawerShell, DropdownMenuItem, Input, SectionHeading, StatTile, cn, formatNumber, formatTime, getLocale, part, translate, useI18n,
} from '@prometheon/ui';
import { UnifiedDiffViewer } from '../outputs/UnifiedDiffViewer';
import { FormView, defaultPatternChecker } from './FormView';
import { MatrixView } from './MatrixView';
import { ProposalsView } from './ProposalsView';
import { RunsView } from './RunsView';
import { StackView } from './StackView';
import {
  Badges, CallBar, DiffLines, Entries, InlineSlot, PluginViewActionsContext, TONE_TEXT, ToneDot, cellText, formatValue, lineDiff, usePluginViewActions,
} from './viewParts';
import type { InlineAnswer, PatternChecker, PluginViewActions } from './viewParts';

export interface PluginViewRendererProps {
  readonly surface: PluginSurfaceDef;
  /** The manifest's actions this surface offers, in the surface's order. */
  readonly actions: readonly PluginActionDef[];
  /**
   * Every action of the manifest: the buttons inside the data (a row's, a cell's, a form's)
   * name them. The surface's own `actions` when missing.
   */
  readonly declaredActions?: readonly PluginActionDef[] | undefined;
  /** The daemon's review says the plugin spends quota: every action asks first. */
  readonly confirmActions: boolean;
  readonly host: Pick<PluginHostApi, 'loadData' | 'runAction'> & Partial<Pick<PluginHostApi, 'openSurface' | 'listChoices' | 'runs' | 'proposals'>>;
  /** Where this surface is drawn, forwarded to data placeholder resolution and action scope. */
  readonly scope?: PluginSurfaceScope | undefined;
  /** Why the surface cannot be read or acted on here (no project open); nothing is loaded then. */
  readonly unavailable?: string | null | undefined;
  /** Runs a form's `pattern`; the app's worker, cut after 50 ms, when missing. */
  readonly checkPattern?: PatternChecker | undefined;
}

const MAX_TABLE_ROWS = 500;
const MAX_DRAWN_ITEMS = 500;
const MAX_DRAWN_CARDS = 200;
/** How long an answer's Undo stays beside its message. */
const UNDO_MS = 10_000;
/** Where a surface's own buttons, and the form of an action, are clicked. */
const SURFACE_PLACE = 'surface';
const ACTION_FORM_PLACE = 'surface/form';

/** An argument without a default can only come from the user: the action opens its form. */
const needsForm = (action: PluginActionDef): boolean => (action.arguments ?? []).some((f) => f.default_value == null);

const messageOf = (err: unknown): string => (err instanceof Error ? err.message : String(err));

function outcomeSentence(label: string, result: PluginToolResult): string {
  const locale = getLocale();
  switch (result.outcome) {
    case 'ok': return translate(locale, result.is_error ? 'pluginView.outcome.error' : 'pluginView.outcome.ok', { label });
    case 'failed': return translate(locale, 'pluginView.outcome.failed', { label, message: result.message });
    case 'timed_out': return translate(locale, 'pluginView.outcome.timedOut', { label });
    case 'cancelled': return translate(locale, 'pluginView.outcome.cancelled', { label });
    case 'output_too_large': return translate(locale, 'pluginView.outcome.tooLarge', { label });
    default: return result satisfies never;
  }
}

/**
 * The form of an action's argument schema: what a surface button asks before it runs.
 * `PluginSettingField` has no `required` flag, so arguments without defaults stay optional here
 * and empty values are omitted on send; the plugin's tool checks any mutual requirements.
 */
function actionFormFields(action: PluginActionDef): PluginFormField[] {
  return (action.arguments ?? []).map((arg: PluginSettingField): PluginFormField => {
    const base = { key: arg.key, label: arg.label, required: false, help: arg.description ?? null, default_value: arg.default_value ?? null };
    const bounds = { min: arg.min ?? null, max: arg.max ?? null };
    switch (arg.field_type) {
      case 'string': return { ...base, field: { type: 'text' } };
      case 'integer': return { ...base, field: { type: 'number', integer: true, ...bounds } };
      case 'number': return { ...base, field: { type: 'number', ...bounds } };
      case 'boolean': return { ...base, default_value: arg.default_value ?? false, field: { type: 'boolean' } };
      case 'enum': return { ...base, field: { type: 'select', options: (arg.options ?? []).map((o) => ({ value: o, label: o })) } };
      default: return arg.field_type satisfies never;
    }
  });
}

// ── The classic kinds, with their D-094 parts ──────────────────────────────────────────

type TableData = Extract<PluginViewData, { kind: 'table' }>;

function TableView(props: { readonly data: TableData; readonly place: string }): ReactElement {
  const { data, place } = props;
  const { locale, t } = useI18n();
  const ctx = usePluginViewActions();
  const [filter, setFilter] = useState('');
  const [sort, setSort] = useState<{ readonly column: number; readonly up: boolean } | null>(null);
  const formats = data.column_formats ?? [];
  const extras = data.row_extras ?? [];
  const withActions = extras.some((x) => (x.actions ?? []).length > 0);
  const order = useMemo(() => {
    const needle = filter.trim().toLowerCase();
    const f = data.filter ?? null;
    let rows = data.rows.map((_, i) => i);
    if (f !== null && needle !== '') {
      rows = rows.filter((i) => {
        const text = cellText(data.rows[i]?.[f.column]).toLowerCase();
        return f.prefix === true ? text.startsWith(needle) : text.includes(needle);
      });
    }
    if (sort !== null) {
      const key = (i: number): Value | undefined => data.rows[i]?.[sort.column];
      rows = [...rows].sort((a, b) => {
        const x = key(a);
        const y = key(b);
        const cmp = typeof x === 'number' && typeof y === 'number' ? x - y : cellText(x).localeCompare(cellText(y), locale, { numeric: true });
        return sort.up ? cmp : -cmp;
      });
    }
    return rows;
  }, [data, filter, sort, locale]);
  if (data.rows.length === 0 && data.empty_text != null) {
    return <p className="text-sm text-muted-foreground" data-testid="plugin-view-table">{data.empty_text}</p>;
  }
  const span = data.columns.length + (withActions ? 1 : 0);
  const shown = order.slice(0, MAX_TABLE_ROWS);
  return (
    <div className="min-w-0 space-y-2">
      {data.filter != null ? (
        <Input
          value={filter} placeholder={data.filter.placeholder ?? t('pluginView.filter')} ariaLabel={data.filter.placeholder ?? t('pluginView.filter')}
          className="max-w-xs" testId="plugin-table-filter" onChange={(e): void => { setFilter(e.currentTarget.value); }}
        />
      ) : null}
      <div className="overflow-x-auto">
      <table {...part('table')} className="w-full text-left text-sm tabular-nums" data-testid="plugin-view-table">
        <thead className="text-muted-foreground">
          <tr {...part('table-row')}>
            {data.columns.map((c, i) => {
              const fmt = formats[i];
              const sorted = sort?.column === i ? sort : null;
              return (
                <th key={i} scope="col" {...part('table-cell', { variant: 'head' })} className="px-2 py-1 align-bottom font-medium" aria-sort={sorted === null ? undefined : sorted.up ? 'ascending' : 'descending'}>
                  {fmt?.sortable === true ? (
                    <Button variant="ghost" size="xs" testId={`plugin-table-sort-${String(i)}`} onClick={(): void => { setSort(sorted === null ? { column: i, up: true } : sorted.up ? { column: i, up: false } : null); }}>
                      {c}{sorted === null ? '' : sorted.up ? ' ↑' : ' ↓'}
                    </Button>
                  ) : c}
                  {fmt?.description != null ? <span className="block text-xs font-normal">{fmt.description}</span> : null}
                </th>
              );
            })}
            {withActions ? <th scope="col" {...part('table-cell', { variant: 'head' })} className="px-2 py-1"><span className="sr-only">{t('pluginView.rowActions')}</span></th> : null}
          </tr>
        </thead>
        <tbody>
          {shown.flatMap((r) => {
            const row = data.rows[r] ?? [];
            const extra = extras[r];
            const rowPlace = `${place}/row:${String(r)}`;
            const open = extra?.open ?? null;
            return [
              <tr key={r} {...part('table-row')} className="border-t border-border align-top">
                {data.columns.map((_, i) => {
                  const fmt = formats[i];
                  const text = formatValue(row[i], fmt?.format, locale);
                  const body = fmt?.truncate === true ? <span className="block max-w-96 truncate" title={text}>{text}</span> : text;
                  return (
                    <td key={i} {...part('table-cell', { variant: 'body' })} className={cn('px-2 py-1', fmt?.format === 'mono' && 'font-mono text-xs')}>
                      {i === 0 && (extra?.tone != null || (extra?.badges ?? []).length > 0 || open !== null) ? (
                        <span className="inline-flex items-center gap-2">
                          <ToneDot tone={extra?.tone} />
                          {open !== null ? (
                            <Button variant="link" size="xs" disabled={ctx === null || ctx.busy} testId={`plugin-row-open-${String(r)}`} onClick={(): void => { if (ctx !== null) void ctx.run(open, rowPlace); }}>{body}</Button>
                          ) : body}
                          <Badges badges={extra?.badges} />
                        </span>
                      ) : body}
                    </td>
                  );
                })}
                {withActions ? <td {...part('table-cell', { variant: 'body' })} className="px-2 py-1 text-right"><CallBar calls={extra?.actions} place={rowPlace} title={cellText(row[0])} /></td> : null}
              </tr>,
              ...(extra?.note != null ? [<tr key={`${String(r)}-note`} {...part('table-row')}><td colSpan={span} {...part('table-cell', { variant: 'body' })} className="px-2 pb-1 text-xs text-muted-foreground">{extra.note}</td></tr>] : []),
              <InlineSlot key={`${String(r)}-answer`} colSpan={span} places={[rowPlace]} />,
            ];
          })}
        </tbody>
      </table>
      </div>
      {order.length === 0 && data.rows.length > 0 ? <p className="text-xs text-muted-foreground">{t('pluginView.noMatch')}</p> : null}
      {order.length > MAX_TABLE_ROWS ? (
        <p className="text-xs text-muted-foreground tabular-nums">{t('pluginView.showing', { shown: formatNumber(MAX_TABLE_ROWS, locale), total: formatNumber(order.length, locale) })}</p>
      ) : null}
    </div>
  );
}

function GraphList(props: { readonly data: Extract<PluginViewData, { kind: 'graph' }>; readonly place: string }): ReactElement {
  const { data, place } = props;
  const prefix = useId();
  const domId = (id: string): string => `${prefix}-${id}`;
  const { locale, t } = useI18n();
  const ctx = usePluginViewActions();
  const { labels, outgoing, nodes } = useMemo(() => {
    const out = new Map<string, PluginGraphEdge[]>();
    for (const edge of data.edges) out.set(edge.from, [...(out.get(edge.from) ?? []), edge]);
    // The node the graph is about comes first; the others keep the plugin's order.
    const focus = data.focus ?? null;
    const ordered = focus === null ? data.nodes : [...data.nodes.filter((n) => n.id === focus), ...data.nodes.filter((n) => n.id !== focus)];
    return { labels: new Map(data.nodes.map((n) => [n.id, n.label])), outgoing: out, nodes: ordered };
  }, [data]);
  if (data.nodes.length === 0 && data.empty_text != null) return <p className="text-sm text-muted-foreground" data-testid="plugin-view-graph">{data.empty_text}</p>;
  const shown = nodes.slice(0, MAX_DRAWN_ITEMS);
  return (
    <div className="space-y-2">
      {data.summary != null ? <p className="text-xs text-muted-foreground tabular-nums">{data.summary}</p> : null}
      <ol className="space-y-2 text-sm" data-testid="plugin-view-graph">
        {shown.map((node) => {
          const out = outgoing.get(node.id) ?? [];
          const open = node.open ?? null;
          const nodePlace = `${place}/node:${node.id}`;
          const isFocus = data.focus != null && node.id === data.focus;
          const depth = Math.min(Math.max(node.group ?? 0, 0), 3);
          return (
            <li
              key={node.id} id={domId(node.id)} tabIndex={-1} {...part('row')}
              className={cn('min-w-0 break-words rounded-md px-2 py-1 focus-visible:bg-muted/50 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/45', isFocus && 'bg-muted/50', depth === 1 && 'ml-4', depth === 2 && 'ml-8', depth === 3 && 'ml-12')}
            >
              <span className="inline-flex flex-wrap items-center gap-2">
                <ToneDot tone={node.tone} />
                {open !== null ? (
                  <Button variant="link" size="xs" disabled={ctx === null || ctx.busy} testId={`plugin-node-open-${node.id}`} onClick={(): void => { if (ctx !== null) void ctx.run(open, nodePlace); }}>{node.label}</Button>
                ) : (
                  <span className={cn('text-foreground', depth === 0 && 'font-medium')}>{node.label}</span>
                )}
                {node.badge != null ? <Badge tone={node.badge.tone ?? 'neutral'}>{node.badge.label}</Badge> : null}
              </span>
              {node.subtitle != null ? <span className="block font-mono text-xs text-muted-foreground">{node.subtitle}</span> : null}
              {out.length > 0 ? (
                <span className="ml-2 text-muted-foreground">
                  {t('pluginView.leadsTo')}
                  {out.map((edge, i) => (
                    <span key={`${edge.to}-${String(i)}`} className={cn(edge.emphasis === true && 'font-medium text-foreground')}>
                      {i > 0 ? ', ' : null}
                      <Button variant="link" size="xs" onClick={(): void => { document.getElementById(domId(edge.to))?.focus(); }}>
                        {labels.get(edge.to) ?? edge.to}
                      </Button>
                      {edge.label != null ? ` (${edge.label})` : null}
                    </span>
                  ))}
                </span>
              ) : null}
              <InlineSlot places={[nodePlace]} />
            </li>
          );
        })}
      </ol>
      {nodes.length > MAX_DRAWN_ITEMS ? (
        <p className="text-xs text-muted-foreground tabular-nums">{t('pluginView.showing', { shown: formatNumber(MAX_DRAWN_ITEMS, locale), total: formatNumber(nodes.length, locale) })}</p>
      ) : null}
    </div>
  );
}

const ALERT_VARIANT: Readonly<Record<PluginTone, 'default' | 'destructive' | 'warning' | 'success'>> = {
  neutral: 'default', info: 'default', success: 'success', warning: 'warning', danger: 'destructive',
};

/**
 * Draws one declared view; every plugin string is plain React text (no HTML, no markdown, no
 * URL, no colour). Its buttons work inside a `PluginViewRenderer`, and are disabled elsewhere.
 */
export function PluginViewBody(props: { readonly data: PluginViewData; readonly place?: string | undefined }): ReactElement | null {
  const { data, place = 'view' } = props;
  const { locale, t } = useI18n();
  switch (data.kind) {
    case 'table':
      return <TableView data={data} place={place} />;
    case 'key_value': {
      const shownEntries = data.entries.slice(0, MAX_DRAWN_ITEMS);
      const list = data.format === 'tiles' ? (
        <div className="grid min-w-0 grid-cols-[repeat(auto-fill,minmax(10rem,1fr))] gap-3" data-testid="plugin-view-key-value">
          {shownEntries.map((e, i) => <StatTile key={i} label={e.label} value={e.value} />)}
        </div>
      ) : (
        <dl className="grid min-w-0 grid-cols-[minmax(0,12rem)_minmax(0,1fr)] gap-x-4 gap-y-1 text-sm" data-testid="plugin-view-key-value">
          {shownEntries.map((e, i) => [
            <dt key={`k${String(i)}`} className="min-w-0 break-words text-muted-foreground">{e.label}</dt>,
            <dd key={`v${String(i)}`} className="min-w-0 break-words text-foreground tabular-nums">{e.value}</dd>,
          ])}
        </dl>
      );
      if (data.entries.length <= MAX_DRAWN_ITEMS) return list;
      return (
        <div className="space-y-2">
          {list}
          <p className="text-xs text-muted-foreground tabular-nums">{t('pluginView.showing', { shown: formatNumber(MAX_DRAWN_ITEMS, locale), total: formatNumber(data.entries.length, locale) })}</p>
        </div>
      );
    }
    case 'cards': {
      if (data.cards.length === 0 && data.empty_text != null) return <p className="text-sm text-muted-foreground" data-testid="plugin-view-cards">{data.empty_text}</p>;
      const shownCards = data.cards.slice(0, MAX_DRAWN_CARDS);
      const grid = (
        <div className="grid min-w-0 grid-cols-[repeat(auto-fit,minmax(min(100%,15rem),1fr))] gap-3" data-testid="plugin-view-cards">
          {shownCards.map((card, i) => {
            const cardPlace = `${place}/card:${String(i)}`;
            const plain = card.badges ?? [];
            return (
              <Card key={i} className="min-w-0">
                <CardHeader className="min-w-0">
                  <div className="flex items-start justify-between gap-2">
                    <CardTitle className="break-words">
                      <span className="inline-flex items-center gap-2"><ToneDot tone={card.tone} />{card.title}</span>
                    </CardTitle>
                    <CallBar calls={card.actions} place={cardPlace} title={card.title} />
                  </div>
                  {card.body != null ? <CardDescription className="break-words">{card.body}</CardDescription> : null}
                  {plain.length > 0 || (card.toned_badges ?? []).length > 0 ? (
                    <div className="flex flex-wrap gap-1">
                      {plain.map((b, j) => <Badge key={`p${String(j)}`}>{b}</Badge>)}
                      <Badges badges={card.toned_badges} />
                    </div>
                  ) : null}
                  <Entries entries={card.entries} />
                  <InlineSlot places={[cardPlace]} />
                </CardHeader>
              </Card>
            );
          })}
        </div>
      );
      if (data.cards.length <= MAX_DRAWN_CARDS) return grid;
      return (
        <div className="space-y-2">
          {grid}
          <p className="text-xs text-muted-foreground tabular-nums">{t('pluginView.showing', { shown: formatNumber(MAX_DRAWN_CARDS, locale), total: formatNumber(data.cards.length, locale) })}</p>
        </div>
      );
    }
    case 'text': {
      const body = data.mono === true
        ? <pre {...part('code')} className="overflow-auto whitespace-pre-wrap rounded-md bg-muted/50 p-2 font-mono text-xs text-foreground" data-testid="plugin-view-text">{data.text}</pre>
        : <p className="min-w-0 break-words whitespace-pre-wrap text-sm text-foreground" data-testid="plugin-view-text">{data.text}</p>;
      if (data.title == null && data.tone == null) return body;
      return (
        <Alert variant={ALERT_VARIANT[data.tone ?? 'neutral']} testId="plugin-view-notice">
          {data.title != null ? <AlertTitle>{data.title}</AlertTitle> : null}
          <AlertDescription>{body}</AlertDescription>
        </Alert>
      );
    }
    case 'diff': {
      if (data.unified != null) {
        return (
          <div className="min-w-0 space-y-2" data-testid="plugin-view-diff">
            {data.path != null ? <p className="min-w-0 break-all font-mono text-xs text-muted-foreground">{data.path}</p> : null}
            <UnifiedDiffViewer patch={data.unified} testIdSuffix="plugin-view" />
          </div>
        );
      }
      if (data.changed_lines_only === true) {
        const changed = lineDiff(data.before, data.after).filter((l) => l.kind !== 'context');
        return (
          <div className="min-w-0 space-y-2" data-testid="plugin-view-diff">
            {data.path != null ? <p className="min-w-0 break-all font-mono text-xs text-muted-foreground">{data.path}</p> : null}
            {changed.length > 0 ? <DiffLines lines={changed} /> : <p className="text-sm text-muted-foreground">{t('pluginView.unchanged')}</p>}
          </div>
        );
      }
      return (
        <div className="min-w-0 space-y-2" data-testid="plugin-view-diff">
          {data.path != null ? <p className="min-w-0 break-all font-mono text-xs text-muted-foreground">{data.path}</p> : null}
          <div className="grid min-w-0 grid-cols-[repeat(auto-fit,minmax(min(100%,14rem),1fr))] gap-3">
            {([[t('mediaCompare.before'), data.before], [t('mediaCompare.after'), data.after]] as const).map(([label, text]) => (
              <div key={label} className="min-w-0 space-y-1">
                <p className="text-xs text-muted-foreground">{label}</p>
                <pre {...part('code')} className="overflow-auto rounded-md bg-muted/50 p-2 font-mono text-xs text-foreground">{text}</pre>
              </div>
            ))}
          </div>
        </div>
      );
    }
    case 'trace': {
      if (data.steps.length === 0 && data.empty_text != null) return <p className="text-sm text-muted-foreground" data-testid="plugin-view-trace">{data.empty_text}</p>;
      const shownSteps = data.steps.slice(0, MAX_DRAWN_ITEMS);
      const list = (
        <ol className="min-w-0 space-y-1 text-sm" data-testid="plugin-view-trace">
          {shownSteps.map((step, i) => {
            const stepPlace = `${place}/step:${String(i)}`;
            return (
              <li key={i} {...part('row')} className="flex min-w-0 gap-3">
                <span className="w-6 shrink-0 text-muted-foreground tabular-nums">{i + 1}</span>
                <span className="min-w-0 flex-1 space-y-1 break-words">
                  <span className="flex flex-wrap items-center gap-2">
                    <span className="break-words text-foreground">{step.label}</span>
                    <Badges badges={step.badges} />
                  </span>
                  {step.detail != null ? <span className="block break-words text-muted-foreground">{step.detail}</span> : null}
                  <Entries entries={step.entries} />
                  <InlineSlot places={[stepPlace]} />
                </span>
                {step.at_utc_ms != null ? <span className="shrink-0 text-xs text-muted-foreground tabular-nums">{formatTime(step.at_utc_ms, locale)}</span> : null}
                <CallBar calls={step.actions} place={stepPlace} title={step.label} />
              </li>
            );
          })}
        </ol>
      );
      if (data.steps.length <= MAX_DRAWN_ITEMS) return list;
      return (
        <div className="space-y-2">
          {list}
          <p className="text-xs text-muted-foreground tabular-nums">{t('pluginView.showing', { shown: formatNumber(MAX_DRAWN_ITEMS, locale), total: formatNumber(data.steps.length, locale) })}</p>
        </div>
      );
    }
    case 'graph':
      return <GraphList data={data} place={place} />;
    case 'form':
      return <FormView data={data} place={place} />;
    case 'matrix':
      return <MatrixView data={data} place={place} />;
    case 'stack':
      return <StackView data={data} place={place} Body={PluginViewBody} />;
    case 'runs':
      return <RunsView data={data} place={place} />;
    case 'proposals':
      return <ProposalsView data={data} place={place} />;
    default:
      return data satisfies never;
  }
}

/** What the user is asked before a call runs, and how the asking ends. */
interface Asking {
  readonly call: PluginActionCall;
  readonly def: PluginActionDef;
  readonly place: string;
  readonly values: Readonly<Record<string, Value>> | undefined;
  readonly confirm: PluginConfirm;
  readonly resolve: (ran: boolean) => void;
}

interface Notice {
  readonly runAction: unknown;
  readonly text: string;
  readonly tone: PluginTone | null;
  readonly undo: PluginActionCall | null;
}

interface Presented {
  readonly runAction: unknown;
  readonly mode: 'drawer' | 'dialog';
  readonly title: string;
  readonly view: PluginViewData | null;
}

/**
 * A declared surface: its title, its actions (one button, the rest in a menu), its data, and
 * what its actions answer (a message, an Undo, a view in a drawer, a dialog or inline). A view
 * over a cap, or of a shape the host cannot read, draws nothing and says so.
 */
export function PluginViewRenderer(props: PluginViewRendererProps): ReactElement | null {
  const { surface, actions, declaredActions, confirmActions, host, scope, unavailable = null } = props;
  const { loadData, runAction, openSurface, listChoices, runs, proposals } = host;
  const checkPattern = props.checkPattern ?? defaultPatternChecker();
  // The last read and the last action's answer, each for one surface and one host (project):
  // another surface or project counts as not read yet and has no answer.
  const [read, setRead] = useState<{ readonly surface: PluginSurfaceDef; readonly loadData: unknown; readonly reload: number; readonly data: PluginViewData | null; readonly error: string | null } | null>(null);
  const [notice, setNotice] = useState<Notice | null>(null);
  const [asking, setAsking] = useState<Asking | null>(null);
  const [actionForm, setActionForm] = useState<PluginActionDef | null>(null);
  const [inline, setInline] = useState<(InlineAnswer & { readonly runAction: unknown }) | null>(null);
  const [presented, setPresented] = useState<Presented | null>(null);
  const [busy, setBusy] = useState(false);
  // Bumped after an action finishes, so the surface's data is read again.
  const [reloads, setReloads] = useState(0);
  const running = useRef(false);
  const { t } = useI18n();
  const defs = useMemo(() => new Map([...actions, ...(declaredActions ?? [])].map((a) => [a.id, a])), [actions, declaredActions]);

  useEffect(() => {
    if (unavailable !== null) return undefined;
    let live = true;
    (scope === undefined ? loadData(surface) : loadData(surface, scope)).then(
      (data) => { if (live) setRead({ surface, loadData, reload: reloads, data, error: null }); },
      (err: unknown) => {
        if (!live) return;
        const error = err instanceof PluginViewUnreadable ? translate(getLocale(), 'pluginView.cannotShow') : messageOf(err);
        setRead({ surface, loadData, reload: reloads, data: null, error });
      },
    );
    return (): void => { live = false; };
  }, [surface, scope, loadData, unavailable, reloads]);

  // An Undo is offered for a short while only.
  const undoNotice = notice?.undo != null ? notice : null;
  useEffect(() => {
    if (undoNotice === null) return undefined;
    const timer = setTimeout(() => { setNotice((n) => (n === undoNotice ? { ...n, undo: null } : n)); }, UNDO_MS);
    return (): void => { clearTimeout(timer); };
  }, [undoNotice]);

  const labelOf = (call: PluginActionCall): string => call.label ?? defs.get(call.action)?.label ?? call.action;

  const present = (def: PluginActionDef, place: string, title: string, view: PluginViewData | null): void => {
    switch (def.presents) {
      case 'drawer':
      case 'dialog':
        setPresented({ runAction, mode: def.presents, title, view });
        break;
      case 'inline':
        // The form of an action closes once it ran: its answer goes under the surface's buttons.
        setInline({ runAction, place: place === ACTION_FORM_PLACE ? SURFACE_PLACE : place, title, view });
        break;
      case null:
      case undefined:
        break;
      default:
        def.presents satisfies never;
    }
  };

  const execute = async (call: PluginActionCall, def: PluginActionDef, place: string, values: Readonly<Record<string, Value>> | undefined): Promise<boolean> => {
    // The confirmation can outlive the project: check again before sending.
    if (running.current || unavailable !== null) return false;
    // In the auto-generated header-action form, empty optional arguments are omitted so typed
    // schema validation on the daemon does not reject blank optional numbers/enums.
    const cleaned = place === ACTION_FORM_PLACE && values !== undefined
      ? Object.fromEntries(Object.entries(values).filter(([, v]) => v !== null && v !== ''))
      : (values ?? {});
    const args: Record<string, Value> = { ...(call.arguments ?? {}), ...cleaned };
    if (utf8ByteLength(JSON.stringify(args)) > PLUGIN_ACTION_ARGUMENTS_MAX_BYTES) {
      setNotice({ runAction, text: t('pluginView.argumentsTooLarge'), tone: 'danger', undo: null });
      return false;
    }
    running.current = true;
    setBusy(true);
    setNotice(null);
    const label = labelOf(call);
    try {
      const result = await (scope === undefined ? runAction(call.action, args) : runAction(call.action, args, scope));
      let answer: PluginActionAnswer | null = null;
      let unreadable = false;
      if (result.outcome === 'ok' && !result.is_error) {
        try {
          answer = parsePluginActionAnswer(result.content, def.presents != null);
        } catch {
          // The action ran: an answer that cannot be read only loses its view and its words.
          unreadable = true;
        }
      }
      const failed = result.outcome !== 'ok' || result.is_error;
      setNotice({ runAction, text: answer?.message ?? outcomeSentence(label, result), tone: answer?.tone ?? (failed ? 'danger' : null), undo: answer?.undo ?? null });
      if (place === ACTION_FORM_PLACE && !failed) setActionForm(null);
      if (unreadable || answer?.view != null) present(def, place, answer?.view_title ?? label, answer?.view ?? null);
      if (answer?.open_surface != null && openSurface !== undefined) openSurface(answer.open_surface);
      if (result.outcome === 'ok') setReloads((n) => n + 1);
      return !failed;
    } catch (err: unknown) {
      setNotice({ runAction, text: messageOf(err), tone: 'danger', undo: null });
      return false;
    } finally {
      running.current = false;
      setBusy(false);
    }
  };

  const run = (call: PluginActionCall, place: string, values?: Readonly<Record<string, Value>>): Promise<boolean> => {
    if (running.current || unavailable !== null) return Promise.resolve(false);
    const def = defs.get(call.action);
    if (def === undefined) {
      setNotice({ runAction, text: t('pluginView.unknownAction', { action: call.action }), tone: 'danger', undo: null });
      return Promise.resolve(false);
    }
    const confirm = call.confirm ?? (confirmActions ? { title: t('pluginView.runQuestion', { label: labelOf(call) }), body: def.description ?? t('pluginView.runBody') } : null);
    if (confirm === null) return execute(call, def, place, values);
    return new Promise((resolve) => { setAsking({ call, def, place, values, confirm, resolve }); });
  };

  const current = read?.surface === surface && read.loadData === loadData ? read : null;
  const data = current?.data ?? null;
  const loadError = current?.error ?? null;
  const shownNotice = notice?.runAction === runAction ? notice : null;
  const shownInline = inline?.runAction === runAction ? inline : null;
  const shownPresented = presented?.runAction === runAction ? presented : null;

  const renderView = (view: PluginViewData | null, place: string): ReactNode => (
    view === null ? <p className="text-sm text-muted-foreground">{t('pluginView.cannotShow')}</p> : <PluginViewBody data={view} place={place} />
  );
  const ctx: PluginViewActions = {
    run, busy, labelOf, inline: shownInline, hideInline: (): void => { setInline(null); }, renderView, checkPattern, listChoices,
    runs, proposals, onDataChanged: (): void => { setReloads((n) => n + 1); },
  };

  // A stack with no section hides its surface.
  if (data?.kind === 'stack' && data.sections.length === 0) return null;
  // A read-only embedded surface whose data file does not exist yet (or whose scope lacks a
  // placeholder id) stays hidden rather than cluttering the screen with an error or empty chrome.
  const missing = unavailable === null && current !== null && loadError === null && data === null;
  if (missing && actions.length === 0 && surface.slot !== 'app_page' && shownNotice === null && shownInline === null && shownPresented === null) {
    return null;
  }

  const blocked = busy || unavailable !== null;
  const choose = (action: PluginActionDef): void => {
    if (needsForm(action)) setActionForm(action);
    else void run({ action: action.id }, SURFACE_PLACE);
  };
  const [first, ...rest] = actions;
  const actionBar = first === undefined ? null : (
    <div className="flex items-center gap-1">
      <Button variant="secondary" size="sm" disabled={blocked} testId={`plugin-action-${first.id}`} onClick={(): void => { choose(first); }}>
        {first.label}
      </Button>
      {rest.length > 0 ? (
        <ActionMenu ariaLabel={t('pluginView.moreActions', { title: surface.title })} testId={`plugin-actions-menu-${surface.id}`}>
          {rest.map((a) => (
            <DropdownMenuItem key={a.id} disabled={blocked} testId={`plugin-action-${a.id}`} onSelect={(): void => { choose(a); }}>{a.label}</DropdownMenuItem>
          ))}
        </ActionMenu>
      ) : null}
    </div>
  );
  const endAsking = (ran: boolean): void => {
    const a = asking;
    setAsking(null);
    if (a === null) return;
    if (ran) void execute(a.call, a.def, a.place, a.values).then(a.resolve);
    else a.resolve(false);
  };

  return (
    <PluginViewActionsContext.Provider value={ctx}>
      <section {...part('plugin-surface')} className="min-w-0 space-y-3" data-testid={`plugin-surface-${surface.id}`}>
        <SectionHeading title={surface.title} actions={actionBar} />
        {shownNotice !== null ? (
          <div className="flex items-center gap-2">
            <p role="status" className={cn('break-words text-sm', shownNotice.tone !== null ? TONE_TEXT[shownNotice.tone] : 'text-muted-foreground')}>{shownNotice.text}</p>
            {shownNotice.undo !== null ? (
              <Button variant="ghost" size="xs" disabled={blocked} testId="plugin-answer-undo" onClick={(): void => { const undo = shownNotice.undo; if (undo !== null) void run(undo, SURFACE_PLACE); }}>
                {shownNotice.undo.label ?? t('pluginView.undo')}
              </Button>
            ) : null}
          </div>
        ) : null}
        <InlineSlot places={[SURFACE_PLACE]} />
        {unavailable !== null ? (
          <p className="break-words text-sm text-muted-foreground">{unavailable}</p>
        ) : loadError !== null ? (
          <p className="break-words text-sm text-status-error" data-testid="plugin-view-error">{loadError}</p>
        ) : current === null ? (
          <p className="text-sm text-muted-foreground">{t('ui.common.loading')}</p>
        ) : data === null ? (
          <p className="text-sm text-muted-foreground" data-testid="plugin-view-empty">{t('pluginView.empty')}</p>
        ) : (
          <PluginViewBody data={data} place="view" />
        )}
        <AlertDialog open={asking !== null} onOpenChange={(open): void => { if (!open) endAsking(false); }}>
          <AlertDialogContent testId="plugin-action-confirm">
            <AlertDialogHeader><AlertDialogTitle>{asking?.confirm.title ?? ''}</AlertDialogTitle></AlertDialogHeader>
            {asking?.confirm.body != null ? <AlertDialogDescription>{asking.confirm.body}</AlertDialogDescription> : null}
            <AlertDialogFooter>
              <Button variant="ghost" autoFocus={asking?.confirm.destructive === true} onClick={(): void => { endAsking(false); }}>{t('ui.common.cancel')}</Button>
              <Button variant={asking?.confirm.destructive === true ? 'danger' : 'primary'} testId="plugin-action-confirm-run" onClick={(): void => { endAsking(true); }}>
                {asking?.confirm.confirm_label ?? (asking !== null && asking.call.confirm == null ? t('pluginView.run') : asking !== null ? labelOf(asking.call) : '')}
              </Button>
            </AlertDialogFooter>
          </AlertDialogContent>
        </AlertDialog>
        <Dialog open={actionForm !== null} onOpenChange={(open): void => { if (!open) setActionForm(null); }}>
          <DialogContent testId="plugin-action-form">
            <DialogHeader>
              <DialogTitle>{actionForm?.label ?? ''}</DialogTitle>
              {actionForm?.description != null ? <DialogDescription>{actionForm.description}</DialogDescription> : null}
            </DialogHeader>
            {actionForm !== null ? (
              <FormView data={{ kind: 'form', fields: actionFormFields(actionForm), submit: { action: actionForm.id, label: actionForm.label } }} place={ACTION_FORM_PLACE} />
            ) : null}
          </DialogContent>
        </Dialog>
        <Dialog open={shownPresented?.mode === 'dialog'} onOpenChange={(open): void => { if (!open) setPresented(null); }}>
          <DialogContent testId="plugin-answer-dialog" className="max-w-3xl">
            <DialogHeader><DialogTitle>{shownPresented?.title ?? ''}</DialogTitle></DialogHeader>
            <div className="max-h-[70vh] overflow-auto">{shownPresented?.mode === 'dialog' ? renderView(shownPresented.view, 'answer') : null}</div>
          </DialogContent>
        </Dialog>
        {shownPresented?.mode === 'drawer' ? (
          <DrawerShell title={shownPresented.title} overlay testId="plugin-answer-drawer" onClose={(): void => { setPresented(null); }}>
            <div className="p-4">{renderView(shownPresented.view, 'answer')}</div>
          </DrawerShell>
        ) : null}
      </section>
    </PluginViewActionsContext.Provider>
  );
}
