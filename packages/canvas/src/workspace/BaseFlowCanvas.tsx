import { useMemo } from 'react';
import type { ReactElement } from 'react';
import type {
  AgentId,
  AgentProfile,
  DetectedProvider,
  FlowRoleSlot,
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
  BackgroundVariant,
  Controls,
  MarkerType,
  ReactFlow,
  ReactFlowProvider,
} from '@xyflow/react';
import type { Edge, NodeTypes } from '@xyflow/react';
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
  readonly providers: readonly DetectedProvider[];
  readonly disabled?: boolean | undefined;
  readonly onAssignSlot: (slotKey: string, agentId: AgentId | null) => void;
  readonly className?: string | undefined;
}

const PRO_OPTIONS = { hideAttribution: false } as const;

const BASE_FLOW_NODE_TYPES: NodeTypes = {
  'base-flow-slot': BaseFlowSlotNode,
  'base-flow-terminal': BaseFlowTerminalNode,
};

const SOFTWARE_TEAM_SLOT_ORDER: readonly string[] = [
  'spec_writer',
  'planner',
  'developer',
  'qa_reviewer',
];

const SOFTWARE_TEAM_LOOP_SLOTS: ReadonlySet<string> = new Set([
  'developer',
  'qa_reviewer',
]);

function createForwardEdge(
  id: string,
  source: string,
  target: string,
  label?: string,
): Edge {
  const edge: Edge = {
    id,
    source,
    sourceHandle: 'out',
    target,
    targetHandle: 'in',
    animated: false,
    className: 'prometheon-edge-forward',
    style: {
      stroke: 'var(--edge-default)',
      strokeWidth: 2,
    },
    markerEnd: {
      type: MarkerType.ArrowClosed,
      color: 'var(--edge-default)',
      width: 16,
      height: 16,
    },
    data: { edgeKind: 'Forward' },
  };
  if (label !== undefined && label.length > 0) {
    return {
      ...edge,
      label,
      labelStyle: {
        fill: 'var(--foreground)',
        fontSize: 10,
        fontWeight: 600,
        fontFamily: 'var(--font-mono)',
      },
      labelBgStyle: {
        fill: 'var(--card)',
        fillOpacity: 0.94,
        stroke: 'var(--edge-active)',
        strokeWidth: 1,
      },
      labelBgPadding: [6, 3],
      labelBgBorderRadius: 4,
    };
  }
  return edge;
}

