import { useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import type {
  Session,
  SessionTimelineSpan,
  TimelineSpanKind,
  TurnId,
} from '@prometheon/contracts';
import { ZoomIn, ZoomOut } from 'lucide-react';
import { Button } from '@prometheon/ui';
import {
  formatDurationCompact,
  formatTimelineTick,
} from './sessionFormatters';

export interface TimelineViewProps {
  readonly session: Session;
  readonly onSelectTurn?: ((turnId: TurnId) => void) | undefined;
}

const ZOOM_LEVELS: readonly number[] = [0.5, 1, 2, 4];

const LEGEND_ITEMS: ReadonlyArray<{
  readonly kind: TimelineSpanKind;
  readonly label: string;
  readonly swatchClass: string;
}> = [
  {
    kind: 'Work',
    label: 'Work',
    swatchClass: 'bg-status-success/80',
  },
  {
    kind: 'QuestionAnswer',
    label: 'Answer to a question',
    swatchClass: 'bg-status-running/75',
  },
  {
    kind: 'Retry',
    label: 'A new try',
    swatchClass: 'bg-status-warning/75',
  },
  {
    kind: 'FallbackModel',
    label: 'On another model',
    swatchClass: 'bg-status-accent/75',
  },
  {
    kind: 'Stuck',
    label: 'Stuck',
    swatchClass: 'bg-status-error/80',
  },
  {
    kind: 'CodeNode',
    label: 'Code node',
    swatchClass: 'bg-status-idle/75',
  },
  {
    kind: 'GateWait',
    label: 'Gate, Wait between rounds, In line for a place',
    swatchClass: 'bg-border-strong',
  },
];

function getSpanBarClass(kind: TimelineSpanKind): string {
  switch (kind) {
    case 'Work':
      return 'bg-status-success/75 hover:bg-status-success/90';
    case 'QuestionAnswer':
      return 'bg-status-running/70 hover:bg-status-running/90';
    case 'Retry':
      return 'bg-status-warning/70 hover:bg-status-warning/90';
    case 'FallbackModel':
      return 'bg-status-accent/70 hover:bg-status-accent/90';
    case 'Stuck':
      return 'bg-status-error/75 hover:bg-status-error/95';
    case 'CodeNode':
      return 'bg-status-idle/75 hover:bg-status-idle/90';
    case 'GateWait':
      return 'bg-border-strong hover:bg-accent';
    default: {
      const unreachable: never = kind;
      return unreachable;
    }
  }
}

export function TimelineView(props: TimelineViewProps): ReactElement {
  const { session, onSelectTurn } = props;
  const [zoomIndex, setZoomIndex] = useState<number>(1);
  const [selectedSpan, setSelectedSpan] = useState<SessionTimelineSpan | null>(
    null,
  );

  const zoomFactor = ZOOM_LEVELS[zoomIndex] ?? 1;

  const { minMs, maxMs, agentNames, ticks } = useMemo(() => {
    let min = session.created_at_utc_ms;
    let max = Math.max(session.created_at_utc_ms + 60_000, session.updated_at_utc_ms);

    const seen = new Set<string>();
    const order: string[] = [];
    const registerAgent = (name: string): void => {
      if (!seen.has(name)) {
        seen.add(name);
        order.push(name);
      }
    };

    for (const span of session.timeline) {
      min = Math.min(min, span.start_utc_ms);
      max = Math.max(max, span.end_utc_ms);
      registerAgent(span.agent_name);
    }
    for (const turn of session.turns) {
      for (const exec of turn.agents) {
        registerAgent(exec.agent_name);
      }
    }

    const total = Math.max(60_000, max - min);
    const tickCount = 6;
    const computedTicks: number[] = [];
    for (let i = 0; i <= tickCount; i += 1) {
      computedTicks.push(Math.round(min + (total * i) / tickCount));
    }

    return {
      minMs: min,
      maxMs: min + total,
      agentNames: order,
      ticks: computedTicks,
    };
  }, [session]);

  const totalRangeMs = Math.max(1, maxMs - minMs);

  return (
    <div
      data-testid="session-view-timeline"
      className="mx-auto max-w-6xl space-y-5 px-6 pt-4 pb-12 text-foreground"
    >
      {/* Legend + Zoom */}
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div
          className="flex flex-wrap items-center gap-x-4 gap-y-1.5 text-[11px] text-muted-foreground"
          title="Time goes from left to right, an agent per line. Point at a bar to see what it was; click it to open its run."
        >
          {LEGEND_ITEMS.map((item) => (
            <div key={item.kind} className="flex items-center gap-1.5">
              <span
                className={`inline-block size-2 rounded-full ${item.swatchClass}`}
              />
              <span>{item.label}</span>
            </div>
          ))}
        </div>

        <div className="flex items-center gap-0.5">
          <Button
            variant="ghost"
            size="icon-sm"
            ariaLabel="Zoom out timeline"
            onClick={() => {
              setZoomIndex((idx) => Math.max(0, idx - 1));
            }}
            disabled={zoomIndex <= 0}
          >
            <ZoomOut />
          </Button>
          <span className="min-w-9 text-center text-xs tabular-nums text-muted-foreground">
            {String(zoomFactor)}x
          </span>
          <Button
            variant="ghost"
            size="icon-sm"
            ariaLabel="Zoom in timeline"
            onClick={() => {
              setZoomIndex((idx) => Math.min(ZOOM_LEVELS.length - 1, idx + 1));
            }}
            disabled={zoomIndex >= ZOOM_LEVELS.length - 1}
          >
            <ZoomIn />
          </Button>
        </div>
      </div>

      {/* Swimlanes */}
      <div className="overflow-x-auto">
        <div
          style={{ minWidth: `${String(Math.round(920 * zoomFactor))}px` }}
        >
          {/* Time axis */}
          <div className="grid grid-cols-12 px-1 py-2 text-[11px] text-muted-foreground">
            <div className="col-span-2 font-medium text-muted-foreground">
              Agent
            </div>
            <div className="col-span-10 flex justify-between tabular-nums">
              {ticks.map((tick, idx) => (
                <span key={`${String(tick)}-${String(idx)}`}>
                  {formatTimelineTick(tick)}
                </span>
              ))}
            </div>
          </div>

          {agentNames.length === 0 ? (
            <p className="border-t border-border px-1 py-4 text-[13px] text-muted-foreground">
              No timeline spans recorded for this session yet.
            </p>
          ) : (
            agentNames.map((agentName) => {
              const agentSpans = session.timeline.filter(
                (span) => span.agent_name === agentName,
              );
              return (
                <div
                  key={agentName}
                  className="grid grid-cols-12 items-center border-t border-border px-1 py-2"
                >
                  <div className="col-span-2 truncate pr-2 text-xs font-medium text-foreground">
                    {agentName}
                  </div>
                  <div className="relative col-span-10 h-6 rounded-sm bg-muted/50">
                    {agentSpans.map((span) => {
                      const leftPct = Math.max(
                        0,
                        Math.min(
                          98,
                          ((span.start_utc_ms - minMs) / totalRangeMs) * 100,
                        ),
                      );
                      const widthPct = Math.max(
                        1.5,
                        Math.min(
                          100 - leftPct,
                          ((span.end_utc_ms - span.start_utc_ms) / totalRangeMs) *
                            100,
                        ),
                      );
                      const isSelected = selectedSpan?.id === span.id;
                      return (
                        <button
                          key={span.id}
                          type="button"
                          data-testid={`timeline-span-${span.id}`}
                          title={`${span.agent_name}: ${span.label} (${formatDurationCompact(span.end_utc_ms - span.start_utc_ms)})`}
                          onClick={() => {
                            setSelectedSpan(span);
                          }}
                          style={{
                            left: `${leftPct.toFixed(2)}%`,
                            width: `${widthPct.toFixed(2)}%`,
                          }}
                          className={`absolute top-1 h-4 rounded-sm transition-[left,width,box-shadow,background-color] ${getSpanBarClass(span.kind)} ${isSelected ? 'ring-2 ring-ring' : ''}`}
                        />
                      );
                    })}
                  </div>
                </div>
              );
            })
          )}
        </div>
      </div>

      {/* Selected span inspector */}
      {selectedSpan !== null ? (
        <div className="flex items-center justify-between gap-4 rounded-md bg-muted/50 px-4 py-3 text-xs">
          <div>
            <div className="font-medium text-foreground">
              {selectedSpan.agent_name} &middot; {selectedSpan.label}
            </div>
            <div className="mt-0.5 text-[11px] tabular-nums text-muted-foreground">
              Kind: {selectedSpan.kind} &middot; Duration:{' '}
              {formatDurationCompact(
                selectedSpan.end_utc_ms - selectedSpan.start_utc_ms,
              )}
              {selectedSpan.card_code !== null &&
              selectedSpan.card_code !== undefined
                ? ` · Card ${selectedSpan.card_code}`
                : ''}
            </div>
          </div>
          {selectedSpan.turn_id !== null &&
          selectedSpan.turn_id !== undefined &&
          onSelectTurn !== undefined ? (
            <Button
              variant="secondary"
              size="sm"
              onClick={() => {
                if (
                  selectedSpan.turn_id !== null &&
                  selectedSpan.turn_id !== undefined
                ) {
                  onSelectTurn(selectedSpan.turn_id);
                }
              }}
            >
              Open turn
            </Button>
          ) : null}
        </div>
      ) : null}

      {/* Collapsible table */}
      <details className="text-xs">
        <summary className="cursor-pointer select-none text-xs font-medium text-muted-foreground transition-colors hover:text-foreground">
          As a table
        </summary>
        <div className="mt-3 overflow-x-auto">
          <table className="w-full border-collapse text-left text-[11px]">
            <thead>
              <tr className="text-muted-foreground">
                <th className="py-2 pr-3 font-medium">Agent</th>
                <th className="py-2 pr-3 font-medium">Kind</th>
                <th className="py-2 pr-3 font-medium">Label</th>
                <th className="py-2 pr-3 font-medium">Card</th>
                <th className="py-2 pr-3 font-medium">Start</th>
                <th className="py-2 text-right font-medium">Duration</th>
              </tr>
            </thead>
            <tbody className="text-secondary-foreground">
              {session.timeline.map((span) => (
                <tr key={span.id} className="border-t border-border">
                  <td className="py-1.5 pr-3 font-medium text-foreground">
                    {span.agent_name}
                  </td>
                  <td className="py-1.5 pr-3">{span.kind}</td>
                  <td className="py-1.5 pr-3">{span.label}</td>
                  <td className="py-1.5 pr-3 font-mono text-muted-foreground">
                    {span.card_code ?? '—'}
                  </td>
                  <td className="py-1.5 pr-3 tabular-nums text-muted-foreground">
                    {formatTimelineTick(span.start_utc_ms)}
                  </td>
                  <td className="py-1.5 text-right tabular-nums">
                    {formatDurationCompact(span.end_utc_ms - span.start_utc_ms)}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      </details>
    </div>
  );
}
