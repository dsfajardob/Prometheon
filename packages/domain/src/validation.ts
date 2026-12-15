import { getNodeKindTag, isPortCompatible } from '@prometheon/contracts';
import type {
  FlowEdge,
  FlowGraph,
  FlowNode,
  NodeId,
  ValidationError,
} from '@prometheon/contracts';

function findForwardCycles(
  nodeIds: readonly NodeId[],
  forwardAdj: ReadonlyMap<NodeId, readonly NodeId[]>,
  forwardSelfLoops: ReadonlySet<NodeId>,
): NodeId[][] {
  let currentIndex = 0;
  const indices = new Map<NodeId, number>();
  const lowlink = new Map<NodeId, number>();
  const onStack = new Set<NodeId>();
  const stack: NodeId[] = [];
  const cycles: NodeId[][] = [];

  const strongConnect = (v: NodeId): void => {
    indices.set(v, currentIndex);
    lowlink.set(v, currentIndex);
    currentIndex += 1;
    stack.push(v);
    onStack.add(v);

    const neighbors = forwardAdj.get(v) ?? [];
    for (const w of neighbors) {
      const wIndex = indices.get(w);
      if (wIndex === undefined) {
        strongConnect(w);
        const vLow = lowlink.get(v) ?? 0;
        const wLow = lowlink.get(w) ?? 0;
        lowlink.set(v, Math.min(vLow, wLow));
      } else if (onStack.has(w)) {
        const vLow = lowlink.get(v) ?? 0;
        lowlink.set(v, Math.min(vLow, wIndex));
      }
    }

    if (lowlink.get(v) === indices.get(v)) {
      const component: NodeId[] = [];
      for (;;) {
        const w = stack.pop();
        if (w === undefined) {
          break;
        }
        onStack.delete(w);
        component.push(w);
        if (w === v) {
          break;
        }
      }

      if (component.length > 1) {
        component.sort();
        cycles.push(component);
      } else {
        const single = component[0];
        if (single !== undefined && forwardSelfLoops.has(single)) {
          cycles.push([single]);
        }
      }
    }
  };

  for (const id of nodeIds) {
    if (!indices.has(id)) {
      strongConnect(id);
    }
  }

  return cycles;
}

