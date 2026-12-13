import { memo, useMemo, useState } from 'react';
import type { ComponentType, ReactElement } from 'react';
import type { Session, SessionTurn, TurnId } from '@prometheon/contracts';
import {
  Background,
  BackgroundVariant,
  Controls,
  Handle,
  MarkerType,
  Position,
  ReactFlow,
  ReactFlowProvider,
  useReactFlow,
} from '@xyflow/react';
import type { Edge, Node, NodeProps, NodeTypes } from '@xyflow/react';
import {
  CheckCircle2,
  Diamond,
  GitBranch,
  List as ListIcon,
  Maximize2,
  Network,
  Play,
  Plus,
  Repeat,
  Square,
  User,
} from 'lucide-react';
import {
  formatDurationCompact,
  formatTokensCompact,
  formatTurnOutputExpectation,
  formatTurnStatusLabel,
} from './sessionFormatters';

export interface SessionGraphViewProps {
  readonly session: Session;
  readonly selectedTurnId: TurnId | null;
  readonly onSelectTurn: (turnId: TurnId) => void;
  readonly onOpenTurnTab: (turnId: TurnId) => void;
  readonly onOpenAddTurn: () => void;
}

type ViewMode = 'graph' | 'list';
type HeatMode = 'none' | 'tokens' | 'duration';

export type GraphTerminalNodeData = {
  readonly terminalKind: 'start' | 'end';
};

export type GraphGateNodeData = {
  readonly label: string;
};

export type GraphTurnNodeData = {
  readonly turn: SessionTurn;
  readonly dimmed: boolean;
  readonly highlighted: boolean;
  readonly heatMode: HeatMode;
  readonly heatRatio: number;
  readonly showTalkLines: boolean;
  readonly onInspect: (turnId: TurnId) => void;
};

export type GraphTerminalFlowNode = Node<
  GraphTerminalNodeData,
  'graph-terminal'
>;
export type GraphGateFlowNode = Node<GraphGateNodeData, 'graph-gate'>;
export type GraphTurnFlowNode = Node<GraphTurnNodeData, 'graph-turn'>;

export type SessionGraphFlowNode =
  | GraphTerminalFlowNode
  | GraphGateFlowNode
  | GraphTurnFlowNode;

const PRO_OPTIONS = { hideAttribution: true } as const;

const GraphTerminalNode: ComponentType<NodeProps<GraphTerminalFlowNode>> =
  memo(function GraphTerminalNodeInner(
    props: NodeProps<GraphTerminalFlowNode>,
  ): ReactElement {
    const { data } = props;
    const isStart = data.terminalKind === 'start';
    return (
      <div className="relative flex items-center gap-1.5 rounded-xl border border-zinc-800 bg-[#121215] px-3 py-2 text-xs font-medium text-zinc-200 shadow">
        <Handle
          type="target"
          position={Position.Left}
          id="in"
          className="!h-2 !w-2 !border-zinc-700 !bg-zinc-600"
        />
        {isStart ? (
          <>
            <Play className="h-3 w-3 text-zinc-400" />
            <span>Start</span>
          </>
        ) : (
          <>
            <Square className="h-3 w-3 text-zinc-400" />
            <span>End</span>
          </>
        )}
        <Handle
          type="source"
          position={Position.Right}
          id="out"
          className="!h-2 !w-2 !border-zinc-700 !bg-zinc-600"
        />
      </div>
    );
  });

const GraphGateNode: ComponentType<NodeProps<GraphGateFlowNode>> = memo(
  function GraphGateNodeInner(
    props: NodeProps<GraphGateFlowNode>,
  ): ReactElement {
    const { data } = props;
    return (
      <div className="relative flex flex-col items-center">
        <Handle
          type="target"
          position={Position.Left}
          id="in"
          className="!h-2 !w-2 !border-zinc-700 !bg-zinc-600"
        />
        <div className="flex h-8 w-8 items-center justify-center rounded-lg border border-zinc-700/80 bg-[#121215] text-zinc-300">
          <Diamond className="h-3.5 w-3.5" />
        </div>
        <span className="mt-1 whitespace-nowrap text-[10px] text-zinc-400">
          {data.label}
        </span>
        <Handle
          type="source"
          position={Position.Right}
          id="out"
          className="!h-2 !w-2 !border-zinc-700 !bg-zinc-600"
        />
      </div>
    );
  },
);