function createReviewLoopEdge(
  id: string,
  source: string,
  target: string,
  label: string,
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
    style: {
      stroke: 'var(--status-warning)',
      strokeWidth: 2,
      strokeDasharray: '6 4',
    },
    label,
    labelStyle: {
      fill: 'var(--foreground)',
      fontSize: 10,
      fontWeight: 600,
      fontFamily: 'var(--font-mono)',
    },
    labelBgStyle: {
      fill: 'var(--card)',
      fillOpacity: 0.94,
      stroke: 'var(--status-warning)',
      strokeWidth: 1,
    },
    labelBgPadding: [6, 3],
    labelBgBorderRadius: 4,
    markerEnd: {
      type: MarkerType.ArrowClosed,
      color: 'var(--status-warning)',
      width: 16,
      height: 16,
    },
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

function findSlotOrFallback(
  slots: readonly FlowRoleSlot[],
  slotKey: string,
  fallback: FlowRoleSlot,
): FlowRoleSlot {
  return slots.find((slot) => slot.slot_key === slotKey) ?? fallback;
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
  readonly providers: readonly DetectedProvider[];
  readonly disabled: boolean;
  readonly onAssignSlot: (slotKey: string, agentId: AgentId | null) => void;
}): BaseFlowTopology {
  const {
    project,
    flowView,
    availableAgents,
    providers,
    disabled,
    onAssignSlot,
  } = params;

  const readinessBySlot = new Map<string, SlotReadiness>();
  for (const item of flowView.slot_readiness) {
    readinessBySlot.set(item.slot_key, item);
  }

  const outputSinkPath = resolveOutputSinkPreview(
    project.root_path,
    project.asset_output_subdir,
  );
  const outputSinkSubtitle = formatOutputSinkSubtitle(
    project.asset_output_subdir,
  );

  switch (flowView.template.kind) {
    case 'SingleAgent': {
      const workerSlot = findSlotOrFallback(
        flowView.template.role_slots,
        'worker',
        {
          slot_key: 'worker',
          label: 'Worker Agent',
          description:
            'Executes one-shot tasks and writes deliverables into the project workspace.',
          required_output: null,
          required: true,
        },
      );
      const readiness = readinessBySlot.get(workerSlot.slot_key) ?? null;
      const assignedAgent = resolveAssignedAgent(
        workerSlot.slot_key,
        flowView,
        readiness,
        availableAgents,
      );

      const inputNode: BaseFlowTerminalFlowNode = {
        id: 'terminal-input',
        type: 'base-flow-terminal',
        position: { x: 40, y: 120 },
        draggable: false,
        selectable: false,
        data: {
          terminalKind: 'input',
          title: 'Brief / Spec Input',
          subtitle: 'Task brief or active Project Spec',
          detail: project.name,
        },
      };

      const workerNode: BaseFlowSlotFlowNode = {
        id: `slot-${workerSlot.slot_key}`,
        type: 'base-flow-slot',
        position: { x: 340, y: 40 },
        draggable: false,
        selectable: false,
        data: {
          stepBadge: '1',
          slot: workerSlot,
          assignedAgent,
          availableAgents,
          providers,
          readiness,
          isLoopMember: false,
          disabled,
          onAssignAgent: onAssignSlot,
        },
      };

      const outputNode: BaseFlowTerminalFlowNode = {
        id: 'terminal-output',
        type: 'base-flow-terminal',
        position: { x: 730, y: 120 },
        draggable: false,
        selectable: false,
        data: {
          terminalKind: 'output',
          title: 'Project Root Folder Assets',
          subtitle: outputSinkSubtitle,
          detail: outputSinkPath,
        },
      };

      return {
        nodes: [inputNode, workerNode, outputNode],
        edges: [
          createForwardEdge(
            'edge-input-worker',
            inputNode.id,
            workerNode.id,
          ),
          createForwardEdge(
            'edge-worker-output',
            workerNode.id,
            outputNode.id,
          ),
        ],
      };
    }

    case 'SoftwareTeam': {
      const slotByKey = new Map<string, FlowRoleSlot>();
      for (const slot of flowView.template.role_slots) {
        slotByKey.set(slot.slot_key, slot);
      }

      const orderedSlots: FlowRoleSlot[] = [];
      for (const key of SOFTWARE_TEAM_SLOT_ORDER) {
        const matched = slotByKey.get(key);
        if (matched !== undefined) {
          orderedSlots.push(matched);
        }
      }
      for (const slot of flowView.template.role_slots) {
        if (!SOFTWARE_TEAM_SLOT_ORDER.includes(slot.slot_key)) {
          orderedSlots.push(slot);
        }
      }

      const inputNode: BaseFlowTerminalFlowNode = {
        id: 'terminal-input',
        type: 'base-flow-terminal',
        position: { x: 20, y: 130 },
        draggable: false,
        selectable: false,
        data: {
          terminalKind: 'input',
          title: 'Brief / Spec',
          subtitle: 'Requirements input for engineering team',
          detail: project.name,
        },
      };

      const slotNodes: BaseFlowSlotFlowNode[] = orderedSlots.map(
        (slot, index) => {
          const readiness = readinessBySlot.get(slot.slot_key) ?? null;
          const assignedAgent = resolveAssignedAgent(
            slot.slot_key,
            flowView,
            readiness,
            availableAgents,
          );
          const isLoopMember = SOFTWARE_TEAM_LOOP_SLOTS.has(slot.slot_key);
          return {
            id: `slot-${slot.slot_key}`,
            type: 'base-flow-slot',
            position: { x: 300 + index * 380, y: 40 },
            draggable: false,
            selectable: false,
            data: {
              stepBadge: String(index + 1),
              slot,
              assignedAgent,
              availableAgents,
              providers,
              readiness,
              isLoopMember,
              disabled,
              onAssignAgent: onAssignSlot,
            },
          };
        },
      );

      const outputX = 300 + orderedSlots.length * 380;
      const outputNode: BaseFlowTerminalFlowNode = {
        id: 'terminal-output',
        type: 'base-flow-terminal',
        position: { x: outputX, y: 130 },
        draggable: false,
        selectable: false,
        data: {
          terminalKind: 'output',
          title: 'Project Repo',
          subtitle: outputSinkSubtitle,
          detail: outputSinkPath,
        },
      };

      const edges: Edge[] = [];
      let previousNodeId = inputNode.id;
      for (const slotNode of slotNodes) {
        edges.push(
          createForwardEdge(
            `edge-${previousNodeId}-${slotNode.id}`,
            previousNodeId,
            slotNode.id,
          ),
        );
        previousNodeId = slotNode.id;
      }
      edges.push(
        createForwardEdge(
          `edge-${previousNodeId}-${outputNode.id}`,
          previousNodeId,
          outputNode.id,
        ),
      );

      const hasDeveloper = slotNodes.some(
        (node) => node.data.slot.slot_key === 'developer',
      );
      const hasQaReviewer = slotNodes.some(
        (node) => node.data.slot.slot_key === 'qa_reviewer',
      );
      if (hasDeveloper && hasQaReviewer) {
        edges.push(
          createReviewLoopEdge(
            'edge-qa_reviewer-developer-loop',
            'slot-qa_reviewer',
            'slot-developer',
            'Review Loop',
          ),
        );
      }

      return {
        nodes: [inputNode, ...slotNodes, outputNode],
        edges,
      };
    }

    default:
      return flowView.template.kind satisfies never;
  }
}