export function validateFlowGraph(graph: FlowGraph): ValidationError[] {
  const errors: ValidationError[] = [];
  const nodeMap = new Map<NodeId, FlowNode>();

  for (const node of graph.nodes) {
    if (nodeMap.has(node.id)) {
      errors.push({ DuplicateNodeId: { node_id: node.id } });
    } else {
      nodeMap.set(node.id, node);
    }
  }

  const seenEdgeIds = new Set<string>();
  const forwardAdj = new Map<NodeId, NodeId[]>();
  const forwardSelfLoops = new Set<NodeId>();

  for (const nodeId of nodeMap.keys()) {
    forwardAdj.set(nodeId, []);
  }

  for (const edge of graph.edges) {
    if (seenEdgeIds.has(edge.id)) {
      errors.push({ DuplicateEdgeId: { edge_id: edge.id } });
    } else {
      seenEdgeIds.add(edge.id);
    }

    const sourceNode = nodeMap.get(edge.source_node);
    const targetNode = nodeMap.get(edge.target_node);

    if (sourceNode === undefined) {
      errors.push({
        MissingNode: {
          edge_id: edge.id,
          node_id: edge.source_node,
        },
      });
    }
    if (targetNode === undefined) {
      errors.push({
        MissingNode: {
          edge_id: edge.id,
          node_id: edge.target_node,
        },
      });
    }
    if (sourceNode === undefined || targetNode === undefined) {
      continue;
    }

    if ('End' in sourceNode.kind) {
      errors.push({
        InvalidEndConnection: {
          edge_id: edge.id,
          node_id: sourceNode.id,
        },
      });
      continue;
    }
    if ('End' in targetNode.kind) {
      errors.push({
        InvalidEndConnection: {
          edge_id: edge.id,
          node_id: targetNode.id,
        },
      });
      continue;
    }

    const sourcePort = sourceNode.outputs.find(
      (port) => port.id === edge.source_port,
    );
    const targetPort = targetNode.inputs.find(
      (port) => port.id === edge.target_port,
    );

    if (sourcePort === undefined) {
      errors.push({
        MissingPort: {
          edge_id: edge.id,
          node_id: edge.source_node,
          port_id: edge.source_port,
          direction: 'Output',
        },
      });
    }
    if (targetPort === undefined) {
      errors.push({
        MissingPort: {
          edge_id: edge.id,
          node_id: edge.target_node,
          port_id: edge.target_port,
          direction: 'Input',
        },
      });
    }

    if (
      sourcePort !== undefined &&
      targetPort !== undefined &&
      !isPortCompatible(sourcePort.data_type, targetPort.data_type)
    ) {
      errors.push({
        IncompatiblePortTypes: {
          edge_id: edge.id,
          source_type: sourcePort.data_type,
          target_type: targetPort.data_type,
        },
      });
    }

    switch (edge.kind) {
      case 'Forward': {
        const neighbors = forwardAdj.get(edge.source_node);
        if (neighbors !== undefined) {
          neighbors.push(edge.target_node);
        }
        if (edge.source_node === edge.target_node) {
          forwardSelfLoops.add(edge.source_node);
        }
        break;
      }
      case 'LoopBack': {
        if (
          targetPort !== undefined &&
          (getNodeKindTag(targetNode.kind) !== 'LoopController' ||
            !targetPort.is_loop_feedback)
        ) {
          errors.push({
            InvalidLoopBackTarget: {
              edge_id: edge.id,
              target_node: edge.target_node,
              target_port: edge.target_port,
            },
          });
        }
        break;
      }
      default: {
        const exhaustive: never = edge.kind satisfies never;
        throw new Error(`Unknown edge kind: ${String(exhaustive)}`);
      }
    }
  }

  const cycles = findForwardCycles(
    Array.from(nodeMap.keys()),
    forwardAdj,
    forwardSelfLoops,
  );
  for (const nodes of cycles) {
    errors.push({ UnguardedCycle: { nodes } });
  }

  return errors;
}

function isErrorForProposedEdge(
  error: ValidationError,
  edge: FlowEdge,
): boolean {
  if ('DuplicateNodeId' in error) {
    return false;
  }
  if ('DuplicateEdgeId' in error) {
    return error.DuplicateEdgeId.edge_id === edge.id;
  }
  if ('MissingNode' in error) {
    return error.MissingNode.edge_id === edge.id;
  }
  if ('MissingPort' in error) {
    return error.MissingPort.edge_id === edge.id;
  }
  if ('IncompatiblePortTypes' in error) {
    return error.IncompatiblePortTypes.edge_id === edge.id;
  }
  if ('InvalidLoopBackTarget' in error) {
    return error.InvalidLoopBackTarget.edge_id === edge.id;
  }
  if ('InvalidEndConnection' in error) {
    return error.InvalidEndConnection.edge_id === edge.id;
  }
  if ('UnguardedCycle' in error) {
    return (
      edge.kind === 'Forward' &&
      error.UnguardedCycle.nodes.includes(edge.source_node) &&
      error.UnguardedCycle.nodes.includes(edge.target_node)
    );
  }
  if (
    'AgentNotChosen' in error ||
    'UnknownAgent' in error ||
    'AgentNotRunnable' in error ||
    'RawCommandNode' in error ||
    'InvalidOutputGlob' in error
  ) {
    return false;
  }
  return error satisfies never;
}

export function validateProposedEdge(
  graph: FlowGraph,
  edge: FlowEdge,
): ValidationError[] {
  const candidate: FlowGraph = {
    ...graph,
    edges: [...graph.edges, edge],
  };
  return validateFlowGraph(candidate).filter((error) =>
    isErrorForProposedEdge(error, edge),
  );
}

