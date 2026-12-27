import { useCallback, useEffect, useRef, useState } from 'react';
import type { ReactElement } from 'react';
import type { PluginSurfaceProps, PluginSurfaceScope, Value } from '@prometheon/contracts';
import { Alert, AlertDescription, AlertTitle, Badge, Button, ErrorBanner, Panel, formatNumber, getLocale, translate, useI18n } from '@prometheon/ui';
import type { MessageKey } from '@prometheon/ui';

const say = (key: MessageKey): string => translate(getLocale(), key);
import { AlertTriangle, RotateCcw } from 'lucide-react';
import { extractActionError, formatBrainTimestamp } from './BrainHistoryDrawer';

export interface KnowledgeTraceQuery { readonly query: string; readonly result_count: number; }
export interface KnowledgeTraceEntryPoint { readonly query: string; readonly id: string; readonly location: string; readonly score: number; readonly how_reached: string; }
export interface KnowledgeTraceStep {
  readonly step: number; readonly note_id: string; readonly title: string; readonly path: string; readonly section?: string | undefined;
  readonly via_note: string | null; readonly via_link: string | null; readonly is_backlink: boolean; readonly tokens_cost: number;
}
export interface KnowledgeTraceUnfollowedLink { readonly from_note: string; readonly to_note: string; readonly to_path: string; readonly label: string; }
export interface KnowledgeTraceBudget { readonly notes_used: number; readonly note_limit: number; readonly tokens_used: number; readonly token_budget: number; readonly tokens_estimated: boolean; }
export interface KnowledgePinnedPart { readonly note_id: string; readonly path: string; readonly section?: string | undefined; readonly stale: boolean; readonly reason: string; readonly tokens: number; }
export interface KnowledgePinnedContext { readonly pack: string; readonly budget_tokens: number; readonly tokens_used: number; readonly empty: boolean; readonly parts: readonly KnowledgePinnedPart[]; }
export interface KnowledgeBrainStateWrite { readonly seq: number; readonly name: string; readonly at_utc_ms?: number | undefined; readonly undone: boolean; }
export interface KnowledgeBrainNoteWrite { readonly seq: number; readonly path: string; readonly redirected_from?: string | undefined; readonly at_utc_ms?: number | undefined; readonly undone: boolean; }
export interface KnowledgeTraceFallback { readonly kind: string; readonly reason: string; readonly mode?: string | undefined; }
export interface KnowledgeTrace {
  readonly run_id: string; readonly mode?: string | undefined;
  readonly queries: readonly KnowledgeTraceQuery[];
  readonly entry_points_offered: readonly KnowledgeTraceEntryPoint[];
  readonly steps: readonly KnowledgeTraceStep[];
  readonly links_offered_not_followed: readonly KnowledgeTraceUnfollowedLink[];
  readonly budget: KnowledgeTraceBudget | null;
  readonly pinned_context: KnowledgePinnedContext | null;
  readonly brain_writes: readonly KnowledgeBrainStateWrite[];
  readonly brain_note_writes: readonly KnowledgeBrainNoteWrite[];
  readonly fallbacks: readonly KnowledgeTraceFallback[];
}
export interface KnowledgeUsageSummary { readonly used: boolean; readonly notesOpened: number; readonly modeLabel: string; readonly writesCount: number; }

const asObj = (v: unknown): Readonly<Record<string, unknown>> | null =>
  typeof v === 'object' && v !== null && !Array.isArray(v) ? Object.fromEntries(Object.entries(v)) : null;
const asStr = (v: unknown): string | undefined => (typeof v === 'string' && v.length > 0 ? v : undefined);
const asNum = (v: unknown): number | undefined => (typeof v === 'number' && Number.isFinite(v) ? v : undefined);
const asArr = (v: unknown): readonly unknown[] => (Array.isArray(v) ? v : []);
const isUnavailableKind = (k: string): boolean => k === 'notes_unavailable' || k === 'notes_folder_unavailable' || k === 'unavailable';
const isKeywordFallback = (f: KnowledgeTraceFallback): boolean => f.kind.startsWith('vector_') || f.kind === 'keyword_only' || f.kind === 'graph_keyword' || f.mode === 'graph_keyword';

/** Normalizes a run ID to match the plugin's on-disk trace filename sanitizer. */
function sanitizeRunId(raw: string): string {
  const cleaned = raw.trim().replace(/[^A-Za-z0-9._-]/g, '_').replace(/^\.+/, '').slice(0, 120);
  return cleaned.length > 0 ? cleaned : 'default';
}

