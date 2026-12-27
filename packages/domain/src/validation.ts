import {
  ASSET_CANDIDATES_DEFAULT, ASSET_TRIES_DEFAULT, breakRuleFindings, breakRuleProblems, CANONICAL_PORTS, CONTEXT_ROOTS, FLOW_INPUT_SOURCE,
  dataFieldFindings, dataFieldFindingText, flowHasCardSteps, flowInterfaceFindings, getNodeKindTag, isPortCompatible, mixedStepFindings,
  mixedStepProblems, nodeContracts, nodeInStep, quotedName, repeatProblems, repeatProblemText, stepIdProblem, stepLastNodes, stepNameError,
  stepNameProblem, stepNameTakenError, subflowNodeFindings, subflowNodeProblems, TALK_LINE_INTO_SUBFLOW, trimStepText,
} from '@prometheon/contracts';
import type {
  AgentId, AgentProfile, BreakRuleFinding, CatalogModelEntry, DataFieldFinding, FlowEdge, FlowInterfaceFinding, MixedStepFinding, StepNameProblem, SubflowNodeFinding, FlowGraph, FlowNode, FlowTurnDef,
  HarnessDescriptor, HarnessId, HarnessModelDef, NodeId, OutputContract, OutputKind, RepeatProblem, StepId,
  ValidateFlowResponse, ValidationDiagnostic, ValidationError, ValidationSeverity,
} from '@prometheon/contracts';
import { mayCarryStopsYolo } from './reviewAdvisers';

export const REVIEWER_MODEL_LACKS_VISION_CODE: string = 'reviewer_model_lacks_vision';

/** The sentences of `validateFlowDiagnostics` that the canvas says from a key and its values. */
export type ValidationWordsKey =
  | 'step_id_letter' | 'step_id_reserved' | 'step_no_agent' | 'step_input_duplicate' | 'step_input_no_fields' | 'step_input_unused'
  | 'step_takes_later' | 'input_code_fields' | `input_returns_${Exclude<OutputContract['kind'], 'data' | 'any' | 'code'>}` | 'input_no_fields'
  | 'input_field_unknown' | 'pin_field_unknown' | 'code_fields_without_data' | 'context_name_shadowed' | 'duplicate_turn' | 'multiple_start'
  | 'missing_start' | 'start_target' | 'missing_node_turn' | 'unknown_turn_node' | 'unknown_turn_talk' | 'unknown_required' | 'requires_later'
  | 'requires_cycle' | 'incompatible_output' | 'fan_out' | 'verdict_edge' | 'branches' | 'router_verdict' | 'router_default' | 'parent_loop'
  | 'loop_iters' | 'loop_into_step' | 'loop_crosses' | 'loop_spans' | 'agent_not_chosen' | 'unknown_agent' | 'harness_not_installed'
  | 'step_name_taken' | 'lacks_vision' | 'custom_disabled' | 'duplicate_agent' | 'self_talk' | 'talk_endpoint' | 'talk_into_subflow' | 'isolated';

/** What a validation problem says, as data: names, ids and kinds stay as written; the canvas puts the rest into words. */
export type ValidationWords =
  | { readonly kind: 'base'; readonly error: ValidationError }
  | { readonly kind: 'repeat'; readonly problem: RepeatProblem }
  | { readonly kind: 'break_rule'; readonly finding: BreakRuleFinding }
  | { readonly kind: 'step_name'; readonly problem: StepNameProblem; readonly step: string }
  | { readonly kind: 'mixed_step'; readonly finding: MixedStepFinding }
  | { readonly kind: 'data_field'; readonly finding: DataFieldFinding; readonly owner: 'code' | 'agent'; readonly label: string }
  | { readonly kind: 'subflow_node'; readonly finding: SubflowNodeFinding }
  | { readonly kind: 'flow_interface'; readonly finding: FlowInterfaceFinding }
  | { readonly kind: 'text'; readonly key: ValidationWordsKey; readonly params: Readonly<Record<string, string | number>> };

/** One diagnostic of `validateFlowFindings` with its words; `null` where another module says it. */
export interface ValidationFinding {
  readonly diagnostic: ValidationDiagnostic;
  readonly words: ValidationWords | null;
}

export interface ValidateFlowFindings {
  readonly errors: readonly ValidationFinding[];
  readonly warnings: readonly ValidationFinding[];
}

const say = (key: ValidationWordsKey, params: Readonly<Record<string, string | number>> = {}): ValidationWords => ({ kind: 'text', key, params });

type CatalogEntriesLookup =
  | ReadonlyMap<HarnessId, readonly CatalogModelEntry[]>
  | Readonly<Partial<Record<HarnessId, readonly CatalogModelEntry[]>>>;

function isCatalogMap(value: CatalogEntriesLookup): value is ReadonlyMap<HarnessId, readonly CatalogModelEntry[]> {
  return value instanceof Map;
}

export interface SemanticValidationContext {
  readonly agents?: readonly AgentProfile[] | ReadonlyMap<AgentId, AgentProfile> | undefined;
  readonly harnesses?: readonly HarnessDescriptor[] | ReadonlyMap<HarnessId, HarnessDescriptor> | undefined;
  readonly catalogEntries?: CatalogEntriesLookup | undefined;
  readonly installedHarnesses?: ReadonlySet<HarnessId> | undefined;
  readonly disabledNodes?: ReadonlySet<NodeId> | undefined;
}

/**
 * Resolves whether `modelId` supports vision from merged catalog entries (active entries checked
 * first) or `HarnessDescriptor.models` (`descriptorModels`). Returns `null` when unknown or unset.
 * Zero hardcoded model IDs; twin of `flow_engine::catalog_rules::model_supports_vision`.
 */
export function modelSupportsVision(
  modelId: string,
  catalogEntries?: readonly CatalogModelEntry[] | null,
  descriptorModels?: readonly HarnessModelDef[] | null,
): boolean | null {
  const trimmed = modelId.trim();
  if (trimmed.length === 0) return null;
  const fromCatalog = catalogEntries?.find(
    (entry) => entry.removed !== true && entry.model.id === trimmed,
  )?.model.supports_vision;
  if (typeof fromCatalog === 'boolean') return fromCatalog;
  const fromDescriptor = descriptorModels?.find(
    (model) => model.id === trimmed,
  )?.supports_vision;
  return typeof fromDescriptor === 'boolean' ? fromDescriptor : null;
}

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

