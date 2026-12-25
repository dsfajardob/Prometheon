import { Suspense, lazy, useEffect, useRef, useState } from 'react';
import type { ReactElement } from 'react';
import type { LiveLimitKind, WatchActiveInvocation } from '@prometheon/contracts';
import { liveStateLabel, useWatchWallStore } from '@prometheon/domain';
import type { Spec003ApiClient, WatchWallReader, WatchWallStream } from '@prometheon/domain';
import { loadInvocationInspectorDrawer } from '@prometheon/inspectors';
import { LimitRing } from '@prometheon/nodes';
import { Button, IdenticonAvatar, PageContainer, PageHeader } from '@prometheon/ui';
import { Maximize2, Minimize2 } from 'lucide-react';
import { formatLastAction, formatLiveElapsed } from '../session/sessionFormatters';
import { useLiveClock } from '../session/useLiveClock';

const LazyInvocationInspectorDrawer = lazy(() => loadInvocationInspectorDrawer());

const LIMIT_WORDS: Readonly<Record<LiveLimitKind, string>> = {
  time: 'Time limit', turns: 'Turn limit', questions: 'Question limit', plan_window: 'Plan window',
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

function WallTile(props: {
  readonly agent: WatchActiveInvocation;
  readonly tail: readonly string[];
  readonly now: number;
  readonly onOpen: () => void;
}): ReactElement {
  const { agent, tail, now } = props;
  const id = agent.running.invocation_id;
  const card = cardLine(agent);
  const elapsed = Math.max(agent.elapsed_ms, now - agent.running.started_at_utc_ms);
  return (
    <button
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
            label={agent.tightest_limit == null ? 'Limit' : LIMIT_WORDS[agent.tightest_limit]}
            testId={`wall-ring-${id}`}
          />
        ) : null}
      </div>
      <div className="flex items-center gap-2 text-xs text-muted-foreground">
        <span aria-hidden="true" className="size-2 shrink-0 animate-pulse rounded-full bg-status-running" />
        <span className="truncate">{agent.state == null ? 'Working' : liveStateLabel(agent.state)}</span>
        <span className="ml-auto tabular-nums">{formatLiveElapsed(elapsed)}</span>
      </div>
      {card !== null ? <div className="truncate text-xs">{card}</div> : null}
      <div
        data-testid={`wall-tail-${id}`}
        className="min-h-0 flex-1 overflow-hidden rounded-md bg-muted/50 p-2 font-mono text-xs leading-relaxed text-muted-foreground"
      >
        {tail.length > 0
          ? tail.map((line, i) => <div key={String(tail.length - i)} className="truncate">{line === '' ? ' ' : line}</div>)
          : <div className="truncate">{agent.last_action == null ? 'Waiting for output…' : formatLastAction(agent.last_action)}</div>}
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
    // Leaving fullscreen with Esc leaves second-screen mode too.
    let wasFull = document.fullscreenElement != null;
    const onChange = (): void => {
      const full = document.fullscreenElement != null;
      if (wasFull && !full) exitRef.current();
      wasFull = full;
    };
    document.addEventListener('fullscreenchange', onChange);
    return (): void => {
      done = true;
      document.removeEventListener('fullscreenchange', onChange);
      if (lock !== null) void lock.release();
      if (document.fullscreenElement != null && typeof document.exitFullscreen === 'function') {
        document.exitFullscreen().catch((): void => { /* already left */ });
      }
    };
  }, [on]);
}

export function WatchWallPage(props: WatchWallPageProps): ReactElement {
  const { reader, stream, secondScreen, onSecondScreenChange } = props;
  const tiles = useWatchWallStore((s) => s.tiles);
  const overflow = useWatchWallStore((s) => s.overflow);
  const tails = useWatchWallStore((s) => s.tails);
  const loading = useWatchWallStore((s) => s.loading);
  const error = useWatchWallStore((s) => s.error);
  const [inspected, setInspected] = useState<string | null>(null);
  const now = useLiveClock(tiles.length > 0);
  useEffect(() => useWatchWallStore.getState().start(reader, stream), [reader, stream]);
  useSecondScreen(secondScreen, () => { onSecondScreenChange(false); });

  const toggle = (
    <Button
      variant="secondary"
      size="md"
      ariaPressed={secondScreen}
      testId="wall-second-screen"
      onClick={(): void => { onSecondScreenChange(!secondScreen); }}
    >
      {secondScreen ? <Minimize2 aria-hidden="true" /> : <Maximize2 aria-hidden="true" />}
      <span>{secondScreen ? 'Leave second screen' : 'Second screen'}</span>
    </Button>
  );
  const columns = wallColumns(tiles.length);

  return (
    <main data-testid="page-watch" data-second-screen={secondScreen ? 'true' : 'false'} className="flex flex-1 flex-col overflow-hidden text-foreground">
      <div className={secondScreen ? 'flex min-h-0 flex-1 flex-col gap-3 p-3' : 'contents'}>
        {secondScreen ? <div className="flex justify-end">{toggle}</div> : null}
        {secondScreen ? null : (
          <PageContainer>
            <PageHeader
              title="Watch"
              meta={<span className="text-xs tabular-nums text-muted-foreground">{`${String(tiles.length + overflow.length)} at work`}</span>}
              actions={toggle}
            />
          </PageContainer>
        )}
        <div className={secondScreen ? 'flex min-h-0 flex-1 flex-col gap-3' : 'flex min-h-0 flex-1 flex-col gap-3 px-6 pb-6'}>
          {error !== null ? <p role="alert" className="text-xs text-status-error">{error}</p> : null}
          {tiles.length === 0 ? (
            <p data-testid="wall-empty" className="text-sm text-muted-foreground">
              {loading ? 'Looking for agents at work…' : 'No agent is at work right now.'}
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
                  tail={tails[agent.running.invocation_id] ?? []}
                  now={now}
                  onOpen={(): void => { setInspected(agent.running.invocation_id); }}
                />
              ))}
            </div>
          )}
          {overflow.length > 0 ? (
            <ul data-testid="wall-overflow" aria-label="More agents at work" className="divide-y divide-border rounded-lg border border-border bg-card">
              {overflow.map((agent) => (
                <li key={agent.running.invocation_id}>
                  <button
                    type="button"
                    data-testid={`wall-row-${agent.running.invocation_id}`}
                    onClick={(): void => { setInspected(agent.running.invocation_id); }}
                    className="flex w-full items-center gap-3 px-3 py-2 text-left text-xs transition-colors hover:bg-muted/40 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
                  >
                    <IdenticonAvatar seed={agent.running.agent_id} name={agent.agent_name} size={16} />
                    <span className="truncate font-medium">{agent.agent_name}</span>
                    <span className="truncate text-muted-foreground">{agent.session_title}</span>
                    <span className="ml-auto truncate text-muted-foreground">{agent.state == null ? 'Working' : liveStateLabel(agent.state)}</span>
                    <span className="tabular-nums text-muted-foreground">{formatLiveElapsed(Math.max(agent.elapsed_ms, now - agent.running.started_at_utc_ms))}</span>
                  </button>
                </li>
              ))}
            </ul>
          ) : null}
        </div>
      </div>
      {inspected !== null ? (
        <Suspense fallback={null}>
          <LazyInvocationInspectorDrawer
            key={inspected}
            invocationId={inspected}
            loadInvocationDetail={props.loadInvocationDetail}
            apiBaseUrl={props.apiBaseUrl}
            onInspectInvocation={setInspected}
            onClose={(): void => { setInspected(null); }}
          />
        </Suspense>
      ) : null}
    </main>
  );
}
