import { useEffect, useId, useMemo, useRef, useState } from 'react';
import type { ReactElement } from 'react';
import type {
  PluginActionDef,
  PluginGraphEdge,
  PluginHostApi,
  PluginSurfaceDef,
  PluginToolResult,
  PluginViewData,
  Value,
} from '@prometheon/contracts';
import {
  ActionMenu, AlertDialog, AlertDialogContent, AlertDialogDescription, AlertDialogFooter, AlertDialogHeader,
  AlertDialogTitle, Badge, Button, Card, CardDescription, CardHeader, CardTitle, DropdownMenuItem, SectionHeading,
  formatNumber, formatTime, getLocale, part, translate, useI18n,
} from '@prometheon/ui';

export interface PluginViewRendererProps {
  readonly surface: PluginSurfaceDef;
  /** The manifest's actions this surface offers, in the surface's order. */
  readonly actions: readonly PluginActionDef[];
  /** The manifest asks for a confirmation before an action runs. */
  readonly confirmActions: boolean;
  readonly host: Pick<PluginHostApi, 'loadData' | 'runAction'>;
  /** Why the surface cannot be read or acted on here (no project open); nothing is loaded then. */
  readonly unavailable?: string | null | undefined;
}

const MAX_TABLE_ROWS = 500;
/** An argument without a default can only come from a form, which is not built yet. */
const needsForm = (action: PluginActionDef): boolean => (action.arguments ?? []).some((f) => f.default_value == null);

const messageOf = (err: unknown): string => (err instanceof Error ? err.message : String(err));

/** A JSON value as plain text: strings as they are, everything else as JSON. */
function cellText(value: Value | undefined): string {
  return value == null ? '' : typeof value === 'string' ? value : JSON.stringify(value);
}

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

function GraphList(props: { readonly data: Extract<PluginViewData, { kind: 'graph' }> }): ReactElement {
  const prefix = useId();
  const domId = (id: string): string => `${prefix}-${id}`;
  const { t } = useI18n();
  const { labels, outgoing } = useMemo(() => {
    const out = new Map<string, PluginGraphEdge[]>();
    for (const edge of props.data.edges) out.set(edge.from, [...(out.get(edge.from) ?? []), edge]);
    return { labels: new Map(props.data.nodes.map((n) => [n.id, n.label])), outgoing: out };
  }, [props.data]);
  return (
    <ol className="min-w-0 space-y-2 text-sm" data-testid="plugin-view-graph">
      {props.data.nodes.map((node) => {
        const out = outgoing.get(node.id) ?? [];
        return (
          <li key={node.id} id={domId(node.id)} tabIndex={-1} {...part('row')} className="min-w-0 break-words rounded-md px-2 py-1 focus:bg-muted/50 focus:outline-none">
            <span className="break-words font-medium text-foreground">{node.label}</span>
            {out.length > 0 ? (
              <span className="ml-2 break-words text-muted-foreground">
                {t('pluginView.leadsTo')}
                {out.map((edge, i) => (
                  <span key={`${edge.to}-${String(i)}`}>
                    {i > 0 ? ', ' : null}
                    <Button variant="link" size="xs" className="h-auto min-h-6 max-w-full whitespace-normal break-all text-left" onClick={(): void => { document.getElementById(domId(edge.to))?.focus(); }}>
                      {labels.get(edge.to) ?? edge.to}
                    </Button>
                    {edge.label != null ? ` (${edge.label})` : null}
                  </span>
                ))}
              </span>
            ) : null}
          </li>
        );
      })}
    </ol>
  );
}