export function formatValidationError(
  error: ValidationError,
  graph?: FlowGraph | null,
): string {
  if ('DuplicateNodeId' in error) {
    return `Duplicate node ID "${error.DuplicateNodeId.node_id}".`;
  }
  if ('DuplicateEdgeId' in error) {
    return `Duplicate edge ID "${error.DuplicateEdgeId.edge_id}".`;
  }
  if ('MissingNode' in error) {
    return `Edge "${error.MissingNode.edge_id}" references missing node "${error.MissingNode.node_id}".`;
  }
  if ('MissingPort' in error) {
    const dir = error.MissingPort.direction.toLowerCase();
    return `Edge "${error.MissingPort.edge_id}" references missing ${dir} port "${error.MissingPort.port_id}" on node "${error.MissingPort.node_id}".`;
  }
  if ('IncompatiblePortTypes' in error) {
    return `Edge "${error.IncompatiblePortTypes.edge_id}" cannot connect ${error.IncompatiblePortTypes.source_type} output to ${error.IncompatiblePortTypes.target_type} input.`;
  }
  if ('InvalidLoopBackTarget' in error) {
    return `LoopBack edge "${error.InvalidLoopBackTarget.edge_id}" must target a LoopController feedback port (got "${error.InvalidLoopBackTarget.target_node}.${error.InvalidLoopBackTarget.target_port}").`;
  }
  if ('InvalidEndConnection' in error) {
    return `Edge "${error.InvalidEndConnection.edge_id}" cannot connect to End node "${error.InvalidEndConnection.node_id}". End is a non-executable visual termination anchor derived from the final turn.`;
  }
  if ('UnguardedCycle' in error) {
    return `Unguarded cycle detected involving nodes: ${error.UnguardedCycle.nodes.join(' -> ')}. Use a LoopController with a LoopBack edge.`;
  }
  if ('AgentNotChosen' in error) {
    const nodeId = error.AgentNotChosen.node_id;
    const matched = graph?.nodes.find((n) => n.id === nodeId);
    const label = matched?.label.trim() || nodeId;
    return `Choose an agent for ${label}`;
  }
  if ('UnknownAgent' in error) {
    return `Agent ${error.UnknownAgent.agent_id} no longer exists`;
  }
  if ('AgentNotRunnable' in error) {
    const { node_id: nodeId, agent_id: agentId, reason } =
      error.AgentNotRunnable;
    const matched = graph?.nodes.find((n) => n.id === nodeId);
    const agentLabel =
      matched?.ui_meta?.agent_name?.trim() || matched?.label.trim() || agentId;
    if (reason === 'CustomProgram') {
      return `${agentLabel} cannot run: custom-program agents cannot run in a flow yet`;
    }
    if ('HarnessNotInstalled' in reason) {
      return `${agentLabel} cannot run: its CLI ${reason.HarnessNotInstalled.harness_id} is not installed`;
    }
    if ('UnknownHarness' in reason) {
      return `${agentLabel} cannot run: unknown CLI harness ${reason.UnknownHarness.harness_id}`;
    }
    return reason satisfies never;
  }
  if ('RawCommandNode' in error) {
    const nodeId = error.RawCommandNode.node_id;
    const matched = graph?.nodes.find((n) => n.id === nodeId);
    const label = matched?.label.trim() || nodeId;
    return `${label} runs a raw command; choose an agent for it`;
  }
  if ('InvalidOutputGlob' in error) {
    const { node_id: nodeId, pattern } = error.InvalidOutputGlob;
    const matched = graph?.nodes.find((n) => n.id === nodeId);
    const label = matched?.label.trim() || nodeId;
    return `${label}: output pattern ${pattern} must stay inside the workspace`;
  }
  return error satisfies never;
}
