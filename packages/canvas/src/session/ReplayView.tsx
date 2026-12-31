import { useContext, useEffect, useMemo, useRef, useState } from 'react';
import type { KeyboardEvent as ReactKeyboardEvent, ReactElement } from 'react';
import type { InvocationRecord, NodeRunStatus, ReplayFrame, Session, SessionViewProps, SubRunState } from '@prometheon/contracts';
import {
  REPLAY_SPEEDS, advanceReplayClock, computeReplaySnapshot, isActiveSubRunState, replayRange, replayStateAt,
  useSessionStore,
} from '@prometheon/domain';
import type { ReplayAgentState, ReplayTurnState, SubRunRead } from '@prometheon/domain';
import { Button, Icon, SectionHeading, getLocale, part, translate, useI18n } from '@prometheon/ui';
import { ReplayFlowFrames } from './NestedFlowSteps';
import { useLiveNestedPipeline } from './useLiveNestedPipeline';
import { formatBoardColumnLabel, formatClockTime, formatSubRunState, formatSubRunTitle } from './sessionFormatters';
import { SessionInvocationContext } from './sessionInvocationContext';

/** How often the replay clock moves while it plays. */
const REPLAY_TICK_MS = 100;

function nodeLightClass(status: NodeRunStatus): string {
  switch (status) {
    case 'Running': return 'bg-status-running animate-pulse';
    case 'Succeeded': return 'bg-status-success';
    case 'Failed': return 'bg-status-error';
    case 'Cancelled':
    case 'RolledBack': return 'bg-status-warning';
    case 'Pending':
    case 'Skipped': return 'bg-status-idle';
    default: return status satisfies never;
  }
}

/** The session's stored frames, read once per session; `null` until read or without a client. */
function useReplayFrames(sessionId: string): readonly ReplayFrame[] | null {
  const load = useSessionStore((s) => s.client)?.getSessionReplay;
  const [answer, setAnswer] = useState<{ readonly sessionId: string; readonly frames: readonly ReplayFrame[] } | null>(null);
  useEffect(() => {
    if (load === undefined) return undefined;
    let live = true;
    load(sessionId).then(
      (r) => { if (live) setAnswer({ sessionId, frames: r.frames }); },
      () => { /* The replay falls back to the session's own record. */ },
    );
    return (): void => { live = false; };
  }, [load, sessionId]);
  return answer?.sessionId === sessionId ? answer.frames : null;
}

/** Reads of stored sub-agents that may be out at once. */
const INSIDE_READS_AT_ONCE = 4;

type StoredSubAgents = { readonly status: 'ready'; readonly subRuns: readonly SubRunRead[] } | { readonly status: 'failed' };

/**
 * The stored sub-agents of each run whose record counts any, read once while the view is open and
 * at most four at a time: no watch, no socket, nothing read again when the session changes.
 */
function useStoredSubAgents(invocationIds: readonly string[]): ReadonlyMap<string, StoredSubAgents> {
  const load = useSessionStore((s) => s.client)?.getInvocationInside;
  const [reads, setReads] = useState<ReadonlyMap<string, StoredSubAgents>>(() => new Map());
  const pool = useRef<{ live: boolean; inFlight: number; readonly asked: Set<string>; readonly queue: string[] }>({
    live: true, inFlight: 0, asked: new Set(), queue: [],
  });
  const key = invocationIds.join('\n');
  useEffect(() => {
    if (load === undefined) return undefined;
    const p = pool.current;
    p.live = true;
    const settle = (id: string, value: StoredSubAgents): void => {
      if (p.live) setReads((prev) => new Map(prev).set(id, value));
    };
    const pump = (): void => {
      while (p.live && p.inFlight < INSIDE_READS_AT_ONCE) {
        const id = p.queue.shift();
        if (id === undefined) return;
        p.inFlight += 1;
        load(id)
          .then(
            (inside) => { settle(id, { status: 'ready', subRuns: inside.sub_runs ?? [] }); },
            () => { settle(id, { status: 'failed' }); },
          )
          .finally(() => { p.inFlight -= 1; pump(); });
      }
    };
    for (const id of key.split('\n')) {
      if (id !== '' && !p.asked.has(id)) { p.asked.add(id); p.queue.push(id); }
    }
    pump();
    return (): void => { p.live = false; };
  }, [load, key]);
  return reads;
}

