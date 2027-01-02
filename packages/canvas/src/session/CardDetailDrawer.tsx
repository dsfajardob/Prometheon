import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import type { FormEvent, ReactElement } from 'react';
import { gateCanSendBack } from '@prometheon/contracts';
import type {
  ArtifactRecord,
  CardAdvice,
  CardDiffResponse,
  InvocationRecord,
  Session,
  SessionCard,
  TestRunReport,
} from '@prometheon/contracts';
import { invocationTotal, singleKeyShortcutsEnabled, useSessionStore } from '@prometheon/domain';
import type { ArtifactsApiClient, Spec003ApiClient } from '@prometheon/domain';
import { ArtifactPreviewDrawer, ReviewAdvicePanel, TestResultsPanel } from '@prometheon/inspectors';
import {
  Button, DrawerLayer, DrawerShell, Icon, Kbd, Tabs, TabsContent, TabsList, TabsTrigger, Textarea, Tooltip, TooltipContent, TooltipTrigger,
  getLocale, isDialogOpen, isEditableElementFocused, part, translate, useI18n,
} from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';
import { buildConversationLabeler, conversationAgentOf, groupConversationThreads, useConversations } from './ConversationThreadsPanel';
import { AgentFace } from './talk/AgentFace';
import { CardTimeline } from './CardTimeline';
import { newestFirst } from './timelineTone';
import { useKeepReadingPlace } from './useKeepReadingPlace';
import { formatClockTime, formatDurationCompact, formatTokensCompact } from './sessionFormatters';
import { ScreenshotGallery } from './ScreenshotGallery';
import { consultAskers, consultRunWords } from './inspectorFacts';
import { OfflineGuard } from '../ConnectionStatusStrip';
import { CardPanelAbout, CardPanelMeta, forgetCardDraft } from './CardPanelAbout';
import { requestPeekFocus, showInPeek, useCardPeek, watchPeekFocus } from './cardPeek';
import type { PeekCardActions, PeekFocusTarget } from './cardPeek';
import { CardMenu } from './board/CardMenu';
import { boardCardElement } from './board/useBoardKeys';

export { CardDetailContext } from './cardDetailContext';

/** One remembered width for every card's detail drawer. */
export const CARD_DETAIL_DRAWER_KEY = 'prometheon.card-detail.drawer-width.v1';

export type CardDetailTab = 'timeline' | 'review' | 'artifacts' | 'conversation' | 'invocations';
const TABS: readonly { readonly id: CardDetailTab; readonly label: MessageKey }[] = [
  { id: 'timeline', label: 'session.view.timeline' },
  { id: 'review', label: 'turn.review' },
  { id: 'artifacts', label: 'cardDetail.tab.artifacts' },
  { id: 'conversation', label: 'turn.conversation' },
  { id: 'invocations', label: 'cardDetail.tab.runs' },
];
const tr = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);

/** The tab the person chose last, for the app's run: the next card's panel opens on it. */
let rememberedTab: CardDetailTab | null = null;
/** Forgets the chosen tab (tests start from the Timeline). */
export function forgetCardDetailTab(): void { rememberedTab = null; }

/** The one card panel on screen. */
const DRAWER_TEST_ID = 'card-detail-drawer';
const drawerElement = (): HTMLElement | null => (typeof document === 'undefined' ? null : document.querySelector<HTMLElement>(`[data-testid="${DRAWER_TEST_ID}"]`));

export interface CardDetailDrawerProps {
  readonly session: Session;
  readonly card: SessionCard;
  readonly client: Spec003ApiClient | null;
  /** Lists and previews the card's files; the store's client when left out. */
  readonly artifactsClient?: ArtifactsApiClient | null | undefined;
  /** The session's agent runs; the card's are listed under Runs. */
  readonly invocations: readonly InvocationRecord[];
  /** Opens one run in the run inspector. */
  readonly onInspectInvocation: (invocationId: string) => void;
  readonly onClose: () => void;
  /** Opens the reviewer with its comments, at `path` when a file was picked; the store's card diff when left out. */
  readonly onOpenChanges?: ((path?: string) => void) | undefined;
  readonly initialTab?: CardDetailTab | undefined;
  /**
   * Opens another card in the panel. With it, and while the Board lists the card, the header walks
   * the Board's visible order (previous, next, "3 of 12"); a view that gives no order shows neither.
   */
  readonly onOpenCard?: ((cardId: string) => void) | undefined;
}

