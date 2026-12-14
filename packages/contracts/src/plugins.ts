import type { ComponentType, ReactNode } from 'react';
import type {
  AgentProfile,
  AssetHandle,
  BreakReason,
  FlowEdge,
  FlowGraph,
  FlowNode,
  FlowValue,
  LogStream,
  NodeId,
  NodeKind,
  NodePosition,
  NodeRunStatus,
  PortDataType,
  PortSpec,
  QuotaStatus,
  TokenUsage,
} from './bindings';

export type NodeKindTag =
  | 'Start'
  | 'End'
  | 'Input'
  | 'Harness'
  | 'LoopController';

export interface PortSchema extends PortSpec {
  readonly description?: string;
}

export interface NodeRuntimeState {
  readonly nodeId: NodeId;
  readonly status: NodeRunStatus;
  readonly iteration: number;
  readonly tokenUsage: TokenUsage;
  readonly quotaStatus: QuotaStatus;
  readonly breakReason: BreakReason | null;
  readonly outputs: Readonly<Record<string, FlowValue>>;
  readonly logAsset: AssetHandle | null;
  readonly error: string | null;
}

export interface LogLineEntry {
  readonly stream: LogStream;
  readonly text: string;
  readonly timestampUnixMs: number;
}

export interface NodeCardProps {
  readonly node: FlowNode;
  readonly selected: boolean;
  readonly runtime: NodeRuntimeState | undefined;
  readonly footerSlot?: ReactNode | undefined;
}

export interface NodeConfigEditorProps {
  readonly node: FlowNode;
  readonly onChange: (updated: FlowNode) => void;
}

export interface NodePlugin {
  readonly kind: NodeKindTag;
  readonly displayName: string;
  readonly description: string;
  readonly accentClass: string;
  readonly createDefaultNode: (id: NodeId, position: NodePosition) => FlowNode;
  readonly getPorts: (node: FlowNode) => {
    readonly inputs: readonly PortSchema[];
    readonly outputs: readonly PortSchema[];
  };
  readonly CardComponent: ComponentType<NodeCardProps>;
  readonly ConfigEditorComponent?: ComponentType<NodeConfigEditorProps>;
}

export interface InspectorPanelProps {
  readonly node: FlowNode;
  readonly runtime: NodeRuntimeState | undefined;
  readonly logs: readonly LogLineEntry[];
  readonly apiBaseUrl: string;
  readonly onClose: () => void;
  readonly onUpdateNode?: (updated: FlowNode) => void;
  readonly graph?: FlowGraph | undefined;
  readonly rosterAgents?: readonly AgentProfile[] | undefined;
  readonly registry?: PluginRegistry | undefined;
  readonly onReplaceNode?:
    | ((replacement: FlowNode, remappedEdges: readonly FlowEdge[]) => void)
    | undefined;
}

export interface InspectorPlugin {
  readonly id: string;
  readonly label: string;
  readonly supports: (node: FlowNode) => boolean;
  readonly loadComponent: () => Promise<{
    readonly default: ComponentType<InspectorPanelProps>;
  }>;
}

export interface PluginRegistry {
  readonly nodes: Readonly<Record<NodeKindTag, NodePlugin>>;
  readonly inspectors: readonly InspectorPlugin[];
  readonly getNodePlugin: (kind: NodeKind) => NodePlugin;
  readonly getInspectorsForNode: (node: FlowNode) => readonly InspectorPlugin[];
}

export const CANONICAL_PORTS = {
  START_OUT: 'out',
  END_IN: 'in',
  INPUT_OUT: 'out',
  HARNESS_IN_WORKSPACE: 'workspace',
  HARNESS_IN_PROMPT: 'prompt',
  HARNESS_IN_ASSET: 'asset',
  HARNESS_IN_FEEDBACK: 'feedback',
  HARNESS_OUT_WORKSPACE: 'workspace',
  HARNESS_OUT_RESULT: 'result',
  HARNESS_OUT_TEXT: 'text',
  HARNESS_OUT_ASSET: 'asset',
  LOOP_IN: 'in',
  LOOP_FEEDBACK: 'feedback',
  LOOP_CONTINUE: 'continue',
  LOOP_EXIT: 'exit',
  LOOP_BREAK_REASON: 'break_reason',
} as const;

export function getNodeKindTag(kind: NodeKind): NodeKindTag {
  if ('Start' in kind) {
    return 'Start';
  }
  if ('End' in kind) {
    return 'End';
  }
  if ('Input' in kind) {
    return 'Input';
  }
  if ('Harness' in kind) {
    return 'Harness';
  }
  if ('LoopController' in kind) {
    return 'LoopController';
  }
  return kind satisfies never;
}

export function getFlowValueDataType(value: FlowValue): PortDataType | null {
  if (value === 'Skip') {
    return null;
  }
  if ('Text' in value) {
    return 'Text';
  }
  if ('Json' in value) {
    return 'Json';
  }
  if ('Asset' in value) {
    return 'Asset';
  }
  if ('Workspace' in value) {
    return 'Workspace';
  }
  return value satisfies never;
}

export function isPortCompatible(
  source: PortDataType,
  target: PortDataType,
): boolean {
  if (target === 'Any') {
    return true;
  }
  return source === target;
}