/** A sub-agent's start or end, as its stored record holds it. */
interface SubAgentMoment {
  readonly at: number;
  /** Its place in the stored lists, the order between moments at the same time. */
  readonly order: number;
  readonly invocationId: string;
  readonly subRun: SubRunRead;
  readonly isEnd: boolean;
}

/** Every stored start and end, by time and then in stored order. */
function subAgentMoments(runs: readonly InvocationRecord[], reads: ReadonlyMap<string, StoredSubAgents>): readonly SubAgentMoment[] {
  const moments: SubAgentMoment[] = [];
  for (const run of runs) {
    const read = reads.get(run.id);
    if (read?.status !== 'ready') continue;
    for (const subRun of read.subRuns) {
      moments.push({ at: subRun.started_at_utc_ms, order: moments.length, invocationId: run.id, subRun, isEnd: false });
      const ended = subRun.ended_at_utc_ms;
      if (typeof ended === 'number') moments.push({ at: ended, order: moments.length, invocationId: run.id, subRun, isEnd: true });
    }
  }
  return moments.sort((a, b) => a.at - b.at || a.order - b.order);
}

interface SubAgentLight {
  readonly invocationId: string;
  readonly subRun: SubRunRead;
  /** Its end was reached; a record with no end time and a state that is not at work shows that state from its start. */
  readonly ended: boolean;
}

/** The sub-agents started by `atMs`, in the order they started, each at work or ended. */
function subAgentsAt(moments: readonly SubAgentMoment[], atMs: number): readonly SubAgentLight[] {
  const lit = new Map<string, SubAgentLight>();
  for (const m of moments) {
    if (m.at > atMs) break;
    const state = m.subRun.state;
    const settled = m.isEnd || (typeof m.subRun.ended_at_utc_ms !== 'number' && state !== null && !isActiveSubRunState(state));
    lit.set(m.subRun.id, { invocationId: m.invocationId, subRun: m.subRun, ended: settled });
  }
  return [...lit.values()];
}

/** At work it pulses; stopped with its run or with no reported end it is idle, never a failure's colour. */
function subAgentLightClass(state: SubRunState | null, ended: boolean): string {
  if (!ended) return 'bg-status-running motion-safe:animate-pulse';
  switch (state) {
    case 'done': return 'bg-status-success';
    case 'failed': return 'bg-status-error';
    case null:
    case 'starting':
    case 'working':
    case 'stopped_with_run':
    case 'end_not_reported':
      return 'bg-status-idle';
    default: return state satisfies never;
  }
}

const HUD_BUTTON_CLASS =
  'inline-flex h-7 cursor-pointer items-center gap-1 rounded-md px-2 text-2xs font-medium text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50';
const HUD_ICON_BUTTON_CLASS =
  'inline-flex size-7 cursor-pointer items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50';

/** A flow node as the replay names it: its label (an agent, a code or router step, a flow step) and the step it is in. */
interface ReplayNodeName {
  readonly name: string;
  readonly step: string | null;
}

/**
 * The nodes worth listing, by node id: the working nodes of the flow the session launched, then
 * any other node a run was recorded for, by its agent. The start, the inputs and the end are
 * plumbing and get no name, so they are not listed.
 */
function replayNodeNames(session: Session, runs: readonly InvocationRecord[]): ReadonlyMap<string, ReplayNodeName> {
  const names = new Map<string, ReplayNodeName>();
  const flow = session.launch_snapshot?.flow;
  const stepTitle = (turnId: string | null | undefined): string | null =>
    flow?.turns.find((turn) => turn.id === turnId)?.title.trim() || null;
  for (const node of [...(flow?.agents ?? []), ...(flow?.code_nodes ?? []), ...(flow?.routers ?? []), ...(flow?.subflow_nodes ?? [])]) {
    const name = node.label.trim();
    if (name !== '') names.set(node.node_id, { name, step: stepTitle(node.turn_id) });
  }
  for (const run of runs) {
    if (names.has(run.node_id)) continue;
    const turn = session.turns.find((t) => t.agents.some((a) => a.agent_id === run.agent_id));
    const agent = turn?.agents.find((a) => a.agent_id === run.agent_id);
    if (agent !== undefined) names.set(run.node_id, { name: agent.agent_name, step: turn?.title ?? null });
  }
  return names;
}

