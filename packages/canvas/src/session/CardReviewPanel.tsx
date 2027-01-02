import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import type { FormEvent, ReactElement } from 'react';
import { gateCanSendBack, isPassiveRasterImageMime } from '@prometheon/contracts';
import type { Actor, AssetCatalogRecord, CardAdvice, CardReviewEntry, GateDecision, IdentityOverview, LinkedFolder, ReviewComment, Session, SessionCard, TestRunReport } from '@prometheon/contracts';
import { createAssetCatalogApiClient, useSessionStore } from '@prometheon/domain';
import type { AssetCatalogApiClient, PreviewApiClient, Spec003ApiClient } from '@prometheon/domain';
import { ReviewAdvicePanel, TestResultsPanel } from '@prometheon/inspectors';
import {
  AlertDialog,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
  Button,
  Icon,
  Textarea,
  getLocale,
  part,
  translate,
  useI18n,
} from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';
import { CardDiffPage } from './CardDiffPage';
import { PreviewControlsPanel } from './PreviewControlsPanel';
import { AnswerGatePanel } from './AnswerGatePanel';
import { formatDateTimeStamp } from './sessionFormatters';
import { OfflineGuard } from '../ConnectionStatusStrip';
import { resolveApiBaseUrl } from '../origin';

export interface CardReviewPanelProps {
  readonly session: Session;
  readonly card: SessionCard;
  readonly folders: readonly LinkedFolder[];
  readonly client: Spec003ApiClient | null;
  readonly previewClient?: PreviewApiClient | null | undefined;
  readonly expanded: boolean;
  readonly apiBaseUrl?: string | undefined;
  readonly assetCatalogClient?: AssetCatalogApiClient | undefined;
}

interface HistoryThumbnail { readonly id: string; readonly src: string; readonly path: string; readonly version: number; readonly iteration: number; readonly caption: string | null }

function resolveCardBaseUrl(client: Spec003ApiClient | null, sessionId: Session['id'], cardId: SessionCard['id'], override?: string): string {
  if (override !== undefined && override.trim().length > 0) return override.replace(/\/+$/, '');
  const probe = client?.cardDiffRawUrl?.(sessionId, cardId, { folder: null, path: '', commit: '' }) ?? '';
  const idx = probe.indexOf('/api/sessions/');
  return idx > 0 ? probe.slice(0, idx) : resolveApiBaseUrl().replace(/\/+$/, '');
}

function joinCaption(prompt: string | null | undefined, description: string | null | undefined): string | null {
  const [p, d] = [prompt?.trim() ?? '', description?.trim() ?? ''];
  return p.length > 0 && d.length > 0 && d !== p ? `${p} — ${d}` : p || d || null;
}

function HistoryThumbStrip(props: { readonly items: readonly HistoryThumbnail[]; readonly testId?: string | undefined }): ReactElement | null {
  if (props.items.length === 0) return null;
  return (
    <div data-testid={props.testId} className="mt-1 flex flex-wrap gap-2">
      {props.items.map((item) => (
        <div {...part('card')} key={item.id} data-testid={`card-review-thumb-${item.id}`} className="flex max-w-xs items-start gap-2 rounded-md border border-border bg-muted/40 p-1.5">
          <img {...part('well')} src={item.src} alt={item.path} loading="lazy" className="h-10 w-10 shrink-0 rounded-sm bg-muted object-cover" />
          <div className="min-w-0 flex-1 space-y-0.5">
            <p className="truncate font-mono text-2xs text-foreground" title={item.path}>{item.path} <span className="tabular-nums text-muted-foreground">v{String(item.version)}</span></p>
            {item.caption !== null ? <p data-testid={`card-review-thumb-caption-${item.id}`} className="line-clamp-2 text-2xs text-muted-foreground" title={item.caption}>{item.caption}</p> : null}
          </div>
        </div>
      ))}
    </div>
  );
}

function resolveFolderIdentityName(overview: IdentityOverview, folderId: string | null): string | null {
  const entry = folderId === null ? undefined : overview.folders.find((f) => f.folder_id === folderId);
  const reading = entry !== undefined ? entry.reading : overview.global;
  const name = reading?.identity.name.trim() ?? '';
  return name.length > 0 ? name : null;
}

const tr = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);