/** A run's tokens on its line: a count no CLI reported reads so, never as 0. */
function runTokens(total: number | null): string {
  return total === null ? tr('cardDetail.tokensNotReported') : tr('output.tokens', { n: formatTokensCompact(total) });
}

/** Reads one thing for the open card, keyed by card, so another card's answer never shows. */
function useCardRead<T>(cardId: string, read: (() => Promise<T>) | null): T | null {
  const [answer, setAnswer] = useState<{ readonly cardId: string; readonly value: T } | null>(null);
  // The latest loader; the read runs once per card while one is given.
  const latest = useRef(read);
  useEffect(() => { latest.current = read; });
  const canRead = read !== null;
  useEffect(() => {
    const load = latest.current;
    if (!canRead || load === null) return undefined;
    let live = true;
    load().then(
      (value) => { if (live) setAnswer({ cardId, value }); },
      () => { /* A failed read leaves the tab empty. */ },
    );
    return (): void => { live = false; };
  }, [cardId, canRead]);
  return answer?.cardId === cardId ? answer.value : null;
}

function ReviewTab(props: { readonly session: Session; readonly card: SessionCard; readonly client: Spec003ApiClient | null; readonly onOpenChanges: (path?: string) => void }): ReactElement {
  const { session, card, client, onOpenChanges } = props;
  const gate = useSessionStore((s) =>
    s.gates?.find((g) => g.session_id === session.id && g.kind === 'approve_card' && g.card_id === card.id && (g.closed_note ?? null) === null) ?? null,
  );
  const getDiff = client?.getCardDiff;
  const getTests = client?.getCardTestResults;
  const getAdvice = client?.getCardAdvice;
  const diff = useCardRead<CardDiffResponse>(card.id, getDiff === undefined ? null : () => getDiff(session.id, card.id, { folder: card.folder_id ?? null, sinceLastReview: false }));
  const tests = useCardRead<readonly TestRunReport[]>(card.id, getTests === undefined ? null : () => getTests(session.id, card.id).then((r) => r.runs));
  const advice = useCardRead<readonly CardAdvice[]>(card.id, getAdvice === undefined ? null : () => getAdvice(session.id, card.id));
  const [sendBack, setSendBack] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [refusal, setRefusal] = useState<string | null>(null);
  useEffect(() => {
    if (useSessionStore.getState().gates === null) void useSessionStore.getState().loadGates(client ?? undefined);
  }, [client]);
  // Deciding belongs to a card in human review whose review gate is open.
  const canDecide = card.column === 'HumanReview' && gate !== null;
  const decide = (decision: { readonly decision: 'approve' } | { readonly decision: 'send_back'; readonly note: string }): void => {
    if (gate === null || busy) return;
    setBusy(true);
    setRefusal(null);
    void useSessionStore.getState().decideGate(gate, decision, client ?? undefined).then((ok) => {
      setBusy(false);
      if (ok) setSendBack(null);
      else setRefusal(useSessionStore.getState().lastGateError ?? tr('cardDetail.decisionRefused'));
    });
  };
  return (
    <div className="space-y-3 text-xs">
      <section aria-label={tr('cardDetail.changes')} className="space-y-1.5">
        <div className="flex items-center justify-between gap-2">
          <h3 className="font-medium text-foreground">{tr('cardDetail.changes')}</h3>
          <Button variant="ghost" size="xs" testId="card-detail-open-changes" onClick={() => { onOpenChanges(); }}>{tr('cardDetail.openChanges')}</Button>
        </div>
        {diff === null ? <p className="text-muted-foreground">{tr('cardDetail.noChanges')}</p> : (
          <ul data-testid="card-detail-diff-files" className="space-y-0.5">
            {diff.files.map((file) => (
              <li key={file.path}>
                {/* A file opens the reviewer at its diff, where its whole text is one switch away. */}
                <button
                  {...part('row')}
                  type="button"
                  data-testid={`card-detail-file-${file.path}`}
                  aria-label={tr('cardDetail.openFile', { path: file.path })}
                  title={file.path}
                  onClick={() => { onOpenChanges(file.path); }}
                  className="flex w-full items-center gap-2 rounded-sm px-1 py-0.5 text-left transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/40"
                >
                  <span className="min-w-0 flex-1 truncate font-mono text-2xs text-foreground">{file.path}</span>
                  <span className="shrink-0 tabular-nums text-status-success">{`+${String(file.insertions)}`}</span>
                  <span className="shrink-0 tabular-nums text-status-error">{`−${String(file.deletions)}`}</span>
                </button>
              </li>
            ))}
          </ul>
        )}
      </section>
      {(tests ?? []).length > 0 ? <TestResultsPanel runs={tests ?? []} testIdPrefix="card-detail-tests" /> : null}
      <ReviewAdvicePanel advice={advice ?? []} />
      <section aria-label={tr('cardDetail.decision')} className="space-y-2 border-t border-border pt-2.5">
        <div className="flex flex-wrap items-center gap-2">
          <OfflineGuard control="card-approve">{(offline) => (
            <Button variant="primary" size="sm" testId="card-detail-approve" disabled={!canDecide || busy || offline} onClick={() => { decide({ decision: 'approve' }); }}>{tr('board.approve')}</Button>
          )}</OfflineGuard>
          <Button variant="secondary" size="sm" testId="card-detail-send-back" disabled={!canDecide || busy || (gate !== null && !gateCanSendBack(gate))} onClick={() => { setSendBack(''); }}>{tr('board.sendBack')}</Button>
          {canDecide ? null : <span data-testid="card-detail-review-closed" className="text-muted-foreground">{tr('cardDetail.decideLater')}</span>}
        </div>
        {sendBack !== null && canDecide ? (
          <form onSubmit={(e: FormEvent<HTMLFormElement>) => { e.preventDefault(); if (sendBack.trim().length > 0) decide({ decision: 'send_back', note: sendBack.trim() }); }} className="space-y-2">
            <Textarea ariaLabel={tr('board.whatChanges')} testId="card-detail-send-back-note" rows={2} required disabled={busy} value={sendBack} onChange={(e) => { setSendBack(e.target.value); }} placeholder={tr('board.whatChanges')} />
            <Button type="submit" variant="secondary" size="sm" testId="card-detail-send-back-submit" disabled={busy || sendBack.trim().length === 0}>{tr('board.sendBack')}</Button>
          </form>
        ) : null}
        {refusal !== null ? <p role="alert" className="text-status-error">{refusal}</p> : null}
      </section>
    </div>
  );
}

