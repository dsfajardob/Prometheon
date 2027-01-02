import type { AgentId, FlowNode } from './bindings';

export function getFlowNodeAgentId(node: FlowNode): AgentId | null {
  if ('Agent' in node.kind) {
    const raw = node.kind.Agent.agent_id;
    return raw !== undefined && raw !== null && raw.trim().length > 0
      ? raw.trim()
      : null;
  }
  if ('Harness' in node.kind) {
    const raw = node.kind.Harness.agent_id;
    return raw !== undefined && raw !== null && raw.trim().length > 0
      ? raw.trim()
      : null;
  }
  return null;
}
