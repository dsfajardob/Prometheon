import { useEffect, useRef, useState } from 'react';
import type { ReactElement } from 'react';
import type { CardTimelineEntry, CardTimelineEntryKind, CardTimelineResponse, InvocationRecord, LiveWorkerState, Session, SessionCard, SessionId, SubRunState } from '@prometheon/contracts';
import { buildSubRunTree, liveElapsedMs, runningInvocationOf, selectLiveInside, selectLiveInvocation, selectLiveText, useAgentRosterStore, useRunTelemetryStore } from '@prometheon/domain';
import { toolKind } from '@prometheon/inspectors';
import type { InvocationInsideRead, Spec003ApiClient, SubRunRead, SubRunTreeNode } from '@prometheon/domain';
import { Icon, StatusIndicator, cn, getLocale, part, translate, useI18n } from '@prometheon/ui';
import type { MessageKey, MessageParams, StatusShape } from '@prometheon/ui';
import { moveReasonWords } from './BoardView';
import { useRunningInvocations } from './LiveActivityLine';
import { AgentFace } from './talk/AgentFace';
import { HELPERS_QUIET_AFTER_MS, cardCheckpoints, cardTimelineNewestFirst, lastLines, limitWords, silenceWords, toolCallWords, updatedWords, waitsOnPurpose } from './cardTimelineModel';
import type { Checkpoint } from './cardTimelineModel';
import {
  formatBoardColumnLabel, formatClockTime, formatDurationCompact, formatLastAction, formatLiveElapsed, formatLiveStateLabel,
  formatStartedSubAgents, formatSubRunState, formatSubRunTitle, formatTokensCompact,
} from './sessionFormatters';
import { timelineTone, tonePresentation } from './timelineTone';
import { useKeepReadingPlace } from './useKeepReadingPlace';
import { useLiveClock } from './useLiveClock';

const tr = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);

export interface CardTimelineProps {
  readonly session: Session;
  readonly card: SessionCard;
  readonly client: Spec003ApiClient | null;
  /** The session's agent runs: the card's own name its sub-agents. */
  readonly invocations: readonly InvocationRecord[];
  /** Opens one run in the run inspector. */
  readonly onInspect: (invocationId: string) => void;
}

/** The least time between two reads of a card's story while it keeps changing. */
const REREAD_GAP_MS = 400;

/**
 * A card's story, read again whenever `version` changes (a move, a run that starts or ends): the
 * first read at once, the next ones gathered for `REREAD_GAP_MS`, and the last answer kept on
 * screen meanwhile. An answer for another card never shows.
 */
function useCardTimeline(client: Spec003ApiClient | null, cardId: string, version: string): CardTimelineResponse | null {
  // `readFor`: the version the answer was read for; a newer one keeps it on screen until its own comes.
  const [answer, setAnswer] = useState<{ readonly cardId: string; readonly readFor: string; readonly value: CardTimelineResponse } | null>(null);
  const read = client?.getCardTimeline;
  const readCard = useRef<string | null>(null);
  useEffect(() => {
    if (read === undefined) return undefined;
    let live = true;
    const first = readCard.current !== cardId;
    readCard.current = cardId;
    const timer = setTimeout(() => {
      read(cardId).then(
        (value) => { if (live) setAnswer({ cardId, readFor: version, value }); },
        () => { /* A failed read keeps the last story on screen. */ },
      );
    }, first ? 0 : REREAD_GAP_MS);
    return (): void => { live = false; clearTimeout(timer); };
  }, [read, cardId, version]);
  return answer?.cardId === cardId ? answer.value : null;
}

// ─── Checkpoints ────────────────────────────────────────────────────────────

function checkpointLabel(mark: Checkpoint): string {
  switch (mark.id) {
    case 'Failed': return tr('cardTimeline.failed');
    case 'Blocked': case 'Backlog': case 'InProgress': case 'ToTest': case 'HumanReview': case 'Done':
      return formatBoardColumnLabel(mark.id);
    default: return mark.id satisfies never;
  }
}

function checkpointShape(mark: Checkpoint, running: boolean): StatusShape {
  switch (mark.state) {
    case 'done': return 'done';
    case 'current': return running ? 'running' : 'waiting';
    case 'todo': return 'idle';
    case 'skipped': return 'skipped';
    case 'stopped': return 'failed';
    default: return mark.state satisfies never;
  }
}

