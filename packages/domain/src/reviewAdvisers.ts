import type {
  FlowGraph,
  FlowNode,
  FlowNodeUiMeta,
  FlowTurnDef,
  OutputKind,
  StepId,
} from '@prometheon/contracts';

function findStep(graph: FlowGraph, stepId: StepId): FlowTurnDef | undefined {
  return graph.ui_meta?.turns.find((turn) => turn.id === stepId);
}

/** Whether `step` holds each card at an `approve_card` gate (mirrors Rust `step_gates_cards`). */
export function stepGatesCards(step: FlowTurnDef): boolean {
  return step.step_mode === 'per_card_loop' && step.gate?.kind === 'approve_card';
}

function effectiveOutputKind(node: FlowNode, step: FlowTurnDef): OutputKind | null {
  const taskOutput =
    node.ui_meta?.turn_tasks?.find((task) => task.turn_id === step.id)?.output_kind ?? null;
  if (taskOutput !== null) {
    return taskOutput;
  }
  if ('Agent' in node.kind) {
    return node.kind.Agent.required_output ?? null;
  }
  return null;
}

function hasAdviserShape(node: FlowNode, step: FlowTurnDef): boolean {
  if (!stepGatesCards(step)) {
    return false;
  }
  if (node.ui_meta?.turn_id !== step.id) {
    return false;
  }
  if (!('Agent' in node.kind)) {
    return false;
  }
  const output = effectiveOutputKind(node, step);
  if (output === null || output === 'Any') {
    return step.output_kind === 'Verdict';
  }
  switch (output) {
    case 'Verdict':
      return true;
    case 'Text':
    case 'Code':
    case 'Data':
    case 'Asset':
    case 'Cards':
      return false;
    default:
      return output satisfies never;
  }
}

/** Whether `node` is a checker of `step`'s own loop (mirrors Rust `card_loop` + `checks_the_loop`). */
function checksTheLoop(graph: FlowGraph, node: FlowNode, step: FlowTurnDef): boolean {
  const loopNode = graph.nodes.find(
    (candidate) => candidate.ui_meta?.turn_id === step.id && 'LoopController' in candidate.kind,
  );
  if (loopNode === undefined) {
    return false;
  }
  return graph.edges.some(
    (edge) =>
      edge.kind === 'LoopBack' &&
      edge.source_node === node.id &&
      edge.target_node === loopNode.id,
  );
}

/**
 * Whether `node` may carry `stops_yolo`: an agent node with a `Verdict` output in a step that
 * holds each card at an approval gate (`per_card_loop` + `approve_card`), not a checker of that
 * step's loop, whether switched on or off. Mirrors `crates/flow-engine/src/session_engine/advice.rs`.
 */
export function mayCarryStopsYolo(graph: FlowGraph, node: FlowNode): boolean {
  const stepId = node.ui_meta?.turn_id;
  if (stepId === undefined || stepId === null) {
    return false;
  }
  const step = findStep(graph, stepId);
  if (step === undefined) {
    return false;
  }
  return hasAdviserShape(node, step) && !checksTheLoop(graph, node, step);
}

function dropStopsYolo(node: FlowNode): FlowNode {
  const meta = node.ui_meta;
  if (meta === undefined || meta === null || !Object.hasOwn(meta, 'stops_yolo')) {
    return node;
  }
  const rest: FlowNodeUiMeta = { ...meta };
  delete rest.stops_yolo;
  return {
    ...node,
    ui_meta: rest,
  };
}

/**
 * Returns `graph` with `stops_yolo` removed from every node that may not carry it
 * (per {@link mayCarryStopsYolo}). Qualifying advisers — including switched-off ones — keep
 * their switch; when nothing changes, `graph` is returned unchanged.
 */
export function stripInvalidStopsYolo(graph: FlowGraph): FlowGraph {
  let changed = false;
  const nextNodes = graph.nodes.map((node) => {
    const meta = node.ui_meta;
    if (meta === undefined || meta === null || !Object.hasOwn(meta, 'stops_yolo')) {
      return node;
    }
    if (mayCarryStopsYolo(graph, node)) {
      return node;
    }
    changed = true;
    return dropStopsYolo(node);
  });
  return changed ? { ...graph, nodes: nextNodes } : graph;
}
