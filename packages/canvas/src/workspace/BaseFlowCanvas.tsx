import { useMemo } from 'react';
import type { ReactElement } from 'react';
import type {
  AgentId,
  AgentProfile,
  FlowRoleSlot,
  HarnessOverview,
  Project,
  ProjectFlowView,
  SlotReadiness,
} from '@prometheon/contracts';
import { BaseFlowSlotNode, BaseFlowTerminalNode } from '@prometheon/nodes';
import type {
  BaseFlowSlotFlowNode,
  BaseFlowTerminalFlowNode,
} from '@prometheon/nodes';
import { useTheme } from '@prometheon/ui';
import {
  Background,
  Controls,
  ReactFlow,
  ReactFlowProvider,
} from '@xyflow/react';
import type { Edge, NodeTypes } from '@xyflow/react';
import {
  BASE_GRAPH_SKIN,
  edgeLabelProps,
  edgePaint,
  toolbarPanelPosition,
  useGraphSkin,
} from '../flows/graphSkin';
import type { GraphSkin } from '../flows/graphSkin';
import { FLOW_EDGE_RENDERERS } from '../flows/FlowEdgeRenderers';
import { resolveOutputSinkPreview } from './shared';

export type BaseFlowCanvasNode =
  | BaseFlowSlotFlowNode
  | BaseFlowTerminalFlowNode;

export interface BaseFlowTopology {
  readonly nodes: readonly BaseFlowCanvasNode[];
  readonly edges: readonly Edge[];
}

export interface BaseFlowCanvasProps {
  readonly project: Project;
  readonly flowView: ProjectFlowView;
  readonly availableAgents: readonly AgentProfile[];
  readonly harnesses: readonly HarnessOverview[];
  readonly disabled?: boolean | undefined;
  readonly onAssignSlot: (slotKey: string, agentId: AgentId | null) => void;
  readonly className?: string | undefined;
}

const PRO_OPTIONS = { hideAttribution: false } as const;

const BASE_FLOW_NODE_TYPES: NodeTypes = {
  'base-flow-slot': BaseFlowSlotNode,
  'base-flow-terminal': BaseFlowTerminalNode,
};

function createForwardEdge(
  id: string,
  source: string,
  target: string,
  skin: GraphSkin,
): Edge {
  return {
    id,
    source,
    sourceHandle: 'out',
    target,
    targetHandle: 'in',
    animated: false,
    className: 'prometheon-edge-forward',
    ...edgePaint(skin.project.handoff),
    data: { edgeKind: 'Forward' },
  };
}

function createReviewLoopEdge(
  id: string,
  source: string,
  target: string,
  label: string,
  skin: GraphSkin,
): Edge {
  return {
    id,
    type: 'smoothstep',
    source,
    sourceHandle: 'loop-out',
    target,
    targetHandle: 'loop-in',
    animated: true,
    className: 'prometheon-edge-loopback',
    label,
    ...edgeLabelProps(skin.project.loopLabel),
    ...edgePaint(skin.project.loop),
    data: { edgeKind: 'LoopBack' },
  };
}

function resolveAssignedAgent(
  slotKey: string,
  flowView: ProjectFlowView,
  readiness: SlotReadiness | null,
  availableAgents: readonly AgentProfile[],
): AgentProfile | null {
  const assignedId =
    flowView.binding.slot_assignments[slotKey] ?? readiness?.agent_id ?? null;
  if (assignedId === null || assignedId.length === 0) {
    return null;
  }
  return availableAgents.find((agent) => agent.id === assignedId) ?? null;
}

function formatOutputSinkSubtitle(assetOutputSubdir: string): string {
  const trimmed = assetOutputSubdir.trim();
  if (trimmed.length === 0 || trimmed === '.') {
    return 'Subfolder: . (project root)';
  }
  return `Subfolder: ${trimmed}`;
}