/** What the agents said about the card, newest first, as every timeline reads; the reader keeps their place when more comes. */
function ConversationTab(props: { readonly session: Session; readonly card: SessionCard }): ReactElement {
  const { session, card } = props;
  const listing = useConversations({ sessionId: session.id, cardId: card.id }, session.status === 'Running');
  const said = listing === null ? [] : groupConversationThreads(listing).flatMap(({ conversation, threads }) => threads.flatMap((thread) => thread.messages.map((message) => ({ conversation, message }))));
  const newest = newestFirst(said, ({ message }) => message.created_at_utc_ms);
  const listRef = useKeepReadingPlace(`${String(newest.length)}|${newest[0]?.message.id ?? ''}`);
  if (listing === null || listing.conversations.length === 0) return <p className="text-xs text-muted-foreground">{tr('cardDetail.noTalk')}</p>;
  const labelFor = buildConversationLabeler(session.turns.flatMap((t) => t.agents));
  return (
    <ol ref={listRef} data-testid="card-detail-conversation" className="space-y-2.5 text-xs">
      {newest.map(({ conversation, message }) => {
        const name = labelFor(conversation, message.sender);
        return (
          <li key={message.id} data-testid={`card-detail-message-${message.id}`} className="flex items-start gap-2">
            <AgentFace agentId={conversationAgentOf(conversation, message.sender) ?? undefined} name={name} size={20} />
            <span className="min-w-0 flex-1">
              <span className="block text-2xs text-muted-foreground">
                <span className="font-medium text-secondary-foreground">{name}</span>
                {` ${tr(message.kind === 'question' ? 'cardDetail.asked' : 'cardDetail.answered')} `}
                {labelFor(conversation, message.recipient)}
              </span>
              <span className="block whitespace-pre-line text-foreground">{message.content}</span>
            </span>
          </li>
        );
      })}
    </ol>
  );
}

