import {
  CANONICAL_PORTS,
  createDefaultPortsForKind,
  describeLoopEndCondition,
  describeNodeAgent,
  getFlowNodeAgentId,
  getNodeKindTag,
  getOutputContractKind,
  isPortCompatible,
} from '@prometheon/contracts';
export {
  CHECKER_APPROVED_EXIT_WHEN,
  describeLoopEndCondition,
} from '@prometheon/contracts';
export type { LoopEndConditionSummary } from '@prometheon/contracts';
import type {
  AgentProfile,
  FlowEdge,
  FlowGraph,
  FlowInputMediaKind,
  FlowNode,
  FlowValue,
  NodeId,
  NodeKind,
  OutputKind,
  PluginRegistry,
  PortDataType,
  NodeReplacementMessage,
  PortSpec,
  ValidationError,
} from '@prometheon/contracts';
import { formatValidationError, validateFlowGraph } from './validation';

export interface LostConfigWarning {
  readonly field: string;
  readonly summary: string;
  /** The same warning as data, for the screen to say in the person's language. */
  readonly message?: NodeReplacementMessage;
}

export type ReplacementCandidateKind = 'agent' | 'node-kind';

export interface ReplacementCandidateResult {
  readonly candidateId: string;
  readonly candidateKind: ReplacementCandidateKind;
  readonly label: string;
  readonly subtitle: string;
  readonly outputKind: OutputKind | null;
  readonly compatible: boolean;
  readonly incompatibilityReasons: readonly string[];
  /** `incompatibilityReasons` as data, one for one. */
  readonly incompatibilityMessages?: readonly NodeReplacementMessage[];
  /** The label and subtitle as data when they are not names (`input_label`, `loop_subtitle`). */
  readonly labelMessage?: NodeReplacementMessage;
  readonly subtitleMessage?: NodeReplacementMessage;
  readonly lostConfigWarnings: readonly LostConfigWarning[];
  readonly preservedUpstreamCount: number;
  readonly preservedDownstreamCount: number;
  readonly replacementNode: FlowNode;
  readonly remappedEdges: readonly FlowEdge[];
}

export interface NodeReplacementEvaluation {
  readonly targetNodeId: NodeId;
  readonly isReplaceable: boolean;
  readonly nonReplaceableReason: string | null;
  readonly nonReplaceableMessage?: NodeReplacementMessage | null;
  readonly compatible: readonly ReplacementCandidateResult[];
  readonly incompatible: readonly ReplacementCandidateResult[];
}

const REPLACEABLE_INPUT_MODES: readonly FlowInputMediaKind[] = [
  'Workspace',
  'Text',
  'Image',
];

function getInputMediaMode(node: FlowNode): FlowInputMediaKind | null {
  if (!('Input' in node.kind)) {
    return null;
  }
  const declared = node.ui_meta?.input_media_kind ?? null;
  if (declared !== null) {
    return declared;
  }
  const val = node.kind.Input.value;
  if (val === 'Skip') {
    return 'Text';
  }
  if ('Workspace' in val) {
    return 'Workspace';
  }
  if ('Asset' in val) {
    return val.Asset.kind === 'Video' ? 'Video' : 'Image';
  }
  return 'Text';
}

function buildDefaultInputValue(
  mode: FlowInputMediaKind,
  nodeId: NodeId,
): FlowValue {
  switch (mode) {
    case 'Workspace':
      return {
        Workspace: {
          repo_root: '.',
          commit_sha: 'HEAD',
          hidden_ref: 'HEAD',
          diff_asset: null,
        },
      };
    case 'Text':
    case 'Code':
      return { Text: '' };
    case 'Image':
      return {
        Asset: {
          hash: 'blake3-placeholder-image',
          kind: 'Image',
          mime: 'image/png',
          size_bytes: 0,
          filename: 'input-image.png',
          producer_node: nodeId,
        },
      };
    case 'Video':
      return {
        Asset: {
          hash: 'blake3-placeholder-video',
          kind: 'Video',
          mime: 'video/mp4',
          size_bytes: 0,
          filename: 'input-video.mp4',
          producer_node: nodeId,
        },
      };
    default: {
      const unreachable: never = mode;
      return unreachable;
    }
  }
}

