import { useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import type {
  Session,
  SessionTimelineSpan,
  TimelineSpanKind,
  TurnId,
} from '@prometheon/contracts';
import { ZoomIn, ZoomOut } from 'lucide-react';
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
  { kind: 'Work', label: 'Work', swatchClass: 'bg-emerald-500/80 border-emerald-400/70' },
  {
    kind: 'QuestionAnswer',
    label: 'Answer to a question',
    swatchClass: 'bg-sky-500/75 border-sky-400/70',
  },
  {
    kind: 'Retry',
    label: 'A new try',
    swatchClass: 'bg-amber-500/75 border-amber-400/70',
  },
  {
    kind: 'FallbackModel',
    label: 'On another model',
    swatchClass: 'bg-indigo-500/75 border-indigo-400/70',
  },
  { kind: 'Stuck', label: 'Stuck', swatchClass: 'bg-rose-500/80 border-rose-400/70' },
  {
    kind: 'CodeNode',
    label: 'Code node',
    swatchClass: 'bg-zinc-500/80 border-zinc-400/70',
  },
  {
    kind: 'GateWait',
    label: 'Gate, Wait between rounds, In line for a place',
    swatchClass: 'bg-zinc-700/70 border-zinc-500/70',
  },
];

function getSpanBarClass(kind: TimelineSpanKind): string {
  switch (kind) {
    case 'Work':
      return 'bg-emerald-500/70 border-emerald-400/80 hover:bg-emerald-500/90';
    case 'QuestionAnswer':
      return 'bg-sky-500/70 border-sky-400/80 hover:bg-sky-500/90';
    case 'Retry':
      return 'bg-amber-500/70 border-amber-400/80 hover:bg-amber-500/90';
    case 'FallbackModel':
      return 'bg-indigo-500/70 border-indigo-400/80 hover:bg-indigo-500/90';
    case 'Stuck':
      return 'bg-rose-500/75 border-rose-400/80 hover:bg-rose-500/95';
    case 'CodeNode':
      return 'bg-zinc-500/75 border-zinc-400/80 hover:bg-zinc-400/90';
    case 'GateWait':
      return 'bg-zinc-700/60 border-zinc-500/70 hover:bg-zinc-600/80';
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
      className="mx-auto max-w-6xl space-y-4 px-6 py-5"
    >
      {/* Subtitle + Zoom */}
      <div className="flex flex-wrap items-center justify-between gap-3">
        <p className="text-xs text-zinc-400">
          Time goes from left to right, an agent per line. Point at a thing to see what it was; a bar opens its run.
        </p>

        <div className="flex items-center gap-1.5">
          <button
            type="button"
            aria-label="Zoom out timeline"
            onClick={() => {
              setZoomIndex((idx) => Math.max(0, idx - 1));
            }}
            disabled={zoomIndex <= 0}
            className="rounded-lg border border-zinc-800 bg-[#121215] p-1.5 text-zinc-300 hover:bg-zinc-900 disabled:opacity-40"
          >
            <ZoomOut className="h-3.5 w-3.5" />
          </button>
          <span className="min-w-[36px] text-center font-mono text-xs text-zinc-300">
            {String(zoomFactor)}x
          </span>
          <button
            type="button"
            aria-label="Zoom in timeline"
            onClick={() => {
              setZoomIndex((idx) => Math.min(ZOOM_LEVELS.length - 1, idx + 1));
            }}
            disabled={zoomIndex >= ZOOM_LEVELS.length - 1}
            className="rounded-lg border border-zinc-800 bg-[#121215] p-1.5 text-zinc-300 hover:bg-zinc-900 disabled:opacity-40"
          >
            <ZoomIn className="h-3.5 w-3.5" />
          </button>
        </div>
      </div>

      {/* 7-item legend */}
      <div className="flex flex-wrap items-center gap-4 text-[11px] text-zinc-400">
        {LEGEND_ITEMS.map((item) => (
          <div key={item.kind} className="flex items-center gap-1.5">
            <span
              className={`inline-block h-2.5 w-5 rounded-full border ${item.swatchClass}`}
            />
            <span>{item.label}</span>
          </div>
        ))}
      </div>

      {/* Swimlanes */}
      <div className="overflow-x-auto rounded-xl border border-zinc-800/90 bg-[#0d0d10]">
        <div
          style={{ minWidth: `${String(Math.round(920 * zoomFactor))}px` }}
          className="divide-y divide-zinc-800/70"
        >
          {/* Time axis */}
          <div className="grid grid-cols-12 border-b border-zinc-800 bg-[#121215] px-4 py-2 text-[10px] text-zinc-500">
            <div className="col-span-2 font-medium text-zinc-400">Agent</div>
            <div className="col-span-10 flex justify-between font-mono">
              {ticks.map((tick, idx) => (
                <span key={`${String(tick)}-${String(idx)}`}>
                  {formatTimelineTick(tick)}
                </span>
              ))}
            </div>
          </div>

          {agentNames.length === 0 ? (
            <div className="px-6 py-8 text-center text-xs text-zinc-500">
              No timeline spans recorded for this session yet.
            </div>
          ) : (
            agentNames.map((agentName) => {
              const agentSpans = session.timeline.filter(
                (span) => span.agent_name === agentName,
              );
              return (
                <div
                  key={agentName}
                  className="grid grid-cols-12 items-center px-4 py-2.5"
                >
                  <div className="col-span-2 truncate pr-2 text-xs font-medium text-zinc-200">
                    {agentName}
                  </div>
                  <div className="relative col-span-10 h-6 rounded bg-[#0b0b0d]">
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
                          className={`absolute top-1 h-4 rounded border transition-all ${getSpanBarClass(span.kind)} ${isSelected ? 'ring-1 ring-white' : ''}`}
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
        <div className="flex items-center justify-between gap-4 rounded-xl border border-zinc-800 bg-[#121215] px-4 py-3 text-xs">
          <div>
            <div className="font-medium text-zinc-100">
              {selectedSpan.agent_name} &middot; {selectedSpan.label}
            </div>
            <div className="mt-0.5 text-[11px] text-zinc-400">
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
            <button
              type="button"
              onClick={() => {
                if (
                  selectedSpan.turn_id !== null &&
                  selectedSpan.turn_id !== undefined
                ) {
                  onSelectTurn(selectedSpan.turn_id);
                }
              }}
              className="rounded-lg border border-zinc-700 bg-zinc-900 px-3 py-1 text-xs font-medium text-zinc-200 hover:bg-zinc-800"
            >
              Open turn
            </button>
          ) : null}
        </div>
      ) : null}

      {/* Collapsible table */}
      <details className="rounded-xl border border-zinc-800/80 bg-[#121215] px-4 py-2.5 text-xs">
        <summary className="cursor-pointer select-none font-medium text-zinc-300 hover:text-zinc-100">
          As a table
        </summary>
        <div className="mt-3 overflow-x-auto">
          <table className="w-full border-collapse text-left text-[11px]">
            <thead>
              <tr className="border-b border-zinc-800 text-zinc-400">
                <th className="py-2 pr-3 font-medium">Agent</th>
                <th className="py-2 pr-3 font-medium">Kind</th>
                <th className="py-2 pr-3 font-medium">Label</th>
                <th className="py-2 pr-3 font-medium">Card</th>
                <th className="py-2 pr-3 font-medium">Start</th>
                <th className="py-2 text-right font-medium">Duration</th>
              </tr>
            </thead>
            <tbody className="divide-y divide-zinc-800/60 text-zinc-300">
              {session.timeline.map((span) => (
                <tr key={span.id}>
                  <td className="py-1.5 pr-3 font-medium text-zinc-100">
                    {span.agent_name}
                  </td>
                  <td className="py-1.5 pr-3">{span.kind}</td>
                  <td className="py-1.5 pr-3">{span.label}</td>
                  <td className="py-1.5 pr-3 font-mono text-zinc-400">
                    {span.card_code ?? '—'}
                  </td>
                  <td className="py-1.5 pr-3 font-mono text-zinc-400">
                    {formatTimelineTick(span.start_utc_ms)}
                  </td>
                  <td className="py-1.5 text-right">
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
