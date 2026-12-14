import { memo, useCallback, useEffect, useMemo, useState } from 'react';
import type { CSSProperties, ComponentType, ReactElement } from 'react';
import type {
  AgentProfile,
  Session,
  SessionTurn,
  TurnAgentExecution,
  TurnId,
  TurnStatus,
} from '@prometheon/contracts';
import {
  defaultDefinitionRegistry,
  useAgentRosterStore,
} from '@prometheon/domain';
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
import type {
  Edge,
  Node,
  NodeChange,
  NodeProps,
  NodeTypes,
} from '@xyflow/react';
import {
  ArrowRight,
  CheckCircle2,
  Clock,
  Cpu,
  Diamond,
  List as ListIcon,
  Maximize2,
  MessageSquare,
  Network,
  Play,
  Plus,
  Repeat,
  RotateCcw,
  Square,
  User,
} from 'lucide-react';
import {
  formatDurationCompact,
  formatTokensCompact,
  formatTokensInteger,
  formatTurnOutputExpectation,
  formatTurnStatusLabel,
} from './sessionFormatters';
import type { FitViewOptions } from '@xyflow/react';

export interface SessionGraphViewProps {
  readonly session: Session;
  readonly selectedTurnId: TurnId | null;
  readonly onSelectTurn: (turnId: TurnId) => void;
  readonly onOpenTurnTab: (turnId: TurnId) => void;
  readonly onOpenAddTurn: () => void;
}

type ViewMode = 'graph' | 'list';
export type HeatMode = 'none' | 'tokens' | 'duration';
export type GraphFilterMode =
  | 'ALL'
  | { readonly turnId: TurnId }
  | { readonly round: number };

export interface NodePosition {
  readonly x: number;
  readonly y: number;
}

type FocusTarget =
  | { readonly kind: 'all'; readonly seq: number }
  | { readonly kind: 'turn'; readonly turnId: TurnId; readonly seq: number }
  | { readonly kind: 'round'; readonly round: number; readonly seq: number };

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
  readonly selectedAgentKey: string | null;
  readonly globalSelectedAgentKey?: string | null | undefined;
  readonly globalSelectedAgentName?: string | null | undefined;
  readonly verdictAgentKeys?: readonly string[] | undefined;
  readonly onInspect: (turnId: TurnId) => void;
  readonly onInspectAgent: (turnId: TurnId, agentKey: string) => void;
  readonly onJumpToConsultTarget?:
    | ((fromTurnId: TurnId, targetName: string) => void)
    | undefined;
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

export interface GraphTopology {
  readonly nodes: readonly SessionGraphFlowNode[];
  readonly edges: readonly Edge[];
}

export const GRAPH_TURN_CARD_WIDTH = 336;
export const GRAPH_COLUMN_SPACING = 486;
export const GRAPH_ROW_SPACING = 430;
export const GRAPH_ORIGIN_X = 160;
export const GRAPH_ORIGIN_Y = 48;
export const GRAPH_FIT_MIN_ZOOM = 0.3;
export const GRAPH_FIT_MAX_ZOOM = 1.2;
export const GRAPH_FIT_PADDING = 0.1;

const GRAPH_FIT_VIEW_OPTIONS: FitViewOptions = {
  padding: GRAPH_FIT_PADDING,
  minZoom: GRAPH_FIT_MIN_ZOOM,
  maxZoom: GRAPH_FIT_MAX_ZOOM,
};

const TURNS_PER_ROW = 4;
const PRO_OPTIONS = { hideAttribution: true } as const;
const TRANSPARENT_NODE_STYLE: CSSProperties = {
  background: 'transparent',
  border: 'none',
  padding: 0,
};

export interface AgentParticipationSummary {
  readonly turnIdsByAgentKey: ReadonlyMap<string, ReadonlySet<TurnId>>;
  readonly turnIdsByAgentName: ReadonlyMap<string, ReadonlySet<TurnId>>;
}

export function resolveTurnAgentKey(exec: TurnAgentExecution): string {
  return exec.agent_id ?? exec.agent_name;
}

export function computeAgentTurnParticipation(
  turns: readonly SessionTurn[],
): AgentParticipationSummary {
  const byKey = new Map<string, Set<TurnId>>();
  const byName = new Map<string, Set<TurnId>>();
  const namesByKey = new Map<string, Set<string>>();
  const keysByName = new Map<string, Set<string>>();

  const addTurnToMap = (
    map: Map<string, Set<TurnId>>,
    id: string,
    turnId: TurnId,
  ): void => {
    const existing = map.get(id);
    if (existing !== undefined) {
      existing.add(turnId);
    } else {
      map.set(id, new Set([turnId]));
    }
  };

  for (const turn of turns) {
    for (const exec of turn.agents) {
      const key = resolveTurnAgentKey(exec);
      const name = exec.agent_name.trim();
      addTurnToMap(byKey, key, turn.id);
      if (name.length > 0) {
        addTurnToMap(byName, name, turn.id);
        const linkedNames = namesByKey.get(key) ?? new Set<string>();
        linkedNames.add(name);
        namesByKey.set(key, linkedNames);
        const linkedKeys = keysByName.get(name) ?? new Set<string>();
        linkedKeys.add(key);
        keysByName.set(name, linkedKeys);
      }
      for (const rawTarget of exec.consult_targets) {
        const target = rawTarget.trim();
        if (target.length > 0) {
          addTurnToMap(byName, target, turn.id);
        }
      }
    }
  }

  const mergedByKey = new Map<string, Set<TurnId>>();
  for (const [key, turnSet] of byKey.entries()) {
    const combined = new Set<TurnId>(turnSet);
    const linkedNames = namesByKey.get(key);
    if (linkedNames !== undefined) {
      for (const name of linkedNames) {
        const nameTurns = byName.get(name);
        if (nameTurns !== undefined) {
          for (const id of nameTurns) {
            combined.add(id);
          }
        }
      }
    }
    mergedByKey.set(key, combined);
  }

  const mergedByName = new Map<string, Set<TurnId>>();
  for (const [name, turnSet] of byName.entries()) {
    const combined = new Set<TurnId>(turnSet);
    const linkedKeys = keysByName.get(name);
    if (linkedKeys !== undefined) {
      for (const key of linkedKeys) {
        const keyTurns = mergedByKey.get(key);
        if (keyTurns !== undefined) {
          for (const id of keyTurns) {
            combined.add(id);
          }
        }
      }
    }
    mergedByName.set(name, combined);
  }

  return {
    turnIdsByAgentKey: mergedByKey,
    turnIdsByAgentName: mergedByName,
  };
}

export function resolveAgentTurnCount(
  summary: AgentParticipationSummary,
  exec: TurnAgentExecution,
): number {
  const key = resolveTurnAgentKey(exec);
  const name = exec.agent_name.trim();
  const combined = new Set<TurnId>();
  const keyTurns = summary.turnIdsByAgentKey.get(key);
  if (keyTurns !== undefined) {
    for (const id of keyTurns) {
      combined.add(id);
    }
  }
  if (name.length > 0) {
    const nameTurns = summary.turnIdsByAgentName.get(name);
    if (nameTurns !== undefined) {
      for (const id of nameTurns) {
        combined.add(id);
      }
    }
  }
  return combined.size;
}

