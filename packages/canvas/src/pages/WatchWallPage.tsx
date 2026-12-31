import { Suspense, lazy, useEffect, useRef, useState } from 'react';
import type { ReactElement } from 'react';
import type { LiveLimitKind, LiveWorkerState, SubRunLive, WatchActiveInvocation } from '@prometheon/contracts';
import { subAgentCounts, useNavigationStore, useWatchWallStore } from '@prometheon/domain';
import type { Spec003ApiClient, WatchLive, WatchWallReader, WatchWallState, WatchWallStream } from '@prometheon/domain';
import type { InvocationInspectorDrawerProps } from '@prometheon/inspectors';
import { loadInvocationInspectorDrawer } from '@prometheon/inspectors';
import { LimitRing } from '@prometheon/nodes';
import { Button, DrawerLayer, Icon, IdenticonAvatar, PageContainer, PageHeader, part, useI18n } from '@prometheon/ui';
import type { MessageKey, UseI18nResult } from '@prometheon/ui';
import { agentStateWord } from '../home/runningLine';
import { formatLastAction, formatLiveElapsed } from '../session/sessionFormatters';
import { SubagentBadge } from '../session/subagents/SubagentBadge';
import { useLiveClock } from '../session/useLiveClock';

const LazyInvocationInspectorDrawer = lazy(() => loadInvocationInspectorDrawer());

type LiveActivityView = NonNullable<InvocationInspectorDrawerProps['live']>;
type Translate = UseI18nResult['t'];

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

/** What the inspector shows of an agent at work, from the wall's own live picture of it. */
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

/** Columns for `count` tiles: the wall fills the screen and the tiles grow as fewer agents work. */
export function wallColumns(count: number): number {
  if (count <= 1) return 1;
  if (count <= 4) return 2;
  if (count <= 9) return 3;
  return 4;
}

export interface WatchWallPageProps {
  readonly reader: WatchWallReader;
  readonly stream: WatchWallStream;
  readonly apiBaseUrl: string;
  readonly loadInvocationDetail?: Spec003ApiClient['getInvocationDetail'] | undefined;
  /** Second-screen mode: browser fullscreen, no sidebar, the screen kept awake. */
  readonly secondScreen: boolean;
  readonly onSecondScreenChange: (on: boolean) => void;
}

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
      className="flex min-h-0 min-w-0 flex-col gap-2 rounded-lg border border-border bg-card p-3 text-left transition-colors hover:bg-muted/40 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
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

