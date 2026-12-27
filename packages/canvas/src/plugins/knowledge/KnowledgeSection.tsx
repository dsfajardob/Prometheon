import { lazy, Suspense, useCallback, useEffect, useState } from 'react';
import type { ReactElement } from 'react';
import type { PluginSurfaceProps, PluginToolResult, Value } from '@prometheon/contracts';
import { Alert, AlertDescription, AlertTitle, Badge, Button, ErrorBanner, Panel, StatTile, formatNumber, getLocale, translate, useI18n } from '@prometheon/ui';
import type { Locale } from '@prometheon/ui';
import { AlertTriangle, Database, Network, RefreshCw } from 'lucide-react';
import type { KnowledgeNoteBacklink, KnowledgeNoteItem, KnowledgeNoteLink } from './KnowledgeGraphView';

const LazyKnowledgeGraphView = lazy(() => import('./KnowledgeGraphView'));

interface UnresolvedLinkItem { readonly from_path: string; readonly target: string; }
interface OrphanNoteItem { readonly id: string; readonly title: string; readonly path: string; }
interface StaleNoteItem { readonly id: string; readonly title: string; readonly path: string; readonly stale_files: readonly string[]; }
interface VectorStatusInfo { readonly ok: boolean; readonly reason?: string | undefined; readonly behind_by?: number | undefined; }
interface KnowledgeStatus {
  readonly indexed_at_utc_ms: number | null;
  readonly notes_count: number;
  readonly links_count: number;
  readonly tags_count: number;
  readonly mode: 'graph' | 'graph_and_vectors';
  readonly vector_configured: boolean;
  readonly vector_status: VectorStatusInfo;
  readonly unresolved_links: readonly UnresolvedLinkItem[];
  readonly orphan_notes: readonly OrphanNoteItem[];
  readonly stale_notes: readonly StaleNoteItem[];
  readonly notes: readonly KnowledgeNoteItem[];
}

const asObj = (v: unknown): Readonly<Record<string, unknown>> | null =>
  typeof v === 'object' && v !== null && !Array.isArray(v) ? Object.fromEntries(Object.entries(v)) : null;
const asStr = (v: unknown): string | undefined => (typeof v === 'string' && v.length > 0 ? v : undefined);
const asNum = (v: unknown): number | undefined => (typeof v === 'number' && Number.isFinite(v) ? v : undefined);
const asArr = (v: unknown): readonly unknown[] => (Array.isArray(v) ? v : []);

function parseLinks(raw: unknown): readonly KnowledgeNoteLink[] {
  return asArr(raw).flatMap((item): KnowledgeNoteLink[] => {
    const r = asObj(item);
    const target_id = asStr(r?.['target_id']);
    if (r === null || target_id === undefined) return [];
    const kind = asStr(r['kind']);
    const label = asStr(r['label']);
    return [{ target_id, target_title: asStr(r['target_title']) ?? target_id, target_path: asStr(r['target_path']) ?? target_id, ...(kind !== undefined ? { kind } : {}), ...(label !== undefined ? { label } : {}) }];
  });
}

function parseBacklinks(raw: unknown): readonly KnowledgeNoteBacklink[] {
  return asArr(raw).flatMap((item): KnowledgeNoteBacklink[] => {
    const r = asObj(item);
    const source_id = asStr(r?.['source_id']);
    if (r === null || source_id === undefined) return [];
    const label = asStr(r['label']);
    return [{ source_id, source_title: asStr(r['source_title']) ?? source_id, source_path: asStr(r['source_path']) ?? source_id, ...(label !== undefined ? { label } : {}) }];
  });
}