/** Backlog → In progress → To test → Done as one quiet row, each mark with the time it was reached; a stop in red. */
function CheckpointStepper(props: { readonly marks: readonly Checkpoint[]; readonly running: boolean }): ReactElement {
  const { marks, running } = props;
  const last = marks.length - 1;
  return (
    <ol data-testid="card-checkpoints" aria-label={tr('cardTimeline.checkpoints')} className="flex items-start">
      {marks.map((mark, index) => {
        const reachedLine = mark.state === 'todo' ? 'bg-border' : 'bg-border-strong';
        const next = marks[index + 1];
        const nextLine = next === undefined || next.state === 'todo' ? 'bg-border' : 'bg-border-strong';
        const checking = mark.id === 'ToTest' && mark.state === 'current';
        return (
          <li
            key={mark.id}
            data-testid={`card-checkpoint-${mark.id}`}
            data-state={mark.state}
            aria-current={mark.state === 'current' ? 'step' : undefined}
            className="flex min-w-0 flex-1 flex-col items-center gap-1 text-center"
          >
            <span aria-hidden="true" className="flex w-full items-center gap-1">
              <span className={cn('h-px flex-1', index === 0 ? 'invisible' : reachedLine)} />
              <StatusIndicator shape={checkpointShape(mark, running)} className="size-3 shrink-0" />
              <span className={cn('h-px flex-1', index === last ? 'invisible' : nextLine)} />
            </span>
            <span className={cn(
              'max-w-full truncate text-2xs',
              mark.state === 'stopped' ? 'font-medium text-status-error' : mark.state === 'current' ? 'font-medium text-foreground' : mark.state === 'done' ? 'text-secondary-foreground' : 'text-muted-foreground',
            )}>
              {checkpointLabel(mark)}
            </span>
            <span className="min-h-3.5 max-w-full truncate text-3xs tabular-nums text-muted-foreground">
              {[checking ? tr('cardTimeline.beingChecked') : null, mark.state === 'skipped' ? tr('cardTimeline.skipped') : null, mark.atMs === null ? null : formatClockTime(mark.atMs, false)].filter((p) => p !== null).join(' · ')}
            </span>
          </li>
        );
      })}
    </ol>
  );
}

// ─── Now ────────────────────────────────────────────────────────────────────

interface LiveNowProps {
  readonly sessionId: SessionId;
  readonly invocationId: string;
  readonly agentId: string | null;
  readonly agentName: string;
}

/** What the silence line says, and how loud: a wait on purpose or sub-agents at work is no alarm. */
function silenceLine(props: {
  readonly stuck: boolean;
  readonly state: LiveWorkerState | null;
  readonly askedYou: boolean;
  readonly helpers: number;
  readonly quietMs: number | null;
}): { readonly text: string; readonly tone: 'error' | 'warning' | 'muted'; readonly quiet: boolean } {
  const { stuck, state, askedYou, helpers, quietMs } = props;
  if (stuck) return { text: tr('cardLive.stuck'), tone: 'error', quiet: false };
  if (state?.kind === 'waiting_answer' && askedYou) return { text: tr('cardLive.waitingForYou'), tone: 'muted', quiet: false };
  if (quietMs === null) return { text: tr('cardLive.waitingFirst'), tone: 'muted', quiet: false };
  // Sub-agents work inside the run, where their lines may not reach the run's own picture: the
  // silence is said with them, and warns only after a longer while.
  if (helpers > 0) {
    const updated = updatedWords(quietMs);
    const text = `${tr(helpers === 1 ? 'cardLive.helpers.one' : 'cardLive.helpers.other', { n: helpers })} · ${tr(updated.key, updated.params)}`;
    const long = quietMs >= HELPERS_QUIET_AFTER_MS && !waitsOnPurpose(state);
    return { text, tone: long ? 'warning' : 'muted', quiet: long };
  }
  const silence = silenceWords(quietMs);
  if (!silence.quiet) return { text: tr(silence.key, silence.params), tone: 'muted', quiet: false };
  if (waitsOnPurpose(state)) return { text: tr('cardLive.updatedMinutes', { n: Math.floor(quietMs / 60_000) }), tone: 'muted', quiet: false };
  return { text: tr(silence.key, silence.params), tone: 'warning', quiet: true };
}

/**
 * What the card's agent does right now: who, a calm working mark, the latest tool call in words,
 * its thinking when the CLI streams it, how long it has run and how fresh its last sign of life
 * is, so working and stuck never look alike. Shown only while a run of the card goes on. Its
 * lines keep their room as they fill (the panel keeps the reader's place when it grows), and
 * only a turn to quiet or stuck is announced.
 */