function getAgentStatusDotClass(status: TurnStatus): string {
  switch (status) {
    case 'Done':
      return 'bg-emerald-400';
    case 'Running':
      return 'bg-sky-400';
    case 'WaitingForYou':
      return 'bg-amber-400';
    case 'Failed':
      return 'bg-rose-400';
    case 'Pending':
    case 'Skipped':
      return 'bg-zinc-600';
    default: {
      const unreachable: never = status;
      return unreachable;
    }
  }
}

function getTurnStatusBadgeClass(status: TurnStatus): string {
  switch (status) {
    case 'Done':
      return 'border-emerald-500/35 bg-emerald-500/10 text-emerald-300';
    case 'Running':
      return 'border-sky-500/40 bg-sky-500/10 text-sky-300';
    case 'WaitingForYou':
      return 'border-amber-500/40 bg-amber-500/10 text-amber-300';
    case 'Failed':
      return 'border-rose-500/40 bg-rose-500/10 text-rose-300';
    case 'Pending':
    case 'Skipped':
      return 'border-zinc-700 bg-zinc-900 text-zinc-400';
    default: {
      const unreachable: never = status;
      return unreachable;
    }
  }
}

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
      <div className="relative flex w-16 flex-col items-center">
        <Handle
          type="target"
          position={Position.Left}
          id="in"
          className="!h-2 !w-2 !border-zinc-700 !bg-zinc-600"
        />
        <div className="flex h-8 w-8 items-center justify-center rounded-lg border border-zinc-700/80 bg-[#131418] text-zinc-300 shadow">
          <Diamond className="h-3.5 w-3.5" />
        </div>
        <span className="mt-1 whitespace-nowrap text-center text-[10px] text-zinc-400">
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
    return 'border-zinc-400 ring-1 ring-zinc-400/25 bg-[#16171c]';
  }
  if (heatMode !== 'none' && heatRatio > 0.65) {
    return 'border-amber-500/60 bg-amber-500/[0.08]';
  }
  if (heatMode !== 'none' && heatRatio > 0.3) {
    return 'border-sky-500/50 bg-sky-500/[0.06]';
  }
  switch (turn.status) {
    case 'Done':
      return 'border-emerald-500/25 bg-[#121614]';
    case 'Running':
      return 'border-sky-500/40 bg-[#111519]';
    case 'WaitingForYou':
      return 'border-amber-500/35 bg-[#161411]';
    case 'Failed':
      return 'border-rose-500/45 bg-[#181214]';
    case 'Pending':
    case 'Skipped':
      return 'border-zinc-800/90 bg-[#131418]';
    default: {
      const unreachable: never = turn.status;
      return unreachable;
    }
  }
}

function renderAgentStatusIndicator(status: TurnStatus): ReactElement {
  if (status === 'Done') {
    return <CheckCircle2 className="h-3 w-3 shrink-0 text-emerald-400" />;
  }
  return (
    <span
      className={`h-1.5 w-1.5 shrink-0 rounded-full ${getAgentStatusDotClass(status)}`}
    />
  );
}

interface AgentProfileIndex {
  readonly byId: ReadonlyMap<string, AgentProfile>;
  readonly byNameLower: ReadonlyMap<string, AgentProfile>;
}

function buildAgentProfileIndex(
  rosterAgents: readonly AgentProfile[],
  registryAgents: readonly AgentProfile[],
): AgentProfileIndex {
  const byId = new Map<string, AgentProfile>();
  const byNameLower = new Map<string, AgentProfile>();

  // Roster entries take precedence over built-in registry defaults when customized at runtime.
  for (const profile of [...rosterAgents, ...registryAgents]) {
    if (!byId.has(profile.id)) {
      byId.set(profile.id, profile);
    }
    const nameKey = profile.name.trim().toLowerCase();
    if (nameKey.length > 0 && !byNameLower.has(nameKey)) {
      byNameLower.set(nameKey, profile);
    }
  }
  return { byId, byNameLower };
}

function resolveAgentProfileForExec(
  exec: TurnAgentExecution,
  index: AgentProfileIndex,
): AgentProfile | undefined {
  if (exec.agent_id !== undefined && exec.agent_id !== null) {
    return index.byId.get(exec.agent_id);
  }
  const nameKey = exec.agent_name.trim().toLowerCase();
  return nameKey.length > 0 ? index.byNameLower.get(nameKey) : undefined;
}

function isVerifierAgent(
  exec: TurnAgentExecution,
  index: AgentProfileIndex,
): boolean {
  const profile = resolveAgentProfileForExec(exec, index);
  return profile !== undefined && profile.output_contract.kind === 'verdict';
}

function partitionLoopStageAgents(
  agents: readonly TurnAgentExecution[],
  verdictAgentKeys?: readonly string[],
): {
  readonly workers: readonly TurnAgentExecution[];
  readonly verifiers: readonly TurnAgentExecution[];
} {
  if (agents.length < 2) {
    return { workers: agents, verifiers: [] };
  }
  let verifierKeySet: ReadonlySet<string>;
  if (verdictAgentKeys !== undefined) {
    verifierKeySet = new Set(verdictAgentKeys);
  } else {
    const index = buildAgentProfileIndex(
      useAgentRosterStore.getState().agents,
      defaultDefinitionRegistry.listAgents(),
    );
    verifierKeySet = new Set(
      agents
        .filter((exec) => isVerifierAgent(exec, index))
        .map((exec) => resolveTurnAgentKey(exec)),
    );
  }
  const verifiers = agents.filter((exec) =>
    verifierKeySet.has(resolveTurnAgentKey(exec)),
  );
  const workers = agents.filter(
    (exec) => !verifierKeySet.has(resolveTurnAgentKey(exec)),
  );
  if (workers.length === 0 || verifiers.length === 0) {
    return { workers: agents, verifiers: [] };
  }
  return { workers, verifiers };
}

function LoopConnectorSvg(props: {
  readonly mode: 'straight' | 'fork' | 'merge';
}): ReactElement {
  const { mode } = props;
  return (
    <svg
      viewBox="0 0 16 40"
      preserveAspectRatio="none"
      aria-hidden="true"
      className="h-9 w-2.5 shrink-0 text-zinc-600"
    >
      {mode === 'straight' ? (
        <path
          d="M 0 20 L 16 20"
          fill="none"
          stroke="currentColor"
          strokeWidth="1.25"
          strokeDasharray="2.5 2.5"
        />
      ) : mode === 'fork' ? (
        <>
          <path
            d="M 0 20 C 7 20, 8 10, 16 10"
            fill="none"
            stroke="currentColor"
            strokeWidth="1.25"
            strokeDasharray="2.5 2.5"
          />
          <path
            d="M 0 20 C 7 20, 8 30, 16 30"
            fill="none"
            stroke="currentColor"
            strokeWidth="1.25"
            strokeDasharray="2.5 2.5"
          />
        </>
      ) : (
        <>
          <path
            d="M 0 10 C 8 10, 9 20, 16 20"
            fill="none"
            stroke="currentColor"
            strokeWidth="1.25"
            strokeDasharray="2.5 2.5"
          />
          <path
            d="M 0 30 C 8 30, 9 20, 16 20"
            fill="none"
            stroke="currentColor"
            strokeWidth="1.25"
            strokeDasharray="2.5 2.5"
          />
        </>
      )}
    </svg>
  );
}

