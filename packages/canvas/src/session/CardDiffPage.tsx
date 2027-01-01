import { Fragment, Suspense, lazy, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import type { ReactElement, ReactNode } from 'react';
import type {
  AssetCatalogId, AssetCatalogRecord, Blake3Hash, CardDiffFile, CardDiffResponse, DiffLinesResponse, LinkedFolder,
  NewReviewComment, ReviewComment, ReviewCommentId, ReviewCommentPatch, SelectCandidateRequest, SelectCandidateResponse,
  Session, SessionCard,
} from '@prometheon/contracts';
import {
  Spec002ApiError, createAssetCatalogApiClient, createDeliveryToolsClient, createMediaReviewApiClient, diffRefusal, relatedCards, singleKeyShortcutsEnabled,
  useSessionStore,
} from '@prometheon/domain';
import type { AssetCatalogApiClient, DeliveryToolsClient, MediaReviewApiClient, Spec003ApiClient } from '@prometheon/domain';
import { loadCardDiffViewer } from '@prometheon/inspectors';
import type { CardDiffViewerProps, DiffSide } from '@prometheon/inspectors';
import { Badge, Button, FIELD_CLASS, Icon, getLocale, isDialogOpen, isEditableElementFocused, part, translate, useI18n } from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';
import { resolveApiBaseUrl } from '../origin';
import { REVIEWER_LAYOUT_KEY, ReviewerOverlay, holdsDraft } from './ReviewerOverlay';
import { formatCardKindLabel } from './sessionFormatters';

const tr = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);
/** The daemon's refusal as sent, else a plain sentence. */
const diffNotice = (err: unknown): string => (err instanceof Error ? diffRefusal(err).sentence : tr('cardDiff.unread'));

const CardDiffViewer = lazy(loadCardDiffViewer);


export interface CardDiffPageProps {
  readonly session: Session;
  readonly card: SessionCard;
  /** The session's linked folders; the switch shows only with more than one. */
  readonly folders: readonly LinkedFolder[];
  readonly client: Spec003ApiClient | null;
  /** The full page in the session's workspace (true) or the drawer over the Board (false). */
  readonly expanded: boolean;
  /** Optional review bar rendered above the diff. */
  readonly topBar?: ReactNode;
  /** Called whenever the card's comments load or change. */
  readonly onCommentsChange?: ((comments: readonly ReviewComment[]) => void) | undefined;
  /** Bump to reload comments from the daemon (e.g. after a send back promotes drafts). */
  readonly commentsVersion?: number | undefined;
  /** Optional daemon origin override for asset catalog and media review routes. */
  readonly apiBaseUrl?: string | undefined;
  /** Optional injected asset catalog client (defaults to daemon origin when `client` is present). */
  readonly assetCatalogClient?: AssetCatalogApiClient | undefined;
  /** Optional injected media review client (defaults to daemon origin when `client` is present). */
  readonly mediaReviewClient?: MediaReviewApiClient | undefined;
  /** Opens a file in the person's editor; by default the daemon's, none without a daemon. */
  readonly toolsClient?: DeliveryToolsClient | undefined;
}

function deriveBaseUrl(client: Spec003ApiClient | null, sessionId: Session['id'], cardId: SessionCard['id'], override?: string): string {
  if (override !== undefined && override.trim().length > 0) return override.replace(/\/+$/, '');
  const probe = client?.cardDiffRawUrl?.(sessionId, cardId, { folder: null, path: '', commit: '' }) ?? '';
  const idx = probe.indexOf('/api/sessions/');
  return idx > 0 ? probe.slice(0, idx) : resolveApiBaseUrl().replace(/\/+$/, '');
}

