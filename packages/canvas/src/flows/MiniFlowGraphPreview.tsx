import type { ReactElement } from 'react';
import type { FlowGraph, FlowId, FlowTurnDef } from '@prometheon/contracts';
import { part, useI18n } from '@prometheon/ui';
import { strokeProps, usePreviewGraphSkin } from './previewSkin';

export interface MiniFlowGraphPreviewProps {
  readonly flowId: FlowId;
  readonly graph: FlowGraph | null;
  readonly fallbackNodeCount?: number | undefined;
}

export function MiniFlowGraphPreview(
  props: MiniFlowGraphPreviewProps,
): ReactElement {
  const { flowId, graph, fallbackNodeCount = 3 } = props;
  const { t } = useI18n();
  const preview = usePreviewGraphSkin();
  const link = strokeProps(preview.link);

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
      {...part('well')}
      data-testid={`mini-graph-preview-${flowId}`}
      viewBox="0 0 320 68"
      height={68}
      role="img"
      aria-label={t('flows.preview', { id: flowId })}
      className="h-[68px] w-full rounded-md bg-muted/60"
    >

      {/* Left Start anchor */}
      <rect
        x="8"
        y="23"
        width="26"
        height="22"
        rx="5"
        fill="var(--card)"
        {...strokeProps(preview.anchor)}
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
        {...link}
      />

      {/* Turn / Node Segments */}
      {Array.from({ length: segmentCount }).map((_, index) => {
        const x = areaStartX + index * (boxWidth + gap);
        const turn = sortedTurns[index];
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
              fill="var(--card)"
              {...strokeProps(hasLoop ? preview.loopStep : preview.step)}
            />
            {turn !== undefined ? (
              <text
                x={String(x + 6)}
                y="25"
                fill="var(--muted-foreground)"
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
                {...strokeProps(preview.loop)}
              />
            ) : (
              <rect
                x={String(x + 6)}
                y="31"
                width={String(Math.max(8, boxWidth - 12))}
                height={turnNodesCount > 1 ? '14' : '10'}
                rx="3"
                fill="var(--secondary)"
              />
            )}

            {hasNext ? (
              <line
                x1={String(nextX)}
                y1="34"
                x2={String(nextX + gap)}
                y2="34"
                {...link}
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
          {...strokeProps(preview.talk)}
          opacity={preview.talkOpacity}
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
        {...link}
      />

      {/* Right End anchor */}
      <rect
        x="286"
        y="23"
        width="26"
        height="22"
        rx="5"
        fill="var(--card)"
        {...strokeProps(preview.anchor)}
      />
      <text
        x="299"
        y="37"
        textAnchor="middle"
        fill="var(--muted-foreground)"
        fontSize="10"
        fontFamily="var(--font-mono)"
      >
        □
      </text>
    </svg>
  );
}