function formatReviewDecision(decision: GateDecision): string {
  switch (decision.decision) {
    case 'approve': return tr('cardReview.approved');
    case 'send_back': return tr('cardReview.sentBack', { note: decision.note });
    case 'select': return tr('cardReview.selected');
    case 'stop': return tr('cardReview.stopped');
    default: { const unreachable: never = decision; return unreachable; }
  }
}

function formatActor(by: Actor): string {
  switch (by.kind) {
    case 'user': return tr('cardReview.you');
    case 'system': return tr('cardReview.system');
    case 'agent': return by.agent_id;
    default: { const unreachable: never = by; return unreachable; }
  }
}

interface MergeCommentsDialog {
  readonly open: number;
  readonly drafts: number;
  readonly message: string | null;
}

function formatMergeDialogTitle(dialog: MergeCommentsDialog): string {
  const openPart = tr(dialog.open === 1 ? 'cardReview.open.one' : 'cardReview.open.other', { n: dialog.open });
  const draftPart = tr(dialog.drafts === 1 ? 'cardReview.drafts.one' : 'cardReview.drafts.other', { n: dialog.drafts });
  if (dialog.open > 0 && dialog.drafts > 0) return tr('cardReview.mergeWithBoth', { open: openPart, drafts: draftPart });
  return tr('cardReview.mergeWith', { what: dialog.open === 0 && dialog.drafts > 0 ? draftPart : openPart });
}

function formatMergeDialogDescription(dialog: MergeCommentsDialog): string {
  const openNote = dialog.message
    ?? (dialog.open > 0 ? tr('cardReview.stillOpen', { open: tr(dialog.open === 1 ? 'cardReview.open.one' : 'cardReview.open.other', { n: dialog.open }) }) : null);
  const draftNote = dialog.drafts === 0 ? null : tr(dialog.drafts === 1 ? 'cardReview.draftsUnsent.one' : 'cardReview.draftsUnsent.other', { n: dialog.drafts });
  return [openNote, draftNote].filter((piece): piece is string => piece !== null).join(' ');
}

