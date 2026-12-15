import { getFlowNodeAgentId, getNodeKindTag } from '@prometheon/contracts';
import type {
  AgentId,
  EdgeInteraction,
  EdgeKind,
  FlowGraph,
  FlowId,
  NodeId,
  NodeKindTag,
  OutputKind,
  PortId,
} from '@prometheon/contracts';

export interface CompiledFlowGoldenNode {
  readonly id: NodeId;
  readonly kind: NodeKindTag;
  readonly agent_id: AgentId | null;
  readonly required_output: OutputKind | null;
  readonly step_id: string | null;
  readonly parent_loop_id: NodeId | null;
  readonly loop_member_ids: readonly NodeId[];
}

export interface CompiledFlowGoldenEdge {
  readonly source_node: NodeId;
  readonly source_port: PortId;
  readonly target_node: NodeId;
  readonly target_port: PortId;
  readonly kind: EdgeKind;
  readonly interaction: EdgeInteraction;
}

export interface CompiledFlowGoldenSnapshot {
  readonly flow_id: FlowId;
  readonly step_ids: readonly string[];
  readonly nodes: readonly CompiledFlowGoldenNode[];
  readonly edges: readonly CompiledFlowGoldenEdge[];
}

function compareCodePoint(left: string, right: string): number {
  if (left < right) {
    return -1;
  }
  if (left > right) {
    return 1;
  }
  return 0;
}

function compareGoldenEdges(
  left: CompiledFlowGoldenEdge,
  right: CompiledFlowGoldenEdge,
): number {
  return (
    compareCodePoint(left.source_node, right.source_node) ||
    compareCodePoint(left.source_port, right.source_port) ||
    compareCodePoint(left.target_node, right.target_node) ||
    compareCodePoint(left.target_port, right.target_port) ||
    compareCodePoint(left.kind, right.kind) ||
    compareCodePoint(left.interaction, right.interaction)
  );
}

/**
 * Reduces a compiled FlowGraph to the structural contract that both the
 * TypeScript (`compileConfigToGraph`) and Rust (`compile_config_to_graph`)
 * flow compilers must match.
 *
 * Edge IDs are omitted because config-authored edge IDs are arbitrary labels
 * rather than values derived from endpoints. Nodes, loop_member_ids and edges
 * are sorted deterministically so compiler emission order does not matter.
 */
export function reduceCompiledFlowSnapshot(
  graph: FlowGraph,
): CompiledFlowGoldenSnapshot {
  const nodes: CompiledFlowGoldenNode[] = graph.nodes
    .map((node) => ({
      id: node.id,
      kind: getNodeKindTag(node.kind),
      agent_id: getFlowNodeAgentId(node),
      required_output:
        'Agent' in node.kind ? (node.kind.Agent.required_output ?? null) : null,
      step_id: node.ui_meta?.turn_id ?? null,
      parent_loop_id: node.ui_meta?.parent_loop_id ?? null,
      loop_member_ids:
        node.ui_meta?.loop_member_ids !== undefined &&
        node.ui_meta.loop_member_ids !== null
          ? [...node.ui_meta.loop_member_ids].sort(compareCodePoint)
          : [],
    }))
    .sort((left, right) => compareCodePoint(left.id, right.id));

  const edges: CompiledFlowGoldenEdge[] = graph.edges
    .map((edge) => ({
      source_node: edge.source_node,
      source_port: edge.source_port,
      target_node: edge.target_node,
      target_port: edge.target_port,
      kind: edge.kind,
      interaction: edge.interaction ?? 'OutputHandoff',
    }))
    .sort(compareGoldenEdges);

  return {
    flow_id: graph.id,
    step_ids: (graph.ui_meta?.turns ?? []).map((turn) => turn.id),
    nodes,
    edges,
  };
}