function CardLiveNow(props: LiveNowProps): ReactElement {
  const { sessionId, invocationId, agentId, agentName } = props;
  const [open, setOpen] = useState(false);
  // The panel reads like an inspector: a pinned follow brings the thinking from its first word.
  useEffect(() => useRunTelemetryStore.getState().watchLiveInvocation(sessionId, invocationId, true), [sessionId, invocationId]);
  const view = useRunTelemetryStore(selectLiveInvocation(invocationId));
  const text = useRunTelemetryStore(selectLiveText(invocationId));
  const inside = useRunTelemetryStore(selectLiveInside(invocationId));
  const nowMs = useLiveClock(true);
  const reasoning = text?.reasoning ?? '', answer = text?.text ?? '';
  const state = view?.state ?? null;
  const stuck = state?.kind === 'stuck';
  const calls = (view?.toolCalls ?? []).slice(-3).toReversed();
  const newest = calls[0];
  // Every frame of the run (text, thinking, a raw line, the inside) moves its last sign of life on.
  const line = silenceLine({
    stuck, state, askedYou: newest !== undefined && toolKind(newest.name) === 'askUser', helpers: inside?.active_subagents ?? 0,
    quietMs: view === undefined ? null : nowMs - view.changedAtMs,
  });
  const doing = newest === undefined ? null : toolCallWords(newest.name, newest.summary);
  const lastAction = doing === null && view?.lastAction != null && view.lastAction.length > 0 ? formatLastAction(view.lastAction) : null;
  // While it writes its answer the answer shows; else its thinking, once it streams any.
  const writes = state?.kind === 'writing' && answer.length > 0;
  const shown = !writes && reasoning.length > 0 ? { label: 'live.state.thinking' as const, body: reasoning } : answer.length > 0 ? { label: 'live.state.writing' as const, body: answer } : null;
  const excerpt = shown === null ? '' : open ? lastLines(shown.body, 60, 6_000) : lastLines(shown.body, 3, 280);
  const tokens = view?.tokens ?? null;
  return (
    <section
      {...part('well')}
      data-testid="card-live-now"
      data-quiet={line.quiet ? 'true' : undefined}
      data-stuck={stuck ? 'true' : undefined}
      aria-label={tr('cardLive.title')}
      className="space-y-1.5 rounded-md bg-muted/50 px-3 py-2.5 text-xs"
    >
      <div className="flex min-w-0 items-center gap-2">
        <AgentFace agentId={agentId ?? undefined} name={agentName} size={20} />
        <span className="min-w-0 truncate font-medium text-foreground">{agentName}</span>
        <StatusIndicator shape={stuck ? 'stuck' : 'running'} className="size-3 shrink-0" testId="card-live-indicator" />
        <span data-testid="card-live-state" className={cn('min-w-0 truncate', stuck ? 'text-status-error' : 'text-secondary-foreground')}>
          {state === null ? tr('live.state.starting') : formatLiveStateLabel(state)}
        </span>
        <span data-testid="card-live-elapsed" className="ml-auto shrink-0 tabular-nums text-muted-foreground">
          {[view === undefined ? null : formatLiveElapsed(liveElapsedMs(view, nowMs)), tokens === null ? null : tr('output.tokens', { n: formatTokensCompact(tokens.input_tokens + tokens.output_tokens) })].filter((p) => p !== null).join(' · ')}
        </span>
      </div>
      {doing !== null || lastAction !== null ? (
        // Room for three calls from the first, so the lines under it never move as they come.
        <ul data-testid="card-live-doing" className="min-h-13 space-y-0.5 pl-7">
          <li className="break-words text-foreground">{doing ?? lastAction}</li>
          {calls.slice(1).map((call) => (
            <li key={call.seq} className="flex min-w-0 items-center gap-1.5 text-muted-foreground">
              {call.ok === false ? <Icon name="x-circle" aria-label={tr('timeline.tone.error')} className="size-3 shrink-0 text-status-error-glyph" /> : <Icon name="check" aria-hidden="true" className="size-3 shrink-0" />}
              <span className="min-w-0 truncate">{toolCallWords(call.name, call.summary)}</span>
            </li>
          ))}
        </ul>
      ) : null}
      {shown !== null ? (
        <div data-testid="card-live-thinking" className="pl-7">
          <p className="text-2xs text-muted-foreground">{tr(shown.label)}</p>
          <p className={cn('whitespace-pre-wrap break-words text-secondary-foreground', open ? 'max-h-60 overflow-y-auto' : 'line-clamp-3 min-h-12')}>{excerpt}</p>
          {shown.body.length > excerpt.length || open ? (
            <button
              type="button"
              {...part('button', { variant: 'link', size: 'xs' })}
              data-testid="card-live-thinking-toggle"
              aria-expanded={open}
              onClick={() => { setOpen((v) => !v); }}
              className="mt-0.5 cursor-pointer text-2xs text-muted-foreground transition-colors hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
            >
              {open ? tr('talk.showLess') : tr('talk.showMore')}
            </button>
          ) : null}
        </div>
      ) : null}
      <p data-testid="card-live-silence" className={cn('truncate pl-7 text-2xs tabular-nums', line.tone === 'error' ? 'text-status-error' : line.tone === 'warning' ? 'text-status-warning' : 'text-muted-foreground')}>
        {line.text}
      </p>
      {/* The line above ticks every second: only its turn to quiet or stuck is read out. */}
      <p role="status" data-testid="card-live-announce" className="sr-only">
        {stuck ? tr('cardLive.stuck') : line.quiet ? tr('cardLive.wentQuiet') : ''}
      </p>
    </section>
  );
}