/** Review mode of the card diff drawer and full page: Merge/Send back at an open ApproveCard gate, quiet notices, waiting sentence, and history above CardDiffPage. */
export function CardReviewPanel(props: CardReviewPanelProps): ReactElement {
  const { session, card, folders, client, apiBaseUrl, assetCatalogClient: assetCatalogClientProp } = props;
  useI18n();
  const openGate = useSessionStore((s) =>
    s.gates?.find((g) => g.session_id === session.id && g.kind === 'approve_card' && g.card_id === card.id && (g.closed_note ?? null) === null) ?? null,
  );
  const lastMove = useSessionStore((s) => s.cardMoves[session.id]?.[card.id] ?? null);

  const [identity, setIdentity] = useState<{ readonly key: string; readonly name: string | null } | null>(null);
  const [reviews, setReviews] = useState<readonly CardReviewEntry[]>([]);
  const [cardAssets, setCardAssets] = useState<readonly AssetCatalogRecord[]>([]);
  const [assetPrompts, setAssetPrompts] = useState<Readonly<Record<string, string>>>({});
  const [adviceState, setAdviceState] = useState<{ readonly key: string; readonly items: readonly CardAdvice[] }>({ key: '', items: [] });
  const [testRunsState, setTestRunsState] = useState<{ readonly key: string; readonly runs: readonly TestRunReport[] }>({ key: '', runs: [] });
  const [comments, setComments] = useState<readonly ReviewComment[]>([]);
  const [commentsVersion, setCommentsVersion] = useState<number>(0);
  const [openCommentsDialog, setOpenCommentsDialog] = useState<MergeCommentsDialog | null>(null);
  const [historyExpanded, setHistoryExpanded] = useState<boolean | null>(null);
  const [sendBackOpen, setSendBackOpen] = useState<boolean>(false);
  const [note, setNote] = useState<string>('');
  const [busy, setBusy] = useState<boolean>(false);
  const [refusal, setRefusal] = useState<string | null>(null);
  const reviewReq = useRef(0);
  const adviceReq = useRef(0);
  const adviceKey = `${session.id}:${card.id}`;
  const advice = adviceState.key === adviceKey ? adviceState.items : [];
  const testRuns = testRunsState.key === adviceKey ? testRunsState.runs : [];

  const draftCount = comments.filter((c) => c.state === 'Draft').length;
  const openCount = comments.filter((c) => c.state === 'Open').length;

  const cardFolderId = card.folder_id ?? folders[0]?.id ?? null;
  const identityKey = openGate === null ? null : `${openGate.gate_id}:${cardFolderId ?? ''}`;
  const identityName = identityKey !== null && identity?.key === identityKey ? identity.name : null;
  const identityLoaded = identityKey !== null && (client?.getGitIdentity === undefined || identity?.key === identityKey);

  useEffect(() => {
    if (useSessionStore.getState().gates === null) void useSessionStore.getState().loadGates(client ?? undefined);
  }, [client]);

  const fetchReviews = useCallback((): void => {
    const get = client?.getCardReviews;
    if (get === undefined) return;
    reviewReq.current += 1;
    const asked = reviewReq.current;
    void get(session.id, card.id).then((list) => {
      if (asked === reviewReq.current) setReviews(list);
    }).catch(() => undefined);
  }, [client, session.id, card.id]);

  const fetchAdvice = useCallback((): void => {
    const get = client?.getCardAdvice;
    if (get === undefined) return;
    adviceReq.current += 1;
    const asked = adviceReq.current;
    const key = `${session.id}:${card.id}`;
    void get(session.id, card.id).then((list) => {
      if (asked === adviceReq.current) setAdviceState({ key, items: list });
    }).catch(() => undefined);
  }, [client, session.id, card.id]);

  const baseUrl = useMemo<string>(
    () => resolveCardBaseUrl(client, session.id, card.id, apiBaseUrl),
    [client, session.id, card.id, apiBaseUrl],
  );
  const catalogClient = useMemo<AssetCatalogApiClient | null>(
    () => assetCatalogClientProp ?? (client !== null ? createAssetCatalogApiClient(baseUrl) : null),
    [assetCatalogClientProp, client, baseUrl],
  );

  useEffect(() => {
    fetchReviews();
    fetchAdvice();
    return (): void => {
      reviewReq.current += 1;
      adviceReq.current += 1;
    };
  }, [fetchReviews, fetchAdvice]);

  useEffect(() => {
    const getTests = client?.getCardTestResults;
    if (getTests === undefined) return undefined;
    let cancelled = false;
    void getTests(session.id, card.id).then((res) => {
      if (!cancelled) setTestRunsState({ key: adviceKey, runs: res.runs });
    }).catch(() => undefined);
    return (): void => { cancelled = true; };
  }, [client, session.id, card.id, adviceKey]);

  useEffect(() => {
    if (reviews.length === 0 || catalogClient === null) return undefined;
    let cancelled = false;
    void catalogClient.listSessionAssets(session.id).then((page) => {
      if (cancelled) return;
      const scoped = page.assets.filter((a) =>
        a.card_id === card.id && (isPassiveRasterImageMime(a.file.mime) || (a.preview_file != null && isPassiveRasterImageMime(a.preview_file.mime))),
      );
      setCardAssets(scoped);
      const tryAssets = scoped.filter((a) => a.made_by.by === 'try').slice(0, 8);
      if (tryAssets.length === 0) return;
      void Promise.all(tryAssets.map(async (asset): Promise<readonly [string, string] | null> => {
        try {
          const detail = await catalogClient.getSessionAsset(session.id, asset.id);
          return detail.made?.source.from === 'picture' && detail.made.source.prompt.trim().length > 0 ? [asset.id, detail.made.source.prompt.trim()] as const : null;
        } catch { return null; }
      })).then((pairs) => {
        if (!cancelled) setAssetPrompts(Object.fromEntries(pairs.filter((p): p is readonly [string, string] => p !== null)));
      });
    }).catch(() => undefined);
    return (): void => { cancelled = true; };
  }, [reviews.length, catalogClient, session.id, card.id]);

  useEffect(() => {
    const getIdentity = client?.getGitIdentity;
    if (identityKey === null || getIdentity === undefined) return undefined;
    let cancelled = false;
    void getIdentity(session.project_id ?? null).then((overview) => {
      if (!cancelled) setIdentity({ key: identityKey, name: resolveFolderIdentityName(overview, cardFolderId) });
    }).catch(() => {
      if (!cancelled) setIdentity({ key: identityKey, name: null });
    });
    return (): void => { cancelled = true; };
  }, [client, identityKey, session.project_id, cardFolderId]);

  const decide = (
    decision: GateDecision,
    options?: { readonly confirmOpenComments?: boolean | undefined; readonly confirmDrafts?: boolean | undefined },
  ): void => {
    if (openGate === null || busy) return;
    if (decision.decision === 'approve' && draftCount > 0 && options?.confirmDrafts !== true) {
      setRefusal(null);
      setOpenCommentsDialog({ open: openCount, drafts: draftCount, message: null });
      return;
    }
    setBusy(true);
    setRefusal(null);
    const gateOptions = options?.confirmOpenComments === true ? { confirmOpenComments: true } : undefined;
    void useSessionStore.getState().decideGate(openGate, decision, client ?? undefined, gateOptions).then((ok) => {
      if (ok) {
        setSendBackOpen(false);
        setNote('');
        setOpenCommentsDialog(null);
        fetchReviews();
        fetchAdvice();
        setCommentsVersion((v) => v + 1);
        return;
      }
      const st = useSessionStore.getState();
      if (decision.decision === 'approve' && options?.confirmOpenComments !== true && st.lastGateConflictReason === 'open_comments') {
        const message = st.lastGateError ?? tr('cardReview.openCommentsFallback');
        const match = /\b(\d+)\s+open\b/i.exec(message);
        const parsed = match?.[1] !== undefined ? Number.parseInt(match[1], 10) : 0;
        setOpenCommentsDialog({ open: openCount > 0 ? openCount : parsed, drafts: draftCount, message });
        return;
      }
      setOpenCommentsDialog(null);
      setRefusal(st.lastGateError ?? st.errorMessage ?? tr('cardReview.notSaved'));
    }).finally(() => { setBusy(false); });
  };

  const notices: { readonly id: string; readonly dotClass: string; readonly text: string }[] = [];
  if (card.qa_not_passed_flag === true || card.qa_passed === false) notices.push({ id: 'qa', dotClass: 'bg-status-error', text: tr('cardReview.qaNotPassed') });
  if (card.conflict_retry_used === true) notices.push({ id: 'conflict', dotClass: 'bg-status-warning', text: tr('cardReview.refusedOnce') });
  if (card.column === 'Blocked') {
    const comment = lastMove?.to === 'Blocked' && lastMove.comment != null && lastMove.comment.trim().length > 0 ? lastMove.comment.trim() : null;
    notices.push({ id: 'blocked', dotClass: 'bg-status-error', text: comment !== null ? tr('cardReview.blockedWhy', { comment }) : tr('cardReview.blocked') });
  }

  const waitingSentence = openGate !== null ? null
    : card.column === 'HumanReview' ? tr('cardReview.waitingReview')
      : card.column === 'InProgress' && card.conflict_retry_used === true ? tr('cardReview.reworked')
        : null;

  const effectivePreviewClient = props.previewClient ?? client;
  const showPreview = folders.length > 0 && effectivePreviewClient?.startPreview !== undefined;
  const handlePreviewComment = useCallback((body: string): void => {
    setNote((prev) => (prev.trim().length > 0 ? `${prev.trim()}\n\n${body}` : body));
    if (openGate !== null && gateCanSendBack(openGate)) setSendBackOpen(true);
  }, [openGate]);

  const historyThumbnails = useMemo<readonly HistoryThumbnail[]>(() => (
    catalogClient === null ? [] : cardAssets.flatMap((asset): HistoryThumbnail[] => {
      const src = isPassiveRasterImageMime(asset.file.mime)
        ? catalogClient.assetContentUrl(session.id, asset.id)
        : asset.preview_file != null && isPassiveRasterImageMime(asset.preview_file.mime) ? `${baseUrl}/api/assets/${encodeURIComponent(asset.preview_file.hash)}` : null;
      return src === null ? [] : [{ id: asset.id, src, path: asset.relative_path, version: asset.version, iteration: asset.iteration, caption: joinCaption(assetPrompts[asset.id], asset.description) }];
    })
  ), [cardAssets, assetPrompts, catalogClient, session.id, baseUrl]);

  const matchedThumbIds = new Set<string>();
  const thumbsByReviewIndex = reviews.map((entry) => {
    const matched = historyThumbnails.filter((t) => t.version === entry.round || t.iteration === entry.round);
    for (const t of matched) matchedThumbIds.add(t.id);
    return matched;
  });
  const unmatchedHistoryThumbs = historyThumbnails.filter((t) => !matchedThumbIds.has(t.id));

  const hasBar = openGate !== null || waitingSentence !== null || notices.length > 0 || refusal !== null || advice.length > 0 || testRuns.length > 0 || reviews.length > 0 || showPreview;
  const showHistory = historyExpanded ?? reviews.length <= 3;

  const topBar = hasBar ? (
    <section {...part('panel')} role="region" aria-label={tr('cardReview.region', { code: card.code })} data-testid="card-review-bar" className="space-y-2 rounded-lg border border-border bg-card px-3 py-2.5 text-xs">
      {openGate !== null ? (
        <div className="space-y-2">
          <div className="flex flex-wrap items-center gap-2">
            <OfflineGuard control="card-approve">{(offline) => (
              <Button variant="primary" size="sm" testId="card-review-merge" disabled={busy || offline} onClick={() => { decide({ decision: 'approve' }); }}>
                {identityName !== null ? tr('cardReview.mergeAs', { name: identityName }) : tr('cardReview.merge')}
              </Button>
            )}</OfflineGuard>
            {gateCanSendBack(openGate) && !sendBackOpen ? (
              <Button variant="secondary" size="sm" testId="card-review-send-back" disabled={busy} onClick={() => { setSendBackOpen(true); }}>
                {draftCount > 0 ? (
                  <span className="tabular-nums">{tr(draftCount === 1 ? 'cardReview.sendBackDrafts.one' : 'cardReview.sendBackDrafts.other', { n: draftCount })}</span>
                ) : tr('board.sendBack')}
              </Button>
            ) : null}
            {identityLoaded && identityName === null ? (
              <span data-testid="card-review-no-identity" className="text-muted-foreground">{tr('cardReview.noIdentity')}</span>
            ) : null}
          </div>
          {sendBackOpen ? (
            <form onSubmit={(e: FormEvent<HTMLFormElement>) => { e.preventDefault(); const t = note.trim(); if (t.length > 0 || draftCount > 0) decide({ decision: 'send_back', note: t }); }} className="space-y-2">
              <Textarea ariaLabel={tr('board.whatChanges')} testId="card-review-send-back-note" rows={2} required={draftCount === 0} disabled={busy} value={note} onChange={(e) => { setNote(e.target.value); }} placeholder={draftCount > 0 ? tr('cardReview.optionalNote') : tr('board.whatChanges')} />
              {draftCount > 0 ? (
                <p data-testid="card-review-draft-count" className="tabular-nums text-muted-foreground">
                  {tr(draftCount === 1 ? 'cardReview.draftsGo.one' : 'cardReview.draftsGo.other', { n: draftCount })}
                </p>
              ) : null}
              <div className="flex items-center gap-2">
                <Button type="submit" variant="secondary" size="sm" testId="card-review-send-back-submit" disabled={busy || (note.trim().length === 0 && draftCount === 0)}>{tr('board.sendBack')}</Button>
                <Button type="button" variant="ghost" size="sm" testId="card-review-send-back-cancel" disabled={busy} onClick={() => { setSendBackOpen(false); setNote(''); }}>{tr('ui.common.cancel')}</Button>
              </div>
            </form>
          ) : null}
        </div>
      ) : waitingSentence !== null ? (
        <p data-testid="card-review-waiting" className="text-muted-foreground">{waitingSentence}</p>
      ) : null}

      {refusal !== null ? <p role="alert" data-testid="card-review-refusal" className="text-status-error">{refusal}</p> : null}

      {notices.length > 0 ? (
        <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
          {notices.map((n) => (
            <span key={n.id} data-testid={`card-review-notice-${n.id}`} className="inline-flex items-center gap-1.5 text-muted-foreground">
              <span aria-hidden="true" className={`size-1.5 shrink-0 rounded-full ${n.dotClass}`} />
              <span>{n.text}</span>
            </span>
          ))}
        </div>
      ) : null}

      <ReviewAdvicePanel advice={advice} />

      {testRuns.length > 0 ? (
        <div className={advice.length > 0 ? 'border-t border-border pt-2' : undefined}>
          <TestResultsPanel runs={testRuns} testIdPrefix="card-review-tests" />
        </div>
      ) : null}

      {showPreview ? (
        <PreviewControlsPanel folders={folders} defaultFolderId={cardFolderId} sessionId={session.id} cardId={card.id} client={effectivePreviewClient} testIdPrefix="card-preview" embedded onSubmitComment={handlePreviewComment} />
      ) : null}

      {reviews.length > 0 ? (
        <div data-testid="card-review-history" className="border-t border-border pt-2">
          <button
            {...part('row')}
            type="button"
            data-testid="card-review-history-toggle"
            aria-expanded={showHistory}
            onClick={() => { setHistoryExpanded(!showHistory); }}
            className="flex w-full cursor-pointer items-center justify-between text-left font-medium text-muted-foreground transition-colors hover:text-foreground"
          >
            <span className="tabular-nums">{tr('cardReview.history', { n: reviews.length })}</span>
            <Icon name="chevron-down" className={`size-3.5 transition-transform ${showHistory ? 'rotate-180' : ''}`} aria-hidden="true" />
          </button>
          {showHistory ? (
            <>
              <ol className="mt-1.5 space-y-1.5">
                {reviews.map((entry, idx) => (
                  <li key={`${entry.gate_id}-${String(entry.decided_at_utc_ms)}-${String(idx)}`} data-testid="card-review-history-entry" className="space-y-1 text-muted-foreground">
                    <div className="flex flex-wrap items-baseline gap-x-2 gap-y-0.5">
                      <span className="font-mono text-2xs tabular-nums">R{String(entry.round)}</span>
                      <span className="text-foreground">{formatReviewDecision(entry.decision)}</span>
                      <span>{formatActor(entry.by)}</span>
                      {entry.merge_commit != null && entry.merge_commit.length > 0 ? (
                        <span className="font-mono text-2xs tabular-nums">{entry.merge_commit.slice(0, 7)}</span>
                      ) : null}
                      <span className="ml-auto text-2xs tabular-nums">{formatDateTimeStamp(entry.decided_at_utc_ms)}</span>
                    </div>
                    <HistoryThumbStrip items={thumbsByReviewIndex[idx] ?? []} />
                  </li>
                ))}
              </ol>
              <HistoryThumbStrip items={unmatchedHistoryThumbs} testId="card-review-history-thumbnails" />
            </>
          ) : null}
        </div>
      ) : null}
    </section>
  ) : null;

  return (
    <>
      {/* The card's questions come first: its work waits on them. */}
      <CardDiffPage {...props} topBar={<><AnswerGatePanel sessionId={session.id} scope={{ kind: 'card', cardId: card.id }} />{topBar}</>} onCommentsChange={setComments} commentsVersion={commentsVersion} />
      <AlertDialog open={openCommentsDialog !== null && openGate !== null} onOpenChange={(open) => { if (!open) setOpenCommentsDialog(null); }}>
        <AlertDialogContent testId="card-review-open-comments-dialog">
          <AlertDialogHeader>
            <AlertDialogTitle>
              <span className="tabular-nums">
                {openCommentsDialog !== null ? formatMergeDialogTitle(openCommentsDialog) : ''}
              </span>
            </AlertDialogTitle>
            <AlertDialogDescription>
              <span className="tabular-nums">
                {openCommentsDialog !== null ? formatMergeDialogDescription(openCommentsDialog) : ''}
              </span>
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <Button variant="ghost" size="sm" autoFocus testId="card-review-open-comments-cancel" disabled={busy} onClick={() => { setOpenCommentsDialog(null); }}>
              {tr('ui.common.cancel')}
            </Button>
            <OfflineGuard control="card-approve">{(offline) => (
              <Button
                variant="primary"
                size="sm"
                testId="card-review-open-comments-confirm"
                disabled={busy || offline}
                onClick={() => {
                  decide(
                    { decision: 'approve' },
                    {
                      ...(openCommentsDialog !== null && openCommentsDialog.open > 0 ? { confirmOpenComments: true } : {}),
                      confirmDrafts: true,
                    },
                  );
                }}
              >
                {tr('cardReview.mergeAnyway')}
              </Button>
            )}</OfflineGuard>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </>
  );
}