export function createDefaultPortsForKind(kind: NodeKind): {
  readonly inputs: PortSpec[];
  readonly outputs: PortSpec[];
} {
  if ('Start' in kind) {
    return {
      inputs: [],
      outputs: [
        {
          id: CANONICAL_PORTS.START_OUT,
          label: 'Start',
          data_type: 'Text',
          required: false,
          is_loop_feedback: false,
        },
      ],
    };
  }
  if ('End' in kind) {
    return {
      inputs: [],
      outputs: [],
    };
  }
  if ('Input' in kind) {
    const dataType = getFlowValueDataType(kind.Input.value) ?? 'Any';
    return {
      inputs: [],
      outputs: [
        {
          id: CANONICAL_PORTS.INPUT_OUT,
          label: 'Output',
          data_type: dataType,
          required: false,
          is_loop_feedback: false,
        },
      ],
    };
  }
  if ('Harness' in kind) {
    return {
      inputs: [
        {
          id: CANONICAL_PORTS.HARNESS_IN_WORKSPACE,
          label: 'Workspace',
          data_type: 'Workspace',
          required: false,
          is_loop_feedback: false,
        },
        {
          id: CANONICAL_PORTS.HARNESS_IN_PROMPT,
          label: 'Prompt',
          data_type: 'Text',
          required: false,
          is_loop_feedback: false,
        },
        {
          id: CANONICAL_PORTS.HARNESS_IN_ASSET,
          label: 'Asset',
          data_type: 'Asset',
          required: false,
          is_loop_feedback: false,
        },
        {
          id: CANONICAL_PORTS.HARNESS_IN_FEEDBACK,
          label: 'Feedback',
          data_type: 'Any',
          required: false,
          is_loop_feedback: false,
        },
      ],
      outputs: [
        {
          id: CANONICAL_PORTS.HARNESS_OUT_WORKSPACE,
          label: 'Workspace',
          data_type: 'Workspace',
          required: false,
          is_loop_feedback: false,
        },
        {
          id: CANONICAL_PORTS.HARNESS_OUT_RESULT,
          label: 'Result JSON',
          data_type: 'Json',
          required: false,
          is_loop_feedback: false,
        },
        {
          id: CANONICAL_PORTS.HARNESS_OUT_TEXT,
          label: 'Stdout Text',
          data_type: 'Text',
          required: false,
          is_loop_feedback: false,
        },
        {
          id: CANONICAL_PORTS.HARNESS_OUT_ASSET,
          label: 'Output Asset',
          data_type: 'Asset',
          required: false,
          is_loop_feedback: false,
        },
      ],
    };
  }
  if ('LoopController' in kind) {
    return {
      inputs: [
        {
          id: CANONICAL_PORTS.LOOP_IN,
          label: 'Entry',
          data_type: 'Any',
          required: false,
          is_loop_feedback: false,
        },
        {
          id: CANONICAL_PORTS.LOOP_FEEDBACK,
          label: 'Loop Feedback',
          data_type: 'Any',
          required: false,
          is_loop_feedback: true,
        },
      ],
      outputs: [
        {
          id: CANONICAL_PORTS.LOOP_CONTINUE,
          label: 'Continue',
          data_type: 'Any',
          required: false,
          is_loop_feedback: false,
        },
        {
          id: CANONICAL_PORTS.LOOP_EXIT,
          label: 'Exit',
          data_type: 'Any',
          required: false,
          is_loop_feedback: false,
        },
        {
          id: CANONICAL_PORTS.LOOP_BREAK_REASON,
          label: 'Break Reason',
          data_type: 'Json',
          required: false,
          is_loop_feedback: false,
        },
      ],
    };
  }
  return kind satisfies never;
}

export function createPluginRegistry(
  nodePlugins: readonly NodePlugin[],
  inspectorPlugins: readonly InspectorPlugin[],
): PluginRegistry {
  let startPlugin: NodePlugin | undefined;
  let endPlugin: NodePlugin | undefined;
  let inputPlugin: NodePlugin | undefined;
  let harnessPlugin: NodePlugin | undefined;
  let loopPlugin: NodePlugin | undefined;

  for (const plugin of nodePlugins) {
    switch (plugin.kind) {
      case 'Start':
        startPlugin = plugin;
        break;
      case 'End':
        endPlugin = plugin;
        break;
      case 'Input':
        inputPlugin = plugin;
        break;
      case 'Harness':
        harnessPlugin = plugin;
        break;
      case 'LoopController':
        loopPlugin = plugin;
        break;
      default: {
        const exhaustive: never = plugin.kind;
        throw new Error(`Unknown node plugin kind: ${String(exhaustive)}`);
      }
    }
  }

  if (!startPlugin || !endPlugin || !inputPlugin || !harnessPlugin || !loopPlugin) {
    throw new Error(
      'PluginRegistry requires Start, End, Input, Harness, and LoopController plugins.',
    );
  }

  const nodes: Readonly<Record<NodeKindTag, NodePlugin>> = {
    Start: startPlugin,
    End: endPlugin,
    Input: inputPlugin,
    Harness: harnessPlugin,
    LoopController: loopPlugin,
  };

  return {
    nodes,
    inspectors: inspectorPlugins,
    getNodePlugin(kind: NodeKind): NodePlugin {
      return nodes[getNodeKindTag(kind)];
    },
    getInspectorsForNode(node: FlowNode): readonly InspectorPlugin[] {
      return inspectorPlugins.filter((inspector) => inspector.supports(node));
    },
  };
}
