import { useEffect, useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import type { NodeRunStatus, ReplayFrame, SessionViewProps } from '@prometheon/contracts';
import { REPLAY_SPEEDS, advanceReplayClock, computeReplaySnapshot, replayRange, replayStateAt, useSessionStore } from '@prometheon/domain';
import type { ReplayAgentState, ReplayTurnState } from '@prometheon/domain';
import {
  CheckCircle2,
  Maximize2,
  Minus,
  Pause,
  Play,
  Plus,
  Square,
  User,
} from 'lucide-react';
import { Button, SectionHeading } from '@prometheon/ui';
import { ReplayFlowFrames } from './NestedFlowSteps';
import { useLiveNestedPipeline } from './useLiveNestedPipeline';
import { formatBoardColumnLabel, formatClockTime } from './sessionFormatters';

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

const HUD_BUTTON_CLASS =
  'inline-flex h-7 cursor-pointer items-center gap-1 rounded-md px-2 text-[11px] font-medium text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50';
const HUD_ICON_BUTTON_CLASS =
  'inline-flex size-7 cursor-pointer items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50';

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
  const [progressPercent, setProgressPercent] = useState<number>(100);
  const [isPlaying, setIsPlaying] = useState<boolean>(false);
  const [hoveredAgent, setHoveredAgent] = useState<string | null>(null);
  const [zoomScale, setZoomScale] = useState<number>(1);
  const [speed, setSpeed] = useState<number>(1);
  const frames = useReplayFrames(session.id);

  const snapshot = useMemo(
    () => computeReplaySnapshot(session, progressPercent / 100),
    [session, progressPercent],
  );
  // The clock runs over the stored frames when they are read, else over the session's record.
  const range = (frames === null ? null : replayRange(frames)) ?? { startMs: snapshot.sessionStartMs, endMs: snapshot.sessionEndMs };
  const rangeMs = Math.max(1, range.endMs - range.startMs);
  const atMs = range.startMs + (rangeMs * progressPercent) / 100;
  const stored = useMemo(() => (frames === null ? null : replayStateAt(frames, atMs)), [frames, atMs]);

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
  // The flows its flow steps ran, from the tree's one read, unfold under their turns on this clock.
  const nestedPipeline = useLiveNestedPipeline(session);

  return (
    <div
      data-testid="session-view-replay"
      className="mx-auto max-w-6xl space-y-4 px-6 pt-4 pb-12 text-foreground"
    >
      {/* Controls row */}
      <div
        className="flex items-center gap-4"
        title="The session as it went, from what was stored. Nothing runs again."
      >
        <Button
          variant="secondary"
          testId="replay-play-toggle"
          onClick={handleTogglePlay}
          className="shrink-0"
        >
          {isPlaying ? (
            <>
              <Pause />
              Pause
            </>
          ) : (
            <>
              <Play />
              Play
            </>
          )}
        </Button>

        <input
          type="range"
          min={0}
          max={100}
          step={1}
          aria-label="Session replay scrubber"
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

        <div role="group" aria-label="Replay speed" className="flex shrink-0 items-center gap-0.5 rounded-md bg-muted/50 p-0.5">
          {REPLAY_SPEEDS.map((s) => (
            <button
              key={s}
              type="button"
              data-testid={`replay-speed-${String(s)}`}
              aria-pressed={speed === s}
              onClick={() => { setSpeed(s); }}
              className={`h-6 rounded px-1.5 text-[11px] font-medium tabular-nums transition-colors ${speed === s ? 'bg-card text-foreground shadow-card' : 'text-muted-foreground hover:text-foreground'}`}
            >
              {`${String(s)}x`}
            </button>
          ))}
        </div>
      </div>

      {stored !== null ? (
        <section data-testid="replay-stored" aria-label="What was stored, played back" className="grid grid-cols-3 gap-4 rounded-lg border border-border bg-card p-3 text-[11px]">
          <div>
            <SectionHeading title="Nodes" count={stored.nodes.size} className="mb-1" />
            <ul className="space-y-1">
              {[...stored.nodes].map(([nodeId, status]) => (
                <li key={nodeId} data-testid={`replay-node-${nodeId}`} data-status={status} className="flex items-center gap-2 text-secondary-foreground">
                  <span aria-hidden="true" className={`size-2 shrink-0 rounded-full ${nodeLightClass(status)}`} />
                  <span className="truncate">{nodeId}</span>
                </li>
              ))}
            </ul>
          </div>
          <div>
            <SectionHeading title="Cards" count={stored.cards.size} className="mb-1" />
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
            <SectionHeading title="Values" count={stored.values.length} className="mb-1" />
            <ul className="space-y-1">
              {stored.values.slice(0, 6).map((frame) => (
                <li key={frame.seq} data-testid={`replay-value-${String(frame.seq)}`} className="truncate text-secondary-foreground">{frame.label}</li>
              ))}
            </ul>
          </div>
          {stored.roundLines.length > 0 ? (
            <ol className="col-span-3 space-y-0.5 border-t border-border pt-2 text-muted-foreground">
              {stored.roundLines.map((frame) => (
                // One line per round, and every such line has no stored event of its own (seq 0).
                <li key={frame.round} data-testid={`replay-round-line-${String(frame.round)}`} className="tabular-nums">
                  {`Round ${String(frame.round)}${frame.label !== '' ? ` · ${frame.label}` : ''}${frame.round_summary != null ? ` · ${String(frame.round_summary.outputs)} outputs` : ''}`}
                </li>
              ))}
            </ol>
          ) : null}
          <p className="col-span-3 tabular-nums text-muted-foreground">{`${String(stored.shown)} of ${String(frames?.length ?? 0)} stored events · nothing runs again`}</p>
        </section>
      ) : null}

      {/* Split panel */}
      <div className="grid grid-cols-12 gap-5">
        {/* Left: Visual Session Graph mini-map */}
        <div className="relative col-span-8 min-h-[420px] overflow-hidden rounded-lg border border-border bg-canvas p-4">
          <div className="absolute top-3 right-3 z-10 flex items-center gap-0.5 rounded-xl border border-border bg-popover/90 p-1 shadow-pop backdrop-blur-md">
            <button
              type="button"
              onClick={() => {
                setZoomScale(1);
              }}
              className={HUD_BUTTON_CLASS}
            >
              <Maximize2 className="size-3" />
              Fit
            </button>
            <span aria-hidden="true" className="mx-0.5 h-4 w-px bg-border" />
            <button
              type="button"
              aria-label="Zoom out replay map"
              onClick={() => {
                setZoomScale((z) => Math.max(0.7, Math.round((z - 0.1) * 10) / 10));
              }}
              className={HUD_ICON_BUTTON_CLASS}
            >
              <Minus className="size-3" />
            </button>
            <span className="min-w-9 text-center text-[11px] tabular-nums text-muted-foreground">
              {`${String(Math.round(zoomScale * 100))}%`}
            </span>
            <button
              type="button"
              aria-label="Zoom in replay map"
              onClick={() => {
                setZoomScale((z) => Math.min(1.4, Math.round((z + 0.1) * 10) / 10));
              }}
              className={HUD_ICON_BUTTON_CLASS}
            >
              <Plus className="size-3" />
            </button>
          </div>

          <div
            style={{
              transform: `scale(${String(zoomScale)})`,
              transformOrigin: 'top left',
            }}
            className="flex flex-wrap items-center gap-3 pt-12"
          >
            <div className="flex h-8 w-14 items-center justify-center rounded-lg border border-border bg-card text-[10px] text-muted-foreground shadow-card">
              <Play className="mr-1 h-2.5 w-2.5" />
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
                      <CheckCircle2 className="h-3 w-3 text-status-success" />
                    ) : entry.state === 'active' ? (
                      <span className="h-2 w-2 rounded-full bg-status-warning" />
                    ) : (
                      <span className="size-2 rounded-full bg-status-idle" />
                    )}
                  </div>

                  {entry.turn.human_gate ? (
                    <div className="mt-2 flex items-center gap-1.5 rounded-sm bg-secondary px-2 py-1 text-[10px] text-muted-foreground">
                      <User className="h-3 w-3" />
                      <span>Human gate</span>
                    </div>
                  ) : (
                    <div className="mt-2 flex flex-wrap gap-1.5">
                      {entry.turn.agents.map((exec) => (
                        <div
                          key={`${entry.turn.id}-${exec.agent_name}`}
                          onMouseEnter={() => {
                            setHoveredAgent(
                              `${exec.agent_name} · ${entry.turn.title}`,
                            );
                          }}
                          onMouseLeave={() => {
                            setHoveredAgent(null);
                          }}
                          className="flex items-center gap-1 rounded-sm bg-secondary px-1.5 py-1 text-[10px] text-secondary-foreground"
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
                    <div className="flex h-8 w-8 items-center justify-center rounded-lg border border-border bg-card text-muted-foreground shadow-card">
                      <Square className="h-3 w-3" />
                    </div>
                  </>
                ) : null}
              </div>
            ))}
          </div>

          {hoveredAgent !== null ? (
            <div className="mt-4 inline-block rounded-md border border-border bg-popover px-2.5 py-1 text-[11px] text-popover-foreground shadow-pop">
              {hoveredAgent}
            </div>
          ) : null}
        </div>

        {/* Right: Review runs + cards status feed */}
        <div className="col-span-4 space-y-4">
          <div>
            <SectionHeading title="Review runs" />
            <ul className="mt-1 space-y-1.5 text-xs">
              {snapshot.agents.length === 0 ? (
                <li className="text-muted-foreground">
                  No agent runs recorded yet.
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
                      <span className="truncate text-[10px] text-muted-foreground">
                        {agent.currentLabel}
                      </span>
                    ) : null}
                  </li>
                ))
              )}
            </ul>
          </div>

          <div>
            <SectionHeading
              title="Completed cards"
              count={snapshot.cardsDoneCount}
              className="mb-1"
            />
            <div className="max-h-64 space-y-1.5 overflow-y-auto pr-1 text-[11px]">
              {snapshot.completedCards.length === 0 ? (
                <p className="text-muted-foreground">
                  No cards completed at this point in the replay.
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