function getTurnHeatBorder(
  turn: SessionTurn,
  heatMode: HeatMode,
  heatRatio: number,
  highlighted: boolean,
): string {
  if (highlighted) {
    return 'border-emerald-400/70 ring-1 ring-emerald-400/35 bg-[#121815]';
  }
  if (heatMode !== 'none' && heatRatio > 0.65) {
    return 'border-amber-500/60 bg-amber-500/[0.08]';
  }
  if (heatMode !== 'none' && heatRatio > 0.3) {
    return 'border-sky-500/50 bg-sky-500/[0.06]';
  }
  if (turn.status === 'Done') {
    return 'border-emerald-500/30 bg-[#111614]';
  }
  if (turn.status === 'WaitingForYou') {
    return 'border-amber-500/45 bg-[#171410]';
  }
  if (turn.status === 'Failed') {
    return 'border-rose-500/50 bg-[#191114]';
  }
  return 'border-zinc-800 bg-[#121215]';
}

const GraphTurnNode: ComponentType<NodeProps<GraphTurnFlowNode>> = memo(
  function GraphTurnNodeInner(
    props: NodeProps<GraphTurnFlowNode>,
  ): ReactElement {
    const { data } = props;
    const { turn, dimmed, highlighted, heatMode, heatRatio, showTalkLines } =
      data;
    const totalTokens = turn.tokens.input_tokens + turn.tokens.output_tokens;
    const doneAgents = turn.agents.filter((a) => a.status === 'Done').length;
    const hasLoop =
      turn.loop_label !== null &&
      turn.loop_label !== undefined &&
      turn.loop_label.trim().length > 0;

    return (
      <div
        role="button"
        tabIndex={0}
        data-testid={`graph-node-${turn.id}`}
        onClick={() => {
          data.onInspect(turn.id);
        }}
        onKeyDown={(e) => {
          if (e.key === 'Enter' || e.key === ' ') {
            e.preventDefault();
            data.onInspect(turn.id);
          }
        }}
        className={`relative min-w-[215px] max-w-[330px] cursor-pointer rounded-xl border p-3 text-left transition-opacity ${getTurnHeatBorder(turn, heatMode, heatRatio, highlighted)} ${dimmed ? 'opacity-40' : 'opacity-100'}`}
      >
        <Handle
          type="target"
          position={Position.Left}
          id="in"
          className="!h-2 !w-2 !border-zinc-700 !bg-zinc-500"
        />
        <Handle
          type="target"
          position={Position.Bottom}
          id="loop-in"
          className="!h-2 !w-2 !border-zinc-700 !bg-zinc-500"
        />

        <div className="flex items-center justify-between gap-2">
          <div className="flex items-center gap-1.5">
            {turn.status === 'Done' ? (
              <CheckCircle2 className="h-3.5 w-3.5 text-emerald-400" />
            ) : (
              <span className="h-2 w-2 rounded-full bg-zinc-500" />
            )}
            <span className="text-xs font-semibold text-zinc-100">
              {turn.title}
            </span>
          </div>
          <span className="text-[10px] text-zinc-400">
            {formatTurnStatusLabel(turn.status)}
          </span>
        </div>

        <div className="mt-1 text-[10px] text-zinc-400">
          {turn.agents.length > 0
            ? `${String(doneAgents)}/${String(turn.agents.length)}`
            : turn.output_spec.requirement}
          {turn.duration_ms > 0
            ? ` · ${formatDurationCompact(turn.duration_ms)}`
            : ''}
          {totalTokens > 0
            ? ` · ${formatTokensCompact(totalTokens)} tok`
            : ''}
        </div>

        {turn.human_gate ? (
          <div className="mt-2.5 flex items-center gap-2 rounded-lg border border-zinc-800 bg-[#0b0b0d] px-2.5 py-2 text-[11px] text-zinc-300">
            <User className="h-3.5 w-3.5 text-amber-400" />
            <span>You &middot; auto</span>
          </div>
        ) : hasLoop ? (
          <div className="mt-2.5 rounded-lg border border-dashed border-zinc-700/80 bg-[#0b0b0d]/90 p-2">
            <div className="mb-1.5 flex items-center gap-1 text-[10px] font-medium text-zinc-300">
              <Repeat className="h-3 w-3 text-zinc-400" />
              <span>{turn.loop_label}</span>
            </div>
            <div className="mb-1.5 flex items-center gap-1.5 rounded border border-zinc-800 bg-[#121215] px-2 py-1 text-[10px] text-zinc-300">
              <GitBranch className="h-3 w-3 text-zinc-400" />
              <span>Router</span>
            </div>
            <div className="grid grid-cols-2 gap-1.5">
              {turn.agents.map((exec) => (
                <div
                  key={exec.agent_name}
                  className="rounded border border-zinc-800 bg-[#121215] px-2 py-1.5 text-[10px]"
                >
                  <div className="flex items-center justify-between gap-1">
                    <span className="truncate font-medium text-zinc-200">
                      {exec.agent_name}
                    </span>
                    <span
                      className={`h-1.5 w-1.5 shrink-0 rounded-full ${
                        exec.status === 'Done'
                          ? 'bg-emerald-400'
                          : exec.status === 'WaitingForYou'
                            ? 'bg-amber-400'
                            : 'bg-zinc-600'
                      }`}
                    />
                  </div>
                  <div className="mt-0.5 truncate text-[9px] text-zinc-500">
                    {exec.model_label}
                  </div>
                  {showTalkLines && exec.consult_targets.length > 0 ? (
                    <div className="mt-1 truncate text-[9px] text-amber-400">
                      &rarr; {exec.consult_targets.join(', ')}
                    </div>
                  ) : null}
                </div>
              ))}
            </div>
          </div>
        ) : (
          <div className="mt-2.5 space-y-1.5">
            {turn.agents.map((exec) => (
              <div
                key={exec.agent_name}
                className="rounded-lg border border-zinc-800 bg-[#0b0b0d] px-2.5 py-1.5 text-[10px]"
              >
                <div className="flex items-center justify-between gap-2">
                  <span className="font-medium text-zinc-200">
                    {exec.agent_name}
                  </span>
                  <span
                    className={`h-1.5 w-1.5 rounded-full ${
                      exec.status === 'Done'
                        ? 'bg-emerald-400'
                        : exec.status === 'WaitingForYou'
                          ? 'bg-amber-400'
                          : 'bg-zinc-600'
                    }`}
                  />
                </div>
                <div className="mt-0.5 text-[9px] text-zinc-500">
                  {exec.model_label}
                  {exec.duration_ms > 0
                    ? ` · ${formatDurationCompact(exec.duration_ms)}`
                    : ''}
                </div>
                {showTalkLines && exec.consult_targets.length > 0 ? (
                  <div className="mt-0.5 text-[9px] text-amber-400">
                    consults {exec.consult_targets.join(', ')}
                  </div>
                ) : null}
              </div>
            ))}
          </div>
        )}

        <Handle
          type="source"
          position={Position.Right}
          id="out"
          className="!h-2 !w-2 !border-zinc-700 !bg-zinc-500"
        />
        <Handle
          type="source"
          position={Position.Bottom}
          id="loop-out"
          className="!h-2 !w-2 !border-zinc-700 !bg-zinc-500"
        />
      </div>
    );
  },
);