/** Resolves the relative JSON trace path for a plugin surface scope. */
export function traceFileForScope(scope: PluginSurfaceScope): string {
  const runId = (scope.kind === 'inspector' || scope.kind === 'session') && scope.runId !== undefined && scope.runId.length > 0
    ? sanitizeRunId(scope.runId)
    : 'default';
  return `paths/${runId}.json`;
}

function parsePinned(raw: unknown): KnowledgePinnedContext | null {
  const r = asObj(raw);
  if (r === null) return null;
  const parts = asArr(r['parts']).flatMap((item): KnowledgePinnedPart[] => {
    const o = asObj(item), p = asStr(o?.['path']);
    if (o === null || p === undefined) return [];
    const section = asStr(o['section']);
    return [{ note_id: asStr(o['note_id']) ?? p, path: p, ...(section !== undefined ? { section } : {}), stale: o['stale'] === true, reason: asStr(o['reason']) ?? say('knowledgePath.selectedForContext'), tokens: asNum(o['tokens']) ?? 0 }];
  });
  return { pack: typeof r['pack'] === 'string' ? r['pack'] : '', budget_tokens: asNum(r['budget_tokens']) ?? 0, tokens_used: asNum(r['tokens_used']) ?? 0, empty: r['empty'] === true && parts.length === 0, parts };
}