function buildAgentReplacementNode(
  targetNode: FlowNode,
  agent: AgentProfile,
): { readonly node: FlowNode; readonly outputKind: OutputKind } {
  const outputGlobs =
    agent.output_contract.kind === 'text'
      ? [...agent.output_contract.expected_files]
      : [];
  const existingTask =
    'Agent' in targetNode.kind
      ? (targetNode.kind.Agent.overrides?.main_prompt ?? null)
      : null;
  const preservedOverrides =
    existingTask !== null && existingTask.trim().length > 0
      ? { main_prompt: existingTask }
      : null;
  const existingRequiredOutput =
    'Agent' in targetNode.kind
      ? (targetNode.kind.Agent.required_output ?? null)
      : null;
  const kind: NodeKind = {
    Agent: {
      agent_id: agent.id,
      overrides: preservedOverrides,
      output_globs: outputGlobs,
      required_output: existingRequiredOutput,
    },
  };
  const ports = createDefaultPortsForKind(kind);
  const outputKind = getOutputContractKind(agent.output_contract);

  const node: FlowNode = {
    id: targetNode.id,
    label: agent.name,
    position: { ...targetNode.position },
    kind,
    inputs: ports.inputs,
    outputs: ports.outputs,
    ui_meta: {
      turn_id: targetNode.ui_meta?.turn_id ?? null,
      round_id: targetNode.ui_meta?.round_id ?? null,
      parent_loop_id: targetNode.ui_meta?.parent_loop_id ?? null,
      gate_role: null,
      consult_agent_names:
        targetNode.ui_meta?.consult_agent_names !== undefined &&
        targetNode.ui_meta.consult_agent_names !== null
          ? [...targetNode.ui_meta.consult_agent_names]
          : null,
      input_media_kind: null,
      loop_member_ids: null,
    },
  };

  return { node, outputKind };
}

function buildInputReplacementNode(
  targetNode: FlowNode,
  mode: FlowInputMediaKind,
  registry: PluginRegistry,
): FlowNode {
  const defaultNode = registry.nodes.Input.createDefaultNode(
    targetNode.id,
    targetNode.position,
  );
  const kind: NodeKind = {
    Input: {
      value: buildDefaultInputValue(mode, targetNode.id),
    },
  };
  const ports = createDefaultPortsForKind(kind);
  const label =
    mode === 'Workspace'
      ? 'Workspace'
      : mode === 'Image'
        ? 'Image Input'
        : 'Text Input';

  return {
    ...defaultNode,
    id: targetNode.id,
    label,
    position: { ...targetNode.position },
    kind,
    inputs: ports.inputs,
    outputs: ports.outputs,
    ui_meta: {
      turn_id: targetNode.ui_meta?.turn_id ?? null,
      round_id: targetNode.ui_meta?.round_id ?? null,
      parent_loop_id: targetNode.ui_meta?.parent_loop_id ?? null,
      gate_role: null,
      consult_agent_names:
        targetNode.ui_meta?.consult_agent_names !== undefined &&
        targetNode.ui_meta.consult_agent_names !== null
          ? [...targetNode.ui_meta.consult_agent_names]
          : null,
      input_media_kind: mode,
      loop_member_ids: null,
    },
  };
}

function buildLoopReplacementNode(
  targetNode: FlowNode,
  registry: PluginRegistry,
): FlowNode {
  const defaultNode = registry.nodes.LoopController.createDefaultNode(
    targetNode.id,
    targetNode.position,
  );
  const ports = createDefaultPortsForKind(defaultNode.kind);

  return {
    ...defaultNode,
    id: targetNode.id,
    position: { ...targetNode.position },
    inputs: ports.inputs,
    outputs: ports.outputs,
    ui_meta: {
      turn_id: targetNode.ui_meta?.turn_id ?? null,
      round_id: targetNode.ui_meta?.round_id ?? null,
      parent_loop_id: targetNode.ui_meta?.parent_loop_id ?? null,
      gate_role: null,
      consult_agent_names:
        targetNode.ui_meta?.consult_agent_names !== undefined &&
        targetNode.ui_meta.consult_agent_names !== null
          ? [...targetNode.ui_meta.consult_agent_names]
          : null,
      input_media_kind: null,
      loop_member_ids:
        targetNode.ui_meta?.loop_member_ids !== undefined &&
        targetNode.ui_meta.loop_member_ids !== null
          ? [...targetNode.ui_meta.loop_member_ids]
          : null,
    },
  };
}