const GRAPH_NODE_TYPES: NodeTypes = {
  'graph-terminal': GraphTerminalNode,
  'graph-gate': GraphGateNode,
  'graph-turn': GraphTurnNode,
};

interface GraphTopology {
  readonly nodes: readonly SessionGraphFlowNode[];
  readonly edges: readonly Edge[];
}

function buildSessionGraphTopology(params: {
  readonly session: Session;
  readonly filterMode: 'ALL' | { readonly turnId: TurnId } | { readonly round: number };
  readonly selectedTurnId: TurnId | null;
  readonly heatMode: HeatMode;
  readonly showTalkLines: boolean;
  readonly onInspect: (turnId: TurnId) => void;
}): GraphTopology {
  const {
    session,
    filterMode,
    selectedTurnId,
    heatMode,
    showTalkLines,
    onInspect,
  } = params;

  const maxTokens = session.turns.reduce(
    (acc, t) => Math.max(acc, t.tokens.input_tokens + t.tokens.output_tokens),
    1,
  );
  const maxDuration = session.turns.reduce(
    (acc, t) => Math.max(acc, t.duration_ms),
    1,
  );

  const nodes: SessionGraphFlowNode[] = [];
  const edges: Edge[] = [];

  nodes.push({
    id: 'graph-start',
    type: 'graph-terminal',
    position: { x: 20, y: 120 },
    draggable: false,
    selectable: false,
    data: { terminalKind: 'start' },
  });

  let prevSourceId = 'graph-start';
  const turnsPerRow = 4;

  session.turns.forEach((turn, idx) => {
    const row = Math.floor(idx / turnsPerRow);
    const col = idx % turnsPerRow;
    const x = 140 + col * 360;
    const y = 40 + row * 280;

    const matchesFilter =
      filterMode === 'ALL' ||
      ('turnId' in filterMode && filterMode.turnId === turn.id) ||
      ('round' in filterMode && filterMode.round === turn.round);
    const highlighted =
      selectedTurnId === turn.id ||
      (filterMode !== 'ALL' && matchesFilter);

    const turnTokens = turn.tokens.input_tokens + turn.tokens.output_tokens;
    const heatRatio =
      heatMode === 'tokens'
        ? turnTokens / maxTokens
        : heatMode === 'duration'
          ? turn.duration_ms / maxDuration
          : 0;

    const turnNodeId = `graph-turn-${turn.id}`;
    nodes.push({
      id: turnNodeId,
      type: 'graph-turn',
      position: { x, y },
      draggable: false,
      selectable: true,
      data: {
        turn,
        dimmed: !matchesFilter,
        highlighted,
        heatMode,
        heatRatio,
        showTalkLines,
        onInspect,
      },
    });

    if (idx > 0 && idx % 2 === 0) {
      const gateId = `graph-gate-${String(idx)}`;
      nodes.push({
        id: gateId,
        type: 'graph-gate',
        position: { x: x - 95, y: y + 55 },
        draggable: false,
        selectable: false,
        data: { label: 'gate · auto' },
      });
      edges.push({
        id: `edge-${prevSourceId}-${gateId}`,
        source: prevSourceId,
        sourceHandle: 'out',
        target: gateId,
        targetHandle: 'in',
        style: { stroke: '#52525b', strokeWidth: 1.5 },
        markerEnd: {
          type: MarkerType.ArrowClosed,
          color: '#71717a',
          width: 14,
          height: 14,
        },
      });
      edges.push({
        id: `edge-${gateId}-${turnNodeId}`,
        source: gateId,
        sourceHandle: 'out',
        target: turnNodeId,
        targetHandle: 'in',
        style: { stroke: '#52525b', strokeWidth: 1.5 },
        markerEnd: {
          type: MarkerType.ArrowClosed,
          color: '#71717a',
          width: 14,
          height: 14,
        },
      });
    } else {
      edges.push({
        id: `edge-${prevSourceId}-${turnNodeId}`,
        source: prevSourceId,
        sourceHandle: 'out',
        target: turnNodeId,
        targetHandle: 'in',
        style: { stroke: '#52525b', strokeWidth: 1.5 },
        markerEnd: {
          type: MarkerType.ArrowClosed,
          color: '#71717a',
          width: 14,
          height: 14,
        },
      });
    }

    if (showTalkLines) {
      const hasConsults = turn.agents.some(
        (exec) => exec.consult_targets.length > 0,
      );
      if (hasConsults && idx + 1 < session.turns.length) {
        const nextTurn = session.turns[idx + 1];
        if (nextTurn !== undefined) {
          edges.push({
            id: `talk-${turn.id}-${nextTurn.id}`,
            source: turnNodeId,
            sourceHandle: 'out',
            target: `graph-turn-${nextTurn.id}`,
            targetHandle: 'in',
            className: 'graph-talk-line-edge',
            style: {
              stroke: '#f59e0b',
              strokeWidth: 1.25,
              strokeDasharray: '4 4',
            },
            data: { isTalkLine: true },
          });
        }
      }
    }

    prevSourceId = turnNodeId;
  });

  // Loop-back dashed edge if multi-round turns exist
  const loopTurns = session.turns.filter(
    (t) =>
      t.loop_label !== null &&
      t.loop_label !== undefined &&
      t.loop_label.trim().length > 0,
  );
  const firstLoop = loopTurns[0];
  const lastLoop = loopTurns[loopTurns.length - 1];
  if (
    firstLoop !== undefined &&
    lastLoop !== undefined &&
    firstLoop.id !== lastLoop.id
  ) {
    edges.push({
      id: `edge-loop-next-round`,
      type: 'smoothstep',
      source: `graph-turn-${lastLoop.id}`,
      sourceHandle: 'loop-out',
      target: `graph-turn-${firstLoop.id}`,
      targetHandle: 'loop-in',
      label: 'next round',
      labelStyle: { fill: '#a1a1aa', fontSize: 10 },
      labelBgStyle: { fill: '#0b0b0d', fillOpacity: 0.9 },
      style: {
        stroke: '#71717a',
        strokeWidth: 1.5,
        strokeDasharray: '5 5',
      },
      markerEnd: {
        type: MarkerType.ArrowClosed,
        color: '#71717a',
        width: 14,
        height: 14,
      },
    });
  }

  const endRow = Math.floor(Math.max(0, session.turns.length - 1) / turnsPerRow);
  const endCol = ((Math.max(1, session.turns.length) - 1) % turnsPerRow) + 1;
  nodes.push({
    id: 'graph-end',
    type: 'graph-terminal',
    position: { x: 140 + endCol * 360, y: 120 + endRow * 280 },
    draggable: false,
    selectable: false,
    data: { terminalKind: 'end' },
  });
  edges.push({
    id: `edge-${prevSourceId}-graph-end`,
    source: prevSourceId,
    sourceHandle: 'out',
    target: 'graph-end',
    targetHandle: 'in',
    style: { stroke: '#52525b', strokeWidth: 1.5 },
    markerEnd: {
      type: MarkerType.ArrowClosed,
      color: '#71717a',
      width: 14,
      height: 14,
    },
  });

  return { nodes, edges };
}

