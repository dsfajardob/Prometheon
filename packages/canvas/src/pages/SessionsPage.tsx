import { Suspense, lazy, useEffect, useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import type { LiveLimitKind, LiveWorkerState, Session, SessionId, SessionViewTab, SubRunLive, WatchActiveInvocation } from '@prometheon/contracts';
import { groupSessionsForPage, sessionEndMs, subAgentCounts, useAppSettingsStore, useRunTelemetryStore, useWatchWallStore } from '@prometheon/domain';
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
import { agentStateWord } from '../home/runningLine';
import { formatLastAction, formatLiveElapsed, formatSessionStand, formatSessionStatusDotClass, formatSessionStatusLabel, formatSessionStop } from '../session/sessionFormatters';
import { SubagentBadge } from '../session/subagents/SubagentBadge';
import { useLiveClock } from '../session/useLiveClock';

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
 * their last lines), the others listed below; a tile or a row opens that agent's inspector.
 */
function AgentsAtWork(props: {
  readonly query: string;
  readonly apiBaseUrl: string;
  readonly loadInvocationDetail?: Spec003ApiClient['getInvocationDetail'] | undefined;
  readonly onOpenSession: (sessionId: SessionId, tab?: SessionViewTab) => void;
}): ReactElement | null {
  const { t } = useI18n();
  const allTiles = useWatchWallStore((s) => s.tiles);
  const allOverflow = useWatchWallStore((s) => s.overflow);
  const error = useWatchWallStore((s) => s.error);
  const q = props.query.trim().toLowerCase();
  const tiles = useMemo(() => allTiles.filter((a) => agentFound(a, q)), [allTiles, q]);
  const overflow = useMemo(() => allOverflow.filter((a) => agentFound(a, q)), [allOverflow, q]);
  const [inspected, setInspected] = useState<string | null>(null);
  // The session of the agent whose tile or row opened the inspector: its "Open session" goes there.
  const [inspectedSession, setInspectedSession] = useState<SessionId | null>(null);
  // The same tile opens and closes the inspector.
  const toggleInspected = (agent: WatchActiveInvocation): void => {
    const id = agent.running.invocation_id;
    setInspectedSession(agent.session_id);
    setInspected((open) => (open === id ? null : id));
  };
  const now = useLiveClock(tiles.length + overflow.length > 0);
  const inspectedAgent = useWatchWallStore((s) =>
    inspected === null
      ? undefined
      : (s.tiles.find((a) => a.running.invocation_id === inspected) ??
         s.overflow.find((a) => a.running.invocation_id === inspected)),
  );
  const inspectedLive = useWatchWallStore((s) => (inspected === null ? undefined : s.live[inspected]));
  if (tiles.length === 0 && overflow.length === 0 && error === null && inspected === null) return null;

  return (
    <div data-testid="sessions-agents-at-work" className="space-y-3 pt-2">
      {error !== null ? <p role="alert" className="text-xs text-status-error">{error}</p> : null}
      {tiles.length > 0 ? (
        <div data-testid="wall-grid" className="grid gap-3 [grid-template-columns:repeat(auto-fill,minmax(17rem,1fr))]">
          {tiles.map((agent) => (
            <WallTile key={agent.running.invocation_id} agent={agent} now={now} onOpen={(): void => { toggleInspected(agent); }} />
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
                onClick={(): void => { toggleInspected(agent); }}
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
                props.onOpenSession(inspectedSession, 'turn');
              }}
              onClose={(): void => { setInspected(null); }}
            />
          </Suspense>
        </DrawerLayer>
      ) : null}
    </div>
  );
}

/**
 * A flow run started outside a session (a project's flow run) while it is followed: its id, its
 * state and its tokens, with the way to its graph. Nothing without one.
 */
function FlowRunRow(props: { readonly onOpenFlows?: (() => void) | undefined }): ReactElement | null {
  const { t } = useI18n();
  const runId = useRunTelemetryStore((state) => state.activeRunId);
  const status = useRunTelemetryStore((state) => state.runStatus);
  const tokens = useRunTelemetryStore((state) => state.totalTokens);
  if (runId === null) return null;
  return (
    <li data-testid="sessions-flow-run" className="flex min-w-0 items-center gap-3 rounded-md px-2 py-1.5 text-mid">
      <span aria-hidden="true" className="size-2 shrink-0 animate-pulse rounded-full bg-status-running" />
      <span className="shrink-0 font-medium text-foreground">{t('workspacePages.activeRun')}</span>
      <span title={runId} className="min-w-0 flex-1 truncate font-mono text-2xs text-muted-foreground">{runId}</span>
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

/** One session of a group: its dot, its name, where it stands and its duration; the row opens it. */
function SessionRow(props: {
  readonly session: Session;
  readonly group: SessionsGroupKey;
  readonly onOpen: () => void;
}): ReactElement {
  const { session, group } = props;
  const { t, locale } = useI18n();
  const prefs = useAppSettingsStore((s) => s.settings.locale);
  const stand = group === 'finished' ? (formatSessionStop(session) ?? formatSessionStand(session)) : formatSessionStand(session);
  const end = sessionEndMs(session);
  return (
    <li data-testid={`sessions-row-${session.id}`} data-group={group}>
      <button
        {...part('row')}
        type="button"
        aria-label={t('sessions.open', { title: session.title })}
        onClick={props.onOpen}
        className="flex w-full min-w-0 cursor-pointer items-center gap-3 rounded-md px-2 py-1.5 text-left text-mid transition-colors hover:bg-accent/60 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
      >
        <span
          aria-hidden="true"
          title={formatSessionStatusLabel(session.status)}
          className={cn('size-2 shrink-0 rounded-full', formatSessionStatusDotClass(session.status), session.status === 'Running' && 'animate-pulse')}
        />
        <span title={session.title} className="min-w-0 max-w-2/5 shrink-0 truncate font-medium text-foreground">{session.title}</span>
        <span title={`${session.project_name} · ${stand}`} className="min-w-0 flex-1 truncate text-xs text-muted-foreground">
          {`${session.project_name} · ${stand}`}
        </span>
        {end !== null ? (
          <span className="hidden shrink-0 text-xs tabular-nums text-muted-foreground md:inline">{formatDateTime(end, locale, { hourCycle: prefs?.hour_cycle, dateStyle: prefs?.date_style })}</span>
        ) : null}
        <SessionDuration session={session} testId={`sessions-duration-${session.id}`} className="min-w-16 text-right text-xs text-muted-foreground" />
      </button>
    </li>
  );
}

export interface SessionsPageProps {
  /** Every session the app knows, of every project; the page keeps the top ones not archived or deleted. */
  readonly sessions: readonly Session[];
  /** The sessions are still being read: no empty-page line yet. */
  readonly loading?: boolean | undefined;
  /** Reads the agents at work; without it (no daemon) the Running group lists its sessions only. */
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
 * Every session across projects, in three groups: Running (with the agents at work in it, as
 * Watch showed them), Needs you, and Finished, newest first, with one search over the names of
 * the sessions and their projects. Each row shows the session's live duration.
 */
export function SessionsPage(props: SessionsPageProps): ReactElement {
  const { sessions, reader, stream, onOpenSession } = props;
  const { t } = useI18n();
  const [query, setQuery] = useState<string>('');
  const [showAllFinished, setShowAllFinished] = useState<boolean>(false);
  const groups = useMemo(() => groupSessionsForPage(sessions, query), [sessions, query]);
  useEffect(() => (reader === undefined || stream === undefined ? undefined : useWatchWallStore.getState().start(reader, stream)), [reader, stream]);
  const tilesCount = useWatchWallStore((s) => s.tiles.length);
  const agentsCount = useWatchWallStore((s) => s.agents.length);
  const subAgents = useWatchWallStore(selectActiveSubagentCount);
  const wallOn = reader !== undefined && stream !== undefined;
  const flowRunOn = useRunTelemetryStore((state) => state.activeRunId !== null);
  const total = groups.running.length + groups.needs_you.length + groups.finished.length;
  const searching = query.trim().length > 0;

  const renderGroup = (key: SessionsGroupKey): ReactElement | null => {
    const list = groups[key];
    const atWork = key === 'running' && ((wallOn && agentsCount > 0) || flowRunOn);
    if (list.length === 0 && !atWork) return null;
    const shown = key === 'finished' && !showAllFinished ? list.slice(0, FINISHED_SHOWN) : list;
    const hidden = list.length - shown.length;
    return (
      <section key={key} data-testid={`sessions-group-${key}`} aria-label={t(GROUP_WORDS[key])} className="space-y-1">
        <SectionHeading title={t(GROUP_WORDS[key])} count={list.length} countTestId={`sessions-group-count-${key}`} />
        {shown.length > 0 || (key === 'running' && flowRunOn) ? (
          <ul>
            {key === 'running' ? <FlowRunRow onOpenFlows={props.onOpenFlows} /> : null}
            {shown.map((session) => (
              <SessionRow key={session.id} session={session} group={key} onOpen={(): void => { onOpenSession(session.id); }} />
            ))}
          </ul>
        ) : null}
        {hidden > 0 ? (
          <Button variant="ghost" size="sm" testId="sessions-show-more" onClick={(): void => { setShowAllFinished(true); }}>
            {t('sessions.showMore', { n: hidden })}
          </Button>
        ) : null}
        {key === 'running' && wallOn ? (
          <AgentsAtWork query={query} apiBaseUrl={props.apiBaseUrl} loadInvocationDetail={props.loadInvocationDetail} onOpenSession={onOpenSession} />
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
            <span data-testid="wall-at-work" className="text-xs tabular-nums text-muted-foreground">{atWorkLabel(agentsCount, subAgents, tilesCount, t)}</span>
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
        {total === 0 && !(wallOn && agentsCount > 0) && !flowRunOn ? (
          props.loading === true && !searching ? null : (
            <p data-testid="sessions-empty" className="text-mid text-muted-foreground">
              {searching ? t('sessions.noMatch', { query: query.trim() }) : t('sessions.empty')}
            </p>
          )
        ) : (
          <div className="space-y-6">
            {renderGroup('running')}
            {renderGroup('needs_you')}
            {renderGroup('finished')}
          </div>
        )}
      </PageContainer>
    </div>
  );
}