// ─── History ────────────────────────────────────────────────────────────────

/** The dot of a line that went as planned, by what happened (a re-test: running until it passed). */
function kindDot(kind: CardTimelineEntryKind, succeeded: boolean | null | undefined): string {
  switch (kind) {
    case 'Moved': case 'Consult': return 'bg-status-accent';
    case 'Invocation': return 'bg-status-running';
    case 'Retest': return succeeded === true ? 'bg-status-success' : 'bg-status-running';
    case 'OutputCheck': case 'Integration': case 'Merge': return 'bg-status-success';
    case 'HumanAction': return 'bg-status-accent';
    case 'Brief': case 'Artifact': case 'Limit': case 'Error': return 'bg-status-idle';
    default: return kind satisfies never;
  }
}

const HUMAN_WORDS: Readonly<Record<string, MessageKey>> = {
  approve: 'cardTimeline.human.approve', send_back: 'cardTimeline.human.sendBack', stop: 'cardTimeline.human.stop', select: 'cardTimeline.human.select',
};

/** What one line says: a move by its column and why, a merge by what it did, else the entry's own words. */
export function cardEntryTitle(entry: CardTimelineEntry): string {
  const label = entry.label.trim();
  switch (entry.kind) {
    case 'Moved': {
      const to = entry.column == null ? null : tr('cardTimeline.moved', { column: formatBoardColumnLabel(entry.column) });
      const why = entry.reason == null || entry.reason === 'finished' ? null : moveReasonWords(entry.reason);
      return [to ?? tr('cardTimeline.movedPlain'), why].filter((p) => p !== null).join(' · ');
    }
    case 'Merge':
      return entry.succeeded === true ? tr('cardTimeline.merged', { commit: label })
        : entry.succeeded === false ? tr(label.length > 0 ? 'cardTimeline.conflict' : 'cardTimeline.conflictPlain', { files: label })
          : tr('cardTimeline.nothingToMerge');
    case 'Limit':
      return limitWords(label) ?? tr('cardTimeline.limitPlain');
    case 'OutputCheck':
      return label.length > 0 ? label : tr(entry.succeeded === false ? 'cardTimeline.checkFailed' : 'cardTimeline.checkPassed');
    case 'HumanAction': {
      const key = HUMAN_WORDS[label];
      return key === undefined ? label : tr(key);
    }
    case 'Integration':
      return label.length > 0 ? label : tr(entry.succeeded === false ? 'cardTimeline.integrationFailed' : 'cardTimeline.integrationPassed');
    case 'Invocation':
      if (label.length > 0) return label;
      if (entry.succeeded !== false) return tr('cardTimeline.ran');
      return tr(entry.error_class === 'cancelled' ? 'cardTimeline.runStopped' : 'cardTimeline.runFailed');
    case 'Brief':
      // A hand-off of data (a workspace, a list) is named, never printed raw.
      return label.length === 0 || label.startsWith('{') || label.startsWith('[') ? tr('cardTimeline.brief') : label;
    case 'Consult': case 'Artifact': case 'Error': case 'Retest':
      return label;
    default:
      return entry.kind satisfies never;
  }
}