/** Parses a `paths/<runId>.json` trace emitted by the Knowledge plugin. */
export function parseKnowledgeTrace(raw: Value | null): KnowledgeTrace | null {
  const r = raw === null ? null : asObj(raw);
  if (r === null) return null;
  const queries = asArr(r['queries']).flatMap((x): KnowledgeTraceQuery[] => {
    const o = asObj(x), query = asStr(o?.['query']);
    return o !== null && query !== undefined ? [{ query, result_count: asNum(o['result_count']) ?? 0 }] : [];
  });
  const entry_points_offered = asArr(r['entry_points_offered']).flatMap((x): KnowledgeTraceEntryPoint[] => {
    const o = asObj(x), id = asStr(o?.['id']) ?? asStr(o?.['location']);
    return o !== null && id !== undefined ? [{ query: asStr(o['query']) ?? '', id, location: asStr(o['location']) ?? id, score: asNum(o['score']) ?? 0, how_reached: asStr(o['how_reached']) ?? 'search' }] : [];
  });
  const steps = asArr(r['steps']).flatMap((x, idx): KnowledgeTraceStep[] => {
    const o = asObj(x), note_id = asStr(o?.['note_id']);
    if (o === null || note_id === undefined) return [];
    const section = asStr(o['section']), dir = asStr(o['via_direction']) ?? asStr(o['via_kind']) ?? asStr(o['via_type']);
    return [{
      step: asNum(o['step']) ?? idx + 1, note_id, title: asStr(o['title']) ?? note_id, path: asStr(o['path']) ?? note_id, ...(section !== undefined ? { section } : {}),
      via_note: asStr(o['via_note']) ?? null, via_link: asStr(o['via_link']) ?? null,
      is_backlink: o['backlink'] === true || o['is_backlink'] === true || dir === 'backlink' || dir === 'incoming',
      tokens_cost: asNum(o['tokens_cost']) ?? 0,
    }];
  });
  const links_offered_not_followed = asArr(r['links_offered_not_followed']).flatMap((x): KnowledgeTraceUnfollowedLink[] => {
    const o = asObj(x), from_note = asStr(o?.['from_note']), to_note = asStr(o?.['to_note']);
    return o !== null && from_note !== undefined && to_note !== undefined ? [{ from_note, to_note, to_path: asStr(o['to_path']) ?? to_note, label: asStr(o['label']) ?? to_note }] : [];
  });
  const b = asObj(r['budget_used']);
  const noteLimit = asNum(b?.['note_limit']) ?? asNum(r['note_limit']), tokenBudget = asNum(b?.['token_budget']) ?? asNum(r['token_budget']);
  const notesUsed = asNum(b?.['notes_used']) ?? asNum(r['notes_opened']) ?? steps.length, tokensUsed = asNum(b?.['tokens_used']) ?? asNum(r['tokens_used']) ?? 0;
  const budget: KnowledgeTraceBudget | null = noteLimit !== undefined || tokenBudget !== undefined || b !== null
    ? { notes_used: notesUsed, note_limit: noteLimit ?? notesUsed, tokens_used: tokensUsed, token_budget: tokenBudget ?? tokensUsed, tokens_estimated: b?.['tokens_estimated'] !== false && r['tokens_estimated'] !== false }
    : null;
  const pinnedList = asArr(r['pinned_contexts']);
  const pinned_context = parsePinned(r['pinned_context'] ?? pinnedList[pinnedList.length - 1]);
  const brain_writes = asArr(r['brain_writes']).flatMap((x): KnowledgeBrainStateWrite[] => {
    const o = asObj(x), seq = asNum(o?.['seq']), name = asStr(o?.['name']);
    if (o === null || seq === undefined || name === undefined) return [];
    const at = asNum(o['at_utc_ms']);
    return [{ seq, name, ...(at !== undefined ? { at_utc_ms: at } : {}), undone: o['undone'] === true }];
  });
  const brain_note_writes = asArr(r['brain_note_writes']).flatMap((x): KnowledgeBrainNoteWrite[] => {
    const o = asObj(x), seq = asNum(o?.['seq']), p = asStr(o?.['path']);
    if (o === null || seq === undefined || p === undefined) return [];
    const at = asNum(o['at_utc_ms']), redir = asStr(o['redirected_from']);
    return [{ seq, path: p, ...(redir !== undefined ? { redirected_from: redir } : {}), ...(at !== undefined ? { at_utc_ms: at } : {}), undone: o['undone'] === true }];
  });
  const fallbacks: KnowledgeTraceFallback[] = asArr(r['fallbacks']).flatMap((x): KnowledgeTraceFallback[] => {
    const o = asObj(x), kind = asStr(o?.['kind']), reason = asStr(o?.['reason']) ?? asStr(o?.['message']);
    if (o === null || (kind === undefined && reason === undefined)) return [];
    const mode = asStr(o['mode']);
    return [{ kind: kind ?? 'fallback', reason: reason ?? '', ...(mode !== undefined ? { mode } : {}) }];
  });
  const topFb = asObj(r['fallback']);
  if (topFb !== null) {
    const fbReason = asStr(topFb['reason']) ?? asStr(topFb['message']) ?? '', fbMode = asStr(topFb['mode']);
    if (fbReason.length > 0 && !fallbacks.some((f) => f.reason === fbReason)) {
      fallbacks.unshift({ kind: asStr(topFb['kind']) ?? (fbMode ?? 'fallback'), reason: fbReason, ...(fbMode !== undefined ? { mode: fbMode } : {}) });
    }
  }
  if (r['status'] === 'unavailable') {
    const msg = asStr(r['message']) ?? say('knowledgePath.notesMissing');
    if (!fallbacks.some((f) => f.reason === msg)) fallbacks.unshift({ kind: 'notes_unavailable', reason: msg });
  }
  const mode = asStr(r['search_mode']) ?? asStr(r['mode']);
  return { run_id: asStr(r['run_id']) ?? 'default', ...(mode !== undefined ? { mode } : {}), queries, entry_points_offered, steps, links_offered_not_followed, budget, pinned_context, brain_writes, brain_note_writes, fallbacks };
}

/** Converts a trace fallback entry into a heading and detail sentence in the chosen language. */
export function describeFallback(fb: KnowledgeTraceFallback): { readonly title: string; readonly detail: string } {
  const fall = (kind: 'vectorsBehind' | 'notesUnavailable' | 'keywordOnly' | 'noteBudget' | 'tokenBudget' | 'pinnedTrimmed' | 'indexLimit'): { readonly title: string; readonly detail: string } =>
    ({ title: say(`knowledgePath.fallback.${kind}.title`), detail: fb.reason || say(`knowledgePath.fallback.${kind}.detail`) });
  if (fb.kind === 'vector_index_behind') return fall('vectorsBehind');
  if (isUnavailableKind(fb.kind)) return fall('notesUnavailable');
  if (isKeywordFallback(fb)) return fall('keywordOnly');
  if (fb.kind === 'note_budget_exhausted') return fall('noteBudget');
  if (fb.kind === 'token_budget_exhausted') return fall('tokenBudget');
  if (fb.kind === 'ground_budget_cut') return fall('pinnedTrimmed');
  if (fb.kind === 'index_limit') return fall('indexLimit');
  return { title: say('knowledgePath.fallback.active'), detail: fb.reason || fb.kind.replaceAll('_', ' ') };
}

