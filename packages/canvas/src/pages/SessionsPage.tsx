import { Suspense, lazy, memo, useCallback, useEffect, useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import type { LiveLimitKind, LiveWorkerState, Session, SessionId, SessionViewTab, SubRunLive, WatchActiveInvocation } from '@prometheon/contracts';
import {
  flowRunGoesOn, groupSessionsForPage, sessionEndMs, subAgentCounts, useAppSettingsStore, useRunTelemetryStore, useWatchWallStore,
} from '@prometheon/domain';
import type { SessionsGroupKey, Spec003ApiClient, WatchLive, WatchWallReader, WatchWallState, WatchWallStream } from '@prometheon/domain';
import type { InvocationInspectorDrawerProps } from '@prometheon/inspectors';
import { loadInvocationInspectorDrawer } from '@prometheon/inspectors';
import { LimitRing } from '@prometheon/nodes';
import {
  Button, DrawerLayer, Icon, IdenticonAvatar, Input, PageContainer, PageHeader, RunStatusBadge, SectionHeading, TokenChip, cn,
  formatDateTime, part, useI18n,
} from '@prometheon/ui';
import type { MessageKey, UseI18nResult } from '@prometheon/ui';
import { SessionDuration } from '../components/SessionDuration';
import { SessionsInsideCount, insideIndent, isTopSession, useOpenTrees, useSessionsInside, withRowsInside } from '../home/SessionsInside';
import type { SessionsInsideOf } from '../home/SessionsInside';
import { agentStateWord } from '../home/runningLine';
import { formatLastAction, formatLiveElapsed, formatSessionStand, formatSessionStop } from '../session/sessionFormatters';
import { SubagentBadge } from '../session/subagents/SubagentBadge';
import { useLiveClock } from '../session/useLiveClock';
import { SessionStatusDot } from '../shell/nav/OpenSessionHeading';

const LazyInvocationInspectorDrawer = lazy(() => loadInvocationInspectorDrawer());

type LiveActivityView = NonNullable<InvocationInspectorDrawerProps['live']>;
type Translate = UseI18nResult['t'];

/** The Finished group shows this many sessions until asked for the rest. */
export const FINISHED_SHOWN = 20;

/** The dot of a state: stuck is an error, waiting for the person a warning; only work pulses. */
function stateDot(state: LiveWorkerState | null | undefined): string {
  switch (state?.kind) {
    case 'stuck': return 'bg-status-error';
    case 'waiting_answer': case 'waiting_plan': return 'bg-status-warning';
    case 'starting': case 'thinking': case 'writing': case 'tool_call': case 'checking_output': case undefined:
      return 'animate-pulse bg-status-running';
    default: return state satisfies never;
  }
}

/** What the inspector shows of an agent at work, from the page's own live picture of it. */
export function wallLiveView(agent: WatchActiveInvocation, live: WatchLive | undefined, now: number, t: Translate): LiveActivityView {
  return {
    stateLabel: agentStateWord(agent, now, t),
    state: agent.state ?? null,
    elapsedLabel: formatLiveElapsed(Math.max(agent.elapsed_ms, now - agent.running.started_at_utc_ms)),
    tokens: live?.tokens ?? null,
    lastAction: agent.last_action == null ? null : formatLastAction(agent.last_action),
    text: live?.text ?? '',
    reasoning: '',
    toolCalls: live?.toolCalls ?? [],
    toolCallsTotal: live?.toolCallsTotal ?? null,
    incomplete: live?.incomplete ?? false,
    agentName: agent.agent_name,
    cardCode: agent.active_card_code ?? null,
  };
}

const LIMIT_WORDS: Readonly<Record<LiveLimitKind, MessageKey>> = {
  time: 'watch.limit.time', turns: 'watch.limit.turns', questions: 'watch.limit.questions', plan_window: 'watch.limit.plan_window',
};

const GROUP_WORDS: Readonly<Record<SessionsGroupKey, MessageKey>> = {
  running: 'sessions.group.running', needs_you: 'sessions.group.needs_you', finished: 'sessions.group.finished',
};

function cardLine(agent: WatchActiveInvocation): string | null {
  if (agent.active_card_code == null) return null;
  return agent.active_card_title == null ? agent.active_card_code : `${agent.active_card_code} · ${agent.active_card_title}`;
}

const NO_TAIL: readonly string[] = [];

/** A tile shows at most this many of its sub-agents' lines, in a slot of that height. */
const WALL_SUB_AGENT_LINES = 3;
const NO_WORKING: readonly SubRunLive[] = [];

const subAgentsLabel = (n: number, t: Translate): string => t(n === 1 ? 'watch.subAgents.one' : 'watch.subAgents.other', { n });

/**
 * "4 agents at work, with 6 sub-agents"; without its second part when no sub-agent works. Only
 * the `shown` tiles are followed: with agents listed below them, it says the count is theirs.
 */
function atWorkLabel(agents: number, subAgents: number, shown: number, t: Translate): string {
  const head = t(agents === 1 ? 'watch.atWork.one' : 'watch.atWork.other', { n: agents });
  if (subAgents === 0) return head;
  const subs = subAgentsLabel(subAgents, t);
  return shown < agents ? t('watch.atWorkWithShown', { head, subs, shown }) : t('watch.atWorkWith', { head, subs });
}

/** A sub-agent's line: the last thing it did, else its task, else what it does now. */
function subAgentLine(live: SubRunLive, t: Translate): string {
  if (live.last_action != null) return formatLastAction(live.last_action);
  if (live.task != null) return live.task;
  if (live.state.kind === 'starting') return t('live.state.starting');
  if (live.state.kind === 'thinking') return t('watch.workingThinking');
  return live.state.kind === 'tool_call' ? t('watch.workingCalling', { tool: live.state.tool_name }) : t('watch.working');
}

function WallTile(props: {
  readonly agent: WatchActiveInvocation;
  readonly now: number;
  readonly onOpen: () => void;
}): ReactElement {
  const { agent, now } = props;
  const { t } = useI18n();
  const id = agent.running.invocation_id;
  // Each tile reads its own tail: a streamed word renders that tile only.
  const tail = useWatchWallStore((s) => s.tails[id]) ?? NO_TAIL;
  const inside = useWatchWallStore((s) => s.inside[id]);
  const subAgents = inside?.active_subagents ?? 0;
  const counts = subAgentCounts(undefined, inside, null);
  const card = cardLine(agent);
  const elapsed = Math.max(agent.elapsed_ms, now - agent.running.started_at_utc_ms);
  return (
    <button
      {...part('card')}
      type="button"
      data-testid={`wall-tile-${id}`}
      onClick={props.onOpen}
      className="flex h-44 min-w-0 flex-col gap-2 rounded-lg border border-border bg-card p-3 text-left transition-colors hover:bg-muted/40 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
    >
      <div className="flex min-w-0 items-center gap-2">
        <IdenticonAvatar seed={agent.running.agent_id} name={agent.agent_name} size={24} />
        <div className="min-w-0 flex-1">
          <div className="truncate text-sm font-medium">{agent.agent_name}</div>
          <div className="truncate text-xs text-muted-foreground">{agent.session_title}</div>
        </div>
        {agent.tightest_limit_ratio != null ? (
          <LimitRing
            ratio={agent.tightest_limit_ratio}
            label={t(agent.tightest_limit == null ? 'watch.limit' : LIMIT_WORDS[agent.tightest_limit])}
            testId={`wall-ring-${id}`}
          />
        ) : null}
      </div>
      <div className="flex items-center gap-2 text-xs text-muted-foreground">
        <span aria-hidden="true" data-testid={`wall-dot-${id}`} className={`size-2 shrink-0 rounded-full ${stateDot(agent.state)}`} />
        <span data-testid={`wall-state-${id}`} className="truncate">{agentStateWord(agent, now, t)}</span>
        {counts !== null ? <SubagentBadge counts={counts} name={agent.agent_name} testId={`wall-subagents-${id}`} bare className="shrink-0" /> : null}
        <span className="ml-auto tabular-nums">{formatLiveElapsed(elapsed)}</span>
      </div>
      {card !== null ? <div className="truncate text-xs">{card}</div> : null}
      {subAgents > 0 ? (
        // A slot of fixed height above a tail held to its newest line: nothing moves as lines come and go.
        <div data-testid={`wall-subagent-lines-${id}`} className="h-12 shrink-0 overflow-hidden text-xs leading-4 text-muted-foreground">
          {(inside?.working ?? NO_WORKING).slice(-WALL_SUB_AGENT_LINES).map((live) => (
            <div key={live.sub_run_id} data-testid={`wall-subagent-${live.sub_run_id}`} className="flex min-w-0 items-center gap-1.5">
              <span aria-hidden="true" className="size-1.5 shrink-0 rounded-full bg-status-running/70" />
              {live.label != null ? <span className="max-w-[45%] shrink-0 truncate font-medium text-foreground">{live.label}</span> : null}
              <span className="min-w-0 truncate">{subAgentLine(live, t)}</span>
              {live.started_at_utc_ms != null ? <span className="ml-auto shrink-0 pl-1 tabular-nums">{formatLiveElapsed(Math.max(0, now - live.started_at_utc_ms))}</span> : null}
            </div>
          ))}
        </div>
      ) : null}
      <div
        {...part('well')}
        data-testid={`wall-tail-${id}`}
        className="flex min-h-0 flex-1 flex-col justify-end overflow-hidden rounded-md bg-muted/50 p-2 font-mono text-xs leading-relaxed text-muted-foreground"
      >
        {/* Lines keep their height: a short tile drops its oldest lines at the top, never squeezes them. */}
        {tail.length > 0
          ? tail.map((line, i) => <div key={String(tail.length - i)} className="shrink-0 truncate">{line === '' ? ' ' : line}</div>)
          : <div className="shrink-0 truncate">{agent.last_action == null ? t('watch.waitingOutput') : formatLastAction(agent.last_action)}</div>}
      </div>
    </button>
  );
}

const subagentCountCache = new WeakMap<WatchWallState['inside'], number>();

function selectActiveSubagentCount(state: WatchWallState): number {
  const cached = subagentCountCache.get(state.inside);
  if (cached !== undefined) return cached;
  let sum = 0;
  for (const key in state.inside) {
    const entry = state.inside[key];
    if (entry !== undefined) sum += entry.active_subagents;
  }
  subagentCountCache.set(state.inside, sum);
  return sum;
}

/** Whether the search (trimmed, lower-cased) finds an agent at work by its session, project or name. */
function agentFound(agent: WatchActiveInvocation, query: string): boolean {
  return query.length === 0 || [agent.session_title, agent.project_name, agent.agent_name].some((text) => text.toLowerCase().includes(query));
}

/**
 * The agents at work now, as Watch showed them: a tile each (the first twelve, followed live with
 * their last lines), the others listed below; a tile or a row opens or closes that agent's inspector.
 */
function AgentsAtWork(props: {
  readonly tiles: readonly WatchActiveInvocation[];
  readonly overflow: readonly WatchActiveInvocation[];
  readonly now: number;
  readonly onToggle: (agent: WatchActiveInvocation) => void;
}): ReactElement {
  const { tiles, overflow, now, onToggle } = props;
  const { t } = useI18n();
  return (
    <div className="space-y-3 pt-1">
      {tiles.length > 0 ? (
        <div data-testid="wall-grid" className="grid gap-3 [grid-template-columns:repeat(auto-fill,minmax(17rem,1fr))]">
          {tiles.map((agent) => (
            <WallTile key={agent.running.invocation_id} agent={agent} now={now} onOpen={(): void => { onToggle(agent); }} />
          ))}
        </div>
      ) : null}
      {overflow.length > 0 ? (
        <ul {...part('card')} data-testid="wall-overflow" aria-label={t('watch.more')} className="divide-y divide-border rounded-lg border border-border bg-card">
          {overflow.map((agent) => (
            <li key={agent.running.invocation_id}>
              <button
                {...part('row')}
                type="button"
                data-testid={`wall-row-${agent.running.invocation_id}`}
                onClick={(): void => { onToggle(agent); }}
                className="flex w-full items-center gap-3 px-3 py-2 text-left text-xs transition-colors hover:bg-muted/40 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
              >
                <IdenticonAvatar seed={agent.running.agent_id} name={agent.agent_name} size={16} />
                <span className="truncate font-medium">{agent.agent_name}</span>
                <span className="truncate text-muted-foreground">{agent.session_title}</span>
                <span className="ml-auto truncate text-muted-foreground">{agentStateWord(agent, now, t)}</span>
                <span className="tabular-nums text-muted-foreground">{formatLiveElapsed(Math.max(agent.elapsed_ms, now - agent.running.started_at_utc_ms))}</span>
              </button>
            </li>
          ))}
        </ul>
      ) : null}
    </div>
  );
}

/**
 * A flow run started outside a session (a project's flow run) while it waits or runs: its id, its
 * state and its tokens, with the way to its graph.
 */
function FlowRunRow(props: { readonly runId: string; readonly onOpenFlows?: (() => void) | undefined }): ReactElement {
  const { t } = useI18n();
  const status = useRunTelemetryStore((state) => state.runStatus);
  const tokens = useRunTelemetryStore((state) => state.totalTokens);
  return (
    <li data-testid="sessions-flow-run" className="flex min-w-0 items-center gap-3 rounded-md px-2 py-1.5 text-mid">
      <span aria-hidden="true" className="size-2 shrink-0 animate-pulse rounded-full bg-status-running" />
      <span className="shrink-0 font-medium text-foreground">{t('workspacePages.activeRun')}</span>
      <span title={props.runId} className="min-w-0 flex-1 truncate font-mono text-2xs text-muted-foreground">{props.runId}</span>
      {status !== null ? <RunStatusBadge status={status} /> : null}
      <TokenChip inputTokens={tokens.input_tokens} outputTokens={tokens.output_tokens} compact />
      {props.onOpenFlows !== undefined ? (
        <Button variant="ghost" size="sm" testId="sessions-flow-run-open" onClick={props.onOpenFlows}>
          <span>{t('workspacePages.inspectInFlows')}</span>
          <Icon name="arrow-right" aria-hidden="true" />
        </Button>
      ) : null}
    </li>
  );
}

interface SessionRowProps {
  readonly session: Session;
  readonly group: SessionsGroupKey;
  readonly inside: SessionsInsideOf | undefined;
  readonly open: boolean;
  /** Some row of the page has sessions inside: each row keeps the toggle's place, so the times line up. */
  readonly insideSlot: boolean;
  readonly onOpenSession: (sessionId: SessionId) => void;
  readonly onToggleInside: (sessionId: SessionId) => void;
}

/**
 * One session of a group: its dot, its name, where it stands, when it ended and its duration (the
 * row's button, named by all of it, and stretched over the whole row), then its sessions inside
 * (a toggle above the button). A session inside shows indented under its top.
 */
function SessionRowView(props: SessionRowProps): ReactElement {
  const { session, group, inside, open } = props;
  const { locale } = useI18n();
  const prefs = useAppSettingsStore((s) => s.settings.locale);
  const stand = group === 'finished' ? (formatSessionStop(session) ?? formatSessionStand(session)) : formatSessionStand(session);
  const end = sessionEndMs(session);
  const top = isTopSession(session);
  return (
    <li
      data-testid={`sessions-row-${session.id}`}
      data-group={group}
      className={cn('relative flex min-w-0 items-center gap-3 rounded-md py-1.5 pr-2 text-mid transition-colors hover:bg-accent/60', top ? 'pl-2' : insideIndent(session))}
    >
      {/* What the row says sits above the button's whole-row layer, so each part's hover text shows; a click on it still opens the session. */}
      <button
        {...part('row')}
        type="button"
        onClick={(): void => { props.onOpenSession(session.id); }}
        className="flex min-w-0 flex-1 cursor-pointer items-center gap-3 text-left after:absolute after:inset-0 after:rounded-md focus-visible:outline-none focus-visible:after:ring-2 focus-visible:after:ring-ring/50"
      >
        <span className="relative z-[1] flex shrink-0"><SessionStatusDot session={session} /></span>
        <span title={session.title} className="relative z-[1] min-w-0 max-w-2/5 shrink-0 truncate font-medium text-foreground">{session.title}</span>
        <span title={`${session.project_name} · ${stand}`} className="relative z-[1] min-w-0 flex-1 truncate text-xs text-muted-foreground">
          {`${session.project_name} · ${stand}`}
        </span>
        {end !== null ? (
          <span className="relative z-[1] hidden shrink-0 text-xs tabular-nums text-muted-foreground md:inline">
            {formatDateTime(end, locale, { hourCycle: prefs?.hour_cycle, dateStyle: prefs?.date_style })}
          </span>
        ) : null}
        <SessionDuration session={session} testId={`sessions-duration-${session.id}`} className="relative z-[1] min-w-16 text-right text-xs text-muted-foreground" />
      </button>
      {props.insideSlot ? (
        <span className="relative z-10 flex min-w-20 shrink-0 justify-end">
          {top ? <SessionsInsideCount inside={inside} open={open} onToggle={(): void => { props.onToggleInside(session.id); }} testId={`sessions-inside-${session.id}`} /> : null}
        </span>
      ) : null}
    </li>
  );
}

/**
 * The session list is read again after each burst of events: a row renders again only when what
 * it shows may have changed. Its callbacks read the current state when called, so a new one with
 * the same meaning does not count.
 */
const SessionRow = memo(SessionRowView, (prev, next) => {
  const a = prev.session, b = next.session;
  const sameSession = a === b || (
    a.id === b.id && a.status === b.status && a.title === b.title && a.project_name === b.project_name
    && a.updated_at_utc_ms === b.updated_at_utc_ms && a.created_at_utc_ms === b.created_at_utc_ms
    && a.paused_at_utc_ms === b.paused_at_utc_ms && a.finished_by_user_at_utc_ms === b.finished_by_user_at_utc_ms
    && a.turns.length === b.turns.length && a.current_round === b.current_round
  );
  return sameSession && prev.group === next.group && prev.open === next.open && prev.insideSlot === next.insideSlot
    && prev.inside?.rows.length === next.inside?.rows.length && prev.inside?.waiting === next.inside?.waiting;
});

export interface SessionsPageProps {
  /** Every session the app knows, of every project; the page keeps the top ones not archived or deleted. */
  readonly sessions: readonly Session[];
  /** The sessions are still being read: no empty-page line yet. */
  readonly loading?: boolean | undefined;
  /** Reads the agents at work; without it (no daemon) the page lists the sessions only. */
  readonly reader?: WatchWallReader | undefined;
  readonly stream?: WatchWallStream | undefined;
  readonly apiBaseUrl: string;
  readonly loadInvocationDetail?: Spec003ApiClient['getInvocationDetail'] | undefined;
  readonly onOpenSession: (sessionId: SessionId, tab?: SessionViewTab) => void;
  /** The page's one primary action; left out, there is none. */
  readonly onNewSession?: (() => void) | undefined;
  /** Opens the graph of a flow run followed outside a session. */
  readonly onOpenFlows?: (() => void) | undefined;
}

/**
 * Every session across projects: Running, then the agents at work (as Watch showed them, in any
 * session), Needs you and Finished, newest first, with one search over the names of the sessions,
 * their projects and the agents. Each row shows the session's live duration.
 */
export function SessionsPage(props: SessionsPageProps): ReactElement {
  const { sessions, reader, stream, onOpenSession } = props;
  const { t } = useI18n();
  const [query, setQuery] = useState<string>('');
  const [showAllFinished, setShowAllFinished] = useState<boolean>(false);
  const q = query.trim().toLowerCase();
  const searching = q.length > 0;
  const groups = useMemo(() => groupSessionsForPage(sessions, query), [sessions, query]);
  const sessionsInside = useSessionsInside(sessions);
  const [openTrees, toggleTree] = useOpenTrees();
  const openSession = useCallback((id: SessionId): void => { onOpenSession(id); }, [onOpenSession]);

  useEffect(() => (reader === undefined || stream === undefined ? undefined : useWatchWallStore.getState().start(reader, stream)), [reader, stream]);
  const wallOn = reader !== undefined && stream !== undefined;
  const allTiles = useWatchWallStore((s) => s.tiles);
  const allOverflow = useWatchWallStore((s) => s.overflow);
  const wallError = useWatchWallStore((s) => s.error);
  const agentsCount = useWatchWallStore((s) => s.agents.length);
  const subAgents = useWatchWallStore(selectActiveSubagentCount);
  const tiles = useMemo(() => (wallOn ? allTiles.filter((a) => agentFound(a, q)) : []), [wallOn, allTiles, q]);
  const overflow = useMemo(() => (wallOn ? allOverflow.filter((a) => agentFound(a, q)) : []), [wallOn, allOverflow, q]);
  const agentsShown = tiles.length + overflow.length;

  // The agent whose inspector is open, and its session ("Open session" goes there). Held by the
  // page, so the inspector stays open while the agent ends or the search hides it.
  const [inspected, setInspected] = useState<string | null>(null);
  const [inspectedSession, setInspectedSession] = useState<SessionId | null>(null);
  const toggleInspected = (agent: WatchActiveInvocation): void => {
    const id = agent.running.invocation_id;
    setInspectedSession(agent.session_id);
    setInspected((open) => (open === id ? null : id));
  };
  const now = useLiveClock(agentsShown > 0 || inspected !== null);
  const inspectedAgent = useWatchWallStore((s) =>
    inspected === null
      ? undefined
      : (s.tiles.find((a) => a.running.invocation_id === inspected) ?? s.overflow.find((a) => a.running.invocation_id === inspected)),
  );
  const inspectedLive = useWatchWallStore((s) => (inspected === null ? undefined : s.live[inspected]));

  // A flow run followed outside a session, while it waits or runs; a search finds it by its id.
  const flowRunId = useRunTelemetryStore((state) => (flowRunGoesOn(state.runStatus) ? state.activeRunId : null));
  const flowRunShown = flowRunId !== null && (!searching || flowRunId.toLowerCase().includes(q));

  const runningCount = groups.running.length + (flowRunShown ? 1 : 0);
  const total = runningCount + groups.needs_you.length + groups.finished.length + agentsShown;

  const renderRows = (key: SessionsGroupKey, list: readonly Session[]): ReactElement[] =>
    withRowsInside(list, sessionsInside, openTrees).map((session) => (
      <SessionRow
        key={session.id}
        session={session}
        group={key}
        inside={sessionsInside.get(session.id)}
        open={openTrees.has(session.id)}
        insideSlot={sessionsInside.size > 0}
        onOpenSession={openSession}
        onToggleInside={toggleTree}
      />
    ));

  const renderGroup = (key: SessionsGroupKey): ReactElement | null => {
    const list = groups[key];
    const count = key === 'running' ? runningCount : list.length;
    if (count === 0) return null;
    const shown = key === 'finished' && !showAllFinished ? list.slice(0, FINISHED_SHOWN) : list;
    const hidden = list.length - shown.length;
    return (
      <section key={key} data-testid={`sessions-group-${key}`} aria-label={t(GROUP_WORDS[key])} className="space-y-1">
        <SectionHeading title={t(GROUP_WORDS[key])} count={count} countTestId={`sessions-group-count-${key}`} />
        <ul>
          {key === 'running' && flowRunShown ? <FlowRunRow runId={flowRunId} onOpenFlows={props.onOpenFlows} /> : null}
          {renderRows(key, shown)}
        </ul>
        {hidden > 0 ? (
          <Button variant="ghost" size="sm" testId="sessions-show-more" onClick={(): void => { setShowAllFinished(true); }}>
            {t('sessions.showMore', { n: hidden })}
          </Button>
        ) : null}
      </section>
    );
  };

  return (
    <div data-testid="page-sessions" className="prometheon-sidebar-scroll min-h-0 flex-1 overflow-y-auto text-foreground">
      <PageContainer>
        <PageHeader
          title={t('shell.page.sessions')}
          meta={agentsCount > 0 ? (
            <span data-testid="wall-at-work" className="text-xs tabular-nums text-muted-foreground">{atWorkLabel(agentsCount, subAgents, allTiles.length, t)}</span>
          ) : undefined}
          actions={props.onNewSession === undefined ? undefined : (
            <Button variant="primary" testId="sessions-new" onClick={props.onNewSession}>{t('sessions.new')}</Button>
          )}
        />
        <Input
          type="search"
          testId="sessions-search"
          ariaLabel={t('sessions.search')}
          placeholder={t('sessions.search')}
          value={query}
          onChange={(event): void => { setQuery(event.currentTarget.value); }}
          className="max-w-sm"
        />
        {wallOn && wallError !== null ? <p role="alert" className="text-xs text-status-error">{wallError}</p> : null}
        {total === 0 ? (
          props.loading === true && !searching ? null : (
            <p data-testid="sessions-empty" className="text-mid text-muted-foreground">
              {searching ? t('sessions.noMatch', { query: query.trim() }) : t('sessions.empty')}
            </p>
          )
        ) : (
          <div className="space-y-6">
            {renderGroup('running')}
            {agentsShown > 0 ? (
              <section data-testid="sessions-at-work" aria-label={t('sessions.atWork')} className="space-y-1">
                <SectionHeading title={t('sessions.atWork')} count={agentsShown} countTestId="sessions-at-work-count" />
                <AgentsAtWork tiles={tiles} overflow={overflow} now={now} onToggle={toggleInspected} />
              </section>
            ) : null}
            {renderGroup('needs_you')}
            {renderGroup('finished')}
          </div>
        )}
      </PageContainer>
      {inspected !== null ? (
        <DrawerLayer testId="watch-inspector-layer">
          <Suspense fallback={null}>
            <LazyInvocationInspectorDrawer
              key={inspected} autoFocus
              invocationId={inspected}
              loadInvocationDetail={props.loadInvocationDetail}
              apiBaseUrl={props.apiBaseUrl}
              onInspectInvocation={setInspected}
              // While the agent works its record is not written yet: the inspector shows the
              // page's live picture of it. Once it ended, it reads the record.
              live={inspectedAgent === undefined ? undefined : wallLiveView(inspectedAgent, inspectedLive, now, t)}
              onOpenSession={inspectedSession === null ? undefined : (): void => {
                setInspected(null);
                onOpenSession(inspectedSession, 'turn');
              }}
              onClose={(): void => { setInspected(null); }}
            />
          </Suspense>
        </DrawerLayer>
      ) : null}
    </div>
  );
}