function InvocationsTab(props: { readonly session: Session; readonly card: SessionCard; readonly runs: readonly InvocationRecord[]; readonly onInspect: (id: string) => void }): ReactElement {
  const { session, card, runs, onInspect } = props;
  // The talk is read only when a consultation is listed, to name whose question it answered.
  const listing = useConversations(runs.some((run) => run.kind === 'consult') ? { sessionId: session.id, cardId: card.id } : null, session.status === 'Running');
  const askers = consultAskers(listing, session);
  if (runs.length === 0) return <p className="text-xs text-muted-foreground">{tr('cardDetail.noRuns')}</p>;
  return (
    <ul {...part('panel')} className="divide-y divide-border rounded-lg border border-border bg-card text-xs">
      {runs.map((run) => (
        <li key={run.id}>
          <button {...part('row')} type="button" data-testid={`card-detail-invocation-${run.id}`} onClick={() => { onInspect(run.id); }}
            className="grid w-full grid-cols-[auto_minmax(0,1fr)_auto] items-center gap-3 px-3 py-2 text-left transition-colors hover:bg-muted/50">
            <span aria-hidden="true" className={`size-2 rounded-full ${run.succeeded ? 'bg-status-success' : 'bg-status-error'}`} />
            <span className="min-w-0 truncate text-foreground">{`${run.agent_id} · ${consultRunWords(run, askers.get(run.id) ?? null, tr) ?? tr('cardDetail.iteration', { n: run.iteration })}`}</span>
            <span className="tabular-nums text-muted-foreground">
              {`${formatClockTime(run.started_at_utc_ms, false)} · ${formatDurationCompact(run.duration_ms)} · ${runTokens(invocationTotal(run))}`}
            </span>
          </button>
        </li>
      ))}
    </ul>
  );
}

/** Previous or next on the Board, with its key in the tooltip. */
function PanelStep(props: { readonly direction: 'previous' | 'next'; readonly to: string | null; readonly onOpenCard: (cardId: string) => void }): ReactElement {
  const { direction, to, onOpenCard } = props;
  const label = tr(direction === 'previous' ? 'board.peek.previous' : 'board.peek.next');
  return (
    <Tooltip>
      <TooltipTrigger>
        <Button
          variant="ghost" size="icon-sm" testId={direction === 'previous' ? 'card-detail-prev' : 'card-detail-next'} ariaLabel={label} disabled={to === null}
          onClick={() => {
            if (to === null) return;
            requestPeekFocus(to, direction);
            onOpenCard(to);
          }}
        >
          <Icon name={direction === 'previous' ? 'chevron-up' : 'chevron-down'} />
        </Button>
      </TooltipTrigger>
      <TooltipContent>{label}<Kbd>{direction === 'previous' ? 'K' : 'J'}</Kbd></TooltipContent>
    </Tooltip>
  );
}

/** The panel's own `…`: the card's actions as the Board lists them. */
function PanelMenu(props: { readonly code: string; readonly actions: PeekCardActions }): ReactElement | null {
  const [open, setOpen] = useState(false);
  if (props.actions.items.length === 0) return null;
  return (
    <CardMenu
      code={props.code} items={props.actions.items} onAction={props.actions.onAction} point={null} open={open} onOpenChange={setOpen}
      triggerTestId="card-detail-menu" triggerSize="panel"
    />
  );
}

/** Previous, next, the place ("3 of 12") in the Board's order, and the card's menu, while the Board gives them. */
/**
 * `J` / `K` with the focus inside the panel show the next / previous card of the Board, as the
 * panel's own buttons do: the focus stays in the panel (the Board's keys leave the panel alone).
 */
