import { getFlowNodeAgentId } from '@prometheon/contracts';
import type {
  AgentProfile,
  FlowGraph,
  FlowNode,
  NodeId,
} from '@prometheon/contracts';

/**
 * Counts distinct steps/turns in which the same agent participates (directly or
 * via consultation / conversation links). Used by the node inspector drawer to
 * surface the "Same agent · N turns" indicator when an agent spans multiple turns.
 */
export function countAgentTurnsInGraph(
  targetNode: FlowNode,
  graph: FlowGraph | undefined,
  rosterAgents: readonly AgentProfile[] | undefined,
): number {
  const targetAgentId = getFlowNodeAgentId(targetNode) ?? '';
  if (graph === undefined || targetAgentId.length === 0) {
    return 0;
  }
  const targetNameLower = (
    rosterAgents?.find((agent) => agent.id === targetAgentId)?.name ?? ''
  )
    .trim()
    .toLowerCase();
  const turns = new Set<string>();
  const nodeById = new Map<NodeId, FlowNode>(
    graph.nodes.map((item) => [item.id, item]),
  );

  for (const candidate of graph.nodes) {
    if ('Start' in candidate.kind || 'End' in candidate.kind) {
      continue;
    }
    const turnId = candidate.ui_meta?.turn_id ?? null;
    if ((getFlowNodeAgentId(candidate) ?? '') === targetAgentId) {
      turns.add(
        turnId !== null && turnId.trim().length > 0
          ? turnId
          : `__unassigned__:${candidate.id}`,
      );
      continue;
    }
    if (turnId === null || 'LoopController' in candidate.kind) {
      continue;
    }
    const consults = candidate.ui_meta?.consult_agent_names ?? [];
    if (
      consults.some((raw) => {
        const trimmed = raw.trim();
        return (
          trimmed === targetAgentId ||
          (targetNameLower.length > 0 &&
            trimmed.toLowerCase() === targetNameLower)
        );
      })
    ) {
      turns.add(turnId);
    }
  }

  for (const edge of graph.edges) {
    if (edge.kind !== 'Forward' || edge.interaction !== 'Conversation') {
      continue;
    }
    const source = nodeById.get(edge.source_node);
    const target = nodeById.get(edge.target_node);
    if (source === undefined || target === undefined) {
      continue;
    }
    if (
      (getFlowNodeAgentId(source) ?? '') === targetAgentId &&
      target.ui_meta?.turn_id
    ) {
      turns.add(target.ui_meta.turn_id);
    } else if (
      (getFlowNodeAgentId(target) ?? '') === targetAgentId &&
      source.ui_meta?.turn_id
    ) {
      turns.add(source.ui_meta.turn_id);
    }
  }

  return turns.size;
}