function SessionGraphCanvasInner(props: {
  readonly topology: GraphTopology;
  readonly followActive: boolean;
  readonly onToggleFollow: () => void;
}): ReactElement {
  const { topology, followActive, onToggleFollow } = props;
  const reactFlow = useReactFlow();

  const nodes = useMemo<SessionGraphFlowNode[]>(
    () => [...topology.nodes],
    [topology.nodes],
  );
  const edges = useMemo<Edge[]>(() => [...topology.edges], [topology.edges]);

  return (
    <div
      data-testid="session-graph-canvas"
      className="relative h-[470px] w-full overflow-hidden rounded-xl border border-zinc-800/90 bg-[#0b0b0d]"
    >
      <div className="absolute right-3 top-3 z-10 flex items-center gap-1.5">
        <button
          type="button"
          onClick={onToggleFollow}
          className={
            followActive
              ? 'rounded-lg border border-emerald-500/50 bg-emerald-500/15 px-2.5 py-1 text-[11px] font-medium text-emerald-200'
              : 'rounded-lg border border-zinc-800 bg-[#121215] px-2.5 py-1 text-[11px] text-zinc-300 hover:bg-zinc-900'
          }
        >
          Follow
        </button>
        <button
          type="button"
          onClick={() => {
            void reactFlow.fitView({ padding: 0.15 });
          }}
          className="inline-flex items-center gap-1 rounded-lg border border-zinc-800 bg-[#121215] px-2.5 py-1 text-[11px] text-zinc-300 hover:bg-zinc-900"
        >
          <Maximize2 className="h-3 w-3" />
          Fit
        </button>
      </div>

      <ReactFlow<SessionGraphFlowNode>
        nodes={nodes}
        edges={edges}
        nodeTypes={GRAPH_NODE_TYPES}
        nodesDraggable={false}
        nodesConnectable={false}
        elementsSelectable
        fitView
        colorMode="dark"
        proOptions={PRO_OPTIONS}
      >
        <Background
          variant={BackgroundVariant.Dots}
          gap={20}
          size={1}
          color="#1f1f24"
        />
        <Controls showInteractive={false} />
      </ReactFlow>
    </div>
  );
}