function usePanelStepKeys(cardId: string, order: readonly string[], onOpenCard: ((cardId: string) => void) | undefined): void {
  const latest = useRef({ cardId, order, onOpenCard });
  useEffect(() => { latest.current = { cardId, order, onOpenCard }; });
  useEffect(() => {
    const onKey = (event: KeyboardEvent): void => {
      const { cardId: id, order: list, onOpenCard: open } = latest.current;
      if (open === undefined || event.defaultPrevented || event.isComposing || event.metaKey || event.ctrlKey || event.altKey || event.shiftKey) return;
      const key = event.key.toLowerCase();
      if (key !== 'j' && key !== 'k') return;
      if (!singleKeyShortcutsEnabled() || isDialogOpen() || isEditableElementFocused(event.target)) return;
      const drawer = drawerElement();
      const target = event.target;
      if (drawer === null || !(target instanceof Element) || !drawer.contains(target) || target.closest('[role="menu"]') !== null) return;
      const at = list.indexOf(id);
      const to = at < 0 ? undefined : list[key === 'j' ? at + 1 : at - 1];
      if (to === undefined) return;
      event.preventDefault();
      requestPeekFocus(to, key === 'j' ? 'next' : 'previous');
      open(to);
    };
    window.addEventListener('keydown', onKey);
    return (): void => { window.removeEventListener('keydown', onKey); };
  }, []);
}

function PanelHeaderActions(props: { readonly cardId: string; readonly code: string; readonly onOpenCard: ((cardId: string) => void) | undefined }): ReactElement | null {
  const { cardId, code, onOpenCard } = props;
  const peek = useCardPeek();
  usePanelStepKeys(cardId, peek.order, onOpenCard);
  const at = onOpenCard === undefined ? -1 : peek.order.indexOf(cardId);
  const actions = peek.actions?.(cardId) ?? null;
  if (at < 0 && actions === null) return null;
  return (
    <>
      {at >= 0 && onOpenCard !== undefined ? (
        <>
          <PanelStep direction="previous" to={peek.order[at - 1] ?? null} onOpenCard={onOpenCard} />
          <PanelStep direction="next" to={peek.order[at + 1] ?? null} onOpenCard={onOpenCard} />
          <span data-testid="card-detail-position" className="px-1 text-2xs tabular-nums text-muted-foreground">
            {tr('board.peek.position', { n: at + 1, total: peek.order.length })}
          </span>
        </>
      ) : null}
      {actions === null ? null : <PanelMenu code={code} actions={actions} />}
    </>
  );
}

/**
 * A card's whole story in one drawer, the same whichever view opens it (Board, Plan, Assets):
 * what it asks and where it stands in the plan, then its timeline, review, files, conversation
 * and runs.
 */