function selectCompatibleInputPort(
  candidateInputs: readonly PortSpec[],
  preferredPortId: string,
  sourceType: PortDataType,
  isLoopBack: boolean,
): PortSpec | undefined {
  if (isLoopBack) {
    const exactFeedback = candidateInputs.find(
      (port) =>
        port.id === preferredPortId &&
        port.is_loop_feedback &&
        isPortCompatible(sourceType, port.data_type),
    );
    if (exactFeedback !== undefined) {
      return exactFeedback;
    }
    return candidateInputs.find(
      (port) =>
        port.is_loop_feedback && isPortCompatible(sourceType, port.data_type),
    );
  }

  const nonFeedbackInputs = candidateInputs.filter(
    (port) => !port.is_loop_feedback,
  );
  const exactPort = nonFeedbackInputs.find(
    (port) =>
      port.id === preferredPortId && isPortCompatible(sourceType, port.data_type),
  );
  if (exactPort !== undefined) {
    return exactPort;
  }
  const exactTypePort = nonFeedbackInputs.find(
    (port) => port.data_type === sourceType,
  );
  if (exactTypePort !== undefined) {
    return exactTypePort;
  }
  return nonFeedbackInputs.find((port) => port.data_type === 'Any');
}

function selectCompatibleOutputPort(
  candidateOutputs: readonly PortSpec[],
  preferredPortId: string,
  targetType: PortDataType,
  outputKind: OutputKind | null,
): PortSpec | undefined {
  const exactPort = candidateOutputs.find(
    (port) =>
      port.id === preferredPortId && isPortCompatible(port.data_type, targetType),
  );
  if (exactPort !== undefined) {
    return exactPort;
  }

  if (targetType === 'Any') {
    const preferredForOutput =
      outputKind === 'Verdict' || outputKind === 'Data' || outputKind === 'Cards'
        ? CANONICAL_PORTS.HARNESS_OUT_RESULT
        : outputKind === 'Asset'
          ? CANONICAL_PORTS.HARNESS_OUT_ASSET
          : CANONICAL_PORTS.HARNESS_OUT_TEXT;
    const semanticPort = candidateOutputs.find(
      (port) =>
        port.id === preferredForOutput &&
        isPortCompatible(port.data_type, targetType),
    );
    if (semanticPort !== undefined) {
      return semanticPort;
    }
  }

  const exactTypePort = candidateOutputs.find(
    (port) => port.data_type === targetType,
  );
  if (exactTypePort !== undefined) {
    return exactTypePort;
  }

  return candidateOutputs.find((port) =>
    isPortCompatible(port.data_type, targetType),
  );
}

function isStructuredVerdictOrDataOutput(outputKind: OutputKind | null): boolean {
  return (
    outputKind === 'Verdict' ||
    outputKind === 'Data' ||
    outputKind === 'Cards' ||
    outputKind === 'Any'
  );
}

