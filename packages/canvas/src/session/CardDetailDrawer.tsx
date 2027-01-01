import { useEffect, useRef, useState } from 'react';
import type { FormEvent, ReactElement } from 'react';
import { gateCanSendBack } from '@prometheon/contracts';
import type {
  ArtifactRecord,
  CardAdvice,
  CardDiffResponse,
  CardTimelineEntry,
  CardTimelineEntryKind,
  CardTimelineResponse,
  InvocationRecord,
  Session,
  SessionCard,
  SubRunState,
  TestRunReport,
} from '@prometheon/contracts';
import { buildSubRunTree, invocationTotal, useSessionStore } from '@prometheon/domain';
import type { ArtifactsApiClient, InvocationInsideRead, Spec003ApiClient, SubRunRead, SubRunTreeNode } from '@prometheon/domain';
import { ArtifactPreviewDrawer, ReviewAdvicePanel, TestResultsPanel } from '@prometheon/inspectors';
import { Button, DrawerLayer, DrawerShell, Icon, Tabs, TabsContent, TabsList, TabsTrigger, Textarea, getLocale, part, translate, useI18n } from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';
import { buildConversationLabeler, conversationAgentOf, groupConversationThreads, useConversations } from './ConversationThreadsPanel';
import { AgentFace } from './talk/AgentFace';
import { formatClockTime, formatDurationCompact, formatStartedSubAgents, formatSubRunState, formatSubRunTitle, formatTokensCompact } from './sessionFormatters';
import { ScreenshotGallery } from './ScreenshotGallery';
import { consultAskers, consultRunWords } from './inspectorFacts';
import { OfflineGuard } from '../ConnectionStatusStrip';
import { CardPanelAbout, CardPanelMeta, forgetCardDraft } from './CardPanelAbout';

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
}

/** A run's tokens on its line: a count no CLI reported reads so, never as 0. */
function runTokens(total: number | null): string {
  return total === null ? tr('cardDetail.tokensNotReported') : tr('output.tokens', { n: formatTokensCompact(total) });
}

