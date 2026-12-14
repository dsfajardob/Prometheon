import type { ReactElement } from 'react';
import type { FlowGraph, FlowId, FlowTurnDef } from '@prometheon/contracts';

export interface MiniFlowGraphPreviewProps {
  readonly flowId: FlowId;
  readonly graph: FlowGraph | null;
  readonly fallbackNodeCount?: number | undefined;
}

interface TonePalette {
  readonly stroke: string;
  readonly fill: string;
  readonly label: string;
}

const PREVIEW_TONES: readonly TonePalette[] = [
  {
    stroke: 'var(--border-strong)',
    fill: 'var(--card)',
    label: 'var(--muted-foreground)',
  },
  {
    stroke: 'var(--border-strong)',
    fill: 'var(--card)',
    label: 'var(--muted-foreground)',
  },
  {
    stroke: 'var(--status-success)',
    fill: 'var(--card)',
    label: 'var(--status-success)',
  },
  {
    stroke: 'var(--status-warning)',
    fill: 'var(--card)',
    label: 'var(--status-warning)',
  },
  {
    stroke: 'var(--border-strong)',
    fill: 'var(--card)',
    label: 'var(--muted-foreground)',
  },
];

function getTonePalette(index: number): TonePalette {
  const len = PREVIEW_TONES.length;
  const idx = ((index % len) + len) % len;
  return (
    PREVIEW_TONES[idx] ?? {
      stroke: 'var(--border-strong)',
      fill: 'var(--card)',
      label: 'var(--muted-foreground)',
    }
  );
}

export function MiniFlowGraphPreview(
  props: MiniFlowGraphPreviewProps,
): ReactElement {
  const { flowId, graph, fallbackNodeCount = 3 } = props;

  const sortedTurns: readonly FlowTurnDef[] =
    graph !== null && (graph.ui_meta?.turns.length ?? 0) > 0
      ? [...(graph.ui_meta?.turns ?? [])].sort(
          (a, b) => a.order_index - b.order_index,
        )
      : [];

  const loopTurnIds = new Set<string>();
  let hasUnassignedLoop = false;
  if (graph !== null) {
    for (const node of graph.nodes) {
      if ('LoopController' in node.kind) {
        const turnId = node.ui_meta?.turn_id;
        if (turnId !== undefined && turnId !== null && turnId.length > 0) {
          loopTurnIds.add(turnId);
        } else {
          hasUnassignedLoop = true;
        }
      }
    }
  }

  const hasConversationEdge =
    graph !== null &&
    graph.edges.some(
      (edge) => edge.kind === 'Forward' && edge.interaction === 'Conversation',
    );

  const segmentCount =
    sortedTurns.length > 0
      ? sortedTurns.length
      : Math.min(Math.max(fallbackNodeCount, 1), 4);

  const areaStartX = 42;
  const areaWidth = 236;
  const gap = segmentCount > 1 ? 6 : 0;
  const boxWidth = Math.max(
    18,
    (areaWidth - gap * (segmentCount - 1)) / segmentCount,
  );

  return (
    <svg
      data-testid={`mini-graph-preview-${flowId}`}
      viewBox="0 0 320 68"
      height={68}
      role="img"
      aria-label={`Mini graph preview for ${flowId}`}
      className="h-[68px] w-full rounded-lg border border-border bg-canvas"
    >
      <rect x="0" y="0" width="320" height="68" rx="6" fill="var(--canvas)" />

      {/* Left Start anchor */}
      <rect
        x="8"
        y="23"
        width="26"
        height="22"
        rx="5"
        fill="var(--card)"
        stroke="var(--border-strong)"
        strokeWidth="1"
      />
      <text
        x="21"
        y="37"
        textAnchor="middle"
        fill="var(--foreground)"
        fontSize="10"
        fontFamily="var(--font-mono)"
      >
        ▷
      </text>

      {/* Connector from Start to first box */}
      <line
        x1="34"
        y1="34"
        x2={String(areaStartX)}
        y2="34"
        stroke="var(--edge-default)"
        strokeWidth="1.2"
      />

      {/* Turn / Node Segments */}
      {Array.from({ length: segmentCount }).map((_, index) => {
        const x = areaStartX + index * (boxWidth + gap);
        const turn = sortedTurns[index];
        const palette = getTonePalette(index);
        const hasLoop =
          (turn !== undefined && loopTurnIds.has(turn.id)) ||
          (hasUnassignedLoop && index === Math.floor(segmentCount / 2));
        const turnNodesCount =
          turn !== undefined && graph !== null
            ? graph.nodes.filter((n) => n.ui_meta?.turn_id === turn.id).length
            : 1;

        const nextX = x + boxWidth;
        const hasNext = index < segmentCount - 1;

        return (
          <g key={turn !== undefined ? turn.id : `seg-${String(index)}`}>
            <rect
              x={String(x)}
              y="14"
              width={String(boxWidth)}
              height="40"
              rx="6"
              fill={palette.fill}
              stroke={palette.stroke}
              strokeWidth="1"
            />
            {turn !== undefined ? (
              <text
                x={String(x + 6)}
                y="25"
                fill={palette.label}
                fontSize="8"
                fontWeight="600"
                fontFamily="var(--font-sans)"
              >
                {String(turn.order_index)}
              </text>
            ) : null}

            {hasLoop ? (
              <rect
                x={String(x + 5)}
                y="28"
                width={String(Math.max(8, boxWidth - 10))}
                height="20"
                rx="3"
                fill="transparent"
                stroke="var(--status-warning)"
                strokeWidth="1"
                strokeDasharray="3 2"
              />
            ) : (
              <rect
                x={String(x + 6)}
                y="31"
                width={String(Math.max(8, boxWidth - 12))}
                height={turnNodesCount > 1 ? '14' : '10'}
                rx="3"
                fill="var(--secondary)"
                stroke="var(--border)"
                strokeWidth="0.9"
              />
            )}

            {hasNext ? (
              <line
                x1={String(nextX)}
                y1="34"
                x2={String(nextX + gap)}
                y2="34"
                stroke="var(--edge-default)"
                strokeWidth="1.2"
              />
            ) : null}
          </g>
        );
      })}

      {/* Optional subtle talk line arc */}
      {hasConversationEdge ? (
        <path
          d="M 88 58 Q 160 65 232 58"
          fill="none"
          stroke="var(--status-warning)"
          strokeWidth="1"
          strokeDasharray="2 3"
          opacity="0.7"
        />
      ) : null}

      {/* Connector from last box to End */}
      <line
        x1={String(
          areaStartX + segmentCount * boxWidth + (segmentCount - 1) * gap,
        )}
        y1="34"
        x2="286"
        y2="34"
        stroke="var(--edge-default)"
        strokeWidth="1.2"
      />

      {/* Right End anchor */}
      <rect
        x="286"
        y="23"
        width="26"
        height="22"
        rx="5"
        fill="var(--card)"
        stroke="var(--border-strong)"
        strokeWidth="1"
      />
      <text
        x="299"
        y="37"
        textAnchor="middle"
        fill="var(--status-success)"
        fontSize="10"
        fontFamily="var(--font-mono)"
      >
        □
      </text>
    </svg>
  );
}