/** A card's diff in the drawer or as the full page; the parent keeps it at one place, so a switch keeps the loaded diff. */
export function CardDiffPage(props: CardDiffPageProps): ReactElement {
  const {
    session, card, folders, client, expanded, topBar, onCommentsChange, commentsVersion,
    apiBaseUrl, assetCatalogClient: assetCatalogClientProp, mediaReviewClient: mediaReviewClientProp, toolsClient: toolsClientProp,
  } = props;
  useI18n();
  const [folder, setFolder] = useState<string | null>(card.folder_id ?? null);
  const [since, setSince] = useState(false);
  const [diff, setDiff] = useState<CardDiffResponse | null>(null);
  const [comments, setComments] = useState<readonly ReviewComment[]>([]);
  const [sessionAssets, setSessionAssets] = useState<readonly AssetCatalogRecord[]>([]);
  const stream = useSessionStore((s) => s.eventStreamClient);
  const assetsReq = useRef(0);
  const [notice, setNotice] = useState<string | null>(null);
  // A `diff_changed` loads the diff again once; a second before a read succeeds shows its sentence.
  const changedInRow = useRef(false);
  // Only the latest read lands: an older answer (another folder, a closed view) is dropped.
  const request = useRef(0);
  const commentsReq = useRef(0);
  const onCommentsChangeRef = useRef(onCommentsChange);
  useEffect(() => { onCommentsChangeRef.current = onCommentsChange; }, [onCommentsChange]);
  const openCardDiff = useSessionStore((s) => s.openCardDiff);
  const expandCardDiff = useSessionStore((s) => s.expandCardDiff);
  const closeCardDiff = useSessionStore((s) => s.closeCardDiff);
  // The file asked for when the reviewer opened (a file picked in the card's panel).
  const initialPath = useSessionStore((s) => (s.cardDiff?.sessionId === session.id && s.cardDiff.cardId === card.id ? s.cardDiff.path : undefined));
  const storeCards = useSessionStore((s) => s.sessions.find((item) => item.id === session.id)?.cards);
  // Per path, the last mark the daemon confirmed (or loaded): a failed change goes back to it.
  const confirmed = useRef(new Map<string, boolean>());

  const fetchComments = useCallback((): Promise<void> => {
    const list = client?.listCardComments;
    if (list === undefined) return Promise.resolve();
    commentsReq.current += 1;
    const asked = commentsReq.current;
    return list(session.id, card.id).then((items) => {
      if (asked !== commentsReq.current) return;
      setComments(items);
      onCommentsChangeRef.current?.(items);
    }).catch(() => undefined);
  }, [client, session.id, card.id]);

  const fetchDiff = useCallback((): void => {
    const get = client?.getCardDiff;
    if (get === undefined) return;
    request.current += 1;
    const asked = request.current;
    void get(session.id, card.id, { folder, sinceLastReview: since }).then((answer) => {
      if (asked !== request.current) return;
      changedInRow.current = false;
      confirmed.current.clear();
      setDiff(answer);
    }).catch((err: unknown) => {
      if (asked !== request.current) return;
      setDiff(null);
      setNotice(diffNotice(err));
    });
  }, [client, session.id, card.id, folder, since]);

  const baseUrl = useMemo<string>(() => deriveBaseUrl(client, session.id, card.id, apiBaseUrl), [client, session.id, card.id, apiBaseUrl]);
  const catalogClient = useMemo<AssetCatalogApiClient | null>(
    () => assetCatalogClientProp ?? (client !== null ? createAssetCatalogApiClient(baseUrl) : null),
    [assetCatalogClientProp, client, baseUrl],
  );
  const mediaClient = useMemo<MediaReviewApiClient | null>(
    () => mediaReviewClientProp ?? (client !== null ? createMediaReviewApiClient(baseUrl) : null),
    [mediaReviewClientProp, client, baseUrl],
  );
  const toolsClient = useMemo<DeliveryToolsClient | null>(
    () => toolsClientProp ?? (client !== null ? createDeliveryToolsClient(baseUrl) : null),
    [toolsClientProp, client, baseUrl],
  );
  // The card's own checkout when it still has one, else the session's folder: what came of it is said in words.
  const openFile = (path: string): void => {
    if (toolsClient === null) return;
    setNotice(null);
    const req = { path, card_id: card.id, ...(folder === null ? {} : { folder_id: folder }) };
    void toolsClient.openInEditor(session.id, req).then((done) => {
      if (done.outcome.outcome !== 'opened') setNotice(done.outcome.outcome === 'failed' ? done.outcome.reason : done.outcome.manual_guidance);
    }, (err: unknown) => {
      setNotice(err instanceof Spec002ApiError ? err.detail : tr('summary.outcome.openInEditorFailed'));
    });
  };

  // Only the latest read of the session's assets lands; the card keeping files reads them again.
  const fetchAssets = useCallback((): void => {
    if (catalogClient === null) return;
    assetsReq.current += 1;
    const asked = assetsReq.current;
    void catalogClient.listSessionAssets(session.id).then(
      (page) => { if (asked === assetsReq.current) setSessionAssets(page.assets); },
      () => undefined,
    );
  }, [catalogClient, session.id]);

  useEffect(() => {
    fetchAssets();
    return (): void => { assetsReq.current += 1; };
  }, [fetchAssets]);

  // A swapped candidate lands when the driver applies it: the open drawer shows it then.
  useEffect(() => {
    const handle = stream?.openSessionStream(session.id, {
      onEvent: (frame) => {
        if (frame.stream !== 'session' || frame.eventType !== 'assets_collected') return;
        if (frame.card_id != null && frame.card_id !== card.id) return;
        fetchAssets();
        fetchDiff();
        void fetchComments();
      },
    });
    return (): void => { handle?.close(); };
  }, [stream, session.id, card.id, fetchAssets, fetchDiff, fetchComments]);

  useEffect(() => {
    fetchDiff();
    void fetchComments();
    return (): void => { request.current += 1; commentsReq.current += 1; };
  }, [fetchDiff, fetchComments]);

  useEffect(() => {
    if (commentsVersion !== undefined && commentsVersion > 0) void fetchComments();
  }, [commentsVersion, fetchComments]);

  // The review is drawn once, into a node of its own that moves between the overlay and the page:
  // switching looks keeps a comment being written, a pasted picture and the place in the diff.
  const [host] = useState<HTMLDivElement | null>(() => {
    if (typeof document === 'undefined') return null;
    const node = document.createElement('div');
    node.className = 'flex min-h-0 flex-1 flex-col';
    return node;
  });
  const placeHost = useCallback((slot: HTMLDivElement | null): void => {
    if (slot !== null && host !== null && host.parentElement !== slot) slot.append(host);
  }, [host]);

  useEffect(() => {
    if (!expanded) return undefined;
    const onKey = (event: KeyboardEvent): void => {
      if (event.key !== 'Escape' || event.defaultPrevented || isEditableElementFocused(event.target)) return;
      if (isDialogOpen() || holdsDraft(host)) return;
      event.preventDefault();
      expandCardDiff(false);
    };
    window.addEventListener('keydown', onKey);
    return (): void => { window.removeEventListener('keydown', onKey); };
  }, [expanded, expandCardDiff, host]);

  /** A `diff_changed` loads the diff again, once until a read succeeds; true when it did. */
  const reloadOnce = (err: unknown): boolean => {
    if (diffRefusal(err).code !== 'diff_changed' || changedInRow.current) return false;
    changedInRow.current = true;
    setNotice(null);
    fetchDiff();
    void fetchComments();
    return true;
  };

  const shownFolder = folder ?? card.folder_id ?? folders[0]?.id ?? null;
  const commits = (card.folder_commits ?? []).find((c) => shownFolder === null || c.folder_id === shownFolder);
  const hasEarlierReview = commits?.reviewed_sha != null && commits.merged_head_sha == null;
  const switchTo = (next: { readonly folder?: string; readonly since?: boolean }): void => {
    setDiff(null);
    setNotice(null);
    if (next.folder !== undefined) setFolder(next.folder);
    if (next.since !== undefined) setSince(next.since);
  };

  const setViewed = (path: string, patchHash: Blake3Hash, viewed: boolean): void => {
    const mark = (on: boolean): void => {
      setDiff((d) => (d === null ? d : { ...d, files: d.files.map((f) => (f.path === path ? { ...f, viewed: on } : f)) }));
    };
    const put = client?.setCardViewedFiles;
    if (put === undefined) return;
    if (!confirmed.current.has(path)) confirmed.current.set(path, !viewed);
    mark(viewed);
    setNotice(null);
    void put(session.id, card.id, folder, [{ path, patch_hash: patchHash, viewed }]).then(() => {
      confirmed.current.set(path, viewed);
    }).catch((err: unknown) => {
      mark(confirmed.current.get(path) ?? !viewed);
      if (!reloadOnce(err)) setNotice(diffNotice(err));
    });
  };

  const loadLines = (shown: CardDiffResponse, path: string, start: number, count: number): Promise<DiffLinesResponse> => {
    const lines = client?.getCardDiffLines;
    if (lines === undefined) return Promise.reject(new Error(tr('cardDiff.needsDaemon')));
    const asked = lines(session.id, card.id, { folder, path, commit: shown.head_sha }, start, count);
    // The viewer says a refusal on its own line; the page only reloads a changed diff.
    void asked.catch(reloadOnce);
    return asked;
  };

  /** A window of the whole file at the diff's base or head, for the reviewer's whole-file view; a refusal reads as its sentence. */
  const loadFileLines = (shown: CardDiffResponse, path: string, side: DiffSide, start: number, count: number): Promise<DiffLinesResponse> => {
    const lines = client?.getCardDiffLines;
    if (lines === undefined) return Promise.reject(new Error(tr('cardDiff.needsDaemon')));
    const commit = side === 'base' ? shown.base_sha : shown.head_sha;
    return lines(session.id, card.id, { folder, path, commit }, start, count).catch((err: unknown) => {
      reloadOnce(err);
      throw new Error(diffNotice(err));
    });
  };

  const loadFileDiff = (shown: CardDiffResponse, path: string): Promise<CardDiffFile> => {
    const get = client?.getCardDiffFile;
    if (get === undefined) return Promise.reject(new Error(tr('cardDiff.needsDaemon')));
    setNotice(null);
    const asked = get(session.id, card.id, { folder, sinceLastReview: since, path, commit: shown.head_sha });
    // The viewer only says it could not load; the daemon's sentence (too large, binary) shows here once.
    void asked.catch((err: unknown) => { if (!reloadOnce(err)) setNotice(diffNotice(err)); });
    return asked;
  };

  const createComment = async (draft: NewReviewComment): Promise<void> => {
    const create = client?.createCardComment;
    if (create === undefined) throw new Error(tr('cardDiff.commentsNeedDaemon'));
    await create(session.id, card.id, { ...draft, folder_id: shownFolder });
    await fetchComments();
  };

  const updateComment = async (commentId: ReviewCommentId, patch: ReviewCommentPatch): Promise<void> => {
    const update = client?.updateCardComment;
    if (update === undefined) throw new Error(tr('cardDiff.commentsNeedDaemon'));
    await update(session.id, card.id, commentId, patch);
    await fetchComments();
  };

  const deleteComment = async (commentId: ReviewCommentId): Promise<void> => {
    const remove = client?.deleteCardComment;
    if (remove === undefined) throw new Error(tr('cardDiff.commentsNeedDaemon'));
    await remove(session.id, card.id, commentId);
    await fetchComments();
  };

  const selectCandidate = useCallback(async (req: SelectCandidateRequest): Promise<SelectCandidateResponse> => {
    if (mediaClient === null) throw new Error(tr('cardDiff.candidatesNeedDaemon'));
    const response = await mediaClient.selectCandidate(session.id, card.id, req);
    await fetchComments();
    if (client !== null) void useSessionStore.getState().loadGates(client);
    return response;
  }, [mediaClient, session.id, card.id, fetchComments, client]);

  const folderComments = folders.length > 1 && shownFolder !== null
    ? comments.filter((c) => c.folder_id === shownFolder)
    : comments;

  const folderAssets = useMemo<readonly AssetCatalogRecord[]>(() => {
    const scoped = folders.length > 1 && shownFolder !== null
      ? sessionAssets.filter((a) => a.folder_id === shownFolder || a.folder_id == null)
      : sessionAssets;
    const byPath = new Map<string, AssetCatalogRecord>();
    for (const item of scoped) {
      const prev = byPath.get(item.relative_path);
      const itemOnCard = item.card_id === card.id;
      const prevOnCard = prev?.card_id === card.id;
      if (prev === undefined || (itemOnCard && !prevOnCard) || (itemOnCard === prevOnCard && item.version > prev.version)) {
        byPath.set(item.relative_path, item);
      }
    }
    return [...byPath.values()];
  }, [folders.length, shownFolder, sessionAssets, card.id]);

  const mediaSupport = useMemo<CardDiffViewerProps['media']>(() => {
    if (catalogClient === null && mediaClient === null) return undefined;
    return {
      assets: folderAssets,
      ...(mediaClient !== null ? { loadDiffPair: (id: AssetCatalogId) => mediaClient.getAssetDiffPair(session.id, id), onSelectCandidate: selectCandidate } : {}),
      ...(catalogClient !== null ? {
        loadAssetDetail: (id: AssetCatalogId) => catalogClient.getSessionAsset(session.id, id),
        assetContentUrl: (id: AssetCatalogId) => catalogClient.assetContentUrl(session.id, id),
        assetSceneUrl: (id: AssetCatalogId, entry: string) => `${baseUrl}/api/sessions/${encodeURIComponent(session.id)}/assets/${encodeURIComponent(id)}/scene/${entry.split('/').map(encodeURIComponent).join('/')}`,
      } : {}),
      blobUrl: (hash: Blake3Hash) => `${baseUrl}/api/assets/${encodeURIComponent(hash)}`,
    };
  }, [catalogClient, mediaClient, folderAssets, session.id, baseUrl, selectCandidate]);

  const kindLabel = formatCardKindLabel(card.kind);
  const related = relatedCards(card, session.cards.length > 0 ? session.cards : (storeCards ?? session.cards));
  const openRelated = (relatedId: SessionCard['id']): void => {
    openCardDiff(session.id, relatedId);
    if (expanded) expandCardDiff(true);
  };

  const controls = (
    <>
      {kindLabel !== null ? <Badge tone="neutral" testId="card-diff-kind">{kindLabel}</Badge> : null}
      {card.qa_not_passed_flag === true ? <Badge tone="danger" testId="card-diff-verdict">{tr('cardReview.qaNotPassed')}</Badge>
        : card.qa_passed === true ? <Badge tone="success" testId="card-diff-verdict">{tr('yolo.qaPassed')}</Badge> : null}
      {folders.length > 1 ? (
        <select {...part('field')} aria-label={tr('cardDiff.folder')} data-testid="card-diff-folder" value={shownFolder ?? ''} onChange={(e) => { switchTo({ folder: e.target.value }); }} className={FIELD_CLASS}>
          {folders.map((f) => <option key={f.id} value={f.id}>{f.label}</option>)}
        </select>
      ) : null}
    </>
  );

  const relatedLine = related.length === 0 ? null : (
    <p data-testid="card-diff-related" className="text-xs text-muted-foreground">
      {tr('cardDiff.related')}{' '}
      {related.map((rel, index) => (
        <Fragment key={rel.id}>
          {index > 0 ? ', ' : null}
          <Button
            variant="link"
            size="xs"
            testId={`card-diff-related-${rel.code}`}
            title={rel.title}
            onClick={() => { openRelated(rel.id); }}
            className="h-auto px-0 font-mono tabular-nums"
          >
            {rel.code}
          </Button>
        </Fragment>
      ))}
    </p>
  );

  const quiet = 'text-xs text-muted-foreground';
  const body = (
    <div className="flex h-full min-h-0 flex-1 flex-col gap-2">
      {relatedLine}
      {/* The card's bar scrolls on its own, so the code keeps most of the height. */}
      {topBar === undefined ? null : <div className="max-h-[40%] shrink-0 overflow-y-auto">{topBar}</div>}
      {notice !== null ? <p role="alert" data-testid="card-diff-notice" className="text-xs text-status-error">{notice}</p> : null}
      {diff === null ? (notice === null ? <p className={quiet}>{tr('cardDiff.loading')}</p> : null) : (
        <>
          {diff.since_last_review ? <p className={quiet}>{tr('cardDiff.sinceReview')}</p> : null}
          <div className="min-h-0 flex-1">
            <Suspense fallback={<p className={quiet}>{tr('cardDiff.loading')}</p>}>
              <CardDiffViewer
                diff={diff}
                onLoadLines={(path, start, count) => loadLines(diff, path, start, count)}
                onLoadFileDiff={client?.getCardDiffFile === undefined ? undefined : (path) => loadFileDiff(diff, path)}
                rawUrl={(path: string, side: DiffSide) => client?.cardDiffRawUrl?.(session.id, card.id, { folder, path, commit: side === 'base' ? diff.base_sha : diff.head_sha }) ?? ''}
                onViewedChange={setViewed}
                sinceLastReview={since}
                onSinceLastReviewChange={(next) => { switchTo({ since: next }); }}
                hasEarlierReview={hasEarlierReview}
                storageKey={REVIEWER_LAYOUT_KEY}
                comments={folderComments}
                onCreateComment={client?.createCardComment === undefined ? undefined : createComment}
                onUpdateComment={client?.updateCardComment === undefined ? undefined : updateComment}
                onDeleteComment={client?.deleteCardComment === undefined ? undefined : deleteComment}
                media={mediaSupport}
                singleKeysEnabled={singleKeyShortcutsEnabled}
                onOpenFile={toolsClient === null ? undefined : openFile}
                onLoadFileLines={client?.getCardDiffLines === undefined ? undefined : (path, side, start, count) => loadFileLines(diff, path, side, start, count)}
                initialPath={initialPath}
                onInitialPathShown={() => { useSessionStore.getState().forgetCardDiffPath(); }}
              />
            </Suspense>
          </div>
        </>
      )}
    </div>
  );

  const drawn = host === null ? null : createPortal(body, host);
  const slotted = host === null ? body : null;
  if (expanded) {
    return (
      <>
      <section data-testid="card-diff-page" aria-label={tr('cardDiff.changesOf', { code: card.code })} className="flex min-h-[32rem] flex-1 flex-col gap-3 px-4 pb-4">
        <div className="flex flex-wrap items-center gap-3">
          <span className="font-mono text-xs tabular-nums text-muted-foreground">{card.code}</span>
          <h2 className="min-w-0 truncate text-sm font-semibold tracking-tight text-foreground">{card.title}</h2>
          {controls}
          <Button variant="ghost" size="sm" testId="card-diff-collapse" className="ml-auto" onClick={() => { expandCardDiff(false); }}>
            <Icon name="minimize-2" />
            {tr('cardDiff.collapse')}
          </Button>
        </div>
        <div ref={placeHost} className="flex min-h-0 flex-1 flex-col">{slotted}</div>
      </section>
      {drawn}
      </>
    );
  }
  // Almost a page: the reviewer covers the window but a margin, so the code reads at full width.
  return (
    <>
    <ReviewerOverlay
      title={card.title}
      subtitle={card.code}
      ariaLabel={tr('cardDiff.changesOf', { code: card.code })}
      onClose={closeCardDiff}
      testId="card-diff-drawer"
      headerActions={(
        <>
          {controls}
          <Button variant="ghost" size="icon-sm" testId="card-diff-expand" ariaLabel={tr('cardDiff.expand')} title={tr('cardDiff.expand')} onClick={() => { expandCardDiff(true); }}>
            <Icon name="maximize-2" />
          </Button>
        </>
      )}
    >
      <div ref={placeHost} className="flex min-h-0 flex-1 flex-col px-4 pb-3 pt-1">{slotted}</div>
    </ReviewerOverlay>
    {drawn}
    </>
  );
}