/** Draws one declared view kind; every plugin string is plain React text (no HTML, no markdown). */
export function PluginViewBody(props: { readonly data: PluginViewData }): ReactElement | null {
  const { data } = props;
  const { locale, t } = useI18n();
  switch (data.kind) {
    case 'table':
      return (
        <div className="min-w-0 space-y-1">
        <div className="overflow-x-auto">
        <table {...part('table')} className="w-full text-left text-sm tabular-nums" data-testid="plugin-view-table">
          <thead className="text-muted-foreground"><tr {...part('table-row')}>{data.columns.map((c, i) => <th key={i} {...part('table-cell', { variant: 'head' })} className="px-2 py-1 font-medium">{c}</th>)}</tr></thead>
          <tbody>
            {data.rows.slice(0, MAX_TABLE_ROWS).map((row, r) => (
              <tr key={r} {...part('table-row')} className="border-t border-border">{data.columns.map((_, i) => <td key={i} {...part('table-cell', { variant: 'body' })} className="px-2 py-1">{cellText(row[i])}</td>)}</tr>
            ))}
          </tbody>
        </table>
        </div>
        {data.rows.length > MAX_TABLE_ROWS ? (
          <p className="text-xs text-muted-foreground tabular-nums">{t('pluginView.showing', { shown: formatNumber(MAX_TABLE_ROWS, locale), total: formatNumber(data.rows.length, locale) })}</p>
        ) : null}
        </div>
      );
    case 'key_value':
      return (
        <dl className="grid min-w-0 grid-cols-[minmax(0,12rem)_minmax(0,1fr)] gap-x-4 gap-y-1 text-sm" data-testid="plugin-view-key-value">
          {data.entries.map((e, i) => [
            <dt key={`k${String(i)}`} className="min-w-0 break-words text-muted-foreground">{e.label}</dt>,
            <dd key={`v${String(i)}`} className="min-w-0 break-words text-foreground tabular-nums">{e.value}</dd>,
          ])}
        </dl>
      );
    case 'cards':
      return (
        <div className="grid min-w-0 grid-cols-[repeat(auto-fit,minmax(min(100%,15rem),1fr))] gap-3" data-testid="plugin-view-cards">
          {data.cards.map((card, i) => (
            <Card key={i} className="min-w-0">
              <CardHeader className="min-w-0">
                <CardTitle className="break-words">{card.title}</CardTitle>
                {card.body != null ? <CardDescription className="break-words">{card.body}</CardDescription> : null}
                {(card.badges ?? []).length > 0 ? (
                  <div className="flex flex-wrap gap-1">{(card.badges ?? []).map((b) => <Badge key={b}>{b}</Badge>)}</div>
                ) : null}
              </CardHeader>
            </Card>
          ))}
        </div>
      );
    case 'text':
      return <p className="min-w-0 break-words whitespace-pre-wrap text-sm text-foreground" data-testid="plugin-view-text">{data.text}</p>;
    case 'diff':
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
    case 'trace':
      return (
        <ol className="min-w-0 space-y-1 text-sm" data-testid="plugin-view-trace">
          {data.steps.map((step, i) => (
            <li key={i} {...part('row')} className="flex min-w-0 gap-3">
              <span className="w-6 shrink-0 text-muted-foreground tabular-nums">{i + 1}</span>
              <span className="min-w-0 flex-1 break-words">
                <span className="break-words text-foreground">{step.label}</span>
                {step.detail != null ? <span className="block break-words text-muted-foreground">{step.detail}</span> : null}
              </span>
              {step.at_utc_ms != null ? <span className="shrink-0 text-xs text-muted-foreground tabular-nums">{formatTime(step.at_utc_ms, locale)}</span> : null}
            </li>
          ))}
        </ol>
      );
    case 'graph':
      return <GraphList data={data} />;
    // D-094: declared in the contract and not drawn yet; their renderers land with Line C step 2.
    case 'form':
    case 'matrix':
    case 'stack':
    case 'runs':
    case 'proposals':
      return null;
    default:
      return null;
  }
}

