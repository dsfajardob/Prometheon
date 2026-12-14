import { useMemo, useState } from 'react';
import type { DragEvent, ReactElement } from 'react';
import type {
  AgentProfile,
  NodeKindTag,
  OutputContract,
  OutputKind,
} from '@prometheon/contracts';
import { createStarterAgents, useFlowGraphStore } from '@prometheon/domain';
import { getOutputKindBadgeStyle } from '@prometheon/nodes';
import {
  Bot,
  Diamond,
  FileInput,
  GripVertical,
  Plus,
  Repeat,
  Search,
} from 'lucide-react';

export const FLOW_PALETTE_MIME_TYPE: string = 'application/prometheon-flow-palette';

export type FlowPaletteNodeKind = NodeKindTag | 'AutoGate';

export type FlowPaletteDropPayload =
  | {
      readonly type: 'agent';
      readonly agentId: string;
    }
  | {
      readonly type: 'node';
      readonly kind: FlowPaletteNodeKind;
    };

export interface FlowGraphPaletteSidebarProps {
  readonly rosterAgents: readonly AgentProfile[];
  readonly onAddNodeKind: (kind: FlowPaletteNodeKind) => void;
  readonly onAddAgent: (agent: AgentProfile) => void;
  readonly usedTurnCountByAgentId?: ReadonlyMap<string, number> | undefined;
}

interface PaletteNodeOption {
  readonly kind: FlowPaletteNodeKind;
  readonly label: string;
  readonly subtitle: string;
  readonly testId: string;
  readonly icon: ReactElement;
}

const PALETTE_NODE_OPTIONS: readonly PaletteNodeOption[] = [
  {
    kind: 'Input',
    label: 'Input',
    subtitle: 'Workspace / Text / Code / Image / Video',
    testId: 'palette-add-input',
    icon: <FileInput className="h-3.5 w-3.5 text-sky-400" aria-hidden="true" />,
  },
  {
    kind: 'Harness',
    label: 'Agent',
    subtitle: 'Generic CLI harness node',
    testId: 'palette-add-harness',
    icon: <Bot className="h-3.5 w-3.5 text-cyan-400" aria-hidden="true" />,
  },
  {
    kind: 'LoopController',
    label: '⇄ Loop',
    subtitle: 'Bounded cycle package',
    testId: 'palette-add-loop',
    icon: <Repeat className="h-3.5 w-3.5 text-amber-400" aria-hidden="true" />,
  },
  {
    kind: 'AutoGate',
    label: '◇ Auto Gate',
    subtitle: 'select · auto decision gate',
    testId: 'palette-add-gate',
    icon: <Diamond className="h-3.5 w-3.5 text-zinc-300" aria-hidden="true" />,
  },
];

function resolveOutputKind(contract: OutputContract): OutputKind {
  switch (contract.kind) {
    case 'any':
      return 'Any';
    case 'text':
      return 'Text';
    case 'code':
      return 'Code';
    case 'data':
      return 'Data';
    case 'verdict':
      return 'Verdict';
    case 'asset':
      return 'Asset';
    case 'cards':
      return 'Cards';
    default: {
      const unreachable: never = contract;
      throw new Error(`Unsupported output contract: ${String(unreachable)}`);
    }
  }
}

function resolveAgentDotColor(iconColor: string | null | undefined): string {
  if (iconColor === undefined || iconColor === null || iconColor.trim().length === 0) {
    return '#64748b';
  }
  const trimmed = iconColor.trim();
  if (trimmed.startsWith('#')) {
    return trimmed;
  }
  switch (trimmed.toLowerCase()) {
    case 'rose':
      return '#f43f5e';
    case 'emerald':
      return '#10b981';
    case 'sky':
      return '#0ea5e9';
    case 'indigo':
      return '#6366f1';
    case 'violet':
      return '#8b5cf6';
    case 'amber':
      return '#f59e0b';
    default:
      return '#94a3b8';
  }
}

function setPaletteDragPayload(
  event: DragEvent<HTMLElement>,
  payload: FlowPaletteDropPayload,
): void {
  if (event.dataTransfer !== null) {
    event.dataTransfer.setData(FLOW_PALETTE_MIME_TYPE, JSON.stringify(payload));
    event.dataTransfer.effectAllowed = 'copy';
  }
}