export function buildBaseFlowTopology(params: {
  readonly project: Project;
  readonly flowView: ProjectFlowView;
  readonly availableAgents: readonly AgentProfile[];
  readonly harnesses: readonly HarnessOverview[];
  readonly disabled: boolean;
  readonly onAssignSlot: (slotKey: string, agentId: AgentId | null) => void;
  /** The paint; `BASE_GRAPH_SKIN` when not given. */
  readonly skin?: GraphSkin | undefined;
}): BaseFlowTopology {
  const {
    project,
    flowView,
    availableAgents,
    harnesses,
    disabled,
    onAssignSlot,
    skin = BASE_GRAPH_SKIN,
  } = params;

  const readinessBySlot = new Map<string, SlotReadiness>();
  for (const item of flowView.slot_readiness) {
    readinessBySlot.set(item.slot_key, item);
  }

  const loopMemberKeys = new Set<string>();
  for (const slot of flowView.template.role_slots) {
    if (slot.is_loop_member === true) {
      loopMemberKeys.add(slot.slot_key);
    }
  }
  const loopBacks = flowView.template.loop_backs ?? [];
  for (const lb of loopBacks) {
    loopMemberKeys.add(lb.from_slot_key);
    loopMemberKeys.add(lb.to_slot_key);
  }

  const outputSinkPath = resolveOutputSinkPreview(
    project.root_path,
    project.asset_output_subdir,
  );
  const outputSinkSubtitle = formatOutputSinkSubtitle(
    project.asset_output_subdir,
  );

  interface StepColumn {
    readonly stepBadge: string;
    readonly slots: FlowRoleSlot[];
  }
  const columns: StepColumn[] = [];
  const columnByTitle = new Map<string, StepColumn>();
  flowView.template.role_slots.forEach((slot, index) => {
    const trimmedTitle = slot.turn_title?.trim() ?? '';
    const stepBadge = trimmedTitle.length > 0 ? trimmedTitle : String(index + 1);
    if (trimmedTitle.length > 0) {
      const existing = columnByTitle.get(trimmedTitle);
      if (existing !== undefined) {
        existing.slots.push(slot);
        return;
      }
      const created: StepColumn = { stepBadge, slots: [slot] };
      columnByTitle.set(trimmedTitle, created);
      columns.push(created);
    } else {
      columns.push({ stepBadge, slots: [slot] });
    }
  });

  const COL_START_X = 340;
  const COL_GAP_X = 360;
  const ROW_START_Y = 40;
  const ROW_GAP_Y = 230;
  const maxRows = columns.reduce(
    (max, col) => Math.max(max, col.slots.length),
    1,
  );
  const terminalY = ROW_START_Y + ((maxRows - 1) * ROW_GAP_Y) / 2 + 80;

  const inputNode: BaseFlowTerminalFlowNode = {
    id: 'terminal-input',
    type: 'base-flow-terminal',
    position: { x: 40, y: terminalY },
    draggable: false,
    selectable: false,
    data: {
      terminalKind: 'input',
      title: 'Brief / Spec Input',
      subtitle: 'Task brief or active Project Spec',
      detail: project.name,
    },
  };

  const slotNodes: BaseFlowSlotFlowNode[] = [];
  columns.forEach((col, colIndex) => {
    const colOffsetY = ((maxRows - col.slots.length) * ROW_GAP_Y) / 2;
    col.slots.forEach((slot, rowIndex) => {
      const readiness = readinessBySlot.get(slot.slot_key) ?? null;
      const assignedAgent = resolveAssignedAgent(
        slot.slot_key,
        flowView,
        readiness,
        availableAgents,
      );
      slotNodes.push({
        id: `slot-${slot.slot_key}`,
        type: 'base-flow-slot',
        position: {
          x: COL_START_X + colIndex * COL_GAP_X,
          y: ROW_START_Y + colOffsetY + rowIndex * ROW_GAP_Y,
        },
        draggable: false,
        selectable: false,
        data: {
          stepBadge: col.stepBadge,
          slot,
          assignedAgent,
          availableAgents,
          harnesses,
          readiness,
          isLoopMember: loopMemberKeys.has(slot.slot_key),
          disabled,
          onAssignAgent: onAssignSlot,
        },
      });
    });
  });

  const outputNode: BaseFlowTerminalFlowNode = {
    id: 'terminal-output',
    type: 'base-flow-terminal',
    position: { x: COL_START_X + columns.length * COL_GAP_X, y: terminalY },
    draggable: false,
    selectable: false,
    data: {
      terminalKind: 'output',
      title: 'Project Root Folder Assets',
      subtitle: outputSinkSubtitle,
      detail: outputSinkPath,
    },
  };

  const slotNodeIds = new Set<string>(slotNodes.map((node) => node.id));
  const edges: Edge[] = [];
  const seenForward = new Set<string>();
  const pushForward = (source: string, target: string): void => {
    const key = `${source}->${target}`;
    if (!seenForward.has(key)) {
      seenForward.add(key);
      edges.push(
        createForwardEdge(`edge-${source}-${target}`, source, target, skin),
      );
    }
  };

  const definedEdges = flowView.template.slot_edges ?? [];
  const incomingCount = new Map<string, number>();
  const outgoingCount = new Map<string, number>();
  for (const node of slotNodes) {
    incomingCount.set(node.id, 0);
    outgoingCount.set(node.id, 0);
  }
  for (const defEdge of definedEdges) {
    const sourceId = `slot-${defEdge.from_slot_key}`;
    const targetId = `slot-${defEdge.to_slot_key}`;
    if (
      sourceId !== targetId &&
      slotNodeIds.has(sourceId) &&
      slotNodeIds.has(targetId)
    ) {
      pushForward(sourceId, targetId);
      outgoingCount.set(sourceId, (outgoingCount.get(sourceId) ?? 0) + 1);
      incomingCount.set(targetId, (incomingCount.get(targetId) ?? 0) + 1);
    }
  }
  if (slotNodes.length === 0) {
    pushForward(inputNode.id, outputNode.id);
  } else {
    for (const node of slotNodes) {
      if ((incomingCount.get(node.id) ?? 0) === 0) {
        pushForward(inputNode.id, node.id);
      }
      if ((outgoingCount.get(node.id) ?? 0) === 0) {
        pushForward(node.id, outputNode.id);
      }
    }
  }
  for (const lb of loopBacks) {
    const sourceId = `slot-${lb.from_slot_key}`;
    const targetId = `slot-${lb.to_slot_key}`;
    if (slotNodeIds.has(sourceId) && slotNodeIds.has(targetId)) {
      edges.push(
        createReviewLoopEdge(
          `edge-${lb.from_slot_key}-${lb.to_slot_key}-loop`,
          sourceId,
          targetId,
          lb.label,
          skin,
        ),
      );
    }
  }

  return {
    nodes: [inputNode, ...slotNodes, outputNode],
    edges,
  };
}