/** Asks the browser for fullscreen and a screen wake lock while `on`; releases both when off. */
function useSecondScreen(on: boolean, onExit: () => void): void {
  const exitRef = useRef(onExit);
  useEffect(() => { exitRef.current = onExit; });
  useEffect(() => {
    if (!on) return undefined;
    let lock: WakeLockSentinel | null = null;
    let done = false;
    const root = document.documentElement;
    if (document.fullscreenElement == null && typeof root.requestFullscreen === 'function') {
      root.requestFullscreen().catch((): void => { /* the browser refused: the chrome stays hidden */ });
    }
    if (typeof navigator.wakeLock?.request === 'function') {
      navigator.wakeLock.request('screen').then(
        (sentinel) => { if (done) void sentinel.release(); else lock = sentinel; },
        (): void => { /* no wake lock here */ },
      );
    }
    // Leaving fullscreen with Esc leaves second-screen mode too; where the browser gave no
    // fullscreen, Esc itself leaves it.
    let wasFull = document.fullscreenElement != null;
    const onChange = (): void => {
      const full = document.fullscreenElement != null;
      if (wasFull && !full) exitRef.current();
      wasFull = full;
    };
    const onKey = (event: KeyboardEvent): void => {
      if (event.key === 'Escape' && document.fullscreenElement == null) exitRef.current();
    };
    // The browser drops a wake lock when the page is hidden: ask again when it shows.
    const onVisible = (): void => {
      if (document.visibilityState !== 'visible' || done || typeof navigator.wakeLock?.request !== 'function') return;
      navigator.wakeLock.request('screen').then(
        (sentinel) => { if (done) void sentinel.release(); else { if (lock !== null) void lock.release(); lock = sentinel; } },
        (): void => { /* no wake lock here */ },
      );
    };
    document.addEventListener('fullscreenchange', onChange);
    document.addEventListener('keydown', onKey);
    document.addEventListener('visibilitychange', onVisible);
    return (): void => {
      done = true;
      document.removeEventListener('fullscreenchange', onChange);
      document.removeEventListener('keydown', onKey);
      document.removeEventListener('visibilitychange', onVisible);
      if (lock !== null) void lock.release();
      if (document.fullscreenElement != null && typeof document.exitFullscreen === 'function') {
        document.exitFullscreen().catch((): void => { /* already left */ });
      }
    };
  }, [on]);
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

export function WatchWallPage(props: WatchWallPageProps): ReactElement {
  const { reader, stream, secondScreen, onSecondScreenChange } = props;
  const { t } = useI18n();
  const tiles = useWatchWallStore((s) => s.tiles);
  const overflow = useWatchWallStore((s) => s.overflow);
  const loading = useWatchWallStore((s) => s.loading);
  const error = useWatchWallStore((s) => s.error);
  const subAgents = useWatchWallStore(selectActiveSubagentCount);
  const [inspected, setInspected] = useState<string | null>(null);
  // The session of the agent whose tile or row opened the inspector: its "Open session" goes there.
  const [inspectedSession, setInspectedSession] = useState<string | null>(null);
  // The same tile opens and closes the inspector.
  const toggleInspected = (agent: WatchActiveInvocation): void => {
    const id = agent.running.invocation_id;
    setInspectedSession(agent.session_id);
    setInspected((open) => (open === id ? null : id));
  };
  const now = useLiveClock(tiles.length > 0);
  useEffect(() => useWatchWallStore.getState().start(reader, stream), [reader, stream]);
  useSecondScreen(secondScreen, () => { onSecondScreenChange(false); });
  // Leaving the page leaves second-screen mode: the workbench shows its sidebar again.
  const leaveRef = useRef(onSecondScreenChange);
  useEffect(() => { leaveRef.current = onSecondScreenChange; });
  useEffect(() => (): void => { leaveRef.current(false); }, []);
  const inspectedAgent = useWatchWallStore((s) =>
    inspected === null
      ? undefined
      : (s.tiles.find((a) => a.running.invocation_id === inspected) ??
         s.overflow.find((a) => a.running.invocation_id === inspected)),
  );
  const inspectedLive = useWatchWallStore((s) => (inspected === null ? undefined : s.live[inspected]));

  const toggle = (
    <Button
      variant="secondary"
      size="md"
      ariaPressed={secondScreen}
      testId="wall-second-screen"
      onClick={(): void => { onSecondScreenChange(!secondScreen); }}
    >
      {secondScreen ? <Icon name="minimize-2" aria-hidden="true" /> : <Icon name="maximize-2" aria-hidden="true" />}
      <span>{t(secondScreen ? 'watch.leaveSecondScreen' : 'watch.secondScreen')}</span>
    </Button>
  );
  const columns = wallColumns(tiles.length);

  return (
    <div data-testid="page-watch" data-second-screen={secondScreen ? 'true' : 'false'} className="flex flex-1 flex-col overflow-hidden text-foreground">
      <div className={secondScreen ? 'flex min-h-0 flex-1 flex-col gap-3 p-3' : 'contents'}>
        {secondScreen ? <div className="flex justify-end">{toggle}</div> : null}
        {secondScreen ? null : (
          <PageContainer>
            <PageHeader
              title={t('shell.page.watch')}
              meta={<span data-testid="wall-at-work" className="text-xs tabular-nums text-muted-foreground">{atWorkLabel(tiles.length + overflow.length, subAgents, tiles.length, t)}</span>}
              actions={toggle}
            />
          </PageContainer>
        )}
        <div className={secondScreen ? 'flex min-h-0 flex-1 flex-col gap-3' : 'flex min-h-0 flex-1 flex-col gap-3 px-6 pb-6'}>
          {error !== null ? <p role="alert" className="text-xs text-status-error">{error}</p> : null}
          {tiles.length === 0 ? (
            <p data-testid="wall-empty" className="text-sm text-muted-foreground">
              {t(loading ? 'watch.looking' : 'watch.empty')}
            </p>
          ) : (
            <div
              data-testid="wall-grid"
              data-columns={String(columns)}
              className="grid min-h-0 flex-1 auto-rows-fr gap-3"
              style={{ gridTemplateColumns: `repeat(${String(columns)}, minmax(0, 1fr))` }}
            >
              {tiles.map((agent) => (
                <WallTile
                  key={agent.running.invocation_id}
                  agent={agent}
                  now={now}
                  onOpen={(): void => { toggleInspected(agent); }}
                />
              ))}
            </div>
          )}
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
        </div>
      </div>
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
              // wall's live picture of it. Once it ended, it reads the record.
              live={inspectedAgent === undefined ? undefined : wallLiveView(inspectedAgent, inspectedLive, now, t)}
              onOpenSession={inspectedSession === null ? undefined : (): void => {
                setInspected(null);
                useNavigationStore.getState().openSession(inspectedSession, 'turn');
              }}
              onClose={(): void => { setInspected(null); }}
            />
          </Suspense>
        </DrawerLayer>
      ) : null}
    </div>
  );
}