export function FlowGraphPaletteSidebar(
  props: FlowGraphPaletteSidebarProps,
): ReactElement {
  const { rosterAgents, onAddNodeKind, onAddAgent, usedTurnCountByAgentId } =
    props;
  const [searchQuery, setSearchQuery] = useState<string>('');
  const graphNodes = useFlowGraphStore((state) => state.nodes);

  const derivedTurnCountByAgentId = useMemo<ReadonlyMap<string, number>>(() => {
    const turnsByAgentId = new Map<string, Set<string>>();
    for (const node of graphNodes) {
      if ('Start' in node.kind || 'End' in node.kind) {
        continue;
      }
      const agentId = node.ui_meta?.agent_id?.trim() ?? '';
      if (agentId.length === 0) {
        continue;
      }
      const turnKey =
        node.ui_meta?.turn_id !== undefined &&
        node.ui_meta.turn_id !== null &&
        node.ui_meta.turn_id.trim().length > 0
          ? node.ui_meta.turn_id.trim()
          : `__unassigned__:${node.id}`;
      let turnSet = turnsByAgentId.get(agentId);
      if (turnSet === undefined) {
        turnSet = new Set<string>();
        turnsByAgentId.set(agentId, turnSet);
      }
      turnSet.add(turnKey);
    }
    const counts = new Map<string, number>();
    for (const [agentId, turnSet] of turnsByAgentId.entries()) {
      counts.set(agentId, turnSet.size);
    }
    return counts;
  }, [graphNodes]);

  const activeTurnCountByAgentId =
    usedTurnCountByAgentId ?? derivedTurnCountByAgentId;

  const availableAgents = useMemo<readonly AgentProfile[]>(
    () => (rosterAgents.length > 0 ? rosterAgents : createStarterAgents()),
    [rosterAgents],
  );

  const normalizedQuery = searchQuery.trim().toLowerCase();

  const filteredAgents = useMemo<readonly AgentProfile[]>(() => {
    if (normalizedQuery.length === 0) {
      return availableAgents;
    }
    return availableAgents.filter((agent) => {
      const runtimeText =
        agent.runtime.runtime_kind === 'cli_harness'
          ? `${agent.runtime.provider} ${agent.runtime.model}`
          : agent.runtime.source_path;
      return (
        agent.name.toLowerCase().includes(normalizedQuery) ||
        agent.role.toLowerCase().includes(normalizedQuery) ||
        runtimeText.toLowerCase().includes(normalizedQuery)
      );
    });
  }, [availableAgents, normalizedQuery]);

  const cliHarnesses = useMemo<readonly AgentProfile[]>(
    () =>
      filteredAgents.filter((agent) => agent.ui_meta?.category === 'Cli'),
    [filteredAgents],
  );

  const roleAndCustomAgents = useMemo<readonly AgentProfile[]>(
    () =>
      filteredAgents.filter((agent) => agent.ui_meta?.category !== 'Cli'),
    [filteredAgents],
  );

  const renderAgentRow = (agent: AgentProfile): ReactElement => {
    const outputKind = resolveOutputKind(agent.output_contract);
    const outputStyle = getOutputKindBadgeStyle(outputKind);
    const dotColor = resolveAgentDotColor(agent.ui_meta?.icon_color);
    const usedTurnCount = activeTurnCountByAgentId.get(agent.id) ?? 0;
    const runtimeSummary =
      agent.runtime.runtime_kind === 'cli_harness'
        ? `${agent.runtime.provider} · ${agent.runtime.model}`
        : agent.runtime.source_path;

    return (
      <div
        key={agent.id}
        data-testid={`palette-drag-agent-${agent.id}`}
        draggable
        onDragStart={(event): void => {
          setPaletteDragPayload(event, { type: 'agent', agentId: agent.id });
        }}
        className="group flex items-center justify-between gap-2 rounded-lg border border-zinc-800/90 bg-[#121215] px-2.5 py-2 transition-colors hover:border-zinc-700 hover:bg-zinc-900/90 cursor-grab active:cursor-grabbing"
      >
        <div className="flex min-w-0 flex-1 items-start gap-2">
          <span
            aria-hidden="true"
            style={{ backgroundColor: dotColor }}
            className="mt-1.5 h-2 w-2 shrink-0 rounded-full"
          />
          <div className="min-w-0 flex-1 space-y-0.5">
            <div className="flex items-center justify-between gap-1">
              <span className="truncate text-xs font-medium text-zinc-100">
                {agent.name}
              </span>
              <span
                className={`inline-flex shrink-0 items-center rounded-full border px-1.5 py-0.5 text-[9px] font-medium leading-none ${outputStyle.className}`}
              >
                {outputStyle.label}
              </span>
            </div>
            <div className="flex items-center justify-between gap-1.5">
              <p
                title={runtimeSummary}
                className="min-w-0 truncate font-mono text-[10px] text-zinc-400"
              >
                {runtimeSummary}
              </p>
              {usedTurnCount > 0 ? (
                <span
                  data-testid={`palette-agent-turns-${agent.id}`}
                  className="inline-flex shrink-0 items-center rounded border border-amber-500/30 bg-amber-500/10 px-1 py-0.5 text-[9px] font-medium leading-none text-amber-200/90"
                >
                  {usedTurnCount === 1
                    ? 'In 1 turn'
                    : `In ${String(usedTurnCount)} turns`}
                </span>
              ) : null}
            </div>
          </div>
        </div>

        <button
          type="button"
          data-testid={`palette-click-agent-${agent.id}`}
          aria-label={`Add ${agent.name} to graph`}
          title={`Add ${agent.name} to graph`}
          onClick={(): void => {
            onAddAgent(agent);
          }}
          className="inline-flex h-6 w-6 shrink-0 cursor-pointer items-center justify-center rounded border border-zinc-800 bg-[#0b0b0d] text-zinc-300 transition-colors hover:border-zinc-600 hover:bg-zinc-800 hover:text-zinc-100"
        >
          <Plus className="h-3 w-3" aria-hidden="true" />
        </button>
      </div>
    );
  };

  return (
    <aside
      data-testid="flow-graph-palette-sidebar"
      aria-label="Flow nodes and agents palette"
      className="prometheon-sidebar-scroll flex h-full w-64 shrink-0 flex-col overflow-y-auto border-r border-zinc-800/90 bg-[#101013] p-3 text-zinc-100"
    >
      {/* Section A: Nodes */}
      <section aria-label="Nodes palette" className="space-y-2">
        <div className="flex items-center justify-between">
          <h2 className="text-[11px] font-semibold uppercase tracking-wider text-zinc-300">
            Nodes
          </h2>
          <span className="text-[10px] text-zinc-500">Drag or click +</span>
        </div>

        <div className="grid grid-cols-1 gap-1.5">
          {PALETTE_NODE_OPTIONS.map((option) => (
            <button
              key={option.kind}
              type="button"
              draggable
              data-testid={option.testId}
              onDragStart={(event): void => {
                setPaletteDragPayload(event, {
                  type: 'node',
                  kind: option.kind,
                });
              }}
              onClick={(): void => {
                onAddNodeKind(option.kind);
              }}
              className="flex w-full cursor-pointer items-center justify-between gap-2 rounded-lg border border-zinc-800/90 bg-[#121215] px-2.5 py-1.5 text-left transition-colors hover:border-zinc-700 hover:bg-zinc-900"
            >
              <div className="flex min-w-0 items-center gap-2">
                <GripVertical
                  className="h-3 w-3 shrink-0 text-zinc-600"
                  aria-hidden="true"
                />
                {option.icon}
                <div className="min-w-0">
                  <div className="truncate text-xs font-medium text-zinc-100">
                    {option.label}
                  </div>
                  <div className="truncate text-[10px] text-zinc-500">
                    {option.subtitle}
                  </div>
                </div>
              </div>
              <Plus
                className="h-3.5 w-3.5 shrink-0 text-zinc-400"
                aria-hidden="true"
              />
            </button>
          ))}
        </div>
      </section>

      <div className="my-3 h-px bg-zinc-800/80" aria-hidden="true" />

      {/* Section B: Agents */}
      <section aria-label="Agents palette" className="flex min-h-0 flex-1 flex-col space-y-2.5">
        <div className="flex items-center justify-between">
          <h2 className="text-[11px] font-semibold uppercase tracking-wider text-zinc-300">
            Agents
          </h2>
          <span className="text-[10px] text-zinc-500">
            {`${String(availableAgents.length)} available`}
          </span>
        </div>

        <div className="relative flex items-center">
          <Search
            className="pointer-events-none absolute left-2.5 h-3.5 w-3.5 text-zinc-500"
            aria-hidden="true"
          />
          <input
            type="text"
            aria-label="Search palette agents"
            data-testid="palette-agent-search"
            value={searchQuery}
            onChange={(event): void => {
              setSearchQuery(event.target.value);
            }}
            placeholder="Filter harnesses & agents..."
            className="h-7 w-full rounded-md border border-zinc-800 bg-[#0b0b0d] pr-2 pl-8 text-xs text-zinc-100 placeholder:text-zinc-500 focus:border-zinc-600 focus:outline-none"
          />
        </div>

        <div className="space-y-3 pb-2">
          {cliHarnesses.length > 0 ? (
            <div className="space-y-1.5">
              <div className="text-[10px] font-semibold uppercase tracking-wider text-zinc-500">
                CLI Harnesses
              </div>
              <div className="space-y-1.5">
                {cliHarnesses.map((agent) => renderAgentRow(agent))}
              </div>
            </div>
          ) : null}

          {roleAndCustomAgents.length > 0 ? (
            <div className="space-y-1.5">
              <div className="text-[10px] font-semibold uppercase tracking-wider text-zinc-500">
                Agents
              </div>
              <div className="space-y-1.5">
                {roleAndCustomAgents.map((agent) => renderAgentRow(agent))}
              </div>
            </div>
          ) : null}

          {cliHarnesses.length === 0 && roleAndCustomAgents.length === 0 ? (
            <p className="rounded-lg border border-dashed border-zinc-800 px-2.5 py-3 text-center text-[11px] text-zinc-500">
              No agents match "{searchQuery.trim()}".
            </p>
          ) : null}
        </div>
      </section>
    </aside>
  );
}