function BaseFlowCanvasInner(props: BaseFlowCanvasProps): ReactElement {
  const {
    project,
    flowView,
    availableAgents,
    harnesses,
    disabled = false,
    onAssignSlot,
    className,
  } = props;

  const { resolvedTheme } = useTheme();
  const graphSkin = useGraphSkin();

  const topology = useMemo<BaseFlowTopology>(
    () =>
      buildBaseFlowTopology({
        project,
        flowView,
        availableAgents,
        harnesses,
        disabled,
        onAssignSlot,
        skin: graphSkin,
      }),
    [
      project,
      flowView,
      availableAgents,
      harnesses,
      disabled,
      onAssignSlot,
      graphSkin,
    ],
  );

  const nodes = useMemo<BaseFlowCanvasNode[]>(
    () => [...topology.nodes],
    [topology.nodes],
  );
  const edges = useMemo<Edge[]>(() => [...topology.edges], [topology.edges]);

  const bgSurfaceClass =
    graphSkin.backgroundMeta.pattern === 'transparent'
      ? 'bg-transparent'
      : 'bg-canvas';

  const controlsOrientation =
    graphSkin.toolbar.position === 'top' || graphSkin.toolbar.align === 'center'
      ? 'horizontal'
      : 'vertical';

  return (
    <div
      data-testid="base-flow-canvas"
      data-flow-template-id={flowView.template.id}
      data-hud-position={graphSkin.toolbar.position}
      data-hud-align={graphSkin.toolbar.align}
      className={
        className !== undefined && className.length > 0
          ? `relative h-[430px] w-full overflow-hidden rounded-lg border border-border ${bgSurfaceClass} ${className}`
          : `relative h-[430px] w-full overflow-hidden rounded-lg border border-border ${bgSurfaceClass}`
      }
    >
      <ReactFlow<BaseFlowCanvasNode>
        key={flowView.template.id}
        nodes={nodes}
        edges={edges}
        nodeTypes={BASE_FLOW_NODE_TYPES}
        edgeTypes={FLOW_EDGE_RENDERERS}
        data-port-shape={graphSkin.ports.shape}
        nodesDraggable={false}
        nodesConnectable={false}
        elementsSelectable={false}
        minZoom={0.2}
        fitView
        colorMode={resolvedTheme}
        proOptions={PRO_OPTIONS}
      >
        <Background {...graphSkin.background} />
        <Controls
          position={toolbarPanelPosition(graphSkin.toolbar)}
          orientation={controlsOrientation}
          showInteractive={false}
        />
      </ReactFlow>
    </div>
  );
}

export function BaseFlowCanvas(props: BaseFlowCanvasProps): ReactElement {
  return (
    <ReactFlowProvider>
      <BaseFlowCanvasInner {...props} />
    </ReactFlowProvider>
  );
}