function isErrorForReplacedNodeOrEdges(
  error: ValidationError,
  nodeId: NodeId,
  edgeIds: ReadonlySet<string>,
): boolean {
  if ('DuplicateNodeId' in error) {
    return error.DuplicateNodeId.node_id === nodeId;
  }
  if ('DuplicateEdgeId' in error) {
    return edgeIds.has(error.DuplicateEdgeId.edge_id);
  }
  if ('MissingNode' in error) {
    return (
      error.MissingNode.node_id === nodeId ||
      edgeIds.has(error.MissingNode.edge_id)
    );
  }
  if ('MissingPort' in error) {
    return (
      error.MissingPort.node_id === nodeId ||
      edgeIds.has(error.MissingPort.edge_id)
    );
  }
  if ('IncompatiblePortTypes' in error) {
    return edgeIds.has(error.IncompatiblePortTypes.edge_id);
  }
  if ('InvalidLoopBackTarget' in error) {
    return (
      error.InvalidLoopBackTarget.target_node === nodeId ||
      edgeIds.has(error.InvalidLoopBackTarget.edge_id)
    );
  }
  if ('InvalidEndConnection' in error) {
    return (
      error.InvalidEndConnection.node_id === nodeId ||
      edgeIds.has(error.InvalidEndConnection.edge_id)
    );
  }
  if ('UnguardedCycle' in error) {
    return error.UnguardedCycle.nodes.includes(nodeId);
  }
  if ('AgentNotChosen' in error) {
    return error.AgentNotChosen.node_id === nodeId;
  }
  if ('UnknownAgent' in error) {
    return error.UnknownAgent.node_id === nodeId;
  }
  if ('AgentNotRunnable' in error) {
    return error.AgentNotRunnable.node_id === nodeId;
  }
  if ('RawCommandNode' in error) {
    return error.RawCommandNode.node_id === nodeId;
  }
  if ('InvalidOutputGlob' in error) {
    return error.InvalidOutputGlob.node_id === nodeId;
  }
  if ('InvalidStopsYolo' in error) {
    return error.InvalidStopsYolo.node_id === nodeId;
  }
  return error satisfies never;
}

function hasCustomizedInputPayload(value: FlowValue): boolean {
  if (value === 'Skip') {
    return false;
  }
  if ('Text' in value) {
    return value.Text.trim().length > 0;
  }
  if ('Json' in value) {
    return true;
  }
  if ('Workspace' in value) {
    return (
      value.Workspace.repo_root.trim() !== '.' ||
      value.Workspace.commit_sha !== 'HEAD' ||
      value.Workspace.hidden_ref !== 'HEAD' ||
      (value.Workspace.diff_asset !== undefined &&
        value.Workspace.diff_asset !== null)
    );
  }
  if ('Asset' in value) {
    const hash = value.Asset.hash.trim();
    const isPlaceholder =
      hash.length === 0 ||
      hash.startsWith('blake3-placeholder-') ||
      hash.startsWith('blake3-ref-image-placeholder');
    return !isPlaceholder || value.Asset.size_bytes > 0;
  }
  return value satisfies never;
}