function collectTurnConsultTargets(
  agents: readonly TurnAgentExecution[],
): readonly string[] {
  const targets: string[] = [];
  const seen = new Set<string>();
  for (const exec of agents) {
    for (const rawTarget of exec.consult_targets) {
      const target = rawTarget.trim();
      if (target.length > 0 && !seen.has(target)) {
        seen.add(target);
        targets.push(target);
      }
    }
  }
  return targets;
}

function getAgentButtonSurfaceClass(params: {
  readonly isPrimarySelected: boolean;
  readonly isSharedIdentityMatch: boolean;
  readonly baseClass: string;
}): string {
  const { isPrimarySelected, isSharedIdentityMatch, baseClass } = params;
  if (isPrimarySelected) {
    return 'border-sky-400/70 bg-zinc-900/95 ring-1 ring-sky-400/40';
  }
  if (isSharedIdentityMatch) {
    return 'border-amber-400/50 bg-amber-500/[0.06] ring-1 ring-amber-400/50';
  }
  return baseClass;
}

function renderTurnHeaderIcon(status: TurnStatus): ReactElement {
  switch (status) {
    case 'Done':
      return <CheckCircle2 className="h-3.5 w-3.5 text-emerald-400" />;
    case 'Running':
      return <span className="h-2 w-2 rounded-full bg-sky-400" />;
    case 'WaitingForYou':
      return <span className="h-2 w-2 rounded-full bg-amber-400" />;
    case 'Failed':
      return <span className="h-2 w-2 rounded-full bg-rose-400" />;
    case 'Pending':
    case 'Skipped':
      return <span className="h-2 w-2 rounded-full bg-zinc-500" />;
    default: {
      const unreachable: never = status;
      return unreachable;
    }
  }
}