function BaseFlowCanvasInner(props: BaseFlowCanvasProps): ReactElement {
  const {
    project,
    flowView,
    availableAgents,
    providers,
    disabled = false,
    onAssignSlot,
    className,
  } = props;

  const { resolvedTheme } = useTheme();

  const topology = useMemo<BaseFlowTopology>(
    () =>
      buildBaseFlowTopology({
        project,
        flowView,
        availableAgents,
        providers,
        disabled,
        onAssignSlot,
      }),
    [project, flowView, availableAgents, providers, disabled, onAssignSlot],
  );

  const nodes = useMemo<BaseFlowCanvasNode[]>(
    () => [...topology.nodes],
    [topology.nodes],
  );
  const edges = useMemo<Edge[]>(() => [...topology.edges], [topology.edges]);

  return (
    <div
      data-testid="base-flow-canvas"
      data-flow-template-id={flowView.template.id}
      data-flow-kind={flowView.template.kind}
      className={
        className !== undefined && className.length > 0
          ? `relative h-[430px] w-full overflow-hidden rounded-lg border border-border bg-canvas ${className}`
          : 'relative h-[430px] w-full overflow-hidden rounded-lg border border-border bg-canvas'
      }
    >
      <ReactFlow<BaseFlowCanvasNode>
        key={flowView.template.id}
        nodes={nodes}
        edges={edges}
        nodeTypes={BASE_FLOW_NODE_TYPES}
        nodesDraggable={false}
        nodesConnectable={false}
        elementsSelectable={false}
        fitView
        colorMode={resolvedTheme}
        proOptions={PRO_OPTIONS}
      >
        <Background
          variant={BackgroundVariant.Dots}
          gap={20}
          size={1.2}
          color="var(--canvas-dots)"
        />
        <Controls showInteractive={false} />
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