export function CardDetailDrawer(props: CardDetailDrawerProps): ReactElement {
  const { session, card, client, invocations, onInspectInvocation, onClose, onOpenCard } = props;
  useI18n();
  const [tab, setTabState] = useState<CardDetailTab>(props.initialTab ?? rememberedTab ?? 'timeline');
  const setTab = (next: CardDetailTab): void => {
    rememberedTab = next;
    setTabState(next);
  };
  const tabRef = useRef(tab);
  useEffect(() => { tabRef.current = tab; });
  const cardId = card.id;
  // Closing with the focus inside gives it back to the card on the Board; moving on to another
  // card (previous/next, the Board's cursor) keeps it in the panel and never comes through here.
  const closePanel = (): void => {
    forgetCardDraft(session, card);
    const drawer = drawerElement();
    const active = typeof document === 'undefined' ? null : document.activeElement;
    const inside = drawer !== null && active instanceof Node && drawer.contains(active);
    onClose();
    if (inside) boardCardElement(cardId)?.focus({ preventScroll: true });
  };
  const closeRef = useRef(closePanel);
  useEffect(() => { closeRef.current = closePanel; });

  // The Board learns which card the panel shows (its cursor goes to it) and how to close it.
  useEffect(() => showInPeek(cardId, () => { closeRef.current(); }), [cardId]);
  useEffect(() => { useSessionStore.getState().focusBoardCard(session.id, card.code); }, [session.id, card.code]);
  // `Enter` on the Board moves the focus into the panel; previous/next keep it on their button.
  useLayoutEffect(() => watchPeekFocus(cardId, (target: PeekFocusTarget) => {
    const drawer = drawerElement();
    if (drawer === null) return;
    const find = (id: string): HTMLElement | null => drawer.querySelector<HTMLElement>(`[data-testid="${id}"]:not([disabled])`);
    const el = target === 'tab'
      ? find(`card-detail-tab-${tabRef.current}`)
      : (find(target === 'previous' ? 'card-detail-prev' : 'card-detail-next') ?? find(target === 'previous' ? 'card-detail-next' : 'card-detail-prev'));
    el?.focus();
  }), [cardId]);
  const storeArtifacts = useSessionStore((s) => s.artifactsClient);
  const artifactsClient = props.artifactsClient !== undefined ? props.artifactsClient : storeArtifacts;
  const artifacts = useCardRead<readonly ArtifactRecord[]>(card.id, artifactsClient === null ? null : () => artifactsClient.listArtifacts({ session_id: session.id, card_id: card.id }));
  const shots = (artifacts ?? []).filter((a) => a.type === 'image').map((a) => ({ artifact_id: a.id, name: a.name, mime: a.mime }));
  const runs = invocations.filter((run) => run.card_id === card.id).toSorted((a, b) => b.started_at_utc_ms - a.started_at_utc_ms);
  return (
    <DrawerLayer>
      <DrawerShell
        title={card.title} subtitle={card.code} meta={<CardPanelMeta session={session} card={card} />} onClose={closePanel}
        headerActions={<PanelHeaderActions cardId={cardId} code={card.code} onOpenCard={onOpenCard} />}
        testId={DRAWER_TEST_ID} defaultWidth={560} minWidth={420} maxWidth={900} storageKey={CARD_DETAIL_DRAWER_KEY}
      >
        <CardPanelAbout session={session} card={card} />
        <Tabs value={tab} onValueChange={(next) => { const found = TABS.find((t) => t.id === next); if (found !== undefined) setTab(found.id); }} className="flex min-h-0 flex-1 flex-col gap-3">
          <TabsList ariaLabel={tr('cardDetail.about', { code: card.code })}>
            {TABS.map((t) => <TabsTrigger key={t.id} value={t.id} testId={`card-detail-tab-${t.id}`}>{tr(t.label)}</TabsTrigger>)}
          </TabsList>
          <TabsContent value="timeline" testId="card-detail-panel-timeline"><CardTimeline session={session} card={card} client={client} invocations={invocations} onInspect={onInspectInvocation} /></TabsContent>
          <TabsContent value="review" testId="card-detail-panel-review"><ReviewTab session={session} card={card} client={client} onOpenChanges={props.onOpenChanges ?? ((path?: string): void => { useSessionStore.getState().openCardDiff(session.id, card.id, path); })} />
            {artifactsClient !== null && shots.length > 0 ? (
              <section data-testid="card-detail-gallery" className="mt-4 space-y-2">
                <h3 className="text-xs font-medium text-foreground">{tr('cardDetail.looksLike')}</h3>
                <ScreenshotGallery images={shots} contentUrl={artifactsClient.contentUrl} testIdPrefix="card-detail-shot" />
              </section>
            ) : null}
          </TabsContent>
          <TabsContent value="artifacts" testId="card-detail-panel-artifacts">
            {artifactsClient === null || (artifacts ?? []).length === 0 ? <p className="text-xs text-muted-foreground">{tr('cardDetail.noFiles')}</p> : (
              <ArtifactPreviewDrawer artifacts={artifacts ?? []} contentUrl={artifactsClient.contentUrl} loadText={artifactsClient.loadText} />
            )}
          </TabsContent>
          <TabsContent value="conversation" testId="card-detail-panel-conversation"><ConversationTab session={session} card={card} /></TabsContent>
          <TabsContent value="invocations" testId="card-detail-panel-invocations"><InvocationsTab session={session} card={card} runs={runs} onInspect={onInspectInvocation} /></TabsContent>
        </Tabs>
      </DrawerShell>
    </DrawerLayer>
  );
}