/** Summarizes whether a trace recorded knowledge usage, and its notes, mode, and writes count. */
export function summarizeKnowledgeUsage(trace: KnowledgeTrace | null): KnowledgeUsageSummary {
  if (trace === null) return { used: false, notesOpened: 0, modeLabel: say('knowledge.mode.graph'), writesCount: 0 };
  const notesOpened = trace.steps.length > 0 ? trace.steps.length : (trace.budget?.notes_used ?? 0);
  const writesCount = trace.brain_writes.length + trace.brain_note_writes.length;
  const pinnedUsed = trace.pinned_context !== null && (!trace.pinned_context.empty || trace.pinned_context.parts.length > 0);
  const used = notesOpened > 0 || trace.queries.length > 0 || pinnedUsed || writesCount > 0 || trace.fallbacks.length > 0;
  let mode: MessageKey = 'knowledge.mode.graph';
  if (trace.fallbacks.some((f) => isUnavailableKind(f.kind))) mode = 'knowledgePath.mode.notesUnavailable';
  else if (trace.fallbacks.some((f) => f.kind === 'vector_index_behind')) mode = 'knowledgePath.mode.vectorsBehind';
  else if (trace.fallbacks.some(isKeywordFallback) || trace.mode === 'graph_keyword' || trace.mode === 'keyword_only') mode = 'knowledgePath.mode.keywordOnly';
  else if (trace.mode === 'hybrid_rrf' || trace.mode === 'graph_and_vectors' || trace.entry_points_offered.some((ep) => ep.how_reached.includes('vector'))) mode = 'knowledgePath.mode.vectors';
  else if (pinnedUsed && notesOpened === 0 && trace.queries.length === 0) mode = 'knowledgePath.pinned';
  return { used, notesOpened, modeLabel: say(mode), writesCount };
}

function WriteRow(p: {
  readonly kind: 'state' | 'note'; readonly seq: number; readonly label: string; readonly note?: string | undefined;
  readonly atMs?: number | undefined; readonly undone: boolean; readonly busy: boolean; readonly onUndo: () => void;
}): ReactElement {
  const key = String(p.seq);
  const { t } = useI18n();
  return (
    <li data-testid={`knowledge-path-${p.kind}-write-${key}`} className="flex items-center justify-between gap-2 rounded-md border border-border bg-card px-2.5 py-1.5">
      <div className="min-w-0 flex-1">
        <div className="flex items-center gap-1.5">
          <Badge tone={p.kind === 'state' ? 'neutral' : 'info'}>{t(p.kind === 'state' ? 'knowledgePath.state' : 'knowledgePath.note')}</Badge>
          <span className="truncate font-mono text-card-foreground">{p.label}</span>
          <span className="font-mono text-[11px] text-muted-foreground tabular-nums">#{key}</span>
          {p.undone ? <Badge tone="warning" testId={`knowledge-path-${p.kind}-undone-${key}`}>{t('brain.undone')}</Badge> : null}
        </div>
        {p.note !== undefined ? <p className="mt-0.5 text-[11px] text-muted-foreground">{p.note}</p> : null}
        {p.atMs !== undefined ? <p className="mt-0.5 text-[11px] text-muted-foreground tabular-nums">{formatBrainTimestamp(p.atMs)}</p> : null}
      </div>
      {!p.undone ? (
        <Button variant="outline" size="xs" disabled={p.busy} testId={`knowledge-path-undo-${p.kind}-${key}`} onClick={p.onUndo}>
          <RotateCcw aria-hidden="true" />{t('brain.undo')}
        </Button>
      ) : null}
    </li>
  );
}