/** The dot of a timeline line, by what happened. */
function kindDot(kind: CardTimelineEntryKind, succeeded: boolean | undefined): string {
  if (succeeded === false) return 'bg-status-error';
  switch (kind) {
    case 'Moved': return 'bg-status-accent';
    case 'Invocation': return 'bg-status-running';
    case 'Consult': return 'bg-status-accent';
    case 'Brief': return 'bg-status-idle';
    case 'OutputCheck': return succeeded === true ? 'bg-status-success' : 'bg-status-idle';
    case 'Artifact': return 'bg-status-idle';
    case 'HumanAction': return 'bg-status-warning';
    case 'Integration': return succeeded === true ? 'bg-status-success' : 'bg-status-idle';
    case 'Error': return 'bg-status-error';
    default: {
      const unreachable: never = kind;
      return unreachable;
    }
  }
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

function TimelineLine(props: { readonly entry: CardTimelineEntry; readonly onInspect: (id: string) => void }): ReactElement {
  const { entry, onInspect } = props;
  const figures = [
    ...(entry.duration_ms !== undefined && entry.duration_ms !== null && entry.duration_ms > 0 ? [formatDurationCompact(entry.duration_ms)] : []),
    ...(entry.tokens !== undefined && entry.tokens !== null && entry.tokens > 0 ? [tr('output.tokens', { n: formatTokensCompact(entry.tokens) })] : []),
  ];
  const text = (
    <>
      <span aria-hidden="true" className={`mt-1 size-2 shrink-0 rounded-full ${kindDot(entry.kind, entry.succeeded ?? undefined)}`} />
      <span className="min-w-0 flex-1">
        <span className="block text-foreground">{entry.label}</span>
        {entry.agent_name !== undefined && entry.agent_name !== null ? <span className="block text-muted-foreground">{entry.agent_name}</span> : null}
      </span>
      <span className="shrink-0 text-right tabular-nums text-muted-foreground">
        {formatClockTime(entry.at_utc_ms, false)}
        {figures.length > 0 ? <span className="block">{figures.join(' · ')}</span> : null}
      </span>
    </>
  );
  const invocationId = entry.invocation_id ?? null;
  return (
    <li data-testid={`card-timeline-entry-${String(entry.seq)}`} data-kind={entry.kind}>
      {invocationId !== null ? (
        <button {...part('row')} type="button" onClick={() => { onInspect(invocationId); }} className="flex w-full items-start gap-2 rounded-md px-2 py-1.5 text-left transition-colors hover:bg-accent/60">
          {text}
        </button>
      ) : (
        <div className="flex items-start gap-2 px-2 py-1.5">{text}</div>
      )}
    </li>
  );
}

/** Done or failed by its colour; stopped with its run or with no reported end it is idle, never a failure. */
function subAgentDot(state: SubRunState | null): string {
  switch (state) {
    case 'done': return 'bg-status-success';
    case 'failed': return 'bg-status-error';
    case null: case 'starting': case 'working': case 'stopped_with_run': case 'end_not_reported': return 'bg-status-idle';
    default: return state satisfies never;
  }
}

function SubAgentTree(props: { readonly nodes: readonly SubRunTreeNode[] }): ReactElement {
  return (
    <ul className="space-y-0.5">
      {props.nodes.map(({ subRun, children }) => (
        <li key={subRun.id} data-testid={`card-timeline-sub-agent-${subRun.id}`}>
          <span className="flex items-center gap-2">
            <span aria-hidden="true" className={`size-1.5 shrink-0 rounded-full ${subAgentDot(subRun.state)}`} />
            <span className="min-w-0 truncate text-foreground">{formatSubRunTitle(subRun)}</span>
            <span className="shrink-0 text-muted-foreground">{formatSubRunState(subRun.state)}</span>
          </span>
          {children.length > 0 ? <div className="pl-3.5 pt-0.5"><SubAgentTree nodes={children} /></div> : null}
        </li>
      ))}
    </ul>
  );
}

/** "Developer started 3 sub-agents" after its run; it unfolds to their names and end states, read once from the store. */
function SubAgentsEntry(props: { readonly invocationId: string; readonly count: number; readonly agentName: string | null; readonly read: (id: string) => Promise<InvocationInsideRead> }): ReactElement {
  const { invocationId, count, agentName, read } = props;
  const [open, setOpen] = useState(false);
  const [subRuns, setSubRuns] = useState<readonly SubRunRead[] | 'failed' | null>(null);
  const toggle = (): void => {
    setOpen(!open);
    if (open || (subRuns !== null && subRuns !== 'failed')) return;
    setSubRuns(null);
    void read(invocationId).then((inside) => { setSubRuns(inside.sub_runs ?? []); }, () => { setSubRuns('failed'); });
  };
  const label = formatStartedSubAgents(count) ?? '';
  return (
    <li data-testid={`card-timeline-sub-${invocationId}`}>
      <button {...part('row')} type="button" aria-expanded={open} data-testid={`card-timeline-sub-open-${invocationId}`} onClick={toggle} className="flex w-full items-start gap-2 rounded-md px-2 py-1.5 text-left transition-colors hover:bg-accent/60">
        <Icon name="chevron-right" aria-hidden="true" className={`mt-0.5 size-3 shrink-0 text-muted-foreground transition-transform ${open ? 'rotate-90' : ''}`} />
        <span className="min-w-0 flex-1 tabular-nums text-foreground">{agentName !== null ? `${agentName} ${label}` : label}</span>
      </button>
      {open ? (
        <div data-testid={`card-timeline-sub-list-${invocationId}`} className="pb-1 pl-7 pr-2">
          {subRuns === null ? <p className="text-muted-foreground">{tr('timeline.subReading')}</p>
            : subRuns === 'failed' ? <p className="text-muted-foreground">{tr('timeline.subFailed')}</p>
              : <SubAgentTree nodes={buildSubRunTree(subRuns)} />}
        </div>
      ) : null}
    </li>
  );
}

function TimelineTab(props: { readonly timeline: CardTimelineResponse | null; readonly onInspect: (id: string) => void; readonly invocations: readonly InvocationRecord[]; readonly readInside: ((id: string) => Promise<InvocationInsideRead>) | null }): ReactElement {
  const { timeline, onInspect, invocations, readInside } = props;
  if (timeline === null) return <p className="text-xs text-muted-foreground">{tr('cardDetail.loadingHistory')}</p>;
  if (timeline.iterations.length === 0) return <p className="text-xs text-muted-foreground">{tr('cardDetail.nothingYet')}</p>;
  // One sub-agent entry per run whose record counts any, after the line of its end.
  const shown = new Set<string>();
  const subAgentsAfter = (entry: CardTimelineEntry): ReactElement | null => {
    const id = entry.invocation_id ?? null;
    const count = id === null ? 0 : invocations.find((r) => r.id === id)?.sub_agent_count ?? 0;
    if (id === null || count <= 0 || readInside === null || entry.succeeded == null || shown.has(id)) return null;
    shown.add(id);
    return <SubAgentsEntry key={`sub-${id}`} invocationId={id} count={count} agentName={entry.agent_name ?? null} read={readInside} />;
  };
  return (
    <div className="space-y-3">
      {timeline.iterations.map((group) => (
        <section key={group.iteration} data-testid={`card-timeline-iteration-${String(group.iteration)}`} className="space-y-1">
          <h3 className="text-2xs font-medium tabular-nums text-muted-foreground">{tr('turn.iteration', { n: group.iteration })}</h3>
          <ol className="space-y-0.5 text-xs">
            {group.entries.flatMap((entry) => {
              const line = <TimelineLine key={entry.seq} entry={entry} onInspect={onInspect} />;
              const sub = subAgentsAfter(entry);
              return sub === null ? [line] : [line, sub];
            })}
          </ol>
        </section>
      ))}
    </div>
  );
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

function ConversationTab(props: { readonly session: Session; readonly card: SessionCard }): ReactElement {
  const { session, card } = props;
  const listing = useConversations({ sessionId: session.id, cardId: card.id }, session.status === 'Running');
  if (listing === null || listing.conversations.length === 0) return <p className="text-xs text-muted-foreground">{tr('cardDetail.noTalk')}</p>;
  const labelFor = buildConversationLabeler(session.turns.flatMap((t) => t.agents));
  return (
    <ol data-testid="card-detail-conversation" className="space-y-2.5 text-xs">
      {groupConversationThreads(listing).flatMap(({ conversation, threads }) => threads.flatMap((thread) => thread.messages.map((message) => {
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
      })))}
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

/**
 * A card's whole story in one drawer, the same whichever view opens it (Board, Plan, Assets):
 * what it asks and where it stands in the plan, then its timeline, review, files, conversation
 * and runs.
 */
export function CardDetailDrawer(props: CardDetailDrawerProps): ReactElement {
  const { session, card, client, invocations, onInspectInvocation, onClose } = props;
  useI18n();
  const [tab, setTab] = useState<CardDetailTab>(props.initialTab ?? 'timeline');
  const storeArtifacts = useSessionStore((s) => s.artifactsClient);
  const artifactsClient = props.artifactsClient !== undefined ? props.artifactsClient : storeArtifacts;
  const getTimeline = client?.getCardTimeline;
  const timeline = useCardRead<CardTimelineResponse>(card.id, getTimeline === undefined ? null : () => getTimeline(card.id));
  const artifacts = useCardRead<readonly ArtifactRecord[]>(card.id, artifactsClient === null ? null : () => artifactsClient.listArtifacts({ session_id: session.id, card_id: card.id }));
  const shots = (artifacts ?? []).filter((a) => a.type === 'image').map((a) => ({ artifact_id: a.id, name: a.name, mime: a.mime }));
  const runs = invocations.filter((run) => run.card_id === card.id).toSorted((a, b) => b.started_at_utc_ms - a.started_at_utc_ms);
  return (
    <DrawerLayer>
      <DrawerShell title={card.title} subtitle={card.code} meta={<CardPanelMeta session={session} card={card} />} onClose={() => { forgetCardDraft(session, card); onClose(); }} testId="card-detail-drawer" defaultWidth={560} minWidth={420} maxWidth={900} storageKey={CARD_DETAIL_DRAWER_KEY}>
        <CardPanelAbout session={session} card={card} />
        <Tabs value={tab} onValueChange={(next) => { const found = TABS.find((t) => t.id === next); if (found !== undefined) setTab(found.id); }} className="flex min-h-0 flex-1 flex-col gap-3">
          <TabsList ariaLabel={tr('cardDetail.about', { code: card.code })}>
            {TABS.map((t) => <TabsTrigger key={t.id} value={t.id} testId={`card-detail-tab-${t.id}`}>{tr(t.label)}</TabsTrigger>)}
          </TabsList>
          <TabsContent value="timeline" testId="card-detail-panel-timeline"><TimelineTab timeline={timeline} onInspect={onInspectInvocation} invocations={invocations} readInside={client?.getInvocationInside ?? null} /></TabsContent>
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
