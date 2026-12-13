import { useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import { getNodeKindTag, isPortCompatible } from '@prometheon/contracts';
import type {
  AgentProfile,
  EdgeInteraction,
  EdgeKind,
  FlowEdge,
  FlowNode,
  FlowTurnDef,
  OutputKind,
  PortSpec,
} from '@prometheon/contracts';
import {
  createStarterAgents,
  useAgentRosterStore,
  useFlowGraphStore,
} from '@prometheon/domain';
import { getOutputKindBadgeStyle } from '@prometheon/nodes';
import {
  ArrowRight,
  LayoutGrid,
  List,
  Plus,
  Sparkles,
  Trash2,
} from 'lucide-react';

export interface FlowGraphListViewProps {
  readonly rosterAgents: readonly AgentProfile[];
  readonly activeTurnFilter: string | null;
  readonly onChangeViewMode: (mode: 'graph' | 'list') => void;
  readonly onAddAgent: (agent: AgentProfile) => void;
}

type EdgeModeOptionValue =
  | 'OutputHandoff'
  | 'Conversation'
  | 'NextRound'
  | 'LoopBack';

function getEdgeModeOptionValue(edge: FlowEdge): EdgeModeOptionValue {
  if (edge.kind === 'LoopBack') {
    return 'LoopBack';
  }
  switch (edge.interaction) {
    case 'Conversation':
      return 'Conversation';
    case 'NextRound':
      return 'NextRound';
    case 'OutputHandoff':
    case undefined:
    case null:
      return 'OutputHandoff';
    default:
      return edge.interaction satisfies never;
  }
}

function getEdgeModeUpdateArgs(value: EdgeModeOptionValue): {
  readonly kind: EdgeKind;
  readonly interaction?: EdgeInteraction;
} {
  switch (value) {
    case 'OutputHandoff':
      return { kind: 'Forward', interaction: 'OutputHandoff' };
    case 'Conversation':
      return { kind: 'Forward', interaction: 'Conversation' };
    case 'NextRound':
      return { kind: 'Forward', interaction: 'NextRound' };
    case 'LoopBack':
      return { kind: 'LoopBack' };
    default:
      return value satisfies never;
  }
}

function isEdgeModeOptionValue(value: string): value is EdgeModeOptionValue {
  return (
    value === 'OutputHandoff' ||
    value === 'Conversation' ||
    value === 'NextRound' ||
    value === 'LoopBack'
  );
}

interface NodeKindBadgeInfo {
  readonly label: string;
  readonly className: string;
}

function getNodeKindBadgeInfo(node: FlowNode): NodeKindBadgeInfo {
  const tag = getNodeKindTag(node.kind);
  switch (tag) {
    case 'Start':
      return {
        label: '▷ Start',
        className: 'border-zinc-700 bg-zinc-800/80 text-zinc-200',
      };
    case 'End':
      return {
        label: '□ End',
        className: 'border-emerald-500/35 bg-emerald-500/15 text-emerald-300',
      };
    case 'Input': {
      const media = node.ui_meta?.input_media_kind;
      const suffix =
        media !== undefined && media !== null ? ` · ${media}` : '';
      return {
        label: `Input${suffix}`,
        className: 'border-sky-500/35 bg-sky-500/15 text-sky-300',
      };
    }
    case 'Harness':
      if (node.ui_meta?.gate_role === 'AutoDecision') {
        return {
          label: '◇ Auto Gate',
          className: 'border-zinc-600 bg-zinc-800/90 text-zinc-200',
        };
      }
      return {
        label: node.ui_meta?.agent_role ?? 'Agent',
        className: 'border-cyan-500/35 bg-cyan-500/15 text-cyan-300',
      };
    case 'LoopController':
      return {
        label: '⇄ Loop',
        className: 'border-amber-500/35 bg-amber-500/15 text-amber-300',
      };
    default:
      return tag satisfies never;
  }
}

function resolveNodeOutputKind(node: FlowNode): OutputKind {
  const metaOutput = node.ui_meta?.agent_output_kind;
  if (metaOutput !== undefined && metaOutput !== null) {
    return metaOutput;
  }
  const firstOutputType = node.outputs[0]?.data_type;
  switch (firstOutputType) {
    case 'Text':
      return 'Text';
    case 'Json':
      return 'Data';
    case 'Asset':
      return 'Asset';
    case 'Workspace':
      return 'Code';
    case 'Any':
    case undefined:
      return 'Any';
    default:
      return firstOutputType satisfies never;
  }
}

export function FlowGraphListView(
  props: FlowGraphListViewProps,
): ReactElement {
  const { rosterAgents, activeTurnFilter, onChangeViewMode, onAddAgent } =
    props;

  const flowName = useFlowGraphStore((state) => state.name);
  const flowUiMeta = useFlowGraphStore((state) => state.flowUiMeta);
  const nodes = useFlowGraphStore((state) => state.nodes);
  const edges = useFlowGraphStore((state) => state.edges);
  const selectedNodeId = useFlowGraphStore((state) => state.selectedNodeId);
  const lastConnectionError = useFlowGraphStore(
    (state) => state.lastConnectionError,
  );
  const selectNode = useFlowGraphStore((state) => state.selectNode);
  const assignNodeToTurn = useFlowGraphStore((state) => state.assignNodeToTurn);
  const quickConnectNewAgent = useFlowGraphStore(
    (state) => state.quickConnectNewAgent,
  );
  const removeNode = useFlowGraphStore((state) => state.removeNode);
  const connectEdge = useFlowGraphStore((state) => state.connectEdge);
  const updateEdgeModeAndInteraction = useFlowGraphStore(
    (state) => state.updateEdgeModeAndInteraction,
  );
  const removeEdge = useFlowGraphStore((state) => state.removeEdge);
  const autoLayoutGraph = useFlowGraphStore((state) => state.autoLayoutGraph);
  const storeAgents = useAgentRosterStore((state) => state.agents);

  const [manualSourceId, setManualSourceId] = useState<string>('');
  const [manualTargetId, setManualTargetId] = useState<string>('');
  const [manualMode, setManualMode] =
    useState<EdgeModeOptionValue>('OutputHandoff');

  const orderedTurns = useMemo<readonly FlowTurnDef[]>(() => {
    const turns = flowUiMeta?.turns ?? [];
    return [...turns].sort((a, b) => a.order_index - b.order_index);
  }, [flowUiMeta]);

  const nodeLabelById = useMemo<ReadonlyMap<string, string>>(() => {
    const map = new Map<string, string>();
    for (const node of nodes) {
      map.set(node.id, node.label);
    }
    return map;
  }, [nodes]);

  const defaultAgent = useMemo<AgentProfile | undefined>(
    () =>
      rosterAgents[0] ?? storeAgents[0] ?? createStarterAgents()[0] ?? undefined,
    [rosterAgents, storeAgents],
  );

  const connectableSourceNodes = useMemo<readonly FlowNode[]>(
    () =>
      nodes.filter((node) => !('End' in node.kind) && node.outputs.length > 0),
    [nodes],
  );

  const connectableTargetNodes = useMemo<readonly FlowNode[]>(
    () =>
      nodes.filter((node) => !('End' in node.kind) && node.inputs.length > 0),
    [nodes],
  );

  const effectiveSourceId = connectableSourceNodes.some(
    (node) => node.id === manualSourceId,
  )
    ? manualSourceId
    : (connectableSourceNodes[0]?.id ?? '');

  const effectiveTargetId = connectableTargetNodes.some(
    (node) => node.id === manualTargetId,
  )
    ? manualTargetId
    : (connectableTargetNodes.find((node) => node.id !== effectiveSourceId)
        ?.id ??
      connectableTargetNodes[0]?.id ??
      '');

  const handleCreateManualConnection = (): void => {
    const sourceNode = connectableSourceNodes.find(
      (node) => node.id === effectiveSourceId,
    );
    const targetNode = connectableTargetNodes.find(
      (node) => node.id === effectiveTargetId,
    );
    if (sourceNode === undefined || targetNode === undefined) {
      return;
    }

    let chosenSourcePort: PortSpec | undefined;
    let chosenTargetPort: PortSpec | undefined;

    if (manualMode === 'LoopBack') {
      chosenTargetPort =
        targetNode.inputs.find((port) => port.is_loop_feedback) ??
        targetNode.inputs[0];
      chosenSourcePort =
        sourceNode.outputs.find((port) => port.id === 'result') ??
        sourceNode.outputs.find(
          (port) =>
            chosenTargetPort !== undefined &&
            isPortCompatible(port.data_type, chosenTargetPort.data_type),
        ) ??
        sourceNode.outputs[0];
    } else {
      for (const sourcePort of sourceNode.outputs) {
        const compatibleTarget = targetNode.inputs.find(
          (targetPort) =>
            !targetPort.is_loop_feedback &&
            isPortCompatible(sourcePort.data_type, targetPort.data_type),
        );
        if (compatibleTarget !== undefined) {
          chosenSourcePort = sourcePort;
          chosenTargetPort = compatibleTarget;
          break;
        }
      }
      chosenSourcePort ??= sourceNode.outputs[0];
      chosenTargetPort ??= targetNode.inputs[0];
    }

    if (chosenSourcePort === undefined || chosenTargetPort === undefined) {
      return;
    }

    const args = getEdgeModeUpdateArgs(manualMode);
    connectEdge({
      sourceNode: sourceNode.id,
      sourcePort: chosenSourcePort.id,
      targetNode: targetNode.id,
      targetPort: chosenTargetPort.id,
      kind: args.kind,
      ...(args.interaction !== undefined
        ? { interaction: args.interaction }
        : {}),
    });
  };

  return (
    <div
      data-testid="flow-graph-list-view"
      className="min-h-full bg-[#0b0b0d] p-4 text-zinc-100"
    >
      <div className="mx-auto max-w-6xl space-y-5">
        {/* Top bar */}
        <header className="flex flex-wrap items-center justify-between gap-3 rounded-xl border border-zinc-800 bg-[#121215] px-4 py-3">
          <div className="space-y-0.5">
            <div className="flex items-center gap-2">
              <h2 className="text-sm font-semibold text-zinc-100">
                {flowName}
              </h2>
              <span className="rounded-full border border-zinc-800 bg-[#0b0b0d] px-2 py-0.5 font-mono text-[10px] text-zinc-400">
                {`${String(nodes.length)} nodes · ${String(edges.length)} connections`}
              </span>
            </div>
            <p className="text-xs text-zinc-400">
              Manage turn assignments, node connections, and step flow structure.
            </p>
          </div>

          <div className="flex flex-wrap items-center gap-2">
            {defaultAgent !== undefined ? (
              <button
                type="button"
                data-testid="flow-list-quick-add-agent"
                onClick={(): void => {
                  onAddAgent(defaultAgent);
                }}
                className="inline-flex h-8 cursor-pointer items-center gap-1.5 rounded-lg border border-zinc-700 bg-[#0b0b0d] px-3 text-xs font-medium text-zinc-100 transition-colors hover:border-zinc-500 hover:bg-zinc-900"
              >
                <Plus className="h-3.5 w-3.5 text-sky-400" aria-hidden="true" />
                <span>Quick Add Agent</span>
              </button>
            ) : null}

            <button
              type="button"
              data-testid="flow-list-tidy-layout"
              onClick={(): void => {
                autoLayoutGraph();
              }}
              className="inline-flex h-8 cursor-pointer items-center gap-1.5 rounded-lg border border-zinc-800 bg-[#0b0b0d] px-3 text-xs font-medium text-zinc-300 transition-colors hover:border-zinc-600 hover:text-zinc-100"
            >
              <Sparkles className="h-3.5 w-3.5 text-zinc-400" aria-hidden="true" />
              <span>Tidy graph layout</span>
            </button>

            <div
              role="group"
              aria-label="Flow view mode"
              className="inline-flex items-center rounded-lg border border-zinc-800 bg-[#0b0b0d] p-0.5"
            >
              <button
                type="button"
                data-testid="flow-list-back-to-graph"
                aria-pressed={false}
                onClick={(): void => {
                  onChangeViewMode('graph');
                }}
                className="inline-flex h-7 cursor-pointer items-center gap-1.5 rounded-md px-2.5 text-xs font-medium text-zinc-400 transition-colors hover:text-zinc-100"
              >
                <LayoutGrid className="h-3.5 w-3.5" aria-hidden="true" />
                <span>Graph</span>
              </button>
              <button
                type="button"
                data-testid="flow-list-mode-active"
                aria-pressed={true}
                onClick={(): void => {
                  onChangeViewMode('list');
                }}
                className="inline-flex h-7 cursor-pointer items-center gap-1.5 rounded-md bg-zinc-800 px-2.5 text-xs font-semibold text-zinc-100"
              >
                <List className="h-3.5 w-3.5" aria-hidden="true" />
                <span>List</span>
              </button>
            </div>
          </div>
        </header>

        {lastConnectionError !== null ? (
          <div
            role="alert"
            className="rounded-lg border border-rose-500/40 bg-rose-500/10 px-3 py-2 text-xs text-rose-200"
          >
            {lastConnectionError}
          </div>
        ) : null}

        {/* Nodes & Turns Table */}
        <section className="overflow-hidden rounded-xl border border-zinc-800 bg-[#121215]">
          <div className="flex items-center justify-between border-b border-zinc-800 px-4 py-2.5">
            <h3 className="text-xs font-semibold uppercase tracking-wider text-zinc-300">
              Nodes & Turns
            </h3>
            {activeTurnFilter !== null ? (
              <span className="text-[11px] text-sky-300">
                Highlighting active turn filter
              </span>
            ) : null}
          </div>
          <div className="overflow-x-auto">
            <table
              data-testid="flow-list-nodes-table"
              className="w-full border-collapse text-left text-xs"
            >
              <thead>
                <tr className="border-b border-zinc-800/80 bg-[#0b0b0d]/60 text-[11px] font-medium uppercase tracking-wider text-zinc-400">
                  <th className="px-4 py-2.5">Node</th>
                  <th className="px-4 py-2.5">Kind / Role</th>
                  <th className="px-4 py-2.5">Output</th>
                  <th className="px-4 py-2.5">Turn</th>
                  <th className="px-4 py-2.5 text-right">Actions</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-zinc-800/70">
                {nodes.map((node) => {
                  const kindBadge = getNodeKindBadgeInfo(node);
                  const outputKind = resolveNodeOutputKind(node);
                  const outputStyle = getOutputKindBadgeStyle(outputKind);
                  const isStart = 'Start' in node.kind;
                  const isEnd = 'End' in node.kind;
                  const isStartOrEnd = isStart || isEnd;
                  const isSelected = selectedNodeId === node.id;
                  const matchesActiveTurn =
                    activeTurnFilter !== null &&
                    node.ui_meta?.turn_id === activeTurnFilter;

                  return (
                    <tr
                      key={node.id}
                      data-testid={`flow-list-node-row-${node.id}`}
                      className={
                        isSelected
                          ? 'bg-zinc-800/45'
                          : matchesActiveTurn
                            ? 'bg-sky-500/5 hover:bg-zinc-900/60'
                            : 'hover:bg-zinc-900/50'
                      }
                    >
                      <td className="px-4 py-2.5">
                        <button
                          type="button"
                          data-testid={`flow-list-inspect-node-${node.id}`}
                          onClick={(): void => {
                            selectNode(node.id);
                          }}
                          className="cursor-pointer text-left font-medium text-zinc-100 underline-offset-2 hover:text-sky-300 hover:underline"
                        >
                          {node.label}
                        </button>
                        <div className="font-mono text-[10px] text-zinc-500">
                          {node.id}
                        </div>
                      </td>
                      <td className="px-4 py-2.5">
                        <span
                          className={`inline-flex items-center rounded-full border px-2 py-0.5 text-[10px] font-medium ${kindBadge.className}`}
                        >
                          {kindBadge.label}
                        </span>
                      </td>
                      <td className="px-4 py-2.5">
                        <span
                          className={`inline-flex items-center rounded-full border px-2 py-0.5 text-[10px] font-medium ${outputStyle.className}`}
                        >
                          {outputStyle.label}
                        </span>
                      </td>
                      <td className="px-4 py-2.5">
                        {isStart ? (
                          <span
                            data-testid={`flow-list-node-turn-readonly-${node.id}`}
                            className="text-xs text-zinc-400"
                          >
                            Entry anchor
                          </span>
                        ) : isEnd ? (
                          <span
                            data-testid={`flow-list-node-turn-readonly-${node.id}`}
                            className="text-xs text-zinc-400"
                          >
                            Visual termination · Final turn
                          </span>
                        ) : (
                          <select
                            aria-label={`Turn for ${node.label}`}
                            data-testid={`flow-list-node-turn-${node.id}`}
                            value={node.ui_meta?.turn_id ?? ''}
                            onChange={(event): void => {
                              const nextTurnId = event.currentTarget.value;
                              assignNodeToTurn(
                                node.id,
                                nextTurnId.length > 0 ? nextTurnId : null,
                              );
                            }}
                            className="h-7 rounded-md border border-zinc-800 bg-[#0b0b0d] px-2 text-xs text-zinc-200 focus:border-zinc-600 focus:outline-none"
                          >
                            <option value="">Unassigned</option>
                            {orderedTurns.map((turn) => (
                              <option key={turn.id} value={turn.id}>
                                {turn.title}
                              </option>
                            ))}
                          </select>
                        )}
                      </td>
                      <td className="px-4 py-2.5 text-right">
                        <div className="inline-flex items-center justify-end gap-1.5">
                          {!isEnd ? (
                            <button
                              type="button"
                              data-testid={`flow-list-connect-next-${node.id}`}
                              onClick={(): void => {
                                quickConnectNewAgent(node.id, defaultAgent);
                              }}
                              className="inline-flex h-7 cursor-pointer items-center gap-1 rounded-md border border-zinc-800 bg-[#0b0b0d] px-2 text-[11px] font-medium text-zinc-200 transition-colors hover:border-zinc-600 hover:bg-zinc-800"
                            >
                              <Plus className="h-3 w-3 text-sky-400" aria-hidden="true" />
                              <span>Connect next</span>
                            </button>
                          ) : null}
                          {!isStartOrEnd ? (
                            <button
                              type="button"
                              data-testid={`flow-list-remove-node-${node.id}`}
                              onClick={(): void => {
                                removeNode(node.id);
                              }}
                              className="inline-flex h-7 cursor-pointer items-center gap-1 rounded-md border border-zinc-800 bg-[#0b0b0d] px-2 text-[11px] font-medium text-zinc-400 transition-colors hover:border-rose-500/40 hover:bg-rose-500/10 hover:text-rose-200"
                            >
                              <Trash2 className="h-3 w-3" aria-hidden="true" />
                              <span>Remove</span>
                            </button>
                          ) : null}
                        </div>
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        </section>

        {/* Connections Table */}
        <section className="overflow-hidden rounded-xl border border-zinc-800 bg-[#121215]">
          <div className="flex flex-wrap items-center justify-between gap-2 border-b border-zinc-800 px-4 py-2.5">
            <h3 className="text-xs font-semibold uppercase tracking-wider text-zinc-300">
              Connections
            </h3>

            {connectableSourceNodes.length > 0 &&
            connectableTargetNodes.length > 0 ? (
              <div
                data-testid="flow-list-manual-connect"
                className="flex flex-wrap items-center gap-1.5"
              >
                <select
                  aria-label="Source node for manual connection"
                  data-testid="flow-list-connect-source"
                  value={effectiveSourceId}
                  onChange={(event): void => {
                    setManualSourceId(event.currentTarget.value);
                  }}
                  className="h-7 rounded-md border border-zinc-800 bg-[#0b0b0d] px-2 text-xs text-zinc-200 focus:border-zinc-600 focus:outline-none"
                >
                  {connectableSourceNodes.map((node) => (
                    <option key={node.id} value={node.id}>
                      {node.label}
                    </option>
                  ))}
                </select>
                <ArrowRight
                  className="h-3 w-3 shrink-0 text-zinc-500"
                  aria-hidden="true"
                />
                <select
                  aria-label="Target node for manual connection"
                  data-testid="flow-list-connect-target"
                  value={effectiveTargetId}
                  onChange={(event): void => {
                    setManualTargetId(event.currentTarget.value);
                  }}
                  className="h-7 rounded-md border border-zinc-800 bg-[#0b0b0d] px-2 text-xs text-zinc-200 focus:border-zinc-600 focus:outline-none"
                >
                  {connectableTargetNodes.map((node) => (
                    <option key={node.id} value={node.id}>
                      {node.label}
                    </option>
                  ))}
                </select>
                <select
                  aria-label="Mode for manual connection"
                  data-testid="flow-list-connect-mode"
                  value={manualMode}
                  onChange={(event): void => {
                    const raw = event.currentTarget.value;
                    if (isEdgeModeOptionValue(raw)) {
                      setManualMode(raw);
                    }
                  }}
                  className="h-7 rounded-md border border-zinc-800 bg-[#0b0b0d] px-2 text-xs text-zinc-200 focus:border-zinc-600 focus:outline-none"
                >
                  <option value="OutputHandoff">Output handoff</option>
                  <option value="Conversation">Talk line</option>
                  <option value="NextRound">Next round</option>
                  <option value="LoopBack">Loop back</option>
                </select>
                <button
                  type="button"
                  data-testid="flow-list-connect-submit"
                  onClick={handleCreateManualConnection}
                  className="inline-flex h-7 cursor-pointer items-center gap-1 rounded-md border border-zinc-700 bg-[#0b0b0d] px-2.5 text-[11px] font-medium text-zinc-100 transition-colors hover:border-zinc-500 hover:bg-zinc-800"
                >
                  <Plus className="h-3 w-3 text-sky-400" aria-hidden="true" />
                  <span>Connect</span>
                </button>
              </div>
            ) : null}
          </div>
          {edges.length === 0 ? (
            <div className="px-4 py-6 text-center text-xs text-zinc-500">
              No connections yet. Use "+ Connect next" above or switch back to Graph view to wire nodes.
            </div>
          ) : (
            <div className="overflow-x-auto">
              <table
                data-testid="flow-list-edges-table"
                className="w-full border-collapse text-left text-xs"
              >
                <thead>
                  <tr className="border-b border-zinc-800/80 bg-[#0b0b0d]/60 text-[11px] font-medium uppercase tracking-wider text-zinc-400">
                    <th className="px-4 py-2.5">Source</th>
                    <th className="px-4 py-2.5">Target</th>
                    <th className="px-4 py-2.5">Mode</th>
                    <th className="px-4 py-2.5 text-right">Actions</th>
                  </tr>
                </thead>
                <tbody className="divide-y divide-zinc-800/70">
                  {edges.map((edge) => {
                    const sourceLabel =
                      nodeLabelById.get(edge.source_node) ?? edge.source_node;
                    const targetLabel =
                      nodeLabelById.get(edge.target_node) ?? edge.target_node;
                    const modeValue = getEdgeModeOptionValue(edge);

                    return (
                      <tr
                        key={edge.id}
                        data-testid={`flow-list-edge-row-${edge.id}`}
                        className="hover:bg-zinc-900/50"
                      >
                        <td className="px-4 py-2.5">
                          <span className="font-medium text-zinc-100">
                            {sourceLabel}
                          </span>
                          <span className="ml-1.5 font-mono text-[10px] text-zinc-500">
                            {edge.source_port}
                          </span>
                        </td>
                        <td className="px-4 py-2.5">
                          <span className="inline-flex items-center gap-1.5">
                            <ArrowRight
                              className="h-3 w-3 text-zinc-500"
                              aria-hidden="true"
                            />
                            <span className="font-medium text-zinc-100">
                              {targetLabel}
                            </span>
                            <span className="font-mono text-[10px] text-zinc-500">
                              {edge.target_port}
                            </span>
                          </span>
                        </td>
                        <td className="px-4 py-2.5">
                          <select
                            aria-label={`Connection mode for ${sourceLabel} to ${targetLabel}`}
                            data-testid={`flow-list-edge-mode-${edge.id}`}
                            value={modeValue}
                            onChange={(event): void => {
                              const raw = event.currentTarget.value;
                              if (!isEdgeModeOptionValue(raw)) {
                                return;
                              }
                              const args = getEdgeModeUpdateArgs(raw);
                              updateEdgeModeAndInteraction(
                                edge.id,
                                args.kind,
                                args.interaction,
                              );
                            }}
                            className="h-7 rounded-md border border-zinc-800 bg-[#0b0b0d] px-2 text-xs text-zinc-200 focus:border-zinc-600 focus:outline-none"
                          >
                            <option value="OutputHandoff">Output handoff</option>
                            <option value="Conversation">Talk line</option>
                            <option value="NextRound">Next round</option>
                            <option value="LoopBack">Loop back</option>
                          </select>
                        </td>
                        <td className="px-4 py-2.5 text-right">
                          <button
                            type="button"
                            data-testid={`flow-list-remove-edge-${edge.id}`}
                            onClick={(): void => {
                              removeEdge(edge.id);
                            }}
                            className="inline-flex h-7 cursor-pointer items-center gap-1 rounded-md border border-zinc-800 bg-[#0b0b0d] px-2 text-[11px] font-medium text-zinc-400 transition-colors hover:border-rose-500/40 hover:bg-rose-500/10 hover:text-rose-200"
                          >
                            <Trash2 className="h-3 w-3" aria-hidden="true" />
                            <span>Delete</span>
                          </button>
                        </td>
                      </tr>
                    );
                  })}
                </tbody>
              </table>
            </div>
          )}
        </section>
      </div>
    </div>
  );
}