function computeLostConfigWarnings(
  targetNode: FlowNode,
  replacementNode: FlowNode,
): readonly LostConfigWarning[] {
  const warnings: LostConfigWarning[] = [];

  if (
    targetNode.kind.Agent !== undefined ||
    targetNode.kind.Harness !== undefined
  ) {
    if (targetNode.kind.Harness !== undefined) {
      const customPrompt = targetNode.kind.Harness.prompt_template.trim();
      const isDefaultPrompt =
        customPrompt.length === 0 || customPrompt === '{{prompt}}';
      if (!isDefaultPrompt) {
        const nextPrompt =
          'Harness' in replacementNode.kind
            ? replacementNode.kind.Harness.prompt_template.trim()
            : 'Agent' in replacementNode.kind
              ? (replacementNode.kind.Agent.overrides?.main_prompt?.trim() ??
                null)
              : null;
        if (nextPrompt !== customPrompt) {
          warnings.push({
            field: 'prompt_template',
            summary:
              'Custom node prompt template will be replaced by the new selection.',
            message: { code: 'lost_prompt' },
          });
        }
      }
    }

    const oldGlobs =
      targetNode.kind.Agent !== undefined
        ? targetNode.kind.Agent.output_globs
        : targetNode.kind.Harness.output_globs;
    if (oldGlobs.length > 0) {
      const newGlobs =
        'Agent' in replacementNode.kind
          ? replacementNode.kind.Agent.output_globs
          : 'Harness' in replacementNode.kind
            ? replacementNode.kind.Harness.output_globs
            : [];
      const globsEqual =
        oldGlobs.length === newGlobs.length &&
        oldGlobs.every((g, idx) => g === newGlobs[idx]);
      if (!globsEqual) {
        warnings.push({
          field: 'output_globs',
          summary: `Output globs (${oldGlobs.join(', ')}) will be replaced.`,
          message: { code: 'lost_globs', globs: oldGlobs.join(', ') },
        });
      }
    }

    const gateRole = targetNode.ui_meta?.gate_role ?? null;
    if (gateRole !== null) {
      warnings.push({
        field: 'gate_role',
        summary: `Gate role "${gateRole}" will be removed.`,
        message: { code: 'lost_gate_role', role: gateRole },
      });
    }
  }

  if (
    'LoopController' in targetNode.kind &&
    !('LoopController' in replacementNode.kind)
  ) {
    const policy = targetNode.kind.LoopController.policy;
    const endCondition = describeLoopEndCondition(policy);
    const maxRounds = policy.max_iterations;
    warnings.push({
      field: 'LoopPolicy',
      summary: `This loop's settings (at most ${String(maxRounds)} ${maxRounds === 1 ? 'round' : 'rounds'}; ${endCondition.text}) will be discarded.`,
      message: { code: 'lost_loop', maxRounds, end: endCondition },
    });
  }

  if (
    'Input' in targetNode.kind &&
    hasCustomizedInputPayload(targetNode.kind.Input.value)
  ) {
    if ('Input' in replacementNode.kind) {
      const mediaMode = getInputMediaMode(replacementNode);
      const nextMode = mediaMode ?? 'Input';
      warnings.push({
        field: 'Input.value',
        summary: `Customized Input payload will be replaced by a new ${nextMode} Input mode.`,
        message: { code: 'lost_input_mode', mode: mediaMode },
      });
    } else {
      const nextKind = getNodeKindTag(replacementNode.kind);
      warnings.push({
        field: 'Input.value',
        summary: `Customized Input payload will be discarded when switching to ${nextKind}.`,
        message: { code: 'lost_input_kind', kind: nextKind },
      });
    }
  }

  return warnings;
}