/** Inspector-slot Knowledge path view showing retrieval trace, pinned context, fallbacks, and Brain writes with Undo. */
export function KnowledgePathPanel({ host, scope }: PluginSurfaceProps): ReactElement {
  const { loadJson, refreshTick = 0 } = host;
  const tracePath = traceFileForScope(scope);
  const tracePathRef = useRef<string>(tracePath);
  const [loaded, setLoaded] = useState<{ readonly path: string; readonly trace: KnowledgeTrace | null; readonly error: string | null }>({ path: '', trace: null, error: null });
  const [busyKey, setBusyKey] = useState<string | null>(null);
  const [undoneKeys, setUndoneKeys] = useState<ReadonlySet<string>>(() => new Set());
  const [reloadNonce, setReloadNonce] = useState<number>(0);
  const { locale, t } = useI18n();
  const n = (v: number): string => formatNumber(v, locale);

  useEffect(() => {
    tracePathRef.current = tracePath;
  }, [tracePath]);

  useEffect(() => {
    let active = true;
    const trigger = refreshTick + reloadNonce;
    if (loadJson === undefined) return undefined;
    void loadJson(tracePath)
      .then((raw) => { if (active && trigger >= 0) setLoaded({ path: tracePath, trace: parseKnowledgeTrace(raw), error: null }); })
      .catch((err: unknown) => { if (active) setLoaded({ path: tracePath, trace: null, error: err instanceof Error ? err.message : say('knowledgePath.loadFailed') }); });
    return (): void => { active = false; };
  }, [loadJson, tracePath, refreshTick, reloadNonce]);

  const handleUndo = useCallback(async (kind: 'state' | 'note', seq: number, actionId: 'brain_undo' | 'brain_undo_note', args: Value): Promise<void> => {
    const requestPath = tracePath;
    const token = `${requestPath}:${kind}:${String(seq)}`;
    setBusyKey(token);
    setLoaded((prev) => (prev.path === requestPath ? { ...prev, error: null } : prev));
    try {
      const errMsg = extractActionError(await host.runAction(actionId, args));
      if (tracePathRef.current !== requestPath) return;
      if (errMsg !== null) { setLoaded((prev) => ({ path: requestPath, trace: prev.path === requestPath ? prev.trace : null, error: errMsg })); return; }
      setUndoneKeys((prev) => new Set([...prev, token]));
      setReloadNonce((v) => v + 1);
    } catch (err: unknown) {
      if (tracePathRef.current !== requestPath) return;
      const message = err instanceof Error ? err.message : say('brain.undoFailed');
      setLoaded((prev) => ({ path: requestPath, trace: prev.path === requestPath ? prev.trace : null, error: message }));
    } finally {
      setBusyKey((prev) => (prev === token ? null : prev));
    }
  }, [host, tracePath]);

  const trace = loaded.path === tracePath ? loaded.trace : null;
  const error = loaded.path === tracePath ? loaded.error : null;
  const loading = loadJson !== undefined && loaded.path !== tracePath;
  const usage = summarizeKnowledgeUsage(trace);
  const displayError = error ?? (loadJson === undefined ? t('knowledgePath.unavailable') : null);

  return (
    <Panel testId="knowledge-path-panel" className="flex flex-col gap-3 p-3 text-xs">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <h3 className="text-xs font-semibold tracking-tight text-card-foreground">{t('knowledgePath.title')}</h3>
        {trace !== null ? <Badge tone={trace.fallbacks.length > 0 ? 'warning' : 'neutral'} testId="knowledge-path-mode">{usage.modeLabel}</Badge> : null}
      </div>
      {displayError !== null ? <ErrorBanner messages={[displayError]} /> : null}
      {trace !== null && trace.fallbacks.length > 0 ? (
        <div className="flex flex-col gap-2" data-testid="knowledge-path-fallbacks">
          {trace.fallbacks.map((fb, idx) => {
            const desc = describeFallback(fb);
            return (
              <Alert key={`${fb.kind}-${String(idx)}`} variant="warning" testId={`knowledge-path-fallback-${String(idx)}`}>
                <AlertTitle className="flex items-center gap-1.5"><AlertTriangle aria-hidden="true" className="size-3.5 shrink-0" />{desc.title}</AlertTitle>
                <AlertDescription>{desc.detail}</AlertDescription>
              </Alert>
            );
          })}
        </div>
      ) : null}

      {loading && trace === null ? <p className="text-muted-foreground">{t('knowledgePath.loading')}</p>
        : trace === null || !usage.used ? <p className="text-muted-foreground" data-testid="knowledge-path-empty">{t('knowledgePath.empty')}</p>
        : (
          <div className="flex flex-col gap-3">
            {trace.queries.length > 0 ? (
              <section className="flex flex-col gap-1.5" data-testid="knowledge-path-queries">
                <h4 className="font-semibold text-card-foreground">{t('knowledgePath.queries')}</h4>
                <ol className="flex flex-col gap-1">
                  {trace.queries.map((q, idx) => (
                    <li key={`${q.query}-${String(idx)}`} className="flex items-center justify-between gap-2 rounded-md border border-border bg-muted/40 px-2.5 py-1.5">
                      <span className="truncate font-mono text-foreground">{q.query}</span>
                      <span className="shrink-0 text-[11px] text-muted-foreground tabular-nums">{t('knowledgePath.hits', { n: n(q.result_count) })}</span>
                    </li>
                  ))}
                </ol>
              </section>
            ) : null}

            {trace.entry_points_offered.length > 0 ? (
              <section className="flex flex-col gap-1.5 border-t border-border pt-2.5" data-testid="knowledge-path-entry-points">
                <h4 className="font-semibold text-card-foreground">{t('knowledgePath.entryPoints')}</h4>
                <ul className="flex flex-col gap-1">
                  {trace.entry_points_offered.map((ep, idx) => (
                    <li key={`${ep.id}-${String(idx)}`} className="flex flex-wrap items-center justify-between gap-2 rounded-md border border-border bg-card px-2.5 py-1.5">
                      <div className="min-w-0 flex-1"><span className="font-mono text-card-foreground">{ep.location}</span><span className="ml-2 text-[11px] text-muted-foreground">{ep.how_reached}</span></div>
                      <span className="shrink-0 font-mono text-[11px] text-muted-foreground tabular-nums">{formatNumber(ep.score, locale, { minimumFractionDigits: 1, maximumFractionDigits: 1 })}</span>
                    </li>
                  ))}
                </ul>
              </section>
            ) : null}

            {trace.steps.length > 0 ? (
              <section className="flex flex-col gap-1.5 border-t border-border pt-2.5" data-testid="knowledge-path-steps">
                <h4 className="font-semibold text-card-foreground">{t('knowledgePath.notesOpened')}</h4>
                <ol className="flex flex-col gap-1.5">
                  {trace.steps.map((s) => (
                    <li key={`step-${String(s.step)}-${s.note_id}`} data-testid={`knowledge-path-step-${String(s.step)}`} className="rounded-md border border-border bg-card px-2.5 py-2">
                      <div className="flex items-center justify-between gap-2">
                        <div className="min-w-0 flex-1 truncate">
                          <span className="mr-1.5 font-mono text-muted-foreground tabular-nums">{String(s.step)}.</span>
                          <span className="font-medium text-card-foreground">{s.title}</span>
                          <span className="ml-1.5 font-mono text-[11px] text-muted-foreground">{s.path}{s.section !== undefined ? `#${s.section}` : ''}</span>
                        </div>
                        <span className="shrink-0 text-[11px] text-muted-foreground tabular-nums">{t('knowledgePath.tok', { n: n(s.tokens_cost) })}</span>
                      </div>
                      <div className="mt-1 flex flex-wrap items-center gap-1.5 text-[11px] text-muted-foreground">
                        {s.via_note !== null ? (
                          <><span>{t('knowledgePath.from')}</span><span className="font-mono text-foreground">{s.via_note}</span>{s.is_backlink ? <Badge tone="info">{t('knowledgePath.backlink')}</Badge> : null}{s.via_link !== null ? <span className="font-mono text-foreground">{t('knowledgePath.via', { link: s.via_link })}</span> : null}</>
                        ) : s.via_link !== null ? <span className="font-mono text-foreground">{t('knowledgePath.via', { link: s.via_link })}</span> : <span>{t('knowledgePath.entryPoint')}</span>}
                      </div>
                    </li>
                  ))}
                </ol>
              </section>
            ) : null}

            {trace.links_offered_not_followed.length > 0 ? (
              <section className="flex flex-col gap-1.5 border-t border-border pt-2.5" data-testid="knowledge-path-unfollowed">
                <h4 className="font-semibold text-card-foreground">{t('knowledgePath.unfollowed')}</h4>
                <ul className="flex flex-col gap-1">
                  {trace.links_offered_not_followed.map((l) => (
                    <li key={`${l.from_note}->${l.to_note}`} className="truncate text-[11px] text-muted-foreground">
                      <span className="font-mono text-foreground">{l.from_note}</span> → <span className="font-mono text-foreground">{l.to_path}</span> ({l.label})
                    </li>
                  ))}
                </ul>
              </section>
            ) : null}

            {trace.budget !== null ? (
              <section className="flex flex-wrap items-center gap-4 border-t border-border pt-2.5" data-testid="knowledge-path-budget">
                <span className="text-muted-foreground">{t('knowledgePath.notesBudget')} <span className="font-mono font-medium text-card-foreground tabular-nums" data-testid="knowledge-path-budget-notes">{n(trace.budget.notes_used)} / {n(trace.budget.note_limit)}</span></span>
                <span className="text-muted-foreground">{t('knowledgePath.tokensBudget')} <span className="font-mono font-medium text-card-foreground tabular-nums" data-testid="knowledge-path-budget-tokens">{n(trace.budget.tokens_used)} / {n(trace.budget.token_budget)}{trace.budget.tokens_estimated ? ` ${t('knowledgePath.est')}` : ''}</span></span>
              </section>
            ) : null}

            {trace.pinned_context !== null ? (
              <section className="flex flex-col gap-2 border-t border-border pt-2.5" data-testid="knowledge-path-pinned">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <h4 className="font-semibold text-card-foreground">{t('knowledgePath.pinned')}</h4>
                  <span className="font-mono text-[11px] text-muted-foreground tabular-nums">{t('knowledgePath.estTok', { used: n(trace.pinned_context.tokens_used), budget: n(trace.pinned_context.budget_tokens) })}</span>
                </div>
                <pre data-testid="knowledge-path-pinned-pack" className="max-h-40 overflow-auto rounded-md border border-border bg-muted/40 p-2 font-mono text-[11px] whitespace-pre-wrap break-words text-foreground">{trace.pinned_context.pack}</pre>
                {trace.pinned_context.parts.length > 0 ? (
                  <ul className="flex flex-col gap-1" data-testid="knowledge-path-pinned-parts">
                    {trace.pinned_context.parts.map((part, idx) => (
                      <li key={`${part.note_id}-${String(idx)}`} className="rounded-md border border-border bg-card px-2.5 py-1.5">
                        <div className="flex items-center justify-between gap-2">
                          <div className="flex min-w-0 items-center gap-1.5"><span className="truncate font-mono text-card-foreground">{part.path}{part.section !== undefined ? `#${part.section}` : ''}</span>{part.stale ? <Badge tone="warning">{t('knowledgePath.staleBadge')}</Badge> : null}</div>
                          <span className="shrink-0 text-[11px] text-muted-foreground tabular-nums">{t('knowledgePath.tok', { n: n(part.tokens) })}</span>
                        </div>
                        <p className="mt-0.5 text-[11px] text-muted-foreground">{part.reason}</p>
                      </li>
                    ))}
                  </ul>
                ) : null}
              </section>
            ) : null}

            {trace.brain_writes.length > 0 || trace.brain_note_writes.length > 0 ? (
              <section className="flex flex-col gap-2 border-t border-border pt-2.5" data-testid="knowledge-path-brain-writes">
                <h4 className="font-semibold text-card-foreground">{t('brain.writes')}</h4>
                {trace.brain_writes.length > 0 ? (
                  <ul className="flex flex-col gap-1.5" data-testid="knowledge-path-state-writes">
                    {trace.brain_writes.map((w) => (
                      <WriteRow key={`state-${String(w.seq)}`} kind="state" seq={w.seq} label={w.name} atMs={w.at_utc_ms} undone={w.undone || undoneKeys.has(`${tracePath}:state:${String(w.seq)}`)} busy={busyKey !== null && busyKey.startsWith(`${tracePath}:`)} onUndo={(): void => { void handleUndo('state', w.seq, 'brain_undo', { name: w.name, seq: w.seq }); }} />
                    ))}
                  </ul>
                ) : null}
                {trace.brain_note_writes.length > 0 ? (
                  <ul className="flex flex-col gap-1.5" data-testid="knowledge-path-note-writes">
                    {trace.brain_note_writes.map((w) => (
                      <WriteRow key={`note-${String(w.seq)}`} kind="note" seq={w.seq} label={w.path} note={w.redirected_from !== undefined ? t('knowledgePath.writtenBeside', { path: w.redirected_from }) : undefined} atMs={w.at_utc_ms} undone={w.undone || undoneKeys.has(`${tracePath}:note:${String(w.seq)}`)} busy={busyKey !== null && busyKey.startsWith(`${tracePath}:`)} onUndo={(): void => { void handleUndo('note', w.seq, 'brain_undo_note', { path: w.path, seq: w.seq }); }} />
                    ))}
                  </ul>
                ) : null}
              </section>
            ) : null}
          </div>
        )}
    </Panel>
  );
}