export function SessionGraphView(props: SessionGraphViewProps): ReactElement {
  const {
    session,
    selectedTurnId,
    onSelectTurn,
    onOpenTurnTab,
    onOpenAddTurn,
  } = props;

  const [filterMode, setFilterMode] = useState<
    'ALL' | { readonly turnId: TurnId } | { readonly round: number }
  >('ALL');
  const [viewMode, setViewMode] = useState<ViewMode>('graph');
  const [heatMode, setHeatMode] = useState<HeatMode>('none');
  const [showTalkLines, setShowTalkLines] = useState<boolean>(true);
  const [followActive, setFollowActive] = useState<boolean>(false);

  const distinctRounds = useMemo<readonly number[]>(() => {
    const set = new Set<number>();
    for (const turn of session.turns) {
      if (turn.round > 0) {
        set.add(turn.round);
      }
    }
    return Array.from(set).sort((a, b) => a - b);
  }, [session.turns]);

  const topology = useMemo(
    () =>
      buildSessionGraphTopology({
        session,
        filterMode,
        selectedTurnId,
        heatMode,
        showTalkLines,
        onInspect: onSelectTurn,
      }),
    [session, filterMode, selectedTurnId, heatMode, showTalkLines, onSelectTurn],
  );

  const inspectedTurn =
    session.turns.find((t) => t.id === selectedTurnId) ??
    session.turns[0] ??
    null;

  return (
    <div data-testid="session-view-graph" className="space-y-3 px-5 py-4">
      {/* Top toolbar */}
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex flex-wrap items-center gap-1.5">
          <button
            type="button"
            data-testid="graph-filter-all"
            onClick={() => {
              setFilterMode('ALL');
            }}
            className={
              filterMode === 'ALL'
                ? 'rounded-lg bg-zinc-100 px-2.5 py-1 text-xs font-semibold text-zinc-950'
                : 'rounded-lg border border-zinc-800 bg-[#121215] px-2.5 py-1 text-xs text-zinc-300 hover:bg-zinc-900'
            }
          >
            All turns
          </button>

          {session.turns.map((turn) => {
            const active =
              filterMode !== 'ALL' &&
              'turnId' in filterMode &&
              filterMode.turnId === turn.id;
            return (
              <button
                key={turn.id}
                type="button"
                data-testid={`graph-filter-turn-${turn.id}`}
                onClick={() => {
                  setFilterMode({ turnId: turn.id });
                  onSelectTurn(turn.id);
                }}
                className={
                  active
                    ? 'rounded-lg border border-zinc-500 bg-zinc-800 px-2.5 py-1 text-xs font-medium text-zinc-100'
                    : 'rounded-lg border border-zinc-800 bg-[#121215] px-2.5 py-1 text-xs text-zinc-400 hover:text-zinc-200'
                }
              >
                {turn.title}
              </button>
            );
          })}

          {distinctRounds.map((round) => {
            const active =
              filterMode !== 'ALL' &&
              'round' in filterMode &&
              filterMode.round === round;
            return (
              <button
                key={round}
                type="button"
                onClick={() => {
                  setFilterMode({ round });
                }}
                className={
                  active
                    ? 'rounded-lg border border-zinc-500 bg-zinc-800 px-2 py-1 text-xs font-medium text-zinc-100'
                    : 'rounded-lg border border-zinc-800 bg-[#121215] px-2 py-1 text-xs text-zinc-400 hover:text-zinc-200'
                }
              >
                R{String(round)}
              </button>
            );
          })}

          <button
            type="button"
            onClick={onOpenAddTurn}
            className="inline-flex items-center gap-1 rounded-lg border border-dashed border-zinc-700 bg-[#121215] px-2.5 py-1 text-xs text-zinc-300 hover:border-zinc-500 hover:text-zinc-100"
          >
            <Plus className="h-3 w-3" />
            Add turn
          </button>
        </div>

        <div className="flex flex-wrap items-center gap-2">
          <div className="inline-flex overflow-hidden rounded-lg border border-zinc-800 bg-[#121215]">
            <button
              type="button"
              onClick={() => {
                setViewMode('graph');
              }}
              className={
                viewMode === 'graph'
                  ? 'inline-flex items-center gap-1 bg-zinc-800 px-2.5 py-1 text-xs font-medium text-zinc-100'
                  : 'inline-flex items-center gap-1 px-2.5 py-1 text-xs text-zinc-400 hover:text-zinc-200'
              }
            >
              <Network className="h-3 w-3" />
              Graph
            </button>
            <button
              type="button"
              onClick={() => {
                setViewMode('list');
              }}
              className={
                viewMode === 'list'
                  ? 'inline-flex items-center gap-1 bg-zinc-800 px-2.5 py-1 text-xs font-medium text-zinc-100'
                  : 'inline-flex items-center gap-1 px-2.5 py-1 text-xs text-zinc-400 hover:text-zinc-200'
              }
            >
              <ListIcon className="h-3 w-3" />
              List
            </button>
          </div>

          <select
            aria-label="Graph heat overlay"
            value={heatMode}
            onChange={(e) => {
              const val = e.target.value;
              if (val === 'none' || val === 'tokens' || val === 'duration') {
                setHeatMode(val);
              }
            }}
            className="rounded-lg border border-zinc-800 bg-[#121215] px-2.5 py-1 text-xs text-zinc-200 focus:outline-none"
          >
            <option value="none">No heat</option>
            <option value="tokens">Token heat</option>
            <option value="duration">Duration heat</option>
          </select>

          <button
            type="button"
            data-testid="graph-toggle-talk-lines"
            onClick={() => {
              setShowTalkLines((prev) => !prev);
            }}
            className="rounded-lg border border-zinc-800 bg-[#121215] px-2.5 py-1 text-xs text-zinc-300 hover:bg-zinc-900"
          >
            {showTalkLines ? 'Hide talk lines' : 'Show talk lines'}
          </button>
        </div>
      </div>

      {/* Main Graph or List */}
      {viewMode === 'graph' ? (
        <ReactFlowProvider>
          <SessionGraphCanvasInner
            topology={topology}
            followActive={followActive}
            onToggleFollow={() => {
              setFollowActive((prev) => !prev);
            }}
          />
        </ReactFlowProvider>
      ) : (
        <div
          data-testid="session-graph-list"
          className="overflow-x-auto rounded-xl border border-zinc-800/90 bg-[#121215]"
        >
          <table className="w-full border-collapse text-left text-xs">
            <thead>
              <tr className="border-b border-zinc-800 text-[11px] text-zinc-400">
                <th className="px-4 py-2.5 font-medium">Turn</th>
                <th className="px-3 py-2.5 font-medium">Round</th>
                <th className="px-3 py-2.5 font-medium">Status</th>
                <th className="px-3 py-2.5 font-medium">Output expectation</th>
                <th className="px-3 py-2.5 font-medium">Agents</th>
                <th className="px-3 py-2.5 text-right font-medium">Duration</th>
                <th className="px-4 py-2.5 text-right font-medium">Tokens</th>
              </tr>
            </thead>
            <tbody className="divide-y divide-zinc-800/70">
              {session.turns.map((turn) => {
                const tok = turn.tokens.input_tokens + turn.tokens.output_tokens;
                return (
                  <tr
                    key={turn.id}
                    onClick={() => {
                      onSelectTurn(turn.id);
                    }}
                    className="cursor-pointer hover:bg-zinc-900/60"
                  >
                    <td className="px-4 py-2.5 font-medium text-zinc-100">
                      {turn.title}
                    </td>
                    <td className="px-3 py-2.5 text-zinc-400">
                      {String(turn.round)}
                    </td>
                    <td className="px-3 py-2.5 text-zinc-300">
                      {formatTurnStatusLabel(turn.status)}
                    </td>
                    <td className="px-3 py-2.5 text-zinc-400">
                      {formatTurnOutputExpectation(turn.output_spec)}
                    </td>
                    <td className="px-3 py-2.5 text-zinc-300">
                      {turn.agents.length > 0
                        ? turn.agents.map((a) => a.agent_name).join(', ')
                        : turn.human_gate
                          ? 'Human gate'
                          : '—'}
                    </td>
                    <td className="px-3 py-2.5 text-right text-zinc-300">
                      {turn.duration_ms > 0
                        ? formatDurationCompact(turn.duration_ms)
                        : '—'}
                    </td>
                    <td className="px-4 py-2.5 text-right font-mono text-zinc-300">
                      {tok > 0 ? formatTokensCompact(tok) : '—'}
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      )}

      {/* Selected turn inline inspector strip */}
      {inspectedTurn !== null ? (
        <div
          data-testid="graph-inspector-strip"
          className="flex flex-wrap items-center justify-between gap-4 rounded-xl border border-zinc-800/90 bg-[#121215] px-4 py-3 text-xs"
        >
          <div className="space-y-0.5">
            <div className="font-medium text-zinc-100">
              {inspectedTurn.title} &middot;{' '}
              <span className="text-zinc-400">
                {formatTurnStatusLabel(inspectedTurn.status)}
              </span>
            </div>
            <div className="text-[11px] text-zinc-400">
              {formatTurnOutputExpectation(inspectedTurn.output_spec)} &middot;{' '}
              {String(inspectedTurn.outputs.length)} recorded output
              {inspectedTurn.outputs.length === 1 ? '' : 's'} &middot;{' '}
              {String(inspectedTurn.agents.length)} agent
              {inspectedTurn.agents.length === 1 ? '' : 's'}
            </div>
          </div>
          <button
            type="button"
            onClick={() => {
              onOpenTurnTab(inspectedTurn.id);
            }}
            className="rounded-lg border border-zinc-700 bg-zinc-900 px-3 py-1.5 text-xs font-medium text-zinc-100 hover:bg-zinc-800"
          >
            Open in Turn tab
          </button>
        </div>
      ) : null}
    </div>
  );
}