function parseKnowledgeStatus(raw: Value | null): KnowledgeStatus | null {
  const r = raw === null ? null : asObj(raw);
  if (r === null) return null;
  const vector_configured = r['vector_configured'] === true || r['mode'] === 'graph_and_vectors';
  const vs = asObj(r['vector_status']);
  const reason = asStr(vs?.['reason']);
  const behind_by = asNum(vs?.['behind_by']);
  const unresolved_links = asArr(r['unresolved_links']).flatMap((x): UnresolvedLinkItem[] => {
    const o = asObj(x);
    const from_path = asStr(o?.['from_path']);
    const target = asStr(o?.['target']);
    return from_path !== undefined && target !== undefined ? [{ from_path, target }] : [];
  });
  const orphan_notes = asArr(r['orphan_notes']).flatMap((x): OrphanNoteItem[] => {
    const o = asObj(x);
    const id = asStr(o?.['id']);
    const path = asStr(o?.['path']);
    return id !== undefined && path !== undefined ? [{ id, title: asStr(o?.['title']) ?? id, path }] : [];
  });
  const stale_notes = asArr(r['stale_notes']).flatMap((x): StaleNoteItem[] => {
    const o = asObj(x);
    const id = asStr(o?.['id']);
    const path = asStr(o?.['path']);
    if (o === null || id === undefined || path === undefined) return [];
    const stale_files = asArr(o['stale_files']).flatMap((f) => {
      const p = asStr(asObj(f)?.['path']) ?? asStr(f);
      return p !== undefined ? [p] : [];
    });
    return [{ id, title: asStr(o['title']) ?? id, path, stale_files }];
  });
  const notes = asArr(r['notes']).flatMap((x): KnowledgeNoteItem[] => {
    const o = asObj(x);
    const id = asStr(o?.['id']);
    const path = asStr(o?.['path']);
    if (o === null || id === undefined || path === undefined) return [];
    return [{
      id, title: asStr(o['title']) ?? id, path,
      tags: asArr(o['tags']).filter((t): t is string => typeof t === 'string'),
      outgoing_links: parseLinks(o['outgoing_links']),
      backlinks: parseBacklinks(o['backlinks']),
    }];
  });
  return {
    indexed_at_utc_ms: asNum(r['indexed_at_utc_ms']) ?? null,
    notes_count: asNum(r['notes_count']) ?? notes.length,
    links_count: asNum(r['links_count']) ?? 0,
    tags_count: asNum(r['tags_count']) ?? 0,
    mode: vector_configured ? 'graph_and_vectors' : 'graph',
    vector_configured,
    vector_status: { ok: vs === null ? true : vs['ok'] !== false, ...(reason !== undefined ? { reason } : {}), ...(behind_by !== undefined ? { behind_by } : {}) },
    unresolved_links, orphan_notes, stale_notes, notes,
  };
}

const formatUtcTime = (ms: number | null, locale: Locale): string =>
  ms === null || !Number.isFinite(ms) ? translate(locale, 'knowledge.never') : `${new Date(ms).toISOString().slice(0, 10)} ${new Date(ms).toISOString().slice(11, 19)} UTC`;

function formatActionOutcome(actionId: 'reindex' | 'build_vector_index', res: PluginToolResult): { readonly ok: boolean; readonly text: string } {
  const locale = getLocale();
  const say = (key: 'failed' | 'cancelled' | 'finished' | 'timed_out' | 'output_too_large'): string =>
    translate(locale, actionId === 'reindex' ? `knowledge.reindex.${key}` : `knowledge.vectors.${key}`);
  if (res.outcome === 'failed') return { ok: false, text: res.message };
  if (res.outcome !== 'ok') return { ok: false, text: say(res.outcome) };
  let rec = asObj(res.content);
  if (rec === null && typeof res.content === 'string') {
    try { rec = asObj(JSON.parse(res.content)); } catch { /* plain text */ }
  }
  const st = asStr(rec?.['status']);
  if (res.is_error || st === 'error' || st === 'disabled' || st === 'unavailable') {
    return { ok: false, text: asStr(rec?.['reason']) ?? asStr(rec?.['message']) ?? (asStr(res.content) ?? say('failed')) };
  }
  if (st === 'cancelled') return { ok: false, text: say('cancelled') };
  if (actionId === 'reindex') {
    const notes = asNum(rec?.['notes']), links = asNum(rec?.['links']);
    if (notes !== undefined && links !== undefined) return { ok: true, text: translate(locale, 'knowledge.reindexed', { notes: formatNumber(notes, locale), links: formatNumber(links, locale) }) };
  } else {
    const embedded = asNum(rec?.['embedded']);
    if (embedded !== undefined) return { ok: true, text: translate(locale, 'knowledge.vectorsBuilt', { embedded: formatNumber(embedded, locale), deleted: formatNumber(asNum(rec?.['deleted']) ?? 0, locale) }) };
  }
  return { ok: true, text: say('finished') };
}