/** Fields whose text says what an output is, in the order they are looked for. */
const OUTPUT_SUMMARY_FIELDS: readonly string[] = ['summary', 'result', 'text', 'message', 'title', 'output', 'content'];
const SUMMARY_FIELD_RE = new RegExp(`"(?:${OUTPUT_SUMMARY_FIELDS.join('|')})"\\s*:\\s*"((?:[^"\\\\]|\\\\.)*)"`, 'u');

/**
 * An output in words: the first line of a text, and for data its summary field, else what it
 * holds. The stored preview of data is cut at 80 characters, so it may not read as JSON.
 */
export function replayOutputWords(preview: string): string {
  const firstLine = (text: string): string => text.trim().split(/\r?\n/u)[0] ?? '';
  const trimmed = preview.trim();
  // The daemon's words for an output that is not text: the project folder, or nothing.
  if (trimmed === 'workspace') return translate(getLocale(), 'replay.outputWorkspace');
  if (trimmed === 'skipped') return translate(getLocale(), 'replay.outputSkipped');
  if (!trimmed.startsWith('{') && !trimmed.startsWith('[')) return firstLine(trimmed);
  let parsed: unknown;
  try {
    parsed = JSON.parse(trimmed);
  } catch {
    const field = SUMMARY_FIELD_RE.exec(trimmed)?.[1];
    return field !== undefined && field.trim() !== '' ? firstLine(field.replace(/\\(["\\/])/gu, '$1').replace(/\\n/gu, '\n')) : translate(getLocale(), 'replay.data');
  }
  if (Array.isArray(parsed)) return translate(getLocale(), `replay.dataItems.${parsed.length === 1 ? 'one' : 'other'}`, { n: parsed.length });
  if (typeof parsed !== 'object' || parsed === null) return firstLine(trimmed);
  const record = new Map(Object.entries(parsed));
  for (const key of OUTPUT_SUMMARY_FIELDS) {
    const value = record.get(key);
    if (typeof value === 'string' && value.trim() !== '') return firstLine(value);
  }
  return translate(getLocale(), `replay.dataFields.${record.size === 1 ? 'one' : 'other'}`, { n: record.size });
}

/** Space on these keeps its own meaning: it presses a button, ticks a box, types a space. */
const SPACE_OWNERS = 'button, a[href], input, select, textarea, summary, [contenteditable=""], [contenteditable="true"], [role="button"], [role="checkbox"], [role="radio"], [role="switch"], [role="slider"], [role="tab"], [role="menuitem"], [role="option"]';

function getReplayTurnBoxClass(state: ReplayTurnState): string {
  switch (state) {
    case 'done':
      return 'border-border bg-card shadow-card';
    case 'active':
      return 'border-border bg-card shadow-card ring-1 ring-status-warning/50';
    case 'pending':
      return 'border-border bg-card opacity-55';
    default: {
      const unreachable: never = state;
      return unreachable;
    }
  }
}

function getReplayAgentDotClass(status: ReplayAgentState): string {
  switch (status) {
    case 'done':
      return 'bg-status-success';
    case 'active':
      return 'bg-status-warning';
    case 'idle':
      return 'bg-status-idle';
    default: {
      const unreachable: never = status;
      return unreachable;
    }
  }
}

export function ReplayView(props: SessionViewProps): ReactElement {
  const { session } = props;
  const { t: tr } = useI18n();
  const [progressPercent, setProgressPercent] = useState<number>(100);
  const [isPlaying, setIsPlaying] = useState<boolean>(false);
  const [hoveredAgent, setHoveredAgent] = useState<string | null>(null);
  const [zoomScale, setZoomScale] = useState<number>(1);
  const [speed, setSpeed] = useState<number>(1);
  const frames = useReplayFrames(session.id);
  const invocationCtx = useContext(SessionInvocationContext);
  const subAgentRuns = useMemo(() => (invocationCtx?.invocations ?? []).filter((r) => (r.sub_agent_count ?? 0) > 0), [invocationCtx]);
  const storedSubAgents = useStoredSubAgents(useMemo(() => subAgentRuns.map((r) => r.id), [subAgentRuns]));
  const moments = useMemo(() => subAgentMoments(subAgentRuns, storedSubAgents), [subAgentRuns, storedSubAgents]);

  const snapshot = useMemo(
    () => computeReplaySnapshot(session, progressPercent / 100),
    [session, progressPercent],
  );
  // The clock runs over the stored frames when they are read, else over the session's record.
  const frameRange = (frames === null ? null : replayRange(frames)) ?? { startMs: snapshot.sessionStartMs, endMs: snapshot.sessionEndMs };
  // A sub-agent's moment past the last frame still plays.
  const range = moments.reduce((r, m) => ({ startMs: Math.min(r.startMs, m.at), endMs: Math.max(r.endMs, m.at) }), frameRange);
  const rangeMs = Math.max(1, range.endMs - range.startMs);
  const atMs = range.startMs + (rangeMs * progressPercent) / 100;
  const stored = useMemo(() => (frames === null ? null : replayStateAt(frames, atMs)), [frames, atMs]);
  const litSubAgents = useMemo(() => subAgentsAt(moments, atMs), [moments, atMs]);
  const nodeNames = useMemo(() => replayNodeNames(session, invocationCtx?.invocations ?? []), [session, invocationCtx]);
  const agentNameOf = (run: InvocationRecord): string =>
    session.turns.flatMap((t) => t.agents).find((a) => a.agent_id === run.agent_id)?.agent_name
      ?? nodeNames.get(run.node_id)?.name
      ?? run.node_id;
  // Only the working nodes are listed, by name; their outputs in words.
  const namedNodes = stored === null ? [] : [...stored.nodes].flatMap(([nodeId, status]) => {
    const named = nodeNames.get(nodeId);
    return named === undefined ? [] : [{ nodeId, status, ...named }];
  });
  const outputs = stored === null ? [] : stored.values.flatMap((frame) => {
    const named = frame.node_id == null ? undefined : nodeNames.get(frame.node_id);
    return named === undefined ? [] : [{ frame, name: named.name, words: replayOutputWords(frame.label) }];
  });

  useEffect(() => {
    if (!isPlaying) {
      return undefined;
    }
    const timer = window.setInterval(() => {
      setProgressPercent((prev) => {
        if (prev >= 100) {
          setIsPlaying(false);
          return 100;
        }
        const at = range.startMs + (rangeMs * prev) / 100;
        return Math.min(100, ((advanceReplayClock(at, REPLAY_TICK_MS, speed, range.endMs) - range.startMs) / rangeMs) * 100);
      });
    }, REPLAY_TICK_MS);
    return () => {
      window.clearInterval(timer);
    };
  }, [isPlaying, speed, range.startMs, range.endMs, rangeMs]);

  const handleTogglePlay = (): void => {
    if (!isPlaying && progressPercent >= 100) {
      setProgressPercent(0);
    }
    setIsPlaying((prev) => !prev);
  };
  // Space plays and pauses while the focus is in the replay, unless it is on something Space already works.
  const onReplayKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>): void => {
    if (event.key !== ' ' || event.defaultPrevented || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
    if (event.target instanceof Element && event.target.closest(SPACE_OWNERS) !== null) return;
    event.preventDefault();
    if (!event.repeat) handleTogglePlay();
  };
  // The flows its flow steps ran, from the tree's one read, unfold under their turns on this clock.
  const nestedPipeline = useLiveNestedPipeline(session);

  return (
    // Focusable from a click inside it (never from Tab), so Space reaches it there.
    <div
      data-testid="session-view-replay"
      tabIndex={-1}
      onKeyDown={onReplayKeyDown}
      className="mx-auto max-w-6xl space-y-4 px-6 pt-4 pb-12 text-foreground outline-none"
    >
      {/* Controls row */}
      <div
        className="flex items-center gap-4"
        title={tr('replay.hint')}
      >
        <Button
          variant="secondary"
          testId="replay-play-toggle"
          onClick={handleTogglePlay}
          className="shrink-0"
        >
          {isPlaying ? (
            <>
              <Icon name="pause" />
              {tr('session.pause')}
            </>
          ) : (
            <>
              <Icon name="play" />
              {tr('replay.play')}
            </>
          )}
        </Button>

        <input
          {...part('field')}
          type="range"
          min={0}
          max={100}
          step={1}
          aria-label={tr('replay.scrubber')}
          data-testid="replay-scrubber"
          value={progressPercent}
          onChange={(e) => {
            const parsed = Number.parseInt(e.target.value, 10);
            setIsPlaying(false);
            if (Number.isFinite(parsed)) {
              setProgressPercent(parsed);
            }
          }}
          className="h-1.5 flex-1 cursor-pointer appearance-none rounded-full bg-secondary accent-primary"
        />

        <span
          data-testid="replay-clock"
          className="shrink-0 text-xs tabular-nums text-muted-foreground"
        >
          {formatClockTime(frames === null ? snapshot.currentTimestampMs : atMs)}
        </span>

        <div {...part('toggle-group')} role="group" aria-label={tr('replay.speed')} className="flex shrink-0 items-center gap-0.5 rounded-md bg-muted/50 p-0.5">
          {REPLAY_SPEEDS.map((s) => (
            <button
              {...part('toggle-item', { state: { pressed: speed === s } })}
              key={s}
              type="button"
              data-testid={`replay-speed-${String(s)}`}
              aria-pressed={speed === s}
              onClick={() => { setSpeed(s); }}
              className={`h-6 rounded-sm px-1.5 text-2xs font-medium tabular-nums transition-colors ${speed === s ? 'bg-card text-foreground shadow-card' : 'text-muted-foreground hover:text-foreground'}`}
            >
              {`${String(s)}x`}
            </button>
          ))}
        </div>
      </div>

      {stored !== null ? (
        <section {...part('panel')} data-testid="replay-stored" aria-label={tr('replay.stored')} className="grid grid-cols-1 gap-4 rounded-lg border border-border bg-card p-3 text-2xs md:grid-cols-3">
          <div>
            <SectionHeading title={tr('replay.agents')} count={namedNodes.length} className="mb-1" />
            <ul className="space-y-1">
              {namedNodes.map(({ nodeId, status, name, step }) => (
                <li key={nodeId} data-testid={`replay-node-${nodeId}`} data-status={status} className="flex items-center gap-2 text-secondary-foreground">
                  <span aria-hidden="true" className={`size-2 shrink-0 rounded-full ${nodeLightClass(status)}`} />
                  <span className="truncate">{name}</span>
                  {step !== null ? <span className="ml-auto shrink-0 truncate text-muted-foreground">{step}</span> : null}
                </li>
              ))}
            </ul>
          </div>
          <div>
            <SectionHeading title={tr('workspacePages.col.cards')} count={stored.cards.size} className="mb-1" />
            <ul className="space-y-1">
              {[...stored.cards].map(([cardId, column]) => (
                <li key={cardId} data-testid={`replay-card-${cardId}`} data-column={column} className="flex items-center justify-between gap-2 text-secondary-foreground transition-colors">
                  <span className="truncate font-mono">{session.cards.find((c) => c.id === cardId)?.code ?? cardId}</span>
                  <span className="text-muted-foreground">{formatBoardColumnLabel(column)}</span>
                </li>
              ))}
            </ul>
          </div>
          <div>
            <SectionHeading title={tr('replay.outputsSoFar')} count={outputs.length} className="mb-1" />
            <ul className="space-y-1">
              {outputs.slice(0, 6).map(({ frame, name, words }) => (
                <li key={frame.seq} data-testid={`replay-value-${String(frame.seq)}`} title={frame.label} className="truncate text-secondary-foreground">
                  <span className="text-muted-foreground">{`${name} · `}</span>
                  {words}
                </li>
              ))}
            </ul>
          </div>
          {subAgentRuns.length > 0 ? (
            <div data-testid="replay-sub-agents" className="md:col-span-3">
              <SectionHeading title={tr('replay.subAgents')} count={litSubAgents.length} className="mb-1" />
              {subAgentRuns.map((run) => {
                const failed = storedSubAgents.get(run.id)?.status === 'failed';
                const lights = litSubAgents.filter((l) => l.invocationId === run.id);
                if (!failed && lights.length === 0) return null;
                return (
                  <div key={run.id} data-testid={`replay-sub-lane-${run.id}`} className="mt-1.5">
                    <p className="text-muted-foreground">{agentNameOf(run)}</p>
                    {failed ? (
                      <p data-testid={`replay-sub-failed-${run.id}`} className="text-muted-foreground">{tr('replay.subFailed')}</p>
                    ) : (
                      <ul className="mt-0.5 space-y-0.5">
                        {lights.map(({ subRun, ended }) => (
                          <li
                            key={subRun.id}
                            data-testid={`replay-sub-${subRun.id}`}
                            data-state={ended ? (subRun.state ?? undefined) : 'working'}
                            className={`flex items-center gap-2 text-secondary-foreground ${subRun.depth > 1 ? 'pl-3' : ''}`}
                          >
                            <span aria-hidden="true" className={`size-2 shrink-0 rounded-full ${subAgentLightClass(subRun.state, ended)}`} />
                            <span className="truncate">{formatSubRunTitle(subRun)}</span>
                            <span className="shrink-0 text-muted-foreground">{ended ? formatSubRunState(subRun.state) : tr('board.light.working')}</span>
                          </li>
                        ))}
                      </ul>
                    )}
                  </div>
                );
              })}
            </div>
          ) : null}
          {stored.roundLines.length > 0 ? (
            <ol className="space-y-0.5 border-t border-border pt-2 text-muted-foreground md:col-span-3">
              {stored.roundLines.map((frame) => (
                // One line per round, and every such line has no stored event of its own (seq 0).
                <li key={frame.round} data-testid={`replay-round-line-${String(frame.round)}`} className="tabular-nums">
                  {`${tr('session.round', { round: frame.round })}${frame.label !== '' ? ` · ${frame.label}` : ''}${frame.round_summary != null ? ` · ${tr('replay.outputs', { n: frame.round_summary.outputs })}` : ''}`}
                </li>
              ))}
            </ol>
          ) : null}
          <p className="tabular-nums text-muted-foreground md:col-span-3">{tr('replay.storedEvents', { n: stored.shown, total: frames?.length ?? 0 })}</p>
        </section>
      ) : null}

      {/* Split panel */}
      <div className="grid grid-cols-1 gap-5 lg:grid-cols-12">
        {/* Left: Visual Session Graph mini-map */}
        <div {...part('graph-canvas')} className="relative min-h-[420px] overflow-hidden rounded-lg border border-border bg-canvas p-4 lg:col-span-8">
          <div {...part('hud')} className="absolute top-3 right-3 z-10 flex items-center gap-0.5 rounded-xl border border-border bg-popover/90 p-1 shadow-pop backdrop-blur-md">
            <button
              {...part('button', { variant: 'ghost', size: 'xs' })}
              type="button"
              onClick={() => {
                setZoomScale(1);
              }}
              className={HUD_BUTTON_CLASS}
            >
              <Icon name="maximize-2" className="size-3" />
              {tr('flowGraph.toolbar.fit')}
            </button>
            <span aria-hidden="true" className="mx-0.5 h-4 w-px bg-border" />
            <button
              {...part('button', { variant: 'ghost', size: 'icon-sm' })}
              type="button"
              aria-label={tr('graph.zoomOut')}
              onClick={() => {
                setZoomScale((z) => Math.max(0.7, Math.round((z - 0.1) * 10) / 10));
              }}
              className={HUD_ICON_BUTTON_CLASS}
            >
              <Icon name="minus" className="size-3" />
            </button>
            <span className="min-w-9 text-center text-2xs tabular-nums text-muted-foreground">
              {`${String(Math.round(zoomScale * 100))}%`}
            </span>
            <button
              {...part('button', { variant: 'ghost', size: 'icon-sm' })}
              type="button"
              aria-label={tr('graph.zoomIn')}
              onClick={() => {
                setZoomScale((z) => Math.min(1.4, Math.round((z + 0.1) * 10) / 10));
              }}
              className={HUD_ICON_BUTTON_CLASS}
            >
              <Icon name="plus" className="size-3" />
            </button>
          </div>

          <div
            style={{
              transform: `scale(${String(zoomScale)})`,
              transformOrigin: 'top left',
            }}
            className="flex flex-wrap items-center gap-3 pt-12"
          >
            <div {...part('node-card', { variant: 'standard', kind: 'start' })} className="flex h-8 w-14 items-center justify-center rounded-lg border border-border bg-card text-3xs text-muted-foreground shadow-card">
              <Icon name="play" className="mr-1 h-2.5 w-2.5" />
            </div>

            {snapshot.turns.map((entry, idx) => (
              <div key={entry.turn.id} className="flex items-center gap-2">
                <span className="h-px w-4 bg-border-strong" />
                <div
                  className={`min-w-[138px] rounded-lg border p-2.5 text-xs transition-opacity ${getReplayTurnBoxClass(entry.state)}`}
                >
                  <div className="flex items-center justify-between gap-2">
                    <span className="font-medium text-foreground">
                      {entry.turn.title}
                    </span>
                    {entry.state === 'done' ? (
                      <Icon name="check-circle-2" className="h-3 w-3 text-status-success" />
                    ) : entry.state === 'active' ? (
                      <span className="h-2 w-2 rounded-full bg-status-warning" />
                    ) : (
                      <span className="size-2 rounded-full bg-status-idle" />
                    )}
                  </div>

                  {entry.turn.human_gate ? (
                    <div {...part('chip')} className="mt-2 flex items-center gap-1.5 rounded-sm bg-secondary px-2 py-1 text-3xs text-muted-foreground">
                      <Icon name="user" className="h-3 w-3" />
                      <span>{tr('newSession.humanGate')}</span>
                    </div>
                  ) : (
                    <div className="mt-2 flex flex-wrap gap-1.5">
                      {entry.turn.agents.map((exec) => (
                        <div
                          {...part('chip')}
                          key={`${entry.turn.id}-${exec.agent_name}`}
                          onMouseEnter={() => {
                            setHoveredAgent(
                              `${exec.agent_name} · ${entry.turn.title}`,
                            );
                          }}
                          onMouseLeave={() => {
                            setHoveredAgent(null);
                          }}
                          className="flex items-center gap-1 rounded-sm bg-secondary px-1.5 py-1 text-3xs text-secondary-foreground"
                        >
                          <span
                            className={`h-1.5 w-1.5 rounded-full ${
                              entry.state === 'done'
                                ? 'bg-status-success'
                                : entry.state === 'active'
                                  ? 'bg-status-warning'
                                  : 'bg-status-idle'
                            }`}
                          />
                          <span>{exec.agent_name}</span>
                        </div>
                      ))}
                    </div>
                  )}
                  <ReplayFlowFrames flow={session.launch_snapshot?.flow} parentId={session.id} stepId={entry.turn.step_id} atMs={atMs} pipeline={nestedPipeline} />
                </div>
                {idx === snapshot.turns.length - 1 ? (
                  <>
                    <span className="h-px w-4 bg-border-strong" />
                    <div {...part('node-card', { variant: 'standard', kind: 'end' })} className="flex h-8 w-8 items-center justify-center rounded-lg border border-border bg-card text-muted-foreground shadow-card">
                      <Icon name="square" className="h-3 w-3" />
                    </div>
                  </>
                ) : null}
              </div>
            ))}
          </div>

          {hoveredAgent !== null ? (
            <div {...part('tooltip')} className="mt-4 inline-block rounded-md border border-border bg-popover px-2.5 py-1 text-2xs text-popover-foreground shadow-pop">
              {hoveredAgent}
            </div>
          ) : null}
        </div>

        {/* Right: Review runs + cards status feed */}
        <div className="space-y-4 lg:col-span-4">
          {/* The agents from the session's record, while no stored frames list them above. */}
          {stored === null ? (
            <div data-testid="replay-agents-record">
              <SectionHeading title={tr('replay.agents')} />
              <ul className="mt-1 space-y-1.5 text-xs">
                {snapshot.agents.length === 0 ? (
                  <li className="text-muted-foreground">
                    {tr('replay.noRuns')}
                  </li>
                ) : (
                  snapshot.agents.map((agent) => (
                    <li
                      key={agent.agentName}
                      className="flex items-center justify-between gap-2 text-foreground"
                    >
                      <span className="flex items-center gap-2">
                        <span
                          className={`h-2 w-2 rounded-full ${getReplayAgentDotClass(agent.status)}`}
                        />
                        <span>{agent.agentName}</span>
                      </span>
                      {agent.currentLabel !== null ? (
                        <span className="truncate text-3xs text-muted-foreground">
                          {agent.currentLabel}
                        </span>
                    ) : null}
                  </li>
                ))
              )}
            </ul>
          </div>
          ) : null}

          <div>
            <SectionHeading
              title={tr('replay.completedCards')}
              count={snapshot.cardsDoneCount}
              className="mb-1"
            />
            <div className="max-h-64 space-y-1.5 overflow-y-auto pr-1 text-2xs">
              {snapshot.completedCards.length === 0 ? (
                <p className="text-muted-foreground">
                  {tr('replay.noCompleted')}
                </p>
              ) : (
                snapshot.completedCards.map((card) => (
                  <div
                    key={card.id}
                    className="flex items-baseline gap-2 text-secondary-foreground"
                  >
                    <span className="shrink-0 font-mono whitespace-nowrap text-muted-foreground">
                      {card.code}
                    </span>
                    <span className="truncate">{card.title}</span>
                  </div>
                ))
              )}
            </div>
          </div>
        </div>
      </div>
    </div>
  );
}

export default ReplayView;