function evaluateCandidate(params: {
  readonly graph: FlowGraph;
  readonly targetNode: FlowNode;
  readonly targetOutputKind: OutputKind | null;
  readonly candidateId: string;
  readonly candidateKind: ReplacementCandidateKind;
  readonly label: string;
  readonly subtitle: string;
  readonly labelMessage?: NodeReplacementMessage;
  readonly subtitleMessage?: NodeReplacementMessage;
  readonly outputKind: OutputKind | null;
  readonly replacementNode: FlowNode;
  readonly nodeById: ReadonlyMap<NodeId, FlowNode>;
  readonly beforeErrorKeys: ReadonlySet<string>;
}): ReplacementCandidateResult {
  const {
    graph,
    targetNode,
    targetOutputKind,
    candidateId,
    candidateKind,
    label,
    subtitle,
    outputKind,
    replacementNode,
    nodeById,
    beforeErrorKeys,
  } = params;

  const reasons: string[] = [];
  const messages: NodeReplacementMessage[] = [];
  const refuse = (text: string, message: NodeReplacementMessage): void => {
    reasons.push(text);
    messages.push(message);
  };
  const warnedExitWhenLoopIds = new Set<NodeId>();
  const remappedEdges: FlowEdge[] = [];
  let preservedUpstreamCount = 0;
  let preservedDownstreamCount = 0;

  const replacementTag = getNodeKindTag(replacementNode.kind);
  const targetIsCardsProducer = targetOutputKind === 'Cards';

  for (const edge of graph.edges) {
    const isIncoming = edge.target_node === targetNode.id;
    const isOutgoing = edge.source_node === targetNode.id;
    if (!isIncoming && !isOutgoing) {
      continue;
    }

    if (isIncoming && isOutgoing) {
      refuse(
        `Self-loop edge "${edge.id}" cannot be remapped cleanly across node replacement.`,
        { code: 'self_loop', edge: edge.id },
      );
      continue;
    }

    if (isIncoming) {
      const sourceNode = nodeById.get(edge.source_node);
      const sourcePort = sourceNode?.outputs.find(
        (port) => port.id === edge.source_port,
      );
      if (sourceNode === undefined || sourcePort === undefined) {
        refuse(
          `Upstream edge "${edge.id}" references missing source node or port.`,
          { code: 'upstream_missing', edge: edge.id },
        );
        continue;
      }

      if (replacementNode.inputs.length === 0) {
        refuse(
          `Upstream edge "${edge.id}" from "${sourceNode.label}" cannot connect because ${label} has no input ports.`,
          { code: 'upstream_no_inputs', edge: edge.id, source: sourceNode.label, label },
        );
        continue;
      }

      if (edge.kind === 'LoopBack' && replacementTag !== 'LoopController') {
        refuse(
          `Upstream LoopBack edge "${edge.id}" from "${sourceNode.label}" requires a LoopController target, not ${replacementTag}.`,
          { code: 'upstream_loopback_needs_loop', edge: edge.id, source: sourceNode.label, kind: replacementTag },
        );
        continue;
      }

      const matchedInputPort = selectCompatibleInputPort(
        replacementNode.inputs,
        edge.target_port,
        sourcePort.data_type,
        edge.kind === 'LoopBack',
      );
      if (matchedInputPort === undefined) {
        refuse(
          `Upstream "${sourceNode.label}" outputs ${sourcePort.data_type}, which has no compatible input port on ${label}.`,
          { code: 'upstream_no_port', source: sourceNode.label, dataType: sourcePort.data_type, label },
        );
        continue;
      }

      remappedEdges.push({
        ...edge,
        target_port: matchedInputPort.id,
      });
      preservedUpstreamCount += 1;
      continue;
    }

    if (isOutgoing) {
      const downstreamNode = nodeById.get(edge.target_node);
      const targetPort = downstreamNode?.inputs.find(
        (port) => port.id === edge.target_port,
      );
      if (downstreamNode === undefined || targetPort === undefined) {
        refuse(
          `Downstream edge "${edge.id}" references missing target node or port.`,
          { code: 'downstream_missing', edge: edge.id },
        );
        continue;
      }

      if (replacementNode.outputs.length === 0) {
        refuse(
          `Downstream edge "${edge.id}" to "${downstreamNode.label}" cannot connect because ${label} has no output ports.`,
          { code: 'downstream_no_outputs', edge: edge.id, target: downstreamNode.label, label },
        );
        continue;
      }

      const matchedOutputPort = selectCompatibleOutputPort(
        replacementNode.outputs,
        edge.source_port,
        targetPort.data_type,
        outputKind,
      );
      if (matchedOutputPort === undefined) {
        refuse(
          `${label} has no output port compatible with "${downstreamNode.label}.${targetPort.id}" (${targetPort.data_type}).`,
          { code: 'downstream_no_port', label, target: `${downstreamNode.label}.${targetPort.id}`, dataType: targetPort.data_type },
        );
        continue;
      }

      const isAssetSourceOrTarget =
        edge.source_port === CANONICAL_PORTS.HARNESS_OUT_ASSET ||
        targetPort.data_type === 'Asset';
      if (
        isAssetSourceOrTarget &&
        replacementTag === 'Agent' &&
        outputKind !== 'Asset' &&
        outputKind !== 'Any'
      ) {
        const target = `${downstreamNode.label}.${targetPort.id}`;
        if (targetPort.data_type === 'Asset') {
          refuse(
            `${label} outputs ${outputKind ?? 'Unknown'}, but downstream "${target}" requires Asset output (or Any).`,
            { code: 'asset_required', label, output: outputKind, target },
          );
        } else {
          refuse(
            `${label} outputs ${outputKind ?? 'Unknown'}, which cannot replace an Asset output edge (${edge.source_port}) to "${target}".`,
            { code: 'asset_edge', label, output: outputKind, sourcePort: edge.source_port, target },
          );
        }
        continue;
      }

      if (
        edge.kind === 'LoopBack' &&
        'LoopController' in downstreamNode.kind
      ) {
        const downstreamPolicy = downstreamNode.kind.LoopController.policy;
        if (downstreamPolicy.until_data.length > 0) {
          const supportsJsonPredicate =
            replacementTag === 'Agent' &&
            isStructuredVerdictOrDataOutput(outputKind);
          if (!supportsJsonPredicate) {
            refuse(
              `${label} (${outputKind ?? replacementTag}) does not emit Verdict, Data, Cards, or Any output required by LoopBack edge "${edge.id}" into loop "${downstreamNode.label}" until_data predicates.`,
              { code: 'loop_data', label, output: outputKind ?? replacementTag, edge: edge.id, loop: downstreamNode.label },
            );
            continue;
          }
        } else if (
          describeLoopEndCondition(downstreamPolicy).hasExitWhen &&
          replacementTag !== 'Agent'
        ) {
          if (!warnedExitWhenLoopIds.has(downstreamNode.id)) {
            warnedExitWhenLoopIds.add(downstreamNode.id);
            refuse(
              `Loop "${downstreamNode.label}" ends on this node's answer, and ${label} gives none, so the loop would run to its limit.`,
              { code: 'loop_answer', loop: downstreamNode.label, label },
            );
          }
          continue;
        }
      }

      if (
        targetIsCardsProducer &&
        downstreamNode.ui_meta?.gate_role === 'AutoDecision'
      ) {
        const supportsAutoDecision =
          replacementTag === 'Agent' &&
          isStructuredVerdictOrDataOutput(outputKind);
        if (!supportsAutoDecision) {
          refuse(
            `${label} (${outputKind ?? replacementTag}) cannot replace a Cards producer feeding AutoDecision gate "${downstreamNode.label}" (requires Cards, Data, Verdict, or Any).`,
            { code: 'auto_decision', label, output: outputKind ?? replacementTag, gate: downstreamNode.label },
          );
          continue;
        }
      }

      remappedEdges.push({
        ...edge,
        source_port: matchedOutputPort.id,
      });
      preservedDownstreamCount += 1;
    }
  }

  const nonIncidentEdges = graph.edges.filter(
    (edge) =>
      edge.source_node !== targetNode.id && edge.target_node !== targetNode.id,
  );
  const candidateGraph: FlowGraph = {
    ...graph,
    nodes: graph.nodes.map((node) =>
      node.id === targetNode.id ? replacementNode : node,
    ),
    edges: [...nonIncidentEdges, ...remappedEdges],
  };

  const remappedIds = new Set<string>(remappedEdges.map((edge) => edge.id));
  const validationErrors = validateFlowGraph(candidateGraph).filter(
    (error) =>
      isErrorForReplacedNodeOrEdges(error, targetNode.id, remappedIds) &&
      !beforeErrorKeys.has(JSON.stringify(error)),
  );
  for (const error of validationErrors) {
    const formatted = formatValidationError(error);
    if (!reasons.includes(formatted)) {
      refuse(formatted, { code: 'validation', text: formatted, error });
    }
  }

  return {
    candidateId,
    candidateKind,
    label,
    subtitle,
    outputKind,
    ...(params.labelMessage !== undefined ? { labelMessage: params.labelMessage } : {}),
    ...(params.subtitleMessage !== undefined ? { subtitleMessage: params.subtitleMessage } : {}),
    compatible: reasons.length === 0,
    incompatibilityReasons: reasons,
    incompatibilityMessages: messages,
    lostConfigWarnings: computeLostConfigWarnings(targetNode, replacementNode),
    preservedUpstreamCount,
    preservedDownstreamCount,
    replacementNode,
    remappedEdges,
  };
}