export function KnowledgeSection({ host }: PluginSurfaceProps): ReactElement {
  const { loadJson, refreshTick = 0 } = host;
  const [status, setStatus] = useState<KnowledgeStatus | null>(null);
  const [loading, setLoading] = useState<boolean>(loadJson !== undefined);
  const [error, setError] = useState<string | null>(null);
  const [busyAction, setBusyAction] = useState<'reindex' | 'build_vector_index' | null>(null);
  const [actionResult, setActionResult] = useState<{ readonly ok: boolean; readonly text: string } | null>(null);
  const [selectedNoteId, setSelectedNoteId] = useState<string | null>(null);
  const [reloadNonce, setReloadNonce] = useState<number>(0);
  const { locale, t } = useI18n();

  useEffect(() => {
    let active = true;
    const triggerKey = refreshTick + reloadNonce;
    if (loadJson === undefined) return undefined;
    void Promise.all([loadJson('status.json'), loadJson('vectors/status.json').catch(() => null)])
      .then(([raw, vecRaw]) => {
        if (!active || triggerKey < 0) return;
        const parsed = parseKnowledgeStatus(raw);
        const vecObj = asObj(vecRaw);
        const rtStatus = asObj(vecObj?.['vector_status']);
        const rtAt = asNum(vecObj?.['updated_at_utc_ms']);
        if (parsed !== null && parsed.vector_configured && rtStatus !== null && rtAt !== undefined && (parsed.indexed_at_utc_ms === null || rtAt >= parsed.indexed_at_utc_ms)) {
          const reason = asStr(rtStatus['reason']);
          const behind_by = asNum(rtStatus['behind_by']);
          setError(null);
          setStatus({
            ...parsed,
            vector_status: {
              ok: rtStatus['ok'] !== false,
              ...(reason !== undefined ? { reason } : {}),
              ...(behind_by !== undefined ? { behind_by } : {}),
            },
          });
          return;
        }
        setError(null);
        setStatus(parsed);
      })
      .catch((err: unknown) => { if (active) setError(err instanceof Error ? err.message : translate(getLocale(), 'knowledge.loadFailed')); })
      .finally(() => { if (active) setLoading(false); });
    return (): void => { active = false; };
  }, [loadJson, refreshTick, reloadNonce]);

  const handleRunAction = useCallback(async (actionId: 'reindex' | 'build_vector_index'): Promise<void> => {
    setBusyAction(actionId);
    setError(null);
    setActionResult(null);
    try {
      setActionResult(formatActionOutcome(actionId, await host.runAction(actionId, {})));
      setReloadNonce((n) => n + 1);
    } catch (err: unknown) {
      setActionResult({ ok: false, text: err instanceof Error ? err.message : translate(getLocale(), 'knowledge.actionFailed') });
    } finally { setBusyAction(null); }
  }, [host]);

  const displayError = error ?? (loadJson === undefined ? t('knowledge.unavailable') : null);
  const modeLabel = t(status?.mode === 'graph_and_vectors' ? 'knowledge.mode.vectors' : 'knowledge.mode.graph');
  const vectorUnusable = status !== null && status.vector_configured && !status.vector_status.ok;
  const vectorReason = status?.vector_status.reason ?? (status?.vector_status.behind_by !== undefined && status.vector_status.behind_by > 0
    ? t(status.vector_status.behind_by === 1 ? 'knowledge.behind.one' : 'knowledge.behind.other', { n: formatNumber(status.vector_status.behind_by, locale) })
    : t('knowledge.vectorsUnavailable'));
  const totalGaps = status !== null ? status.unresolved_links.length + status.orphan_notes.length + status.stale_notes.length : 0;

  return (
    <Panel testId="knowledge-section" className="flex flex-col gap-4 p-4">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="flex flex-wrap items-center gap-2">
          <h3 className="text-sm font-semibold tracking-tight text-card-foreground">{t('knowledge.title')}</h3>
          {status !== null ? <Badge tone={status.vector_configured ? (status.vector_status.ok ? 'info' : 'warning') : 'neutral'} testId="knowledge-mode">{modeLabel}</Badge> : null}
          {status !== null ? <span className="text-xs text-muted-foreground tabular-nums" data-testid="knowledge-last-indexed">{t('knowledge.lastIndexed', { when: formatUtcTime(status.indexed_at_utc_ms, locale) })}</span> : null}
        </div>
        <div className="flex flex-wrap items-center gap-2">
          {status?.vector_configured === true ? (
            <Button variant="outline" size="sm" disabled={busyAction !== null} testId="knowledge-build-vectors-btn" onClick={(): void => { void handleRunAction('build_vector_index'); }}>
              <Database aria-hidden="true" />
              {t(busyAction === 'build_vector_index' ? 'knowledge.building' : 'knowledge.buildVectors')}
            </Button>
          ) : null}
          <Button variant="primary" size="sm" disabled={busyAction !== null} testId="knowledge-reindex-btn" onClick={(): void => { void handleRunAction('reindex'); }}>
            <RefreshCw aria-hidden="true" />
            {t(busyAction === 'reindex' ? 'knowledge.reindexing' : 'knowledge.reindex')}
          </Button>
        </div>
      </div>

      {displayError !== null ? <ErrorBanner messages={[displayError]} /> : null}
      {actionResult !== null ? <p role="status" data-testid="knowledge-action-result" className={`text-xs ${actionResult.ok ? 'text-status-success' : 'text-status-error'}`}>{actionResult.text}</p> : null}
      {vectorUnusable ? (
        <Alert variant="warning" testId="knowledge-vector-warning">
          <AlertTitle className="flex items-center gap-1.5"><AlertTriangle aria-hidden="true" className="size-3.5 shrink-0" />{t('knowledge.graphOnly')}</AlertTitle>
          <AlertDescription>{vectorReason}</AlertDescription>
        </Alert>
      ) : null}

      {loading && status === null ? (
        <p className="py-4 text-xs text-muted-foreground">{t('knowledge.loading')}</p>
      ) : status === null ? (
        <p className="py-2 text-xs text-muted-foreground" data-testid="knowledge-empty">{t('knowledge.empty')}</p>
      ) : (
        <>
          <div className="grid grid-cols-3 gap-3">
            <StatTile label={t('knowledge.notes')} value={status.notes_count} valueTestId="knowledge-notes-count" />
            <StatTile label={t('knowledge.links')} value={status.links_count} valueTestId="knowledge-links-count" />
            <StatTile label={t('knowledge.tags')} value={status.tags_count} valueTestId="knowledge-tags-count" />
          </div>

          <section className="flex flex-col gap-3 border-t border-border pt-3" data-testid="knowledge-gaps">
            <div className="flex items-baseline gap-2">
              <h4 className="text-xs font-semibold tracking-tight text-card-foreground">{t('knowledge.gaps')}</h4>
              <span className="text-xs text-muted-foreground tabular-nums" data-testid="knowledge-gaps-count">{formatNumber(totalGaps, locale)}</span>
            </div>
            <div className="grid grid-cols-1 gap-3 lg:grid-cols-3">
              <div className="flex flex-col gap-1.5" data-testid="knowledge-gaps-unresolved">
                <span className="text-[11px] font-medium text-muted-foreground">{t('knowledge.unresolved')} <span className="tabular-nums">({formatNumber(status.unresolved_links.length, locale)})</span></span>
                {status.unresolved_links.length === 0 ? <p className="text-xs text-muted-foreground">{t('knowledge.none')}</p> : (
                  <ul className="flex flex-col gap-1 text-xs">
                    {status.unresolved_links.map((item) => (
                      <li key={`${item.from_path}->${item.target}`} className="truncate">
                        <span className="font-mono text-foreground">{item.target}</span>
                        <span className="text-muted-foreground"> {t('knowledge.in')} </span>
                        <span className="font-mono text-muted-foreground">{item.from_path}</span>
                      </li>
                    ))}
                  </ul>
                )}
              </div>
              <div className="flex flex-col gap-1.5" data-testid="knowledge-gaps-orphans">
                <span className="text-[11px] font-medium text-muted-foreground">{t('knowledge.orphans')} <span className="tabular-nums">({formatNumber(status.orphan_notes.length, locale)})</span></span>
                {status.orphan_notes.length === 0 ? <p className="text-xs text-muted-foreground">{t('knowledge.none')}</p> : (
                  <ul className="flex flex-col gap-1 text-xs">
                    {status.orphan_notes.map((item) => (
                      <li key={item.id}>
                        <button type="button" onClick={(): void => { setSelectedNoteId(item.id); }} className="max-w-full truncate text-left text-foreground hover:text-primary">
                          {item.title} <span className="font-mono text-muted-foreground">{item.path}</span>
                        </button>
                      </li>
                    ))}
                  </ul>
                )}
              </div>
              <div className="flex flex-col gap-1.5" data-testid="knowledge-gaps-stale">
                <span className="text-[11px] font-medium text-muted-foreground">{t('knowledge.stale')} <span className="tabular-nums">({formatNumber(status.stale_notes.length, locale)})</span></span>
                {status.stale_notes.length === 0 ? <p className="text-xs text-muted-foreground">{t('knowledge.none')}</p> : (
                  <ul className="flex flex-col gap-1 text-xs">
                    {status.stale_notes.map((item) => (
                      <li key={item.id} className="truncate">
                        <button type="button" onClick={(): void => { setSelectedNoteId(item.id); }} className="text-left text-foreground hover:text-primary">{item.title}</button>
                        {item.stale_files.length > 0 ? <span className="font-mono text-muted-foreground">{' · '}{item.stale_files.join(', ')}</span> : null}
                      </li>
                    ))}
                  </ul>
                )}
              </div>
            </div>
          </section>

          {status.notes.length > 0 ? (
            <section className="flex flex-col gap-2 border-t border-border pt-3" data-testid="knowledge-notes-list">
              <div className="flex items-baseline justify-between gap-2">
                <h4 className="text-xs font-semibold tracking-tight text-card-foreground">{t('knowledge.notes')}</h4>
                <span className="text-[11px] text-muted-foreground">{t('knowledge.selectNote')}</span>
              </div>
              <ul className="divide-y divide-border">
                {status.notes.map((note) => (
                  <li key={note.id}>
                    <button type="button" data-testid={`knowledge-note-row-${note.id}`} onClick={(): void => { setSelectedNoteId(note.id); }} className="flex w-full items-center justify-between gap-3 py-2 text-left text-xs transition-colors hover:bg-accent/50">
                      <div className="min-w-0 flex-1">
                        <span className="font-medium text-card-foreground">{note.title}</span>
                        <span className="ml-2 font-mono text-[11px] text-muted-foreground">{note.path}</span>
                      </div>
                      <div className="flex shrink-0 items-center gap-3 text-[11px] text-muted-foreground tabular-nums">
                        <span>{t('knowledge.out', { n: formatNumber(note.outgoing_links.length, locale) })}</span>
                        <span>{t('knowledge.inCount', { n: formatNumber(note.backlinks.length, locale) })}</span>
                        <Network aria-hidden="true" className="size-3.5 text-muted-foreground" />
                      </div>
                    </button>
                  </li>
                ))}
              </ul>
            </section>
          ) : null}
        </>
      )}

      {selectedNoteId !== null && status !== null ? (
        <Suspense fallback={<p className="text-xs text-muted-foreground">{t('knowledge.loadingGraph')}</p>}>
          <LazyKnowledgeGraphView noteId={selectedNoteId} notes={status.notes} onClose={(): void => { setSelectedNoteId(null); }} />
        </Suspense>
      ) : null}
    </Panel>
  );
}
