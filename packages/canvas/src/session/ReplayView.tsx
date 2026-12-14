import { useEffect, useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import type { Session } from '@prometheon/contracts';
import { computeReplaySnapshot } from '@prometheon/domain';
import type { ReplayAgentState, ReplayTurnState } from '@prometheon/domain';
import {
  CheckCircle2,
  Maximize2,
  Pause,
  Play,
  Square,
  User,
} from 'lucide-react';
import { formatClockTime } from './sessionFormatters';

export interface ReplayViewProps {
  readonly session: Session;
}

function getReplayTurnBoxClass(state: ReplayTurnState): string {
  switch (state) {
    case 'done':
      return 'border-status-success/45 bg-status-success/8';
    case 'active':
      return 'border-status-warning/50 bg-status-warning/10';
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

export function ReplayView(props: ReplayViewProps): ReactElement {
  const { session } = props;
  const [progressPercent, setProgressPercent] = useState<number>(100);
  const [isPlaying, setIsPlaying] = useState<boolean>(false);
  const [hoveredAgent, setHoveredAgent] = useState<string | null>(null);
  const [zoomScale, setZoomScale] = useState<number>(1);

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
        return Math.min(100, prev + 2);
      });
    }, 150);
    return () => {
      window.clearInterval(timer);
    };
  }, [isPlaying]);

  const snapshot = useMemo(
    () => computeReplaySnapshot(session, progressPercent / 100),
    [session, progressPercent],
  );

  const handleTogglePlay = (): void => {
    if (!isPlaying && progressPercent >= 100) {
      setProgressPercent(0);
    }
    setIsPlaying((prev) => !prev);
  };

  return (
    <div
      data-testid="session-view-replay"
      className="mx-auto max-w-6xl space-y-4 px-6 py-5 text-foreground"
    >
      <p className="text-xs text-muted-foreground">
        The session as it went, from what was stored. Nothing runs again.
      </p>

      {/* Controls row */}
      <div className="flex items-center gap-4">
        <button
          type="button"
          data-testid="replay-play-toggle"
          onClick={handleTogglePlay}
          className="inline-flex shrink-0 items-center gap-1.5 rounded-lg border border-border bg-card px-3 py-1.5 text-xs font-medium text-card-foreground shadow-2xs hover:border-border-strong hover:bg-accent"
        >
          {isPlaying ? (
            <>
              <Pause className="h-3.5 w-3.5" />
              Pause
            </>
          ) : (
            <>
              <Play className="h-3.5 w-3.5" />
              Play
            </>
          )}
        </button>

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
          className="shrink-0 font-mono text-xs tabular-nums text-secondary-foreground"
        >
          {formatClockTime(snapshot.currentTimestampMs)}
        </span>
      </div>

      {/* Split panel */}
      <div className="grid grid-cols-12 gap-5">
        {/* Left: Visual Session Graph mini-map */}
        <div className="relative col-span-8 min-h-[420px] overflow-hidden rounded-xl border border-border bg-canvas p-4">
          <div className="absolute right-3 top-3 z-10 flex items-center gap-1.5">
            <button
              type="button"
              onClick={() => {
                setZoomScale(1);
              }}
              className="inline-flex items-center gap-1 rounded-md border border-border bg-popover px-2 py-1 text-[11px] text-popover-foreground shadow-2xs hover:bg-accent"
            >
              <Maximize2 className="h-3 w-3" />
              Fit
            </button>
          </div>

          <div
            style={{
              transform: `scale(${String(zoomScale)})`,
              transformOrigin: 'top left',
            }}
            className="flex flex-wrap items-center gap-3 pt-4"
          >
            <div className="flex h-8 w-14 items-center justify-center rounded-lg border border-border bg-card text-[10px] text-muted-foreground shadow-2xs">
              <Play className="mr-1 h-2.5 w-2.5" />
            </div>

            {snapshot.turns.map((entry, idx) => (
              <div key={entry.turn.id} className="flex items-center gap-2">
                <span className="h-px w-4 bg-border-strong" />
                <div
                  className={`min-w-[138px] rounded-xl border p-2.5 text-xs shadow-2xs transition-opacity ${getReplayTurnBoxClass(entry.state)}`}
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
                      <span className="h-2 w-2 rounded-full border border-border-strong" />
                    )}
                  </div>

                  {entry.turn.human_gate ? (
                    <div className="mt-2 flex items-center gap-1.5 rounded border border-border bg-muted px-2 py-1 text-[10px] text-muted-foreground">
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
                          className="flex items-center gap-1 rounded border border-border bg-muted px-1.5 py-1 text-[10px] text-secondary-foreground"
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
                </div>
                {idx === snapshot.turns.length - 1 ? (
                  <>
                    <span className="h-px w-4 bg-border-strong" />
                    <div className="flex h-8 w-8 items-center justify-center rounded-lg border border-border bg-card text-muted-foreground shadow-2xs">
                      <Square className="h-3 w-3" />
                    </div>
                  </>
                ) : null}
              </div>
            ))}
          </div>

          {hoveredAgent !== null ? (
            <div className="mt-4 inline-block rounded-lg border border-border bg-popover px-2.5 py-1 text-[11px] text-popover-foreground shadow">
              {hoveredAgent}
            </div>
          ) : null}

          <div className="absolute bottom-3 left-3 flex flex-col overflow-hidden rounded-lg border border-border bg-popover shadow-2xs">
            <button
              type="button"
              aria-label="Zoom in replay map"
              onClick={() => {
                setZoomScale((z) => Math.min(1.4, Math.round((z + 0.1) * 10) / 10));
              }}
              className="border-b border-border px-2.5 py-1 text-xs text-popover-foreground hover:bg-accent"
            >
              +
            </button>
            <button
              type="button"
              aria-label="Zoom out replay map"
              onClick={() => {
                setZoomScale((z) => Math.max(0.7, Math.round((z - 0.1) * 10) / 10));
              }}
              className="px-2.5 py-1 text-xs text-popover-foreground hover:bg-accent"
            >
              -
            </button>
          </div>
        </div>

        {/* Right: Review runs + cards status feed */}
        <div className="col-span-4 space-y-4">
          <div>
            <h3 className="text-xs font-medium text-secondary-foreground">
              Review runs
            </h3>
            <ul className="mt-2 space-y-1.5 text-xs">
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

          <div className="border-t border-border pt-3">
            <div className="mb-2 text-[11px] font-medium tabular-nums text-muted-foreground">
              Completed cards ({String(snapshot.cardsDoneCount)})
            </div>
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
                    <span className="font-mono text-muted-foreground">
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