function TimelineLine(props: { readonly entry: CardTimelineEntry; readonly onInspect: (id: string) => void }): ReactElement {
  const { entry, onInspect } = props;
  const tone = timelineTone({ kind: 'card', entry });
  const look = tonePresentation(tone);
  const comment = entry.kind === 'Moved' && entry.label.trim().length > 0 ? entry.label.trim() : null;
  const figures = [
    ...(entry.duration_ms != null && entry.duration_ms > 0 ? [formatDurationCompact(entry.duration_ms)] : []),
    ...(entry.tokens != null && entry.tokens > 0 ? [tr('output.tokens', { n: formatTokensCompact(entry.tokens) })] : []),
  ];
  const text = (
    <>
      {look.icon !== null && look.label !== null ? (
        <Icon name={look.icon} aria-label={tr(look.label)} className={cn('mt-0.5 size-3 shrink-0', look.glyph)} />
      ) : (
        <span aria-hidden="true" className={cn('mx-0.5 mt-1 size-2 shrink-0 rounded-full', kindDot(entry.kind, entry.succeeded))} />
      )}
      <span className="min-w-0 flex-1">
        <span className={cn('block break-words', look.text ?? 'text-foreground', tone === 'normal' ? '' : 'font-medium')}>{cardEntryTitle(entry)}</span>
        {comment !== null ? <span className="block break-words text-secondary-foreground">{comment}</span> : null}
        {entry.agent_name != null ? <span className="block text-muted-foreground">{entry.agent_name}</span> : null}
      </span>
      <span className="shrink-0 text-right tabular-nums text-muted-foreground">
        {formatClockTime(entry.at_utc_ms, false)}
        {figures.length > 0 ? <span className="block">{figures.join(' · ')}</span> : null}
      </span>
    </>
  );
  const invocationId = entry.invocation_id ?? null;
  return (
    <li data-testid={`card-timeline-entry-${String(entry.seq)}`} data-kind={entry.kind} data-tone={tone}>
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

/** "Developer started 3 sub-agents" under its run; it unfolds to their names and end states, read once from the store. */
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

function CardHistory(props: { readonly timeline: CardTimelineResponse | null; readonly onInspect: (id: string) => void; readonly invocations: readonly InvocationRecord[]; readonly readInside: ((id: string) => Promise<InvocationInsideRead>) | null }): ReactElement {
  const { timeline, onInspect, invocations, readInside } = props;
  if (timeline === null) return <p className="text-xs text-muted-foreground">{tr('cardDetail.loadingHistory')}</p>;
  if (timeline.iterations.length === 0) return <p className="text-xs text-muted-foreground">{tr('cardDetail.nothingYet')}</p>;
  // One sub-agent entry per run whose record counts any, right under the line of its end.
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
      {cardTimelineNewestFirst(timeline).map((group) => (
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

/**
 * The card's timeline tab: its checkpoints (Backlog → In progress → To test → Done, a stop in
 * red), what its agent does right now while a run goes on, and its story, newest first, with
 * failures red, work that did not land orange and alerts yellow. It reads the card's story again
 * when the card moves or a run of it starts or ends.
 */
export function CardTimeline(props: CardTimelineProps): ReactElement {
  const { session, card, client, invocations, onInspect } = props;
  useI18n();
  const running = useRunningInvocations(session.id);
  const liveId = runningInvocationOf(running, { cardId: card.id });
  const live = liveId === null ? undefined : running.find((r) => r.invocationId === liveId);
  const runsOfCard = invocations.filter((run) => run.card_id === card.id).length;
  const timeline = useCardTimeline(client, card.id, `${String(card.updated_at_utc_ms)}|${card.column}|${liveId ?? ''}|${String(runsOfCard)}`);
  const roster = useAgentRosterStore((s) => s.agents);
  const agentId = live?.agentId ?? null;
  const agentName = (agentId === null ? undefined : session.turns.flatMap((t) => t.agents).find((a) => a.agent_id === agentId)?.agent_name)
    ?? (agentId === null ? undefined : roster.find((a) => a.id === agentId)?.name)
    ?? card.assigned_agent_name ?? agentId ?? tr('talk.anAgent');
  const entries = timeline === null ? [] : timeline.iterations.flatMap((i) => i.entries);
  // Newest on top: a reader further down keeps their place when a line or the live block comes.
  const rootRef = useKeepReadingPlace(`${String(entries.length)}|${String(Math.max(0, ...entries.map((e) => e.seq)))}|${liveId ?? ''}`);
  return (
    <div ref={rootRef} data-testid="card-timeline" className="space-y-4">
      <CheckpointStepper marks={cardCheckpoints(card, timeline)} running={liveId !== null} />
      {liveId !== null ? <CardLiveNow key={liveId} sessionId={session.id} invocationId={liveId} agentId={agentId} agentName={agentName} /> : null}
      <CardHistory timeline={timeline} onInspect={onInspect} invocations={invocations} readInside={client?.getInvocationInside ?? null} />
    </div>
  );
}