const GraphTurnNode: ComponentType<NodeProps<GraphTurnFlowNode>> = memo(
  function GraphTurnNodeInner(
    props: NodeProps<GraphTurnFlowNode>,
  ): ReactElement {
    const { data } = props;
    const {
      turn,
      dimmed,
      highlighted,
      heatMode,
      heatRatio,
      showTalkLines,
      selectedAgentKey,
      globalSelectedAgentKey = null,
      globalSelectedAgentName = null,
      verdictAgentKeys,
    } = data;
    const totalTokens = turn.tokens.input_tokens + turn.tokens.output_tokens;
    const doneAgents = turn.agents.filter((a) => a.status === 'Done').length;
    const hasLoop =
      turn.loop_label !== null &&
      turn.loop_label !== undefined &&
      turn.loop_label.trim().length > 0;
    const consultTargets = collectTurnConsultTargets(turn.agents);
    const { workers, verifiers } = partitionLoopStageAgents(
      turn.agents,
      verdictAgentKeys,
    );

    const isSharedAgentAppearance = (exec: TurnAgentExecution): boolean => {
      const key = resolveTurnAgentKey(exec);
      if (globalSelectedAgentKey !== null && key === globalSelectedAgentKey) {
        return true;
      }
      if (
        globalSelectedAgentName !== null &&
        exec.agent_name.trim() === globalSelectedAgentName.trim()
      ) {
        return true;
      }
      return false;
    };

    const renderAgentCardButton = (
      exec: TurnAgentExecution,
      variant: 'loop' | 'standard',
    ): ReactElement => {
      const agentKey = resolveTurnAgentKey(exec);
      const isAgentSelected = selectedAgentKey === agentKey;
      const isSharedMatch = !isAgentSelected && isSharedAgentAppearance(exec);
      const isLoopVariant = variant === 'loop';
      return (
        <button
          key={agentKey}
          type="button"
          data-testid={`graph-turn-agent-${turn.id}-${agentKey}`}
          onClick={(e) => {
            e.stopPropagation();
            data.onInspectAgent(turn.id, agentKey);
          }}
          onKeyDown={(e) => {
            if (e.key === 'Enter' || e.key === ' ') {
              e.preventDefault();
              e.stopPropagation();
              data.onInspectAgent(turn.id, agentKey);
            }
          }}
          className={`w-full cursor-pointer border text-left text-[10px] transition-colors hover:border-zinc-600 hover:bg-zinc-900/90 ${
            isLoopVariant
              ? 'min-w-0 rounded-md px-2 py-1.5'
              : 'rounded-lg px-2.5 py-1.5'
          } ${getAgentButtonSurfaceClass({
            isPrimarySelected: isAgentSelected,
            isSharedIdentityMatch: isSharedMatch,
            baseClass: isLoopVariant
              ? 'border-zinc-800/90 bg-[#131418]'
              : 'border-zinc-800/90 bg-[#0d0e12]',
          })}`}
        >
          <div
            className={`flex items-center justify-between ${isLoopVariant ? 'gap-1' : 'gap-2'}`}
          >
            <span className="truncate font-medium text-zinc-200">
              {exec.agent_name}
            </span>
            {renderAgentStatusIndicator(exec.status)}
          </div>
          <div className="mt-0.5 truncate text-[9px] text-zinc-500">
            {exec.model_label}
            {!isLoopVariant && exec.duration_ms > 0
              ? ` · ${formatDurationCompact(exec.duration_ms)}`
              : ''}
          </div>
        </button>
      );
    };

    return (
      <div
        role="button"
        tabIndex={0}
        data-testid={`graph-node-${turn.id}`}
        style={{ width: GRAPH_TURN_CARD_WIDTH }}
        onClick={() => {
          data.onInspect(turn.id);
        }}
        onKeyDown={(e) => {
          if (e.key === 'Enter' || e.key === ' ') {
            e.preventDefault();
            data.onInspect(turn.id);
          }
        }}
        className={`relative cursor-pointer rounded-xl border p-3 text-left transition-opacity ${getTurnHeatBorder(turn, heatMode, heatRatio, highlighted)} ${dimmed ? 'opacity-40' : 'opacity-100'}`}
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
          style={{ left: '16%' }}
          className="!h-2 !w-2 !border-zinc-700 !bg-zinc-500"
        />
        <Handle
          type="target"
          position={Position.Bottom}
          id="talk-in"
          style={{ left: '32%' }}
          className="!h-2 !w-2 !border-amber-500/40 !bg-amber-600/50"
        />

        <div className="flex items-center justify-between gap-2">
          <div className="flex min-w-0 items-center gap-1.5">
            {renderTurnHeaderIcon(turn.status)}
            <span className="truncate text-xs font-semibold text-zinc-100">
              {turn.title}
            </span>
          </div>
          <span className="shrink-0 text-[10px] text-zinc-400">
            {formatTurnStatusLabel(turn.status)}
          </span>
        </div>

        <div className="mt-1 truncate text-[10px] text-zinc-400">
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
          <div className="mt-2.5 flex items-center justify-between gap-2 rounded-lg border border-zinc-800/90 bg-[#0d0e12] px-2.5 py-2 text-[11px] text-zinc-300">
            <div className="flex items-center gap-2">
              <User className="h-3.5 w-3.5 text-amber-400" />
              <span>You &middot; auto</span>
            </div>
            {renderAgentStatusIndicator(turn.status)}
          </div>
        ) : hasLoop ? (
          <div className="mt-2.5 rounded-lg border border-dashed border-zinc-700/80 bg-[#0d0e12]/95 p-2.5">
            <div className="mb-2 flex items-center justify-between gap-2 text-[10px]">
              <div className="flex items-center gap-1.5 font-medium text-zinc-200">
                <Repeat className="h-3 w-3 text-zinc-400" />
                <span>{turn.loop_label}</span>
                {turn.status === 'Done' ? (
                  <CheckCircle2 className="h-3 w-3 text-emerald-400" />
                ) : null}
              </div>
              <span className="rounded border border-zinc-800/90 bg-[#14151a] px-1.5 py-0.5 text-[9px] text-zinc-400">
                {turn.status === 'Done'
                  ? `${String(doneAgents)}/${String(turn.agents.length)} done`
                  : formatTurnStatusLabel(turn.status)}
              </span>
            </div>
            <div className="flex items-center gap-0.5">
              <div
                data-testid={`session-graph-loop-router-${turn.id}`}
                className="flex shrink-0 items-center gap-0.5 rounded-md border border-zinc-700/80 bg-[#14161c] px-1.5 py-1 text-[10px] font-medium text-zinc-200"
              >
                <Repeat className="h-2.5 w-2.5 text-zinc-400" />
                <Play className="h-2.5 w-2.5 text-zinc-300" />
                <span className="ml-0.5">Router</span>
              </div>
              {workers.length > 0 ? (
                <>
                  <LoopConnectorSvg
                    mode={workers.length > 1 ? 'fork' : 'straight'}
                  />
                  <div
                    data-testid={`session-graph-loop-workers-${turn.id}`}
                    className="flex min-w-0 flex-1 flex-col gap-1.5"
                  >
                    {workers.map((exec) => renderAgentCardButton(exec, 'loop'))}
                  </div>
                </>
              ) : (
                <span className="ml-2 text-[10px] text-zinc-500">
                  No agents
                </span>
              )}
              {verifiers.length > 0 ? (
                <>
                  <LoopConnectorSvg
                    mode={workers.length > 1 ? 'merge' : 'straight'}
                  />
                  <div
                    data-testid={`session-graph-loop-verifiers-${turn.id}`}
                    className="flex w-[88px] shrink-0 flex-col gap-1.5"
                  >
                    {verifiers.map((exec) =>
                      renderAgentCardButton(exec, 'loop'),
                    )}
                  </div>
                </>
              ) : null}
            </div>
          </div>
        ) : (
          <div className="mt-2.5 space-y-1.5">
            {turn.agents.map((exec) => renderAgentCardButton(exec, 'standard'))}
          </div>
        )}

        {consultTargets.length > 0 ? (
          <div
            data-testid={`graph-turn-consult-strip-${turn.id}`}
            className="mt-1.5 flex flex-wrap items-start gap-x-2 gap-y-1 pt-0.5"
          >
            {consultTargets.map((target) => {
              const isMatchedTarget =
                globalSelectedAgentName !== null &&
                globalSelectedAgentName.trim() === target;
              return (
                <div key={target} className="flex flex-col items-start">
                  {showTalkLines ? (
                    <span
                      aria-hidden="true"
                      className="ml-3 h-2.5 w-px border-l border-dotted border-amber-500/60"
                    />
                  ) : null}
                  <button
                    type="button"
                    data-testid={`graph-turn-consult-chip-${turn.id}-${target}`}
                    onClick={(e) => {
                      e.stopPropagation();
                      data.onJumpToConsultTarget?.(turn.id, target);
                    }}
                    onKeyDown={(e) => {
                      if (e.key === 'Enter' || e.key === ' ') {
                        e.preventDefault();
                        e.stopPropagation();
                        data.onJumpToConsultTarget?.(turn.id, target);
                      }
                    }}
                    className={`inline-flex max-w-[146px] cursor-pointer items-center gap-1 rounded-md border px-2 py-0.5 text-[10px] transition-colors ${
                      isMatchedTarget
                        ? 'border-amber-400/60 bg-amber-500/15 text-amber-200 ring-1 ring-amber-400/50'
                        : 'border-zinc-800/90 bg-[#0d0e12] text-zinc-300 hover:border-amber-500/45 hover:text-zinc-100'
                    }`}
                  >
                    <span aria-hidden="true" className="text-amber-400/80">
                      &bull;
                    </span>
                    <span className="truncate">{target}</span>
                  </button>
                </div>
              );
            })}
          </div>
        ) : null}

        <Handle
          type="source"
          position={Position.Right}
          id="out"
          className="!h-2 !w-2 !border-zinc-700 !bg-zinc-500"
        />
        <Handle
          type="source"
          position={Position.Bottom}
          id="talk-out"
          style={{ left: '68%' }}
          className="!h-2 !w-2 !border-amber-500/40 !bg-amber-600/50"
        />
        <Handle
          type="source"
          position={Position.Bottom}
          id="loop-out"
          style={{ left: '84%' }}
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

export function buildSessionGraphTopology(params: {
  readonly session: Session;
  readonly filterMode: GraphFilterMode;
  readonly selectedTurnId: TurnId | null;
  readonly selectedAgentKey?: {
    readonly turnId: TurnId;
    readonly agentKey: string;
  } | null;
  readonly heatMode: HeatMode;
  readonly showTalkLines: boolean;
  readonly agents?: readonly AgentProfile[] | undefined;
  readonly onInspect: (turnId: TurnId) => void;
  readonly onInspectAgent: (turnId: TurnId, agentKey: string) => void;
  readonly onJumpToConsultTarget?:
    | ((fromTurnId: TurnId, targetName: string) => void)
    | undefined;
}): GraphTopology {
  const {
    session,
    filterMode,
    selectedTurnId,
    selectedAgentKey = null,
    heatMode,
    showTalkLines,
    agents,
    onInspect,
    onInspectAgent,
    onJumpToConsultTarget,
  } = params;

  const agentProfileIndex = buildAgentProfileIndex(
    agents ?? useAgentRosterStore.getState().agents,
    defaultDefinitionRegistry.listAgents(),
  );

  const fallbackJumpToConsultTarget = (
    fromTurnId: TurnId,
    targetName: string,
  ): void => {
    const currentTurn = session.turns.find((t) => t.id === fromTurnId);
    if (currentTurn === undefined) {
      return;
    }
    const match = findTurnForConsultTarget(
      session.turns,
      currentTurn,
      targetName,
    );
    if (match !== null) {
      onInspectAgent(match.turn.id, resolveTurnAgentKey(match.agent));
    }
  };
  const resolvedJumpToConsultTarget =
    onJumpToConsultTarget ?? fallbackJumpToConsultTarget;

  let globalSelectedAgentKey: string | null = null;
  let globalSelectedAgentName: string | null = null;
  if (selectedAgentKey !== null) {
    globalSelectedAgentKey = selectedAgentKey.agentKey;
    const sourceTurn = session.turns.find(
      (t) => t.id === selectedAgentKey.turnId,
    );
    const matchedExec = sourceTurn?.agents.find(
      (a) => resolveTurnAgentKey(a) === selectedAgentKey.agentKey,
    );
    if (matchedExec !== undefined) {
      globalSelectedAgentName = matchedExec.agent_name;
    } else {
      for (const t of session.turns) {
        const fallbackExec = t.agents.find(
          (a) => resolveTurnAgentKey(a) === selectedAgentKey.agentKey,
        );
        if (fallbackExec !== undefined) {
          globalSelectedAgentName = fallbackExec.agent_name;
          break;
        }
      }
      if (globalSelectedAgentName === null) {
        globalSelectedAgentName = selectedAgentKey.agentKey;
      }
    }
  }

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
    position: { x: 24, y: 120 },
    draggable: false,
    selectable: false,
    style: TRANSPARENT_NODE_STYLE,
    data: { terminalKind: 'start' },
  });

  let prevSourceId = 'graph-start';

  session.turns.forEach((turn, idx) => {
    const row = Math.floor(idx / TURNS_PER_ROW);
    const col = idx % TURNS_PER_ROW;
    const x = GRAPH_ORIGIN_X + col * GRAPH_COLUMN_SPACING;
    const y = GRAPH_ORIGIN_Y + row * GRAPH_ROW_SPACING;

    const matchesFilter =
      filterMode === 'ALL' ||
      ('turnId' in filterMode && filterMode.turnId === turn.id) ||
      ('round' in filterMode && filterMode.round === turn.round);
    const highlighted =
      selectedTurnId === turn.id || (filterMode !== 'ALL' && matchesFilter);

    const turnTokens = turn.tokens.input_tokens + turn.tokens.output_tokens;
    const heatRatio =
      heatMode === 'tokens'
        ? turnTokens / maxTokens
        : heatMode === 'duration'
          ? turn.duration_ms / maxDuration
          : 0;

    const activeAgentKeyForTurn =
      selectedAgentKey !== null && selectedAgentKey.turnId === turn.id
        ? selectedAgentKey.agentKey
        : null;

    const verdictAgentKeys = turn.agents
      .filter((exec) => isVerifierAgent(exec, agentProfileIndex))
      .map((exec) => resolveTurnAgentKey(exec));

    const turnNodeId = `graph-turn-${turn.id}`;
    nodes.push({
      id: turnNodeId,
      type: 'graph-turn',
      position: { x, y },
      draggable: true,
      selectable: true,
      style: TRANSPARENT_NODE_STYLE,
      data: {
        turn,
        dimmed: !matchesFilter,
        highlighted,
        heatMode,
        heatRatio,
        showTalkLines,
        selectedAgentKey: activeAgentKeyForTurn,
        globalSelectedAgentKey,
        globalSelectedAgentName,
        verdictAgentKeys,
        onInspect,
        onInspectAgent,
        onJumpToConsultTarget: resolvedJumpToConsultTarget,
      },
    });

    if (idx > 0 && idx % 2 === 0) {
      const gateId = `graph-gate-${String(idx)}`;
      nodes.push({
        id: gateId,
        type: 'graph-gate',
        position: { x: x - 107, y: y + 72 },
        draggable: true,
        selectable: false,
        style: TRANSPARENT_NODE_STYLE,
        data: { label: 'select · auto' },
      });
      edges.push({
        id: `edge-${prevSourceId}-${gateId}`,
        type: 'smoothstep',
        source: prevSourceId,
        sourceHandle: 'out',
        target: gateId,
        targetHandle: 'in',
        style: { stroke: '#52525b', strokeWidth: 1.75 },
        markerEnd: {
          type: MarkerType.ArrowClosed,
          color: '#71717a',
          width: 14,
          height: 14,
        },
      });
      edges.push({
        id: `edge-${gateId}-${turnNodeId}`,
        type: 'smoothstep',
        source: gateId,
        sourceHandle: 'out',
        target: turnNodeId,
        targetHandle: 'in',
        style: { stroke: '#52525b', strokeWidth: 1.75 },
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
        type: 'smoothstep',
        source: prevSourceId,
        sourceHandle: 'out',
        target: turnNodeId,
        targetHandle: 'in',
        style: { stroke: '#52525b', strokeWidth: 1.75 },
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
            type: 'default',
            source: turnNodeId,
            sourceHandle: 'talk-out',
            target: `graph-turn-${nextTurn.id}`,
            targetHandle: 'talk-in',
            className: 'graph-talk-line-edge',
            style: {
              stroke: '#d97706',
              strokeOpacity: 0.45,
              strokeWidth: 1.35,
              strokeDasharray: '3 4',
            },
            data: { isTalkLine: true },
          });
        }
      }
    }

    prevSourceId = turnNodeId;
  });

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
      id: 'edge-loop-next-round',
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

  const lastIdx = Math.max(0, session.turns.length - 1);
  const endRow = Math.floor(lastIdx / TURNS_PER_ROW);
  const lastTurnCol = lastIdx % TURNS_PER_ROW;
  const endX =
    session.turns.length === 0
      ? 240
      : GRAPH_ORIGIN_X +
        lastTurnCol * GRAPH_COLUMN_SPACING +
        GRAPH_TURN_CARD_WIDTH +
        150;
  const endY = 120 + endRow * GRAPH_ROW_SPACING;

  nodes.push({
    id: 'graph-end',
    type: 'graph-terminal',
    position: { x: endX, y: endY },
    draggable: false,
    selectable: false,
    style: TRANSPARENT_NODE_STYLE,
    data: { terminalKind: 'end' },
  });
  edges.push({
    id: `edge-${prevSourceId}-graph-end`,
    type: 'smoothstep',
    source: prevSourceId,
    sourceHandle: 'out',
    target: 'graph-end',
    targetHandle: 'in',
    style: { stroke: '#52525b', strokeWidth: 1.75 },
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
  readonly turns: readonly SessionTurn[];
  readonly followActive: boolean;
  readonly focusTarget: FocusTarget | null;
  readonly onToggleFollow: () => void;
}): ReactElement {
  const { topology, turns, followActive, focusTarget, onToggleFollow } = props;
  const reactFlow = useReactFlow<SessionGraphFlowNode>();

  const [customPositions, setCustomPositions] = useState<
    ReadonlyMap<string, NodePosition>
  >(() => new Map());

  const nodes = useMemo<SessionGraphFlowNode[]>(
    () =>
      topology.nodes.map((node) => {
        const override = customPositions.get(node.id);
        if (override === undefined) {
          return node;
        }
        return {
          ...node,
          position: override,
        };
      }),
    [topology.nodes, customPositions],
  );
  const edges = useMemo<Edge[]>(() => [...topology.edges], [topology.edges]);

  const handleNodesChange = useCallback(
    (changes: NodeChange<SessionGraphFlowNode>[]) => {
      setCustomPositions((prev) => {
        let next: Map<string, NodePosition> | null = null;
        for (const change of changes) {
          if (change.type === 'position' && change.position !== undefined) {
            if (next === null) {
              next = new Map(prev);
            }
            next.set(change.id, {
              x: change.position.x,
              y: change.position.y,
            });
          }
        }
        return next ?? prev;
      });
    },
    [],
  );

  const activeFollowTurn = useMemo<SessionTurn | null>(
    () =>
      turns.find(
        (t) => t.status === 'Running' || t.status === 'WaitingForYou',
      ) ??
      turns[turns.length - 1] ??
      null,
    [turns],
  );

  useEffect(() => {
    if (!followActive || activeFollowTurn === null) {
      return;
    }
    if (typeof reactFlow.fitView !== 'function') {
      return;
    }
    void reactFlow.fitView({
      nodes: [{ id: `graph-turn-${activeFollowTurn.id}` }],
      padding: 0.35,
      duration: 240,
    });
  }, [followActive, activeFollowTurn, reactFlow]);

  useEffect(() => {
    if (focusTarget === null || typeof reactFlow.fitView !== 'function') {
      return;
    }
    switch (focusTarget.kind) {
      case 'all':
        void reactFlow.fitView({
          padding: GRAPH_FIT_PADDING,
          minZoom: GRAPH_FIT_MIN_ZOOM,
          maxZoom: GRAPH_FIT_MAX_ZOOM,
          duration: 240,
        });
        return;
      case 'turn':
        void reactFlow.fitView({
          nodes: [{ id: `graph-turn-${focusTarget.turnId}` }],
          padding: 0.25,
          minZoom: GRAPH_FIT_MIN_ZOOM,
          maxZoom: GRAPH_FIT_MAX_ZOOM,
          duration: 240,
        });
        return;
      case 'round': {
        const matchingNodes = turns
          .filter((t) => t.round === focusTarget.round)
          .map((t) => ({ id: `graph-turn-${t.id}` }));
        if (matchingNodes.length > 0) {
          void reactFlow.fitView({
            nodes: matchingNodes,
            padding: 0.25,
            minZoom: GRAPH_FIT_MIN_ZOOM,
            maxZoom: GRAPH_FIT_MAX_ZOOM,
            duration: 240,
          });
        }
        return;
      }
      default: {
        const unreachable: never = focusTarget;
        throw new Error(`Unhandled focus target: ${String(unreachable)}`);
      }
    }
  }, [focusTarget, turns, reactFlow]);

  const handleResetLayout = useCallback(() => {
    setCustomPositions(new Map());
    if (typeof reactFlow.fitView === 'function') {
      void reactFlow.fitView({
        padding: GRAPH_FIT_PADDING,
        minZoom: GRAPH_FIT_MIN_ZOOM,
        maxZoom: GRAPH_FIT_MAX_ZOOM,
        duration: 240,
      });
    }
  }, [reactFlow]);

  return (
    <div
      data-testid="session-graph-canvas"
      className="relative h-[clamp(480px,56vh,760px)] min-h-[480px] w-full overflow-hidden rounded-xl border border-zinc-800/90 bg-[#0b0b0d]"
    >
      <div className="absolute right-3 top-3 z-10 flex items-center gap-1.5">
        <button
          type="button"
          data-testid="session-graph-follow"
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
          data-testid="session-graph-reset-layout"
          title="Reset layout"
          onClick={handleResetLayout}
          className="inline-flex items-center gap-1 rounded-lg border border-zinc-800 bg-[#121215] px-2.5 py-1 text-[11px] text-zinc-300 hover:bg-zinc-900"
        >
          <RotateCcw className="h-3 w-3" />
          Tidy
        </button>
        <button
          type="button"
          data-testid="session-graph-fit"
          onClick={() => {
            if (typeof reactFlow.fitView === 'function') {
              void reactFlow.fitView({
                padding: GRAPH_FIT_PADDING,
                minZoom: GRAPH_FIT_MIN_ZOOM,
                maxZoom: GRAPH_FIT_MAX_ZOOM,
                duration: 240,
              });
            }
          }}
          className="inline-flex items-center gap-1 rounded-lg border border-zinc-800 bg-[#121215] px-2.5 py-1 text-[11px] text-zinc-300 hover:bg-zinc-900"
        >
          <Maximize2 className="h-3 w-3" />
          Fit
        </button>
      </div>

      <div className="absolute inset-0">
        <ReactFlow<SessionGraphFlowNode>
          nodes={nodes}
          edges={edges}
          nodeTypes={GRAPH_NODE_TYPES}
          onNodesChange={handleNodesChange}
          nodesDraggable
          nodesConnectable={false}
          elementsSelectable
          fitView
          fitViewOptions={GRAPH_FIT_VIEW_OPTIONS}
          minZoom={0.25}
          maxZoom={1.5}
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
    </div>
  );
}