export function evaluateNodeReplacements(params: {
  readonly graph: FlowGraph;
  readonly targetNodeId: NodeId;
  readonly rosterAgents: readonly AgentProfile[];
  readonly registry: PluginRegistry;
}): NodeReplacementEvaluation {
  const { graph, targetNodeId, rosterAgents, registry } = params;
  const targetNode = graph.nodes.find((node) => node.id === targetNodeId);
  if (targetNode === undefined) {
    return {
      targetNodeId,
      isReplaceable: false,
      nonReplaceableReason: `Node "${targetNodeId}" was not found in the flow graph.`,
      nonReplaceableMessage: { code: 'not_found', node: targetNodeId },
      compatible: [],
      incompatible: [],
    };
  }

  if ('Start' in targetNode.kind || 'End' in targetNode.kind) {
    return {
      targetNodeId,
      isReplaceable: false,
      nonReplaceableReason:
        'Start and End are flow boundary anchors and cannot be replaced.',
      nonReplaceableMessage: { code: 'boundary' },
      compatible: [],
      incompatible: [],
    };
  }

  const nodeById = new Map<NodeId, FlowNode>();
  for (const node of graph.nodes) {
    nodeById.set(node.id, node);
  }
  const beforeErrorKeys = new Set<string>(
    validateFlowGraph(graph).map((err) => JSON.stringify(err)),
  );
  const targetOutputKind: OutputKind | null =
    'Agent' in targetNode.kind || 'Harness' in targetNode.kind
      ? describeNodeAgent(targetNode, rosterAgents).outputKind
      : null;

  const compatible: ReplacementCandidateResult[] = [];
  const incompatible: ReplacementCandidateResult[] = [];

  for (const agent of rosterAgents) {
    if (agent.ui_meta?.archived === true) {
      continue;
    }
    const isSameUnadornedAgent =
      getFlowNodeAgentId(targetNode) === agent.id &&
      ('Agent' in targetNode.kind || 'Harness' in targetNode.kind) &&
      (targetNode.ui_meta?.gate_role ?? null) === null;
    if (isSameUnadornedAgent) {
      continue;
    }

    const built = buildAgentReplacementNode(targetNode, agent);
    const result = evaluateCandidate({
      graph,
      targetNode,
      targetOutputKind,
      candidateId: `agent:${agent.id}`,
      candidateKind: 'agent',
      label: agent.name,
      subtitle: agent.role,
      outputKind: built.outputKind,
      replacementNode: built.node,
      nodeById,
      beforeErrorKeys,
    });
    if (result.compatible) {
      compatible.push(result);
    } else {
      incompatible.push(result);
    }
  }

  const currentInputMode =
    'Input' in targetNode.kind ? getInputMediaMode(targetNode) : null;
  for (const mode of REPLACEABLE_INPUT_MODES) {
    if ('Input' in targetNode.kind && currentInputMode === mode) {
      continue;
    }
    const replacementNode = buildInputReplacementNode(
      targetNode,
      mode,
      registry,
    );
    const result = evaluateCandidate({
      graph,
      targetNode,
      targetOutputKind,
      candidateId: `input:${mode}`,
      candidateKind: 'node-kind',
      label: `${mode} Input`,
      subtitle: registry.nodes.Input.displayName,
      labelMessage: { code: 'input_label', mode },
      outputKind: null,
      replacementNode,
      nodeById,
      beforeErrorKeys,
    });
    if (result.compatible) {
      compatible.push(result);
    } else {
      incompatible.push(result);
    }
  }

  if (!('LoopController' in targetNode.kind)) {
    const replacementNode = buildLoopReplacementNode(targetNode, registry);
    const result = evaluateCandidate({
      graph,
      targetNode,
      targetOutputKind,
      candidateId: 'node:LoopController',
      candidateKind: 'node-kind',
      label: registry.nodes.LoopController.displayName,
      subtitle: 'Bounded Cycle Controller',
      subtitleMessage: { code: 'loop_subtitle' },
      outputKind: null,
      replacementNode,
      nodeById,
      beforeErrorKeys,
    });
    if (result.compatible) {
      compatible.push(result);
    } else {
      incompatible.push(result);
    }
  }

  return {
    targetNodeId,
    isReplaceable: true,
    nonReplaceableReason: null,
    compatible,
    incompatible,
  };
}