/** A declared surface: its title, its actions (one button, the rest in a menu) and its data. */
export function PluginViewRenderer(props: PluginViewRendererProps): ReactElement {
  const { surface, actions, confirmActions, host, unavailable = null } = props;
  const { loadData, runAction } = host;
  // The last read and the last action's sentence, each for one surface and one host (project):
  // another surface or project counts as not read yet and has no sentence.
  const [read, setRead] = useState<{ readonly surface: PluginSurfaceDef; readonly loadData: unknown; readonly reload: number; readonly data: PluginViewData | null; readonly error: string | null } | null>(null);
  const [notice, setNotice] = useState<{ readonly runAction: unknown; readonly text: string } | null>(null);
  const [asking, setAsking] = useState<PluginActionDef | null>(null);
  const [busy, setBusy] = useState(false);
  // Bumped after an action finishes, so the surface's data is read again.
  const [reloads, setReloads] = useState(0);
  const running = useRef(false);
  const { t } = useI18n();

  useEffect(() => {
    if (unavailable !== null) return undefined;
    let live = true;
    loadData(surface).then(
      (data) => { if (live) setRead({ surface, loadData, reload: reloads, data, error: null }); },
      (err: unknown) => { if (live) setRead({ surface, loadData, reload: reloads, data: null, error: messageOf(err) }); },
    );
    return (): void => { live = false; };
  }, [surface, loadData, unavailable, reloads]);

  const run = async (action: PluginActionDef): Promise<void> => {
    // The confirmation can outlive the project or the form rule: check again before sending.
    if (running.current || unavailable !== null || needsForm(action)) return;
    running.current = true;
    setBusy(true);
    setNotice(null);
    try {
      const result = await runAction(action.id, {});
      setNotice({ runAction, text: outcomeSentence(action.label, result) });
      if (result.outcome === 'ok') setReloads((n) => n + 1);
    } catch (err: unknown) {
      setNotice({ runAction, text: messageOf(err) });
    } finally {
      running.current = false;
      setBusy(false);
    }
  };
  const choose = (action: PluginActionDef): void => {
    if (confirmActions) setAsking(action);
    else void run(action);
  };

  const current = read?.surface === surface && read.loadData === loadData ? read : null;
  const data = current?.data ?? null;
  const loadError = current?.error ?? null;
  const noticeText = notice?.runAction === runAction ? notice.text : null;
  const blocked = (a: PluginActionDef): boolean => busy || unavailable !== null || needsForm(a);
  const [first, ...rest] = actions;
  const actionBar = first === undefined ? null : (
    <div className="flex items-center gap-1">
      <Button variant="secondary" size="sm" disabled={blocked(first)} title={needsForm(first) ? t('pluginView.needsForm') : undefined} testId={`plugin-action-${first.id}`} onClick={(): void => { choose(first); }}>
        {first.label}
      </Button>
      {rest.length > 0 ? (
        <ActionMenu ariaLabel={t('pluginView.moreActions', { title: surface.title })} testId={`plugin-actions-menu-${surface.id}`}>
          {rest.map((a) => (
            <DropdownMenuItem key={a.id} disabled={blocked(a)} testId={`plugin-action-${a.id}`} onSelect={(): void => { choose(a); }}>{a.label}</DropdownMenuItem>
          ))}
        </ActionMenu>
      ) : null}
    </div>
  );

  return (
    <section {...part('plugin-surface')} className="min-w-0 space-y-3" data-testid={`plugin-surface-${surface.id}`}>
      <SectionHeading title={surface.title} actions={actionBar} />
      {actions.filter(needsForm).map((a) => (
        <p key={a.id} className="break-words text-xs text-muted-foreground" data-testid={`plugin-action-needs-form-${a.id}`}>{`${a.label}: ${t('pluginView.needsForm')}`}</p>
      ))}
      {noticeText !== null ? <p role="status" className="break-words text-sm text-muted-foreground">{noticeText}</p> : null}
      {unavailable !== null ? (
        <p className="break-words text-sm text-muted-foreground">{unavailable}</p>
      ) : loadError !== null ? (
        <p className="break-words text-sm text-status-error">{loadError}</p>
      ) : data === null ? (
        <p className="text-sm text-muted-foreground">{t('ui.common.loading')}</p>
      ) : (
        <PluginViewBody data={data} />
      )}
      <AlertDialog open={asking !== null} onOpenChange={(open): void => { if (!open) setAsking(null); }}>
        <AlertDialogContent testId="plugin-action-confirm">
          <AlertDialogHeader><AlertDialogTitle>{t('pluginView.runQuestion', { label: asking?.label ?? '' })}</AlertDialogTitle></AlertDialogHeader>
          <AlertDialogDescription>{asking?.description ?? t('pluginView.runBody')}</AlertDialogDescription>
          <AlertDialogFooter>
            <Button variant="ghost" onClick={(): void => { setAsking(null); }}>{t('ui.common.cancel')}</Button>
            <Button variant="primary" testId="plugin-action-confirm-run" onClick={(): void => { const a = asking; setAsking(null); if (a !== null) void run(a); }}>{t('pluginView.run')}</Button>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </section>
  );
}