function findTurnForConsultTarget(
  turns: readonly SessionTurn[],
  currentTurn: SessionTurn,
  targetName: string,
): { readonly turn: SessionTurn; readonly agent: TurnAgentExecution } | null {
  const afterTurns = turns.filter(
    (t) => t.order_index > currentTurn.order_index,
  );
  for (const turn of afterTurns) {
    const found = turn.agents.find((a) => a.agent_name === targetName);
    if (found !== undefined) {
      return { turn, agent: found };
    }
  }
  for (const turn of turns) {
    const found = turn.agents.find((a) => a.agent_name === targetName);
    if (found !== undefined) {
      return { turn, agent: found };
    }
  }
  return null;
}

export function SessionGraphView(props: SessionGraphViewProps): ReactElement {
  const {
    session,
    selectedTurnId,
    onSelectTurn,
    onOpenTurnTab,
    onOpenAddTurn,
  } = props;

  const [filterMode, setFilterMode] = useState<GraphFilterMode>('ALL');
  const [viewMode, setViewMode] = useState<ViewMode>('graph');
  const [heatMode, setHeatMode] = useState<HeatMode>('none');
  const [showTalkLines, setShowTalkLines] = useState<boolean>(true);
  const [followActive, setFollowActive] = useState<boolean>(false);
  const [focusTarget, setFocusTarget] = useState<FocusTarget | null>(null);
  const [selectedAgentKey, setSelectedAgentKey] = useState<{
    readonly turnId: TurnId;
    readonly agentKey: string;
  } | null>(null);

  const distinctRounds = useMemo<readonly number[]>(() => {
    const set = new Set<number>();
    for (const turn of session.turns) {
      if (turn.round > 0) {
        set.add(turn.round);
      }
    }
    return Array.from(set).sort((a, b) => a - b);
  }, [session.turns]);

  const handleInspectTurn = useCallback(
    (turnId: TurnId) => {
      onSelectTurn(turnId);
      setSelectedAgentKey((prev) =>
        prev !== null && prev.turnId === turnId ? prev : null,
      );
    },
    [onSelectTurn],
  );

  const handleInspectAgent = useCallback(
    (turnId: TurnId, agentKey: string) => {
      onSelectTurn(turnId);
      setSelectedAgentKey({ turnId, agentKey });
    },
    [onSelectTurn],
  );

  const handleJumpToConsultTarget = useCallback(
    (fromTurnId: TurnId, targetName: string) => {
      const currentTurn = session.turns.find((t) => t.id === fromTurnId);
      if (currentTurn === undefined) {
        return;
      }
      const match = findTurnForConsultTarget(
        session.turns,
        currentTurn,
        targetName,
      );
      if (match === null) {
        return;
      }
      const targetAgentKey = resolveTurnAgentKey(match.agent);
      onSelectTurn(match.turn.id);
      setSelectedAgentKey({
        turnId: match.turn.id,
        agentKey: targetAgentKey,
      });
      setFocusTarget((prev) => ({
        kind: 'turn',
        turnId: match.turn.id,
        seq: (prev?.seq ?? 0) + 1,
      }));
    },
    [session.turns, onSelectTurn],
  );

  const agentParticipation = useMemo<AgentParticipationSummary>(
    () => computeAgentTurnParticipation(session.turns),
    [session.turns],
  );

  const inspectedTurn =
    session.turns.find((t) => t.id === selectedTurnId) ??
    session.turns[0] ??
    null;

  const resolvedSelectedAgent = useMemo<TurnAgentExecution | null>(() => {
    if (inspectedTurn === null || inspectedTurn.agents.length === 0) {
      return null;
    }
    if (
      selectedAgentKey !== null &&
      selectedAgentKey.turnId === inspectedTurn.id
    ) {
      const matched = inspectedTurn.agents.find(
        (a) => resolveTurnAgentKey(a) === selectedAgentKey.agentKey,
      );
      if (matched !== undefined) {
        return matched;
      }
    }
    return inspectedTurn.agents[0] ?? null;
  }, [inspectedTurn, selectedAgentKey]);

  const effectiveSelectedAgentKey = useMemo<{
    readonly turnId: TurnId;
    readonly agentKey: string;
  } | null>(() => {
    if (inspectedTurn === null || resolvedSelectedAgent === null) {
      return null;
    }
    return {
      turnId: inspectedTurn.id,
      agentKey: resolveTurnAgentKey(resolvedSelectedAgent),
    };
  }, [inspectedTurn, resolvedSelectedAgent]);

  const selectedAgentTurnCount = useMemo<number>(() => {
    if (resolvedSelectedAgent === null) {
      return 0;
    }
    return resolveAgentTurnCount(agentParticipation, resolvedSelectedAgent);
  }, [agentParticipation, resolvedSelectedAgent]);

  const rosterAgents = useAgentRosterStore((state) => state.agents);

  const topology = useMemo(
    () =>
      buildSessionGraphTopology({
        session,
        filterMode,
        selectedTurnId,
        selectedAgentKey: effectiveSelectedAgentKey,
        heatMode,
        showTalkLines,
        agents: rosterAgents,
        onInspect: handleInspectTurn,
        onInspectAgent: handleInspectAgent,
        onJumpToConsultTarget: handleJumpToConsultTarget,
      }),
    [
      session,
      filterMode,
      selectedTurnId,
      effectiveSelectedAgentKey,
      heatMode,
      showTalkLines,
      rosterAgents,
      handleInspectTurn,
      handleInspectAgent,
      handleJumpToConsultTarget,
    ],
  );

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
              setFocusTarget((prev) => ({
                kind: 'all',
                seq: (prev?.seq ?? 0) + 1,
              }));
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
                  handleInspectTurn(turn.id);
                  setFocusTarget((prev) => ({
                    kind: 'turn',
                    turnId: turn.id,
                    seq: (prev?.seq ?? 0) + 1,
                  }));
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
                data-testid={`graph-filter-round-${String(round)}`}
                onClick={() => {
                  setFilterMode({ round });
                  setFocusTarget((prev) => ({
                    kind: 'round',
                    round,
                    seq: (prev?.seq ?? 0) + 1,
                  }));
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
            turns={session.turns}
            followActive={followActive}
            focusTarget={focusTarget}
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
                      handleInspectTurn(turn.id);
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

      {/* Interactive Turn & Agent Detail Panel */}
      {inspectedTurn !== null ? (
        <div
          data-testid="graph-inspector-strip"
          className="space-y-3 rounded-xl border border-zinc-800/90 bg-[#121215] px-4 py-3.5 text-xs"
        >
          <div className="flex flex-wrap items-center justify-between gap-3">
            <div className="space-y-0.5">
              <div className="flex flex-wrap items-center gap-2 font-medium text-zinc-100">
                <span>{inspectedTurn.title}</span>
                <span
                  className={`rounded-md border px-1.5 py-0.5 text-[10px] font-medium ${getTurnStatusBadgeClass(inspectedTurn.status)}`}
                >
                  {formatTurnStatusLabel(inspectedTurn.status)}
                </span>
                {inspectedTurn.round > 0 ? (
                  <span className="text-[11px] text-zinc-400">
                    Round {String(inspectedTurn.round)}
                  </span>
                ) : null}
              </div>
              <div className="text-[11px] text-zinc-400">
                {formatTurnOutputExpectation(inspectedTurn.output_spec)} &middot;{' '}
                {String(inspectedTurn.outputs.length)} recorded output
                {inspectedTurn.outputs.length === 1 ? '' : 's'} &middot;{' '}
                {String(inspectedTurn.agents.length)} agent
                {inspectedTurn.agents.length === 1 ? '' : 's'}
              </div>
            </div>

            <div className="flex flex-wrap items-center gap-2">
              <button
                type="button"
                onClick={onOpenAddTurn}
                className="inline-flex items-center gap-1 rounded-lg border border-dashed border-zinc-700 bg-[#0b0b0d] px-2.5 py-1.5 text-xs text-zinc-300 hover:border-zinc-500 hover:text-zinc-100"
              >
                <Plus className="h-3 w-3" />
                Add follow-up turn
              </button>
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
          </div>

          {inspectedTurn.agents.length > 0 ? (
            <div className="flex flex-wrap items-center gap-1.5">
              {inspectedTurn.agents.map((exec) => {
                const agentKey = resolveTurnAgentKey(exec);
                const isSelected =
                  resolvedSelectedAgent !== null &&
                  resolveTurnAgentKey(resolvedSelectedAgent) === agentKey;
                return (
                  <button
                    key={agentKey}
                    type="button"
                    data-testid={`graph-inspector-agent-chip-${agentKey}`}
                    onClick={() => {
                      handleInspectAgent(inspectedTurn.id, agentKey);
                    }}
                    className={`inline-flex items-center gap-1.5 rounded-lg border px-2.5 py-1 text-[11px] transition-colors ${
                      isSelected
                        ? 'border-sky-400/70 bg-sky-500/10 font-medium text-sky-200'
                        : 'border-zinc-800 bg-[#0b0b0d] text-zinc-300 hover:border-zinc-700 hover:text-zinc-100'
                    }`}
                  >
                    <span
                      className={`h-1.5 w-1.5 rounded-full ${getAgentStatusDotClass(exec.status)}`}
                    />
                    <span>{exec.agent_name}</span>
                  </button>
                );
              })}
            </div>
          ) : null}

          {resolvedSelectedAgent !== null ? (
            <div
              data-testid="graph-agent-detail-panel"
              className="grid gap-3 rounded-lg border border-zinc-800/90 bg-[#0b0b0d] p-3 md:grid-cols-2"
            >
              <div className="space-y-2">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <div className="flex flex-wrap items-center gap-2">
                    <span className="text-xs font-semibold text-zinc-100">
                      {resolvedSelectedAgent.agent_name}
                    </span>
                    <span className="rounded border border-zinc-800 bg-[#121215] px-1.5 py-0.5 text-[10px] text-zinc-400">
                      {resolvedSelectedAgent.agent_role}
                    </span>
                    {selectedAgentTurnCount >= 2 ? (
                      <span
                        data-testid="session-graph-same-agent-badge"
                        className="rounded border border-amber-500/35 bg-amber-500/10 px-1.5 py-0.5 text-[10px] font-medium text-amber-300"
                      >
                        Same agent &middot; active in{' '}
                        {String(selectedAgentTurnCount)} turns
                      </span>
                    ) : null}
                  </div>
                  <span
                    className={`rounded-md border px-1.5 py-0.5 text-[10px] font-medium ${getTurnStatusBadgeClass(resolvedSelectedAgent.status)}`}
                  >
                    {formatTurnStatusLabel(resolvedSelectedAgent.status)}
                  </span>
                </div>

                <div className="flex flex-wrap items-center gap-3 text-[11px] text-zinc-400">
                  <span className="inline-flex items-center gap-1 text-zinc-300">
                    <Cpu className="h-3 w-3 text-zinc-500" />
                    {resolvedSelectedAgent.model_label}
                  </span>
                  <span className="inline-flex items-center gap-1">
                    <Clock className="h-3 w-3 text-zinc-500" />
                    {resolvedSelectedAgent.duration_ms > 0
                      ? formatDurationCompact(resolvedSelectedAgent.duration_ms)
                      : '—'}
                  </span>
                  <span className="font-mono text-zinc-300">
                    {formatTokensInteger(
                      resolvedSelectedAgent.tokens.input_tokens,
                    )}{' '}
                    in /{' '}
                    {formatTokensInteger(
                      resolvedSelectedAgent.tokens.output_tokens,
                    )}{' '}
                    out
                  </span>
                </div>

                {resolvedSelectedAgent.note !== null &&
                resolvedSelectedAgent.note !== undefined &&
                resolvedSelectedAgent.note.trim().length > 0 ? (
                  <p className="text-[11px] text-zinc-400">
                    {resolvedSelectedAgent.note}
                  </p>
                ) : null}

                {resolvedSelectedAgent.consult_targets.length > 0 ? (
                  <div className="flex flex-wrap items-center gap-1.5 pt-0.5">
                    <span className="inline-flex items-center gap-1 text-[10px] text-amber-400">
                      <MessageSquare className="h-3 w-3" />
                      Talk lines:
                    </span>
                    {resolvedSelectedAgent.consult_targets.map((target) => {
                      const match = findTurnForConsultTarget(
                        session.turns,
                        inspectedTurn,
                        target,
                      );
                      return match !== null ? (
                        <button
                          key={target}
                          type="button"
                          data-testid={`graph-consult-target-${target}`}
                          onClick={() => {
                            handleJumpToConsultTarget(inspectedTurn.id, target);
                          }}
                          className="inline-flex items-center gap-1 rounded border border-amber-500/35 bg-amber-500/10 px-2 py-0.5 text-[10px] font-medium text-amber-300 hover:border-amber-400/60 hover:bg-amber-500/20"
                        >
                          <span>{target}</span>
                          <ArrowRight className="h-2.5 w-2.5" />
                          <span className="text-amber-200/80">
                            {match.turn.title}
                          </span>
                        </button>
                      ) : (
                        <span
                          key={target}
                          data-testid={`graph-consult-target-${target}`}
                          className="inline-flex items-center rounded border border-zinc-800 bg-[#121215] px-2 py-0.5 text-[10px] text-zinc-400"
                        >
                          {target}
                        </span>
                      );
                    })}
                  </div>
                ) : null}
              </div>

              <div className="space-y-1.5 border-t border-zinc-800/80 pt-2 md:border-l md:border-t-0 md:pl-3 md:pt-0">
                <div className="text-[10px] font-medium uppercase tracking-wide text-zinc-400">
                  Recorded turn outputs
                </div>
                {inspectedTurn.outputs.length > 0 ? (
                  <div className="space-y-1.5">
                    {inspectedTurn.outputs.map((output) => (
                      <div
                        key={output.id}
                        className="rounded border border-zinc-800 bg-[#121215] px-2.5 py-1.5"
                      >
                        <div className="flex items-center justify-between gap-2">
                          <span className="font-medium text-zinc-200">
                            {output.label}
                          </span>
                          <span className="rounded border border-zinc-700 bg-zinc-900 px-1.5 py-0.5 text-[9px] text-zinc-300">
                            {output.kind}
                          </span>
                        </div>
                        <p className="mt-0.5 text-[11px] text-zinc-400">
                          {output.summary}
                        </p>
                      </div>
                    ))}
                  </div>
                ) : (
                  <div className="rounded border border-dashed border-zinc-800 px-2.5 py-2 text-[11px] text-zinc-500">
                    No recorded outputs yet.
                  </div>
                )}
              </div>
            </div>
          ) : inspectedTurn.outputs.length > 0 ? (
            <div className="space-y-1.5 rounded-lg border border-zinc-800/90 bg-[#0b0b0d] p-3">
              <div className="text-[10px] font-medium uppercase tracking-wide text-zinc-400">
                Recorded turn outputs
              </div>
              {inspectedTurn.outputs.map((output) => (
                <div
                  key={output.id}
                  className="rounded border border-zinc-800 bg-[#121215] px-2.5 py-1.5"
                >
                  <div className="flex items-center justify-between gap-2">
                    <span className="font-medium text-zinc-200">
                      {output.label}
                    </span>
                    <span className="rounded border border-zinc-700 bg-zinc-900 px-1.5 py-0.5 text-[9px] text-zinc-300">
                      {output.kind}
                    </span>
                  </div>
                  <p className="mt-0.5 text-[11px] text-zinc-400">
                    {output.summary}
                  </p>
                </div>
              ))}
            </div>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}