/** Whether `edge` hands a value on within one round, so that it may close a cycle (twin of `validate_flow`). */
function handsOnWithinRound(edge: FlowEdge): boolean {
  return edge.kind === 'Forward' && (edge.interaction ?? 'OutputHandoff') === 'OutputHandoff';
}

export function validateFlowGraph(graph: FlowGraph): ValidationError[] {
  const errors: ValidationError[] = [];
  const nodeMap = new Map<NodeId, FlowNode>();
  const foldedIds = new Set<string>();

  for (const node of graph.nodes) {
    const folded = node.id.toLowerCase();
    if (foldedIds.has(folded)) {
      errors.push({ DuplicateNodeId: { node_id: node.id } });
    } else {
      foldedIds.add(folded);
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
        // A talk line and a handoff to the next round (also to the node itself) close no cycle.
        if (!handsOnWithinRound(edge)) break;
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
      handsOnWithinRound(edge) &&
      error.UnguardedCycle.nodes.includes(edge.source_node) &&
      error.UnguardedCycle.nodes.includes(edge.target_node)
    );
  }
  if (
    'AgentNotChosen' in error ||
    'UnknownAgent' in error ||
    'AgentNotRunnable' in error ||
    'RawCommandNode' in error ||
    'InvalidOutputGlob' in error ||
    'InvalidStopsYolo' in error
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
    const agentLabel = matched?.label.trim() || agentId;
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
  if ('InvalidStopsYolo' in error) {
    return 'Only a review adviser can carry the Stops YOLO switch.';
  }
  return error satisfies never;
}

const MAX_LOOP_ITERS = 10;
const CONTRACT_KIND: Readonly<Record<OutputContract['kind'], OutputKind>> = {
  any: 'Any', text: 'Text', code: 'Code', data: 'Data', verdict: 'Verdict', asset: 'Asset', cards: 'Cards',
};
const isDisabled = (n: FlowNode, disabled?: ReadonlySet<NodeId>): boolean =>
  disabled?.has(n.id) === true || n.ui_meta?.enabled === false || n.ui_meta?.override_patch?.enabled === false || ('Agent' in n.kind && n.kind.Agent.overrides?.enabled === false);
const hasVerdict = (s: string): boolean => /\b(?:output\.)?verdict\b/i.test(s);
const isExhaustiveVerdict = (whens: readonly string[]): boolean =>
  (['approved', 'rejected'] as const).every((v) =>
    whens.some((r) => new RegExp(`(?:\\b(?:output\\.)?verdict\\s*==\\s*['"]${v}['"]|['"]${v}['"]\\s*==\\s*(?:output\\.)?verdict\\b)`, 'i').test(r)));

function mapBaseError(err: ValidationError, graph: FlowGraph): ValidationDiagnostic {
  // Said again from `err` by the canvas (`ValidationWords` of kind `base`).
  const message = formatValidationError(err, graph);
  if ('DuplicateNodeId' in err) return { severity: 'error', code: 'duplicate_node_id', message, node_id: err.DuplicateNodeId.node_id };
  if ('DuplicateEdgeId' in err) return { severity: 'error', code: 'duplicate_edge_id', message, edge_id: err.DuplicateEdgeId.edge_id };
  if ('MissingNode' in err) return { severity: 'error', code: 'missing_node', message, node_id: err.MissingNode.node_id, edge_id: err.MissingNode.edge_id };
  if ('MissingPort' in err) return { severity: 'error', code: 'missing_port', message, node_id: err.MissingPort.node_id, edge_id: err.MissingPort.edge_id };
  if ('IncompatiblePortTypes' in err) return { severity: 'error', code: 'incompatible_port_types', message, edge_id: err.IncompatiblePortTypes.edge_id };
  if ('InvalidLoopBackTarget' in err) return { severity: 'error', code: 'invalid_loop_back_target', message, node_id: err.InvalidLoopBackTarget.target_node, edge_id: err.InvalidLoopBackTarget.edge_id };
  if ('InvalidEndConnection' in err) return { severity: 'error', code: 'invalid_end_connection', message, node_id: err.InvalidEndConnection.node_id, edge_id: err.InvalidEndConnection.edge_id };
  if ('UnguardedCycle' in err) return { severity: 'error', code: 'unguarded_cycle', message, ...(err.UnguardedCycle.nodes[0] !== undefined ? { node_id: err.UnguardedCycle.nodes[0] } : {}) };
  if ('AgentNotChosen' in err) return { severity: 'error', code: 'agent_not_chosen', message, node_id: err.AgentNotChosen.node_id };
  if ('UnknownAgent' in err) return { severity: 'error', code: 'unknown_agent', message, node_id: err.UnknownAgent.node_id };
  if ('AgentNotRunnable' in err) return { severity: 'error', code: 'agent_not_runnable', message, node_id: err.AgentNotRunnable.node_id };
  if ('RawCommandNode' in err) return { severity: 'error', code: 'raw_command_node', message, node_id: err.RawCommandNode.node_id };
  if ('InvalidOutputGlob' in err) return { severity: 'error', code: 'invalid_output_glob', message, node_id: err.InvalidOutputGlob.node_id };
  if ('InvalidStopsYolo' in err) return { severity: 'error', code: 'invalid_stops_yolo', message, node_id: err.InvalidStopsYolo.node_id };
  return err satisfies never;
}

/** Twin of the engine's `later_sources`: the steps whose output `stepId` takes although they run after it. */
function laterSources(graph: FlowGraph, stepId: StepId, disabled: (n: FlowNode) => boolean): FlowTurnDef[] {
  const order = [...(graph.ui_meta?.turns ?? [])].sort((a, b) => a.order_index - b.order_index);
  const rank = new Map(order.map((s, i) => [s.id, i]));
  const own = rank.get(stepId);
  if (own === undefined) return [];
  const stepOf = (id: NodeId): StepId | null => graph.nodes.find((n) => n.id === id && !disabled(n))?.ui_meta?.turn_id ?? null;
  const later = new Set<StepId>();
  for (const e of graph.edges) {
    if (e.kind !== 'Forward' || e.interaction === 'Conversation' || e.interaction === 'NextRound' || stepOf(e.target_node) !== stepId) continue;
    const from = stepOf(e.source_node);
    if (from !== null && (rank.get(from) ?? -1) > own) later.add(from);
  }
  return order.filter((s) => later.has(s.id));
}

/** Twin of the engine's `custom_turns::step_problems`: the same codes and sentences, in its order. */
function stepProblems(graph: FlowGraph, disabled: (n: FlowNode) => boolean): ValidationFinding[] {
  const found: ValidationFinding[] = [];
  const names = new Set<string>();
  for (const step of graph.ui_meta?.turns ?? []) {
    const report = (severity: ValidationSeverity, code: string, message: string, words: ValidationWords | null = null): void => {
      found.push({ diagnostic: { severity, code, message, turn_id: step.id }, words });
    };
    const name = trimStepText(step.title);
    // A name that breaks the rule only warns in a flow; one name twice is an error.
    const why = stepNameError(name);
    const nameProblem = stepNameProblem(name);
    const shown = name.length > 0 ? name : step.id;
    if (why !== null) report('warning', 'step_name_invalid', `${why} (step '${shown}')`, nameProblem === null ? null : { kind: 'step_name', problem: nameProblem, step: shown });
    const folded = name.toLowerCase();
    if (name.length > 0 && names.has(folded)) report('error', 'step_name_taken', stepNameTakenError(name), say('step_name_taken', { name }));
    if (name.length > 0) names.add(folded);
    const idProblem = stepIdProblem(step.id);
    if (idProblem === 'no_leading_letter') report('error', 'step_id_invalid', `Step '${name}': its id '${step.id}' must start with a letter`, say('step_id_letter', { name, id: step.id }));
    if (idProblem === 'reserved') report('error', 'step_id_invalid', `Step '${name}': '${step.id}' is a reserved name, not a step id`, say('step_id_reserved', { name, id: step.id }));
    if (stepLastNodes(graph, step.id, disabled).length === 0) report('error', 'turn_missing_active_node', `Step '${name}' has no enabled agent that returns something`, say('step_no_agent', { name }));
    const inside = (id: NodeId): boolean => graph.nodes.some((n) => n.id === id && nodeInStep(n, step.id));
    const sources = new Set<string>();
    for (const input of step.inputs ?? []) {
      const { source } = input;
      if (sources.has(source)) report('error', 'step_input_duplicate', `Step '${name}' narrows '${source}' twice`, say('step_input_duplicate', { name, source }));
      sources.add(source);
      if (input.mode === 'selected_fields' && (input.fields.length === 0 || input.fields.some((f) => trimStepText(f).length === 0))) {
        report('error', 'step_input_no_fields', `Step '${name}' takes some fields of '${source}': name them`, say('step_input_no_fields', { name, source }));
      }
      // A handoff to the next round brings a value in reach, also one of the step's own.
      const inReach = source === FLOW_INPUT_SOURCE || graph.edges.some((e) =>
        e.kind === 'Forward' && e.interaction !== 'Conversation' && e.source_node === source && (!inside(e.source_node) || e.interaction === 'NextRound') && inside(e.target_node));
      if (!inReach) report('warning', 'step_input_unused', `Step '${name}' narrows '${source}', which nothing hands to it`, say('step_input_unused', { name, source }));
    }
    for (const later of laterSources(graph, step.id, disabled)) {
      report('error', 'step_takes_later_output', `Step '${name}' takes the output of step '${trimStepText(later.title)}', which runs after it`, say('step_takes_later', { name, later: trimStepText(later.title) }));
    }
  }
  return found;
}

/** How a sentence says what a node returns that is neither data, code nor any output. */
const RETURNS_WORDS: Readonly<Record<Exclude<OutputContract['kind'], 'data' | 'any' | 'code'>, string>> = {
  text: 'text', verdict: 'a verdict', asset: 'an asset', cards: 'cards',
};

/** The parts of what a node that returns code changed, which a later step can take by name. */
const CHANGE_PARTS: readonly string[] = ['summary', 'files', 'lines', 'commit'];

/**
 * Twin of the engine's `flow_context::context_problems`: the names a flow file holds that point at
 * a part of a node's output, checked against what each node returns (`nodeContracts`), and the
 * field lists of its code nodes and agents, with the same codes and sentences.
 */
function contextProblems(graph: FlowGraph, agents: ReadonlyMap<AgentId, AgentProfile>, disabled: (n: FlowNode) => boolean): ValidationFinding[] {
  const found: ValidationFinding[] = [];
  const add = (diagnostic: ValidationDiagnostic, words: ValidationWords | null = null): void => { found.push({ diagnostic, words }); };
  const contracts = nodeContracts(graph, agents, disabled);
  for (const step of graph.ui_meta?.turns ?? []) {
    const name = quotedName(trimStepText(step.title));
    for (const input of step.inputs ?? []) {
      const contract = contracts.get(input.source);
      // What the session was asked and a source of any output may hand fields; nothing to check.
      if (input.mode !== 'selected_fields' || input.source === FLOW_INPUT_SOURCE || contract === undefined || contract.kind === 'any') continue;
      const node = quotedName(input.source);
      if (contract.kind === 'code') {
        // What it changed is handed by the names of its parts.
        if (input.fields.some((f) => !CHANGE_PARTS.includes(trimStepText(f)))) {
          add({ severity: 'warning', code: 'step_input_not_data', message: `Step '${name}' takes some fields of '${node}', which returns code: only its summary, files, lines and commit are handed`, turn_id: step.id }, say('input_code_fields', { name, node }));
        }
      } else if (contract.kind !== 'data') {
        add({ severity: 'warning', code: 'step_input_not_data', message: `Step '${name}' takes some fields of '${node}', which returns ${RETURNS_WORDS[contract.kind]}: nothing will be handed`, turn_id: step.id }, say(`input_returns_${contract.kind}`, { name, node }));
      } else if (contract.fields == null) {
        add({ severity: 'warning', code: 'step_input_field_unchecked', message: `Step '${name}' takes some fields of '${node}', which declares no fields: their names are not checked`, turn_id: step.id }, say('input_no_fields', { name, node }));
      } else {
        const declared = new Set(contract.fields.map((f) => f.name));
        for (const field of input.fields) {
          if (trimStepText(field).length > 0 && !declared.has(field)) add({ severity: 'error', code: 'step_input_field_unknown', message: `Step '${name}' takes the field '${quotedName(field)}' of '${node}', which '${node}' does not declare`, turn_id: step.id }, say('input_field_unknown', { name, node, field: quotedName(field) }));
        }
      }
    }
  }
  // A pin is older than names: one whose every source declares fields, none of them its first segment, only warns.
  const declares = (id: NodeId, field: string): boolean => {
    const contract = contracts.get(id);
    return contract?.kind !== 'data' || contract.fields == null || contract.fields.some((f) => f.name === field);
  };
  for (const pin of graph.ui_meta?.default_pins ?? []) {
    const { source } = pin;
    if (source.kind === 'kpi') continue;
    const path = source.field_path.trim();
    const segment = (path.startsWith('/') ? path.slice(1).split('/')[0] : path.split('.')[0]?.trim()) ?? '';
    const from = source.kind === 'node_output' ? [source.node_id] : stepLastNodes(graph, source.step_id, disabled).map((n) => n.id);
    if (segment.length === 0 || from.length === 0 || from.some((id) => declares(id, segment))) continue;
    add({
      severity: 'warning', code: 'pin_field_unknown', message: `The pin '${quotedName(pin.name)}' reads the field '${quotedName(segment)}', which no node it reads from declares`,
      ...(source.kind === 'node_output' ? { node_id: source.node_id } : { turn_id: source.step_id }),
    }, say('pin_field_unknown', { pin: quotedName(pin.name), field: quotedName(segment) }));
  }
  for (const n of graph.nodes) {
    if (disabled(n)) continue;
    if ('Code' in n.kind && n.kind.Code.data_fields != null) {
      const label = quotedName(n.label.trim() || n.id);
      if (n.kind.Code.output_kind !== 'Data') add({ severity: 'error', code: 'code_fields_without_data', message: `The code node '${label}' lists fields but does not return data`, node_id: n.id }, say('code_fields_without_data', { label }));
      else for (const field of dataFieldFindings(n.kind.Code.data_fields)) add({ severity: 'error', code: 'code_fields_invalid', message: `Code node '${label}': ${dataFieldFindingText(field)}`, node_id: n.id }, { kind: 'data_field', finding: field, owner: 'code', label });
    }
    const agent = 'Agent' in n.kind && n.kind.Agent.agent_id != null ? agents.get(n.kind.Agent.agent_id) : undefined;
    const own = agent?.output_contract;
    if (agent !== undefined && own?.kind === 'data' && own.fields != null) {
      const agentName = quotedName(agent.name);
      for (const field of dataFieldFindings(own.fields)) add({ severity: 'warning', code: 'agent_fields_invalid', message: `Agent '${agentName}': ${dataFieldFindingText(field)}`, node_id: n.id }, { kind: 'data_field', finding: field, owner: 'agent', label: agentName });
    }
    if (contracts.has(n.id) && CONTEXT_ROOTS.includes(n.id)) add({ severity: 'warning', code: 'context_name_shadowed', message: `The node id '${n.id}' is also a reserved name, so nothing can read its output by name`, node_id: n.id }, say('context_name_shadowed', { id: n.id }));
  }
  return found;
}

/** Pure semantic validation returning structured errors and warnings for a flow graph. */
export function validateFlowDiagnostics(graph: FlowGraph, context: SemanticValidationContext = {}): ValidateFlowResponse {
  const found = validateFlowFindings(graph, context);
  const errors = found.errors.map((f) => f.diagnostic);
  return { valid: errors.length === 0, errors, warnings: found.warnings.map((f) => f.diagnostic) };
}

/** `validateFlowDiagnostics` with what each diagnostic says as data (`ValidationWords`), for the canvas. */
export function validateFlowFindings(graph: FlowGraph, context: SemanticValidationContext = {}): ValidateFlowFindings {
  const errors: ValidationFinding[] = [];
  const warnings: ValidationFinding[] = [];
  const keep = (f: ValidationFinding): void => { (f.diagnostic.severity === 'error' ? errors : warnings).push(f); };
  const push = (
    severity: ValidationSeverity, code: string, message: string,
    r: { node_id?: NodeId | null; edge_id?: string | null; turn_id?: StepId | null; loop_id?: NodeId | null } = {},
    words: ValidationWords | null = null,
  ): void => {
    keep({ diagnostic: {
      severity, code, message,
      ...(r.node_id != null ? { node_id: r.node_id } : {}), ...(r.edge_id != null ? { edge_id: r.edge_id } : {}),
      ...(r.turn_id != null ? { turn_id: r.turn_id } : {}), ...(r.loop_id != null ? { loop_id: r.loop_id } : {}),
    }, words });
  };

  const agentMap = new Map<AgentId, AgentProfile>();
  if (context.agents instanceof Map) { for (const [id, p] of context.agents) agentMap.set(id, p); }
  else if (Array.isArray(context.agents)) { for (const p of context.agents) agentMap.set(p.id, p); }
  const nodeMap = new Map<NodeId, FlowNode>();
  for (const n of graph.nodes) if (!nodeMap.has(n.id)) nodeMap.set(n.id, n);
  const turns = graph.ui_meta?.turns ?? [];
  const turnMap = new Map<StepId, { readonly idx: number; readonly turn: FlowTurnDef }>();
  turns.forEach((turn, idx) => turnMap.has(turn.id) ? push('error', 'duplicate_turn_id', `Duplicate step "${turn.id}".`, { turn_id: turn.id }, say('duplicate_turn', { id: turn.id })) : turnMap.set(turn.id, { idx, turn }));

  let starts = 0;
  for (const n of graph.nodes) if ('Start' in n.kind && ++starts > 1) push('error', 'multiple_start_nodes', `Multiple Start nodes ("${n.id}").`, { node_id: n.id }, say('multiple_start', { id: n.id }));
  if (starts === 0) push('error', 'missing_start_node', 'Flow is missing a Start node.', {}, say('missing_start'));
  for (const baseErr of validateFlowGraph(graph)) errors.push({ diagnostic: mapBaseError(baseErr, graph), words: { kind: 'base', error: baseErr } });
  for (const e of graph.edges) if (((t) => t !== undefined && 'Start' in t.kind)(nodeMap.get(e.target_node))) push('error', 'invalid_start_connection', `Edge "${e.id}" cannot target Start.`, { edge_id: e.id, node_id: e.target_node }, say('start_target', { edge: e.id }));

  for (const n of graph.nodes) {
    if (!('Agent' in n.kind || 'Router' in n.kind || 'LoopController' in n.kind)) continue;
    const refs = [...(n.ui_meta?.turn_id != null ? [n.ui_meta.turn_id] : []), ...(n.ui_meta?.turn_tasks?.map((t) => t.turn_id) ?? [])];
    if (refs.length === 0) push('error', 'missing_node_turn', `${n.label.trim() || n.id} is not assigned to a step.`, { node_id: n.id }, say('missing_node_turn', { label: n.label.trim() || n.id }));
    for (const tid of refs) if (!turnMap.has(tid)) push('error', 'unknown_turn', `${n.label.trim() || n.id} references unknown step "${tid}".`, { node_id: n.id, turn_id: tid }, say('unknown_turn_node', { label: n.label.trim() || n.id, step: tid }));
  }
  for (const t of graph.ui_meta?.talk_lines ?? []) if (t.turn_id != null && !turnMap.has(t.turn_id)) push('error', 'unknown_turn', `Talk line "${t.id}" references unknown step "${t.turn_id}".`, { edge_id: t.id, turn_id: t.turn_id }, say('unknown_turn_talk', { talk: t.id, step: t.turn_id }));
  const reqAdj = new Map<StepId, StepId[]>(turns.map((t) => [t.id, []]));
  const selfReq = new Set<StepId>();
  turns.forEach((turn, idx) => {
    for (const req of turn.requires ?? []) {
      if (req === turn.id) { selfReq.add(turn.id); continue; }
      const target = turnMap.get(req);
      if (target === undefined) push('error', 'unknown_required_turn', `Step "${turn.title}" requires unknown step "${req}".`, { turn_id: turn.id }, say('unknown_required', { step: turn.title, req }));
      else {
        if (target.turn.order_index > turn.order_index || (target.turn.order_index === turn.order_index && target.idx >= idx)) push('error', 'turn_requires_not_earlier', `Step "${turn.title}" requires later step "${target.turn.title}".`, { turn_id: turn.id }, say('requires_later', { step: turn.title, later: target.turn.title }));
        reqAdj.get(turn.id)?.push(req);
      }
    }
  });
  for (const cycle of findForwardCycles(turns.map((t) => t.id), reqAdj, selfReq)) for (const tid of cycle) push('error', 'turn_requires_cycle', `Circular step requirement involving "${tid}".`, { turn_id: tid }, say('requires_cycle', { step: tid }));
  const nodeKindForTurn = (n: FlowNode, tid: StepId): OutputKind => {
    const tk = n.ui_meta?.turn_tasks?.find((t) => t.turn_id === tid)?.output_kind;
    if (tk != null) return tk;
    if ('SubFlow' in n.kind) return n.kind.SubFlow.output_kind;
    if (!('Agent' in n.kind)) return 'Any';
    const ro = n.kind.Agent.required_output;
    if (ro != null && ro !== 'Any') return ro;
    const p = n.kind.Agent.agent_id != null ? agentMap.get(n.kind.Agent.agent_id) : undefined;
    return p !== undefined ? CONTRACT_KIND[p.output_contract.kind] : 'Any';
  };
  const off = (n: FlowNode): boolean => isDisabled(n, context.disabledNodes);
  // Then where a step marked before or after the card rounds stands (twin of `mixed_flow::mixed_step_problems`).
  for (const f of stepProblems(graph, off)) keep(f);
  const mixed = mixedStepFindings(turns);
  mixedStepProblems(turns).forEach((d, i) => { const finding = mixed[i]; keep({ diagnostic: d, words: finding === undefined ? null : { kind: 'mixed_step', finding } }); });
  for (const f of contextProblems(graph, agentMap, off)) keep(f);
  // The node problems come first, then those of the flow's interface (as `subflowNodeProblems` lists them).
  const nodeFound = subflowNodeFindings(graph, agentMap, off);
  const iface = graph.ui_meta?.interface;
  const ifaceFound = iface != null ? flowInterfaceFindings(iface, nodeContracts(graph, agentMap, off)) : [];
  subflowNodeProblems(graph, agentMap, off).forEach((d, i) => {
    const node = nodeFound[i];
    const own = ifaceFound[i - nodeFound.length];
    keep({ diagnostic: d, words: node !== undefined ? { kind: 'subflow_node', finding: node } : own !== undefined ? { kind: 'flow_interface', finding: own } : null });
  });
  // How the flow repeats (twin of the engine's `repeat_problems` and `break_rule_problems`).
  const repeat = graph.ui_meta?.repeat;
  if (repeat != null) {
    for (const p of repeatProblems(repeat, flowHasCardSteps(turns))) push('error', p.code, repeatProblemText(p), {}, { kind: 'repeat', problem: p });
    const contracts = nodeContracts(graph, agentMap, off);
    const ruleFindings = breakRuleFindings(repeat.rules ?? [], contracts);
    breakRuleProblems(repeat.rules ?? [], contracts).forEach((d, i) => {
      const finding = ruleFindings[i];
      keep({ diagnostic: d, words: finding === undefined ? null : { kind: 'break_rule', finding } });
    });
  }
  for (const turn of turns) {
    // A step with no enabled agent is one of the step problems above, declared output or not.
    if (turn.output_kind == null || turn.output_kind === 'Any') continue;
    const active = graph.nodes.filter((n) => ('Agent' in n.kind || 'Harness' in n.kind || 'SubFlow' in n.kind) && !isDisabled(n, context.disabledNodes) && nodeInStep(n, turn.id));
    if (active.length > 0 && !active.some((n) => { const k = nodeKindForTurn(n, turn.id); return k === 'Any' || k === turn.output_kind; })) push('error', 'turn_incompatible_output', `Step "${turn.title}" expects ${turn.output_kind} output.`, { turn_id: turn.id }, say('incompatible_output', { step: turn.title, kind: turn.output_kind }));
  }

  const loopMembers = (ln: FlowNode): NodeId[] => [...new Set([...(ln.ui_meta?.loop_member_ids ?? []), ...graph.nodes.filter((n) => n.ui_meta?.parent_loop_id === ln.id).map((n) => n.id)].filter((id) => id !== ln.id))];
  const produces = (n: FlowNode, target: OutputKind, seen = new Set<NodeId>()): boolean => {
    if (seen.has(n.id)) return false;
    seen.add(n.id);
    const tk = n.ui_meta?.turn_id != null ? turnMap.get(n.ui_meta.turn_id)?.turn.output_kind : undefined;
    if ('Agent' in n.kind) {
      const ro = n.kind.Agent.required_output;
      if (ro === target || (n.ui_meta?.turn_tasks?.some((t) => t.output_kind === target) ?? false)) return true;
      if (ro != null && ro !== 'Any') return false;
      const pk = n.kind.Agent.agent_id != null ? agentMap.get(n.kind.Agent.agent_id)?.output_contract : undefined;
      const ok = pk !== undefined ? CONTRACT_KIND[pk.kind] : undefined;
      return ok === target || ((ok === undefined || ok === 'Any') && tk === target);
    }
    if ('LoopController' in n.kind) return tk === target || loopMembers(n).some((id) => ((m) => m !== undefined && produces(m, target, seen))(nodeMap.get(id)));
    if ('Router' in n.kind) return tk === target || graph.edges.some((e) => e.target_node === n.id && e.kind === 'Forward' && e.interaction !== 'Conversation' && ((s) => s !== undefined && produces(s, target, seen))(nodeMap.get(e.source_node)));
    if ('SubFlow' in n.kind) return n.kind.SubFlow.output_kind === target || (n.kind.SubFlow.output_kind === 'Any' && tk === target);
    if ('Code' in n.kind) return n.kind.Code.output_kind === target || (n.ui_meta?.turn_tasks?.some((t) => t.output_kind === target) ?? false) || (n.kind.Code.output_kind === 'Any' && tk === target);
    return 'Harness' in n.kind && tk === target;
  };
  for (const e of graph.edges) {
    const src = nodeMap.get(e.source_node);
    const dt = src?.outputs.find((p) => p.id === e.source_port)?.data_type;
    const t = src?.ui_meta?.turn_id ?? null;
    if (e.fan_out === true && !((dt === undefined || dt === 'Json' || dt === 'Any') && src !== undefined && produces(src, 'Cards'))) push('error', 'invalid_fan_out_source', `Fan-out edge "${e.id}" requires a Cards source.`, { edge_id: e.id, node_id: e.source_node, turn_id: t }, say('fan_out', { edge: e.id }));
    if (e.when != null && hasVerdict(e.when) && !((dt === undefined || dt === 'Json' || dt === 'Text' || dt === 'Any') && src !== undefined && produces(src, 'Verdict'))) push('error', 'invalid_verdict_source', `Verdict condition on edge "${e.id}" requires a Verdict source.`, { edge_id: e.id, node_id: e.source_node, turn_id: t }, say('verdict_edge', { edge: e.id }));
  }
  // A condition inside a loop needs no default: what it holds back ends the round.
  const loops = graph.nodes.filter((n) => 'LoopController' in n.kind).map((n) => new Set(loopMembers(n)));
  const inLoop = (e: FlowEdge): boolean => loops.some((m) => m.has(e.source_node) && m.has(e.target_node));
  for (const n of graph.nodes) {
    const t = n.ui_meta?.turn_id ?? null;
    const fwd = graph.edges.filter((e) => e.source_node === n.id && e.kind === 'Forward' && e.interaction !== 'Conversation');
    const conds = fwd.map((e) => e.when?.trim() ?? '').filter(Boolean);
    if (fwd.some((e) => (e.when?.trim() ?? '') !== '' && !inLoop(e)) && !fwd.some((e) => e.is_default === true) && !isExhaustiveVerdict(conds)) push('error', 'non_exhaustive_conditional_branches', `Conditional branches from "${n.label || n.id}" need a default or approved/rejected verdict paths.`, { node_id: n.id, turn_id: t }, say('branches', { label: n.label || n.id }));
    if ('Router' in n.kind) {
      const routes = n.kind.Router.routes ?? [];
      const whens = routes.map((r) => r.when?.trim() ?? '').filter(Boolean);
      if (whens.some(hasVerdict) && !produces(n, 'Verdict')) push('error', 'invalid_verdict_source', `Router "${n.label || n.id}" verdict rule requires a Verdict source.`, { node_id: n.id, turn_id: t }, say('router_verdict', { label: n.label || n.id }));
      if (whens.length > 0 && !routes.some((r) => r.is_default) && !isExhaustiveVerdict(whens)) push('error', 'non_exhaustive_conditional_branches', `Router "${n.label || n.id}" needs a default route or approved/rejected verdict routes.`, { node_id: n.id, turn_id: t }, say('router_default', { label: n.label || n.id }));
    }
    const pl = n.ui_meta?.parent_loop_id;
    if (pl != null && !((p) => p !== undefined && 'LoopController' in p.kind)(nodeMap.get(pl))) push('error', 'invalid_parent_loop', `Node "${n.id}" references invalid loop "${pl}".`, { loop_id: pl, node_id: n.id, turn_id: t }, say('parent_loop', { node: n.id, loop: pl }));
    if (!('LoopController' in n.kind)) continue;
    if (n.kind.LoopController.policy.max_iterations > MAX_LOOP_ITERS) push('warning', 'loop_max_iterations_high', `Loop "${n.label || n.id}" max_iterations (${String(n.kind.LoopController.policy.max_iterations)}) exceeds ${String(MAX_LOOP_ITERS)}.`, { node_id: n.id, loop_id: n.id, turn_id: t }, say('loop_iters', { label: n.label || n.id, n: n.kind.LoopController.policy.max_iterations, max: MAX_LOOP_ITERS }));
    const mTurns = new Set<StepId>();
    for (const mid of loopMembers(n)) {
      const m = nodeMap.get(mid);
      if (m === undefined) continue;
      const mt = m.ui_meta?.turn_id ?? null;
      if (mt !== null) { mTurns.add(mt); if (t !== null && mt !== t) push('error', 'loop_crosses_turns', `Loop "${n.label || n.id}" crosses into step "${mt}".`, { loop_id: n.id, node_id: mid, turn_id: mt }, say('loop_into_step', { label: n.label || n.id, step: mt })); }
      else if (t !== null && (m.ui_meta?.turn_tasks?.length ?? 0) > 0 && !m.ui_meta?.turn_tasks?.some((x) => x.turn_id === t)) push('error', 'loop_crosses_turns', `Loop "${n.label || n.id}" crosses steps.`, { loop_id: n.id, node_id: mid }, say('loop_crosses', { label: n.label || n.id }));
    }
    if (t === null && mTurns.size > 1) push('error', 'loop_crosses_turns', `Loop "${n.label || n.id}" spans multiple steps.`, { loop_id: n.id, node_id: n.id }, say('loop_spans', { label: n.label || n.id }));
  }

  const harnessMap = new Map<HarnessId, HarnessDescriptor>();
  if (context.harnesses instanceof Map) { for (const [id, d] of context.harnesses) harnessMap.set(id, d); }
  else if (Array.isArray(context.harnesses)) { for (const d of context.harnesses) harnessMap.set(d.harness_id, d); }
  const catalogEntriesFor = (id: HarnessId): readonly CatalogModelEntry[] | undefined => {
    const src = context.catalogEntries;
    if (src === undefined) return undefined;
    if (isCatalogMap(src)) return src.get(id);
    return src[id];
  };
  const edgeDeliversAsset = (e: FlowEdge, seen = new Set<NodeId>()): boolean => {
    if (e.kind !== 'Forward' || e.interaction === 'Conversation') return false;
    const src = nodeMap.get(e.source_node);
    if (src === undefined || off(src)) return false;
    const dst = nodeMap.get(e.target_node);
    if (
      src.outputs.some((p) => p.id === e.source_port && p.data_type === 'Asset') ||
      (dst?.inputs.some((p) => p.id === e.target_port && p.data_type === 'Asset') ?? false)
    ) return true;
    if (seen.has(src.id)) return false;
    seen.add(src.id);
    if ('Input' in src.kind) return typeof src.kind.Input.value === 'object' && 'Asset' in src.kind.Input.value;
    if ('LoopController' in src.kind) {
      if (e.source_port === CANONICAL_PORTS.LOOP_CONTINUE) {
        return graph.edges.some((inc) => inc.target_node === src.id && edgeDeliversAsset(inc, seen));
      }
      return produces(src, 'Asset');
    }
    if ('Router' in src.kind) {
      return produces(src, 'Asset') || graph.edges.some((inc) => inc.target_node === src.id && edgeDeliversAsset(inc, seen));
    }
    return produces(src, 'Asset');
  };
  const inTurnActive = (m: FlowNode, sid: StepId): boolean =>
    ('Agent' in m.kind || 'Code' in m.kind || 'Harness' in m.kind) && !off(m) && nodeInStep(m, sid);
  const stepProducesAsset = (sid: StepId): boolean => {
    const step = turnMap.get(sid)?.turn;
    if (step === undefined) return false;
    if (step.output_kind === 'Asset') return true;
    if (step.output_kind != null && step.output_kind !== 'Any') return false;
    return graph.nodes.some((m) => inTurnActive(m, sid) && produces(m, 'Asset'));
  };
  const stepReceivesAssetOutput = (sid: StepId): boolean => {
    const step = turnMap.get(sid)?.turn;
    if (step === undefined) return false;
    if (step.requires?.some(stepProducesAsset) === true) return true;
    return step.prerequisite_outputs?.some((name) =>
      turns.some((u) => u.order_index < step.order_index && u.output_name === name && stepProducesAsset(u.id)),
    ) === true;
  };
  const nodeReceivesAsset = (n: FlowNode): boolean => {
    if (graph.edges.some((e) => e.target_node === n.id && e.source_node !== n.id && edgeDeliversAsset(e))) return true;
    const refs = [...(n.ui_meta?.turn_id != null ? [n.ui_meta.turn_id] : []), ...(n.ui_meta?.turn_tasks?.map((x) => x.turn_id) ?? [])];
    return refs.some(stepReceivesAssetOutput);
  };
  const stepIsAssetFed = (sid: StepId): boolean => {
    if (stepReceivesAssetOutput(sid) || turnMap.get(sid)?.turn.output_kind === 'Asset') return true;
    if (graph.nodes.some((m) => inTurnActive(m, sid) && produces(m, 'Asset'))) return true;
    return graph.edges.some((e) => {
      const dst = nodeMap.get(e.target_node);
      return dst !== undefined && !off(dst) && nodeInStep(dst, sid) && edgeDeliversAsset(e);
    });
  };
  const isSelfReviewingAssetWorker = (profile: AgentProfile): boolean => {
    if (profile.runtime.runtime_kind !== 'cli_harness' || profile.runtime.asset_worker == null) return false;
    const aw = profile.runtime.asset_worker;
    return (aw.max_tries ?? ASSET_TRIES_DEFAULT) > 1 || (aw.candidate_count ?? ASSET_CANDIDATES_DEFAULT) > 1;
  };
  const nodeNeedsVision = (n: FlowNode, profile: AgentProfile): boolean =>
    isSelfReviewingAssetWorker(profile) ||
    nodeReceivesAsset(n) ||
    (mayCarryStopsYolo(graph, n) && n.ui_meta?.turn_id != null && stepIsAssetFed(n.ui_meta.turn_id));

  const enabledAgents: FlowNode[] = [];
  const byName = new Map<string, Array<{ readonly node: FlowNode; readonly agentId: AgentId | null }>>();
  for (const n of graph.nodes) {
    if (!('Agent' in n.kind) || isDisabled(n, context.disabledNodes)) continue;
    enabledAgents.push(n);
    const aid = n.kind.Agent.agent_id?.trim() ? n.kind.Agent.agent_id : null;
    const t = n.ui_meta?.turn_id ?? null;
    const p = aid !== null ? agentMap.get(aid) : undefined;
    const key = (p?.name.trim() || n.label.trim()).toLowerCase();
    if (key.length > 0) byName.set(key, [...(byName.get(key) ?? []), { node: n, agentId: aid }]);
    if (aid === null) push('error', 'agent_not_chosen', `Choose an agent for "${n.label || n.id}".`, { node_id: n.id, turn_id: t }, say('agent_not_chosen', { label: n.label || n.id }));
    else if (context.agents !== undefined && p === undefined) push('error', 'unknown_agent', `Agent "${aid}" does not exist.`, { node_id: n.id, turn_id: t }, say('unknown_agent', { agent: aid }));
    else if (p !== undefined) {
      if (p.runtime.runtime_kind === 'cli_harness') {
        const eff = n.ui_meta?.override_patch?.provider ?? n.kind.Agent.overrides?.provider ?? p.runtime.provider;
        if (context.installedHarnesses !== undefined && !context.installedHarnesses.has(eff)) push('error', 'harness_not_installed', `${p.name} requires uninstalled CLI harness "${eff}".`, { node_id: n.id, turn_id: t }, say('harness_not_installed', { agent: p.name, harness: eff }));
        const rawModel = n.ui_meta?.override_patch?.model ?? n.kind.Agent.overrides?.model ?? p.runtime.model;
        const effModel = rawModel.trim().length > 0 ? rawModel : null;
        if (
          effModel !== null &&
          modelSupportsVision(effModel, catalogEntriesFor(eff), harnessMap.get(eff)?.models) === false &&
          nodeNeedsVision(n, p)
        ) {
          const nodeName = n.label.trim() || n.id;
          const agentName = p.name.trim() || p.id;
          push(
            'warning',
            REVIEWER_MODEL_LACKS_VISION_CODE,
            `${nodeName} (agent '${agentName}') uses model '${effModel}', which lacks vision to review visual assets.`,
            { node_id: n.id, turn_id: t },
            say('lacks_vision', { node: nodeName, agent: agentName, model: effModel }),
          );
        }
      } else if (!p.runtime.enabled || (p.runtime.approved_hash?.trim().length ?? 0) === 0) push('error', 'custom_program_not_enabled', `Custom agent "${p.name}" is not enabled.`, { node_id: n.id, turn_id: t }, say('custom_disabled', { agent: p.name }));
    }
  }
  for (const entries of byName.values()) {
    if (entries.length < 2) continue;
    entries.forEach((e, i) => {
      const t = e.node.ui_meta?.turn_id ?? null;
      if (entries.some((o, j) => i !== j && (e.agentId === null || o.agentId === null || e.agentId !== o.agentId || (t !== null && t === (o.node.ui_meta?.turn_id ?? null))))) push('error', 'duplicate_agent_name', `Duplicate agent name "${e.node.label || e.node.id}".`, { node_id: e.node.id, turn_id: t }, say('duplicate_agent', { label: e.node.label || e.node.id }));
    });
  }
  const talkPeers = new Set<NodeId>();
  const talks = [
    ...(graph.ui_meta?.talk_lines ?? []).map((t) => ({ id: t.id, from: t.from_node, to: t.to_node, turn: t.turn_id ?? null })),
    ...graph.edges.filter((e) => e.interaction === 'Conversation').map((e) => ({ id: e.id, from: e.source_node, to: e.target_node, turn: nodeMap.get(e.source_node)?.ui_meta?.turn_id ?? null })),
  ];
  for (const talk of talks) {
    if (talk.from === talk.to) { push('error', 'self_talk_line', `Talk line "${talk.id}" cannot target itself.`, { edge_id: talk.id, node_id: talk.from, turn_id: talk.turn }, say('self_talk', { talk: talk.id })); continue; }
    let ok = true;
    for (const ep of [talk.from, talk.to]) {
      const end = nodeMap.get(ep);
      const n = end !== undefined && !isDisabled(end, context.disabledNodes) ? end : undefined;
      if (n !== undefined && 'Agent' in n.kind) continue;
      ok = false;
      const at = { edge_id: talk.id, node_id: ep, turn_id: talk.turn };
      if (ep === talk.to && n !== undefined && 'SubFlow' in n.kind) push('error', 'talk_line_into_subflow', TALK_LINE_INTO_SUBFLOW, at, say('talk_into_subflow'));
      else push('error', 'invalid_talk_line_endpoint', `Talk line "${talk.id}" endpoint "${ep}" must be an enabled agent.`, at, say('talk_endpoint', { talk: talk.id, node: ep }));
    }
    if (ok) { talkPeers.add(talk.from); talkPeers.add(talk.to); }
  }
  if (enabledAgents.length >= 2 && (talks.length > 0 || turns.some((t) => (t.conversation_turns ?? 0) > 0))) {
    for (const n of enabledAgents) if (!talkPeers.has(n.id) && !(n.ui_meta?.consult_agent_names?.some((s) => s.trim().length > 0) ?? false)) push('warning', 'isolated_agent_no_talk_lines', `${n.label || n.id} has no talk lines.`, { node_id: n.id, turn_id: n.ui_meta?.turn_id ?? null }, say('isolated', { label: n.label || n.id }));
  }
  return { errors, warnings };
}
