import { useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import {
  FLOW_INPUT_SOURCE,
  describeNodeAgent,
  getNodeKindTag,
  getOutputContractKind,
  isPortCompatible,
  nodeContracts,
  nodeInStep,
} from '@prometheon/contracts';
import type {
  AgentId,
  AgentProfile,
  DataFieldType,
  EdgeInteraction,
  EdgeKind,
  FlowEdge,
  FlowNode,
  FlowTurnDef,
  NodeId,
  OutputContract,
  OutputKind,
  PortSpec,
} from '@prometheon/contracts';
import {
  isFlowNodeDisabled,
  projectPipelineLayout,
  useFlowGraphStore,
} from '@prometheon/domain';
import { getOutputKindBadgeStyle } from '@prometheon/nodes';
import { Badge, Icon, formatNumber, getLocale, part, toast, translate, useI18n } from '@prometheon/ui';
import type { MessageKey } from '@prometheon/ui';

const say = (key: MessageKey, params?: Record<string, string>): string => translate(getLocale(), key, params);
import { connectionErrorText } from '../connectionErrorText';
import { resolveFlowEdgePresentation } from './FlowEdgeRenderers';

export interface FlowGraphListViewProps {
  readonly rosterAgents: readonly AgentProfile[];
  readonly activeTurnFilter: string | null;
  readonly onChangeViewMode: (mode: 'graph' | 'list') => void;
  readonly onAddAgent: (agent: AgentProfile) => void;
  readonly onPreloadNode?: ((nodeId: NodeId) => void) | undefined;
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

function getNodeKindBadgeInfo(
  node: FlowNode,
  rosterAgents: readonly AgentProfile[],
): NodeKindBadgeInfo {
  const tag = getNodeKindTag(node.kind);
  switch (tag) {
    case 'Start':
      return {
        label: `▷ ${say('inspector.kind.Start')}`,
        className: 'bg-secondary text-secondary-foreground',
      };
    case 'End':
      return {
        label: `□ ${say('inspector.kind.End')}`,
        className: 'bg-status-success/14 text-status-success',
      };
    case 'Input': {
      const media = node.ui_meta?.input_media_kind;
      const suffix =
        media !== undefined && media !== null ? ` · ${media}` : '';
      return {
        label: `${say('inspector.kind.Input')}${suffix}`,
        className: 'bg-status-running/14 text-status-running',
      };
    }
    case 'Agent': {
      if (node.ui_meta?.gate_role === 'AutoDecision') {
        return {
          label: say('flowList.autoGate'),
          className: 'bg-secondary text-secondary-foreground',
        };
      }
      const described = describeNodeAgent(node, rosterAgents);
      return {
        label: described.subtitle,
        className: 'bg-secondary text-secondary-foreground',
      };
    }
    case 'LoopController':
      return {
        label: say('inspector.kind.LoopController'),
        className: 'bg-status-warning/14 text-status-warning',
      };
    case 'Router':
      return {
        label: say('inspector.kind.Router'),
        className: 'bg-status-accent/14 text-status-accent',
      };
    case 'Code':
      return {
        label: say('inspector.kind.Code'),
        className: 'bg-secondary text-secondary-foreground',
      };
    case 'SubFlow':
      return {
        label: say('inspector.kind.SubFlow'),
        className: 'bg-secondary text-secondary-foreground',
      };
    default:
      return tag satisfies never;
  }
}

function resolveNodeOutputKind(
  node: FlowNode,
  rosterAgents: readonly AgentProfile[],
): OutputKind {
  if ('Agent' in node.kind || 'Harness' in node.kind) {
    return describeNodeAgent(node, rosterAgents).outputKind;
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

const DATA_FIELD_TYPE_LABELS: Readonly<Record<DataFieldType, MessageKey>> = {
  text: 'stepInspector.field.text',
  number: 'stepInspector.field.number',
  yes_no: 'stepInspector.field.yes_no',
  list: 'stepInspector.field.list',
  object: 'stepInspector.field.object',
  date_time: 'stepInspector.field.date_time',
  assets: 'stepInspector.field.assets',
};

function resolveNodeDisplayName(
  node: FlowNode,
  rosterAgents: readonly AgentProfile[],
): string {
  if ('Agent' in node.kind || 'Harness' in node.kind) {
    return describeNodeAgent(node, rosterAgents).title;
  }
  const trimmed = node.label.trim();
  return trimmed.length > 0 ? trimmed : node.id;
}

interface IncomingNodeHandoff {
  readonly sourceNode: FlowNode;
  readonly fromRoundBefore: boolean;
}

function collectIncomingHandoffs(
  targetId: NodeId,
  nodeById: ReadonlyMap<NodeId, FlowNode>,
  edges: readonly FlowEdge[],
): readonly IncomingNodeHandoff[] {
  const visited = new Set<string>();
  const seen = new Set<string>();
  const results: IncomingNodeHandoff[] = [];

  const walk = (
    currentTargetId: NodeId,
    accFromRoundBefore: boolean,
    viaLoopExit: boolean,
  ): void => {
    const visitKey = `${currentTargetId}:${accFromRoundBefore ? '1' : '0'}:${viaLoopExit ? '1' : '0'}`;
    if (visited.has(visitKey)) {
      return;
    }
    visited.add(visitKey);

    for (const edge of edges) {
      if (
        edge.target_node !== currentTargetId ||
        edge.interaction === 'Conversation'
      ) {
        continue;
      }
      const sourceNode = nodeById.get(edge.source_node);
      if (
        sourceNode === undefined ||
        'Start' in sourceNode.kind ||
        'End' in sourceNode.kind
      ) {
        continue;
      }
      const edgeFromRoundBefore =
        edge.interaction === 'NextRound' ||
        (edge.kind === 'LoopBack' && !viaLoopExit);
      const fromRoundBefore = accFromRoundBefore || edgeFromRoundBefore;

      if ('Router' in sourceNode.kind) {
        walk(sourceNode.id, fromRoundBefore, false);
      } else if ('LoopController' in sourceNode.kind) {
        walk(sourceNode.id, fromRoundBefore, edge.source_port === 'exit');
      } else {
        const resultKey = `${sourceNode.id}:${fromRoundBefore ? '1' : '0'}`;
        if (!seen.has(resultKey)) {
          seen.add(resultKey);
          results.push({ sourceNode, fromRoundBefore });
        }
      }
    }
  };

  walk(targetId, false, false);
  return results;
}

function formatNodeTakesSummary(
  node: FlowNode,
  nodeById: ReadonlyMap<NodeId, FlowNode>,
  edges: readonly FlowEdge[],
  orderedTurns: readonly FlowTurnDef[],
  rosterAgents: readonly AgentProfile[],
): string {
  const nodeSteps = orderedTurns.filter((turn) => nodeInStep(node, turn.id));
  const incoming = collectIncomingHandoffs(node.id, nodeById, edges);
  const parts: string[] = [];

  for (const step of nodeSteps) {
    const requestNarrowing = step.inputs?.find(
      (input) => input.source === FLOW_INPUT_SOURCE,
    );
    if (requestNarrowing?.mode === 'selected_fields') {
      parts.push(
        `${say('stepInspector.whatYouAsked')} (${say('flowList.someFields', { fields: requestNarrowing.fields.join(', ') })})`,
      );
      break;
    }
    if (requestNarrowing?.mode === 'none') {
      parts.push(`${say('stepInspector.whatYouAsked')} (${say('stepInspector.nothing')})`);
      break;
    }
  }

  for (const item of incoming) {
    const sourceName = resolveNodeDisplayName(item.sourceNode, rosterAgents);
    let narrowing = undefined;
    for (const step of nodeSteps) {
      if (!nodeInStep(item.sourceNode, step.id)) {
        const match = step.inputs?.find(
          (input) => input.source === item.sourceNode.id,
        );
        if (match !== undefined) {
          narrowing = match;
          break;
        }
      }
    }
    const qualifiers: string[] = [];
    if (item.fromRoundBefore) {
      qualifiers.push(say('stepInspector.roundBefore'));
    }
    if (narrowing?.mode === 'selected_fields') {
      qualifiers.push(say('flowList.someFields', { fields: narrowing.fields.join(', ') }));
    } else if (narrowing?.mode === 'none') {
      qualifiers.push(say('stepInspector.nothing'));
    }
    parts.push(
      qualifiers.length > 0
        ? `${sourceName} (${qualifiers.join(' · ')})`
        : sourceName,
    );
  }

  return parts.length > 0 ? parts.join(', ') : say('stepInspector.whatYouAsked');
}

function formatNodeReturnsSummary(contract: OutputContract): string {
  if (contract.kind !== 'data') {
    return getOutputContractKind(contract);
  }
  if (contract.fields == null || contract.fields.length === 0) {
    return say('flowList.dataAnyFields');
  }
  const fieldsText = contract.fields
    .map(
      (field) =>
        `${field.name} (${say(DATA_FIELD_TYPE_LABELS[field.field_type])})`,
    )
    .join(', ');
  return say('flowList.dataFields', { fields: fieldsText });
}

function ListNodeTurnTasks(props: {
  readonly node: FlowNode;
  readonly projectedTurnIds: readonly (string | null)[];
  readonly turnTitleById: ReadonlyMap<string, string>;
}): ReactElement | null {
  const { node, projectedTurnIds, turnTitleById } = props;
  const turnTasks = node.ui_meta?.turn_tasks ?? [];
  if (turnTasks.length === 0 && projectedTurnIds.length <= 1) return null;
  const items =
    turnTasks.length > 0
      ? turnTasks.map((t) => ({ turnId: t.turn_id, outputKind: t.output_kind ?? null, taskPrompt: t.task_prompt ?? null }))
      : projectedTurnIds.filter((id): id is string => id !== null).map((turnId) => ({ turnId, outputKind: null, taskPrompt: null }));
  return (
    <div data-testid={`flow-list-node-turn-tasks-${node.id}`} className="mt-1 flex flex-wrap items-center gap-1">
      {items.map((entry) => {
        const title = turnTitleById.get(entry.turnId) ?? entry.turnId;
        return (
          <Badge key={`${node.id}-${entry.turnId}`} tone="accent" title={entry.taskPrompt ?? title} className="px-1.5 py-0">
            {entry.outputKind !== null ? `${title} · ${entry.outputKind}` : title}
          </Badge>
        );
      })}
    </div>
  );
}

function ListEdgeConditionBadges(props: { readonly edge: FlowEdge }): ReactElement | null {
  const { edge } = props;
  const presentation = resolveFlowEdgePresentation(edge);
  const trimmedWhen = edge.when?.trim() ?? '';
  if (!presentation.isConditional && !presentation.isFanOut) return null;
  return (
    <div className="mt-1 flex flex-wrap items-center gap-1">
      {trimmedWhen.length > 0 ? (
        <Badge tone="accent" testId={`flow-list-edge-when-${edge.id}`} className="px-1.5 py-0 font-mono">
          {`when: ${trimmedWhen}`}
        </Badge>
      ) : null}
      {presentation.isDefault ? (
        <Badge tone="neutral" testId={`flow-list-edge-default-${edge.id}`} className="px-1.5 py-0 font-mono">
          default
        </Badge>
      ) : null}
      {presentation.isFanOut ? (
        <Badge tone="warning" testId={`flow-list-edge-fanout-${edge.id}`} className="px-1.5 py-0 font-mono">
          fan_out
        </Badge>
      ) : null}
    </div>
  );
}

export function FlowGraphListView(
  props: FlowGraphListViewProps,
): ReactElement {
  const { rosterAgents, activeTurnFilter, onChangeViewMode, onAddAgent, onPreloadNode } =
    props;
  const { locale, t } = useI18n();

  const flowId = useFlowGraphStore((state) => state.flowId);
  const flowName = useFlowGraphStore((state) => state.name);
  const flowUiMeta = useFlowGraphStore((state) => state.flowUiMeta);
  const nodes = useFlowGraphStore((state) => state.nodes);
  const edges = useFlowGraphStore((state) => state.edges);
  const selectedNodeId = useFlowGraphStore((state) => state.selectedNodeId);
  const lastConnectionError = useFlowGraphStore(
    (state) => state.lastConnectionError,
  );
  const lastConnectionErrorNote = useFlowGraphStore((state) => state.lastConnectionErrorNote);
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

  const [manualSourceId, setManualSourceId] = useState<string>('');
  const [manualTargetId, setManualTargetId] = useState<string>('');
  const [manualMode, setManualMode] =
    useState<EdgeModeOptionValue>('OutputHandoff');

  const orderedTurns = useMemo<readonly FlowTurnDef[]>(() => {
    const turns = flowUiMeta?.turns ?? [];
    return [...turns].sort((a, b) => a.order_index - b.order_index);
  }, [flowUiMeta]);

  const turnTitleById = useMemo<ReadonlyMap<string, string>>(
    () => new Map(orderedTurns.map((turn) => [turn.id, turn.title])),
    [orderedTurns],
  );

  const nodeById = useMemo<ReadonlyMap<NodeId, FlowNode>>(
    () => new Map(nodes.map((node) => [node.id, node])),
    [nodes],
  );

  const agentById = useMemo<ReadonlyMap<AgentId, AgentProfile>>(
    () => new Map(rosterAgents.map((agent) => [agent.id, agent])),
    [rosterAgents],
  );

  const contractsByNodeId = useMemo<ReadonlyMap<NodeId, OutputContract>>(
    () =>
      nodeContracts(
        {
          nodes: [...nodes],
          ui_meta: flowUiMeta,
        },
        agentById,
        () => false,
      ),
    [agentById, flowUiMeta, nodes],
  );

  const pipelineProjection = useMemo(
    () =>
      projectPipelineLayout({
        id: flowId,
        name: flowName,
        description: '',
        nodes: [...nodes],
        edges: [...edges],
        ...(flowUiMeta !== null ? { ui_meta: flowUiMeta } : {}),
      }),
    [edges, flowId, flowName, flowUiMeta, nodes],
  );

  const nodeLabelById = useMemo<ReadonlyMap<string, string>>(() => {
    const map = new Map<string, string>();
    for (const node of nodes) {
      map.set(node.id, node.label);
    }
    return map;
  }, [nodes]);

  const defaultAgent = rosterAgents[0];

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
      className="min-h-full bg-canvas px-6 pt-4 pb-8 text-foreground"
    >
      <div className="mx-auto max-w-6xl space-y-6">
        {/* Top bar */}
        <header className="flex flex-wrap items-center justify-between gap-3">
          <p className="text-xs tabular-nums text-muted-foreground">
            <span className="sr-only">{flowName}: </span>
            {`${t(nodes.length === 1 ? 'flowList.nodes.one' : 'flowList.nodes.other', { n: formatNumber(nodes.length, locale) })} · ${t(edges.length === 1 ? 'flowList.connections.one' : 'flowList.connections.other', { n: formatNumber(edges.length, locale) })}`}
          </p>

          <div className="flex flex-wrap items-center gap-1.5">
            {defaultAgent !== undefined ? (
              <button
                {...part('button', { variant: 'secondary', size: 'md' })}
                type="button"
                data-testid="flow-list-quick-add-agent"
                onClick={(): void => {
                  onAddAgent(defaultAgent);
                }}
                className="inline-flex h-8 cursor-pointer items-center gap-1.5 rounded-md bg-secondary px-3 text-xs font-medium text-secondary-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
              >
                <Icon name="plus" className="h-3.5 w-3.5" aria-hidden="true" />
                <span>{t('flowList.addAgent')}</span>
              </button>
            ) : null}

            <button
              {...part('button', { variant: 'ghost', size: 'md' })}
              type="button"
              data-testid="flow-list-tidy-layout"
              title={t('flowList.tidyTitle')}
              onClick={(): void => {
                autoLayoutGraph();
              }}
              className="inline-flex h-8 cursor-pointer items-center gap-1.5 rounded-md px-3 text-xs font-medium text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
            >
              <Icon name="sparkles" className="h-3.5 w-3.5" aria-hidden="true" />
              <span>{t('flowList.tidy')}</span>
            </button>

            <div
              {...part('toggle-group', { size: 'sm' })}
              role="group"
              aria-label={t('flowList.viewMode')}
              className="inline-flex items-center gap-0.5 rounded-md bg-muted p-0.5"
            >
              <button
                {...part('toggle-item', { size: 'sm', state: { pressed: false } })}
                type="button"
                data-testid="flow-list-back-to-graph"
                aria-pressed={false}
                onClick={(): void => {
                  onChangeViewMode('graph');
                }}
                className="inline-flex h-7 cursor-pointer items-center gap-1.5 rounded-sm px-2.5 text-xs font-medium text-muted-foreground transition-colors hover:text-foreground"
              >
                <Icon name="layout-grid" className="h-3.5 w-3.5" aria-hidden="true" />
                <span>{t('flowCanvas.graph')}</span>
              </button>
              <button
                {...part('toggle-item', { size: 'sm', state: { pressed: true } })}
                type="button"
                data-testid="flow-list-mode-active"
                aria-pressed={true}
                onClick={(): void => {
                  onChangeViewMode('list');
                }}
                className="inline-flex h-7 cursor-pointer items-center gap-1.5 rounded-sm bg-card px-2.5 text-xs font-medium text-foreground shadow-card"
              >
                <Icon name="list" className="h-3.5 w-3.5" aria-hidden="true" />
                <span>{t('flowCanvas.list')}</span>
              </button>
            </div>
          </div>
        </header>

        {lastConnectionError !== null ? (
          <div
            role="alert"
            className="rounded-md bg-status-error/12 px-3 py-2 text-xs text-status-error"
          >
            {connectionErrorText(lastConnectionError, lastConnectionErrorNote)}
          </div>
        ) : null}

        {/* Nodes & Turns Table */}
        <section className="space-y-2">
          <div className="flex min-h-7 items-center justify-between gap-3">
            <h3 className="text-sm font-semibold tracking-tight text-foreground">
              {t('flowList.nodesAndSteps')}
            </h3>
            {activeTurnFilter !== null ? (
              <span className="text-xs text-muted-foreground">
                {t('flowList.highlighted')}
              </span>
            ) : null}
          </div>
          <div {...part('table')} className="overflow-x-auto rounded-lg border border-border bg-card shadow-card">
            <table
              data-testid="flow-list-nodes-table"
              className="w-full border-collapse text-left text-xs"
            >
              <thead>
                <tr className="text-2xs font-medium text-muted-foreground">
                  <th className="px-4 pt-3 pb-2 font-medium">{t('flowList.col.node')}</th>
                  <th className="px-4 pt-3 pb-2 font-medium">{t('flowList.col.kind')}</th>
                  <th className="px-4 pt-3 pb-2 font-medium">{t('flowCanvas.output')}</th>
                  <th className="px-4 pt-3 pb-2 font-medium">{t('flowList.col.step')}</th>
                  <th className="px-4 pt-3 pb-2 text-right font-medium">
                    <span className="sr-only">{t('flowList.col.actions')}</span>
                  </th>
                </tr>
              </thead>
              <tbody>
                {nodes.map((node) => {
                  const kindBadge = getNodeKindBadgeInfo(node, rosterAgents);
                  const outputKind = resolveNodeOutputKind(node, rosterAgents);
                  const outputStyle = getOutputKindBadgeStyle(outputKind);
                  const displayName =
                    'Agent' in node.kind || 'Harness' in node.kind
                      ? describeNodeAgent(node, rosterAgents).title
                      : node.label;
                  const isStart = 'Start' in node.kind;
                  const isEnd = 'End' in node.kind;
                  const isStartOrEnd = isStart || isEnd;
                  const isAgentOrCode = 'Agent' in node.kind || 'Code' in node.kind;
                  const nodeContract = isAgentOrCode
                    ? (contractsByNodeId.get(node.id) ?? { kind: 'any' as const })
                    : null;
                  const takesSummary =
                    nodeContract !== null
                      ? formatNodeTakesSummary(
                          node,
                          nodeById,
                          edges,
                          orderedTurns,
                          rosterAgents,
                        )
                      : null;
                  const returnsSummary =
                    nodeContract !== null
                      ? formatNodeReturnsSummary(nodeContract)
                      : null;
                  const isDisabled = isFlowNodeDisabled(node);
                  const isSelected = !isStartOrEnd && selectedNodeId === node.id;
                  const projectedInstances = pipelineProjection.instancesByLogicalNodeId.get(node.id) ?? [];
                  const activeTurnIds =
                    projectedInstances.length > 0
                      ? projectedInstances.map((i) => i.turnId).filter((id): id is string => id !== null)
                      : node.ui_meta?.turn_id != null
                        ? [node.ui_meta.turn_id]
                        : [];
                  const matchesActiveTurn = activeTurnFilter !== null && activeTurnIds.includes(activeTurnFilter);
                  const routerRoutes = 'Router' in node.kind ? (node.kind.Router.routes?.length ?? 0) : 0;
                  const routerField = 'Router' in node.kind ? (node.kind.Router.route_field?.trim() || 'auto') : null;

                  return (
                    <tr
                      key={node.id}
                      data-testid={`flow-list-node-row-${node.id}`}
                      data-disabled={isDisabled ? 'true' : undefined}
                      className={
                        isSelected
                          ? `border-t border-border bg-primary/14${isDisabled ? ' opacity-60' : ''}`
                          : matchesActiveTurn
                            ? `border-t border-border bg-primary/6 hover:bg-accent/50${isDisabled ? ' opacity-60' : ''}`
                            : `border-t border-border hover:bg-accent/50${isDisabled ? ' opacity-60' : ''}`
                      }
                    >
                      <td className="px-4 py-2.5">
                        {isStartOrEnd ? (
                          <span
                            data-testid={`flow-list-inspect-node-${node.id}`}
                            className="font-medium text-card-foreground"
                          >
                            {displayName}
                          </span>
                        ) : (
                          <button
                            {...part('link')}
                            type="button"
                            data-testid={`flow-list-inspect-node-${node.id}`}
                            onPointerEnter={(): void => {
                              onPreloadNode?.(node.id);
                            }}
                            onFocus={(): void => {
                              onPreloadNode?.(node.id);
                            }}
                            onClick={(): void => {
                              onPreloadNode?.(node.id);
                              selectNode(node.id);
                            }}
                            className="cursor-pointer text-left font-medium text-card-foreground underline-offset-2 hover:text-primary hover:underline"
                          >
                            {displayName}
                          </button>
                        )}
                        {isDisabled ? (
                          <Badge tone="neutral" testId={`flow-list-node-disabled-${node.id}`} className="ml-1.5 px-1.5 py-0">
                            {t('flowCanvas.disabled')}
                          </Badge>
                        ) : null}
                        <div
                          title={node.id}
                          className="max-w-44 truncate font-mono text-3xs text-muted-foreground"
                        >
                          {node.id}
                        </div>
                        {takesSummary !== null && returnsSummary !== null ? (
                          <div className="mt-1 space-y-0.5">
                            <div
                              data-testid={`flow-list-node-takes-${node.id}`}
                              title={`${t('stepInspector.takes')}: ${takesSummary}`}
                              className="max-w-md truncate text-2xs text-muted-foreground"
                            >
                              <span className="font-medium text-foreground/80">
                                {t('stepInspector.takes')}
                              </span>
                              {`: ${takesSummary}`}
                            </div>
                            <div
                              data-testid={`flow-list-node-returns-${node.id}`}
                              title={`${t('flowList.returns')}: ${returnsSummary}`}
                              className="max-w-md truncate text-2xs text-muted-foreground"
                            >
                              <span className="font-medium text-foreground/80">
                                {t('flowList.returns')}
                              </span>
                              {`: ${returnsSummary}`}
                            </div>
                          </div>
                        ) : null}
                      </td>
                      <td className="px-4 py-2.5">
                        <span
                          className={`inline-flex items-center whitespace-nowrap rounded-sm px-1.5 py-0.5 text-2xs font-medium ${kindBadge.className}`}
                        >
                          {kindBadge.label}
                        </span>
                        {routerField !== null ? (
                          <div data-testid={`flow-list-router-meta-${node.id}`} className="mt-1 font-mono text-3xs tabular-nums text-muted-foreground">
                            {`${routerField} · ${t(routerRoutes === 1 ? 'flowList.branches.one' : 'flowList.branches.other', { n: formatNumber(routerRoutes, locale) })}`}
                          </div>
                        ) : null}
                      </td>
                      <td className="px-4 py-2.5">
                        <span
                          className={`inline-flex items-center rounded-sm border-transparent px-1.5 py-0.5 font-mono text-3xs font-medium ${outputStyle.className}`}
                        >
                          {outputStyle.label}
                        </span>
                      </td>
                      <td className="px-4 py-2.5">
                        {isStart ? (
                          <span
                            data-testid={`flow-list-node-turn-readonly-${node.id}`}
                            className="text-xs text-muted-foreground"
                          >
                            {t('flowList.entryAnchor')}
                          </span>
                        ) : isEnd ? (
                          <span
                            data-testid={`flow-list-node-turn-readonly-${node.id}`}
                            className="text-xs text-muted-foreground"
                          >
                            {t('flowList.endAnchor')}
                          </span>
                        ) : (
                          <>
                            <select
                              {...part('field', { size: 'sm' })}
                              aria-label={t('flowList.turnFor', { name: node.label })}
                              data-testid={`flow-list-node-turn-${node.id}`}
                              value={node.ui_meta?.turn_id ?? ''}
                              onChange={(event): void => {
                                const nextTurnId = event.currentTarget.value;
                                assignNodeToTurn(
                                  node.id,
                                  nextTurnId.length > 0 ? nextTurnId : null,
                                );
                              }}
                              className="h-7 rounded-md border border-input bg-field px-2 text-xs text-foreground transition-colors hover:border-border-strong focus:border-ring focus:ring-2 focus:ring-ring/25 focus:outline-none"
                            >
                              <option value="">{t('flowList.unassigned')}</option>
                              {orderedTurns.map((turn) => (
                                <option key={turn.id} value={turn.id}>
                                  {turn.title}
                                </option>
                              ))}
                            </select>
                            <ListNodeTurnTasks
                              node={node}
                              projectedTurnIds={projectedInstances.map((i) => i.turnId)}
                              turnTitleById={turnTitleById}
                            />
                          </>
                        )}
                      </td>
                      <td className="px-4 py-2.5 text-right">
                        <div className="inline-flex items-center justify-end gap-1.5">
                          {!isEnd ? (
                            <button
                              {...part('button', { variant: 'ghost', size: 'sm' })}
                              type="button"
                              data-testid={`flow-list-connect-next-${node.id}`}
                              onClick={(): void => {
                                quickConnectNewAgent(node.id, defaultAgent);
                              }}
                              className="inline-flex h-7 cursor-pointer items-center gap-1 whitespace-nowrap rounded-md px-2 text-2xs font-medium text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
                            >
                              <Icon name="plus" className="h-3 w-3" aria-hidden="true" />
                              <span>{t('flowList.connectNext')}</span>
                            </button>
                          ) : null}
                          {!isStartOrEnd ? (
                            <button
                              {...part('button', { variant: 'ghost', size: 'sm' })}
                              type="button"
                              data-testid={`flow-list-remove-node-${node.id}`}
                              onClick={(): void => {
                                removeNode(node.id);
                                toast.info(t('flowList.nodeDeleted'), {
                                  action: {
                                    label: t('flowGraph.toolbar.undo'),
                                    onClick: (): void => {
                                      useFlowGraphStore
                                        .getState()
                                        .undoGraphMutation();
                                    },
                                  },
                                });
                              }}
                              className="inline-flex h-7 cursor-pointer items-center gap-1 rounded-md px-2 text-2xs font-medium text-muted-foreground transition-colors hover:bg-destructive/12 hover:text-destructive focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
                            >
                              <Icon name="trash-2" className="h-3 w-3" aria-hidden="true" />
                              <span>{t('flowList.remove')}</span>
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
        <section className="space-y-2">
          <div className="flex min-h-7 flex-wrap items-center justify-between gap-2">
            <h3 className="text-sm font-semibold tracking-tight text-foreground">
              {t('flowList.connections')}
            </h3>

            {connectableSourceNodes.length > 0 &&
            connectableTargetNodes.length > 0 ? (
              <div
                data-testid="flow-list-manual-connect"
                className="flex flex-wrap items-center gap-1.5"
              >
                <select
                  {...part('field', { size: 'sm' })}
                  aria-label={t('flowList.manualSource')}
                  data-testid="flow-list-connect-source"
                  value={effectiveSourceId}
                  onChange={(event): void => {
                    setManualSourceId(event.currentTarget.value);
                  }}
                  className="h-7 rounded-md border border-input bg-field px-2 text-xs text-foreground transition-colors hover:border-border-strong focus:border-ring focus:ring-2 focus:ring-ring/25 focus:outline-none"
                >
                  {connectableSourceNodes.map((node) => (
                    <option key={node.id} value={node.id}>
                      {node.label}
                    </option>
                  ))}
                </select>
                <Icon name="arrow-right"
                  className="h-3 w-3 shrink-0 text-muted-foreground"
                  aria-hidden="true"
                />
                <select
                  {...part('field', { size: 'sm' })}
                  aria-label={t('flowList.manualTarget')}
                  data-testid="flow-list-connect-target"
                  value={effectiveTargetId}
                  onChange={(event): void => {
                    setManualTargetId(event.currentTarget.value);
                  }}
                  className="h-7 rounded-md border border-input bg-field px-2 text-xs text-foreground transition-colors hover:border-border-strong focus:border-ring focus:ring-2 focus:ring-ring/25 focus:outline-none"
                >
                  {connectableTargetNodes.map((node) => (
                    <option key={node.id} value={node.id}>
                      {node.label}
                    </option>
                  ))}
                </select>
                <select
                  {...part('field', { size: 'sm' })}
                  aria-label={t('flowList.manualMode')}
                  data-testid="flow-list-connect-mode"
                  value={manualMode}
                  onChange={(event): void => {
                    const raw = event.currentTarget.value;
                    if (isEdgeModeOptionValue(raw)) {
                      setManualMode(raw);
                    }
                  }}
                  className="h-7 rounded-md border border-input bg-field px-2 text-xs text-foreground transition-colors hover:border-border-strong focus:border-ring focus:ring-2 focus:ring-ring/25 focus:outline-none"
                >
                  <option value="OutputHandoff">{t('flowList.outputHandoff')}</option>
                  <option value="Conversation">{t('glossary.talk-line.label')}</option>
                  <option value="NextRound">{t('flowCanvas.nextRound')}</option>
                  <option value="LoopBack">{t('flowCanvas.loopBack')}</option>
                </select>
                <button
                  {...part('button', { variant: 'secondary', size: 'sm' })}
                  type="button"
                  data-testid="flow-list-connect-submit"
                  onClick={handleCreateManualConnection}
                  className="inline-flex h-7 cursor-pointer items-center gap-1 rounded-md bg-secondary px-2.5 text-2xs font-medium text-secondary-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
                >
                  <Icon name="plus" className="h-3 w-3" aria-hidden="true" />
                  <span>{t('flowList.connect')}</span>
                </button>
              </div>
            ) : null}
          </div>
          {edges.length === 0 ? (
            <p className="text-mid text-muted-foreground">
              {t('flowList.noConnections')}
            </p>
          ) : (
            <div {...part('table')} className="overflow-x-auto rounded-lg border border-border bg-card shadow-card">
              <table
                data-testid="flow-list-edges-table"
                className="w-full border-collapse text-left text-xs"
              >
                <thead>
                  <tr className="text-2xs font-medium text-muted-foreground">
                    <th className="px-4 pt-3 pb-2 font-medium">{t('flowList.col.source')}</th>
                    <th className="px-4 pt-3 pb-2 font-medium">{t('flowList.col.target')}</th>
                    <th className="px-4 pt-3 pb-2 font-medium">{t('flowList.col.type')}</th>
                    <th className="px-4 pt-3 pb-2 text-right font-medium">
                      <span className="sr-only">{t('flowList.col.actions')}</span>
                    </th>
                  </tr>
                </thead>
                <tbody>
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
                        className="border-t border-border hover:bg-accent/50"
                      >
                        <td className="px-4 py-2.5">
                          <span className="font-medium text-card-foreground">
                            {sourceLabel}
                          </span>
                          <span className="ml-1.5 font-mono text-3xs text-muted-foreground">
                            {edge.source_port}
                          </span>
                        </td>
                        <td className="px-4 py-2.5">
                          <span className="inline-flex items-center gap-1.5">
                            <Icon name="arrow-right"
                              className="h-3 w-3 text-muted-foreground"
                              aria-hidden="true"
                            />
                            <span className="font-medium text-card-foreground">
                              {targetLabel}
                            </span>
                            <span className="font-mono text-3xs text-muted-foreground">
                              {edge.target_port}
                            </span>
                          </span>
                        </td>
                        <td className="px-4 py-2.5">
                          <select
                            {...part('field', { size: 'sm' })}
                            aria-label={t('flowList.edgeModeFor', { source: sourceLabel, target: targetLabel })}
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
                            className="h-7 rounded-md border border-input bg-field px-2 text-xs text-foreground transition-colors hover:border-border-strong focus:border-ring focus:ring-2 focus:ring-ring/25 focus:outline-none"
                          >
                            <option value="OutputHandoff">{t('flowList.outputHandoff')}</option>
                            <option value="Conversation">{t('glossary.talk-line.label')}</option>
                            <option value="NextRound">{t('flowCanvas.nextRound')}</option>
                            <option value="LoopBack">{t('flowCanvas.loopBack')}</option>
                          </select>
                          <ListEdgeConditionBadges edge={edge} />
                        </td>
                        <td className="px-4 py-2.5 text-right">
                          <button
                            {...part('button', { variant: 'ghost', size: 'sm' })}
                            type="button"
                            data-testid={`flow-list-remove-edge-${edge.id}`}
                            onClick={(): void => {
                              removeEdge(edge.id);
                            }}
                            className="inline-flex h-7 cursor-pointer items-center gap-1 rounded-md px-2 text-2xs font-medium text-muted-foreground transition-colors hover:bg-destructive/12 hover:text-destructive focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
                          >
                            <Icon name="trash-2" className="h-3 w-3" aria-hidden="true" />
                            <span>{t('flowList.delete')}</span>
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
