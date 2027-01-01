import { create } from 'zustand';
import type { StoreApi, UseBoundStore } from 'zustand';
import {
  CANONICAL_PORTS,
  createDefaultPortsForKind,
  getFlowNodeAgentId,
  isCardWorkStep,
  isPortCompatible,
  nodeInStep,
  repeatSaysNothing,
  stepAfterCadence,
  stepLastNodes,
  stepNameRefusal,
  stepSegment,
  trimStepText,
} from '@prometheon/contracts';
import type {
  AfterCadence,
  AgentId,
  AgentNotRunnableReason,
  AgentProfile,
  NodeReplacementMessage,
  EdgeInteraction,
  EdgeKind,
  FlowDefaultPinDef,
  FlowEdge,
  FlowGraph,
  FlowGraphUiMeta,
  FlowId,
  FlowInterfaceDef,
  FlowNode,
  FlowNodeTurnTask,
  FlowRepeat,
  FlowRoundDef,
  FlowTalkLineDef,
  FlowTurnDef,
  HandoffMode,
  NodeId,
  NodeKind,
  NodePosition,
  OutputKind,
  PluginRegistry,
  PortId,
  QuestionAskingPolicy,
  StepGateDef,
  StepId,
  StepInputDef,
  StepMode,
  StepSegment,
  TalkDirection,
  TalkLineStepOverride,
  ValidateFlowResponse,
  ValidationDiagnostic,
  ValidationError,
} from '@prometheon/contracts';
import type { FlowApiClient, SubFlowFields } from './apiClient';
import {
  deriveDefaultStepOutputName,
  turnRoundFlowEngine,
} from './flowEngineClass';
import { mayCarryStopsYolo, stripInvalidStopsYolo } from './reviewAdvisers';
import {
  detectLoopExecutionGroups,
  ESTIMATED_NODE_CARD_WIDTH,
  isLoopMemberEligible,
  LOOP_PACKAGE_HEADER_HEIGHT,
  LOOP_PACKAGE_ROUTER_LANE_WIDTH,
} from './loopGroups';
import { extractGraphMetaExtras } from './flowConfigHelpers';
import { clampConversationTurns, cleanOutputName, pickLinkPorts } from './stepRules';
import { evaluateNodeReplacements } from './nodeReplacement';
import { createBlankTurnAwareFlow } from './flowTemplateHelpers';
import {
  formatValidationError,
  validateFlowAll,
  validateFlowFindings,
  validateFlowGraph,
  validateProposedEdge,
} from './validation';
import type { SemanticValidationContext, ValidateFlowFindings, ValidationFinding } from './validation';

/** A connection error as data: the English `text` the store shows, and the messages that say it in the person's language. */
export interface ConnectionErrorNote {
  readonly text: string;
  readonly messages: readonly NodeReplacementMessage[];
}

const connectionError = (
  text: string,
  messages: readonly NodeReplacementMessage[],
): { readonly lastConnectionError: string; readonly lastConnectionErrorNote: ConnectionErrorNote } => ({
  lastConnectionError: text,
  lastConnectionErrorNote: { text, messages },
});

/** Graph errors as the connection error: the English sentences, and each error as data for the screen. */
const validationConnectionError = (errors: readonly ValidationError[]): ReturnType<typeof connectionError> => connectionError(
  errors.map((err) => formatValidationError(err)).join(' '),
  errors.map((err) => ({ code: 'validation', text: formatValidationError(err), error: err })),
);

export interface ConnectEdgeParams {
  readonly sourceNode: NodeId;
  readonly sourcePort: PortId;
  readonly targetNode: NodeId;
  readonly targetPort: PortId;
  readonly kind: EdgeKind;
  readonly interaction?: EdgeInteraction | undefined;
}

export interface ConnectEdgeResult {
  readonly ok: boolean;
  readonly errors: readonly ValidationError[];
}

export interface NodePositionUpdate {
  readonly nodeId: NodeId;
  readonly position: NodePosition;
}

export interface FlowRoundPatch {
  readonly title?: string | undefined;
  readonly short_label?: string | undefined;
  readonly turn_ids?: readonly string[] | undefined;
  readonly auto_advance?: boolean | undefined;
}

export interface FlowStepPatch {
  readonly title?: string | undefined;
  readonly description?: string | undefined;
  readonly output_name?: string | null | undefined;
  readonly output_kind?: OutputKind | null | undefined;
  /** Whether the step may end without its output; only `true` is kept. */
  readonly optional?: boolean | null | undefined;
  readonly conversation_turns?: number | null | undefined;
  readonly conversations_allowed?: boolean | null | undefined;
  readonly gate?: StepGateDef | null | undefined;
  readonly step_mode?: StepMode | null | undefined;
  /** This step's own say on whether its agents may ask the person; `null` removes the key (the flow's applies). */
  readonly question_policy?: QuestionAskingPolicy | null | undefined;
  /** "Wait for me"; turning it off also drops an old `pre_turn_wait_for_me` gate of the step. */
  readonly wait_for_me?: boolean | null | undefined;
  /** How much the step takes of each value in its reach; empty or `null` means all of each. */
  readonly inputs?: readonly StepInputDef[] | null | undefined;
  /** Before or after the card rounds; `main` or `null` stores no mark. A step marked before or after moves where its mark lets it stand. */
  readonly segment?: StepSegment | null | undefined;
  /** When an after step runs; `each_round` or `null` stores none, and a step that is not marked after keeps none. */
  readonly after_cadence?: AfterCadence | null | undefined;
  /** Whether a flow step may sit in this step; only `false` is kept, `true` or `null` removes the key (yes). */
  readonly allow_subflow?: boolean | null | undefined;
}

/** What one change of a flow step node sets; a field left out keeps its value. */
export type SubFlowNodePatch = Partial<SubFlowFields> & { readonly label?: string };

/** What one Save of the flow's session defaults changes: a field left out keeps its value, `null` removes its key. */
export interface FlowSessionDefaultsPatch {
  readonly default_pins?: readonly FlowDefaultPinDef[] | null | undefined;
  readonly default_responder_agent_id?: AgentId | null | undefined;
  readonly question_policy?: QuestionAskingPolicy | null | undefined;
  readonly max_questions_per_asking?: number | null | undefined;
}

/**
 * A handoff into a Code node joins its `feedback`, where the program reads named values, from the
 * source's structured `result` when it has one (`prompt` is text: a value would lose its shape
 * there). Null when the target is not a Code node or neither port fits: the common rule applies.
 */
export function pickCodeFeedbackPorts(source: FlowNode, target: FlowNode): { readonly sourcePort: PortId; readonly targetPort: PortId } | null {
  if (!('Code' in target.kind)) return null;
  const feedback = target.inputs.find((p) => p.id === 'feedback' && !p.is_loop_feedback);
  if (feedback === undefined) return null;
  const fits = source.outputs.filter((p) => isPortCompatible(p.data_type, feedback.data_type) && p.data_type !== 'Workspace');
  const output = fits.find((p) => p.id === 'result') ?? fits[0];
  return output === undefined ? null : { sourcePort: output.id, targetPort: feedback.id };
}

function normalizeDefaultPins(pins: readonly FlowDefaultPinDef[]): FlowDefaultPinDef[] {
  return pins.map((pin) => ({
    name: pin.name.trim(),
    ...(pin.label?.trim() ? { label: pin.label.trim() } : {}),
    source:
      pin.source.kind === 'kpi'
        ? { kind: 'kpi', kpi_name: pin.source.kpi_name.trim() }
        : pin.source.kind === 'step_output'
          ? { kind: 'step_output', step_id: pin.source.step_id, field_path: pin.source.field_path.trim() }
          : { kind: 'node_output', node_id: pin.source.node_id, field_path: pin.source.field_path.trim() },
    ...(pin.value_kind != null ? { value_kind: pin.value_kind } : {}),
    ...(pin.unit?.trim() ? { unit: pin.unit.trim() } : {}),
  }));
}

function sameDefaultPinSource(
  a: FlowDefaultPinDef['source'],
  b: FlowDefaultPinDef['source'],
): boolean {
  if (a.kind !== b.kind) return false;
  switch (a.kind) {
    case 'kpi':
      return b.kind === 'kpi' && a.kpi_name === b.kpi_name;
    case 'step_output':
      return (
        b.kind === 'step_output' &&
        a.step_id === b.step_id &&
        a.field_path === b.field_path
      );
    case 'node_output':
      return (
        b.kind === 'node_output' &&
        a.node_id === b.node_id &&
        a.field_path === b.field_path
      );
    default:
      return a satisfies never;
  }
}

function sameDefaultPins(
  a: readonly FlowDefaultPinDef[] | null | undefined,
  b: readonly FlowDefaultPinDef[] | null | undefined,
): boolean {
  if (a === b) return true;
  if (a == null || b == null || a.length !== b.length) return false;
  for (let i = 0; i < a.length; i += 1) {
    const left = a[i];
    const right = b[i];
    if (
      left === undefined ||
      right === undefined ||
      left.name !== right.name ||
      left.label !== right.label ||
      left.value_kind !== right.value_kind ||
      left.unit !== right.unit ||
      !sameDefaultPinSource(left.source, right.source)
    ) {
      return false;
    }
  }
  return true;
}

function sameStepInputs(
  a: readonly StepInputDef[] | null | undefined,
  b: readonly StepInputDef[] | null | undefined,
): boolean {
  const left = a ?? null;
  const right = b ?? null;
  if (left === right) return true;
  if (left === null || right === null || left.length !== right.length) {
    return false;
  }
  for (let i = 0; i < left.length; i += 1) {
    const l = left[i];
    const r = right[i];
    if (
      l === undefined ||
      r === undefined ||
      l.mode !== r.mode ||
      l.source !== r.source
    ) {
      return false;
    }
    if (l.mode === 'selected_fields') {
      if (r.mode !== 'selected_fields' || l.fields.length !== r.fields.length) {
        return false;
      }
      for (let j = 0; j < l.fields.length; j += 1) {
        if (l.fields[j] !== r.fields[j]) return false;
      }
    }
  }
  return true;
}

function agentNotRunnableReasonKey(reason: AgentNotRunnableReason): string {
  if (reason === 'CustomProgram') {
    return 'CustomProgram';
  }
  if ('HarnessNotInstalled' in reason) {
    return `HarnessNotInstalled\0${reason.HarnessNotInstalled.harness_id}`;
  }
  if ('UnknownHarness' in reason) {
    return `UnknownHarness\0${reason.UnknownHarness.harness_id}`;
  }
  return reason satisfies never;
}

function validationErrorKey(error: ValidationError): string {
  if ('DuplicateNodeId' in error) {
    return `DuplicateNodeId\0${error.DuplicateNodeId.node_id}`;
  }
  if ('DuplicateEdgeId' in error) {
    return `DuplicateEdgeId\0${error.DuplicateEdgeId.edge_id}`;
  }
  if ('MissingNode' in error) {
    return `MissingNode\0${error.MissingNode.edge_id}\0${error.MissingNode.node_id}`;
  }
  if ('MissingPort' in error) {
    const p = error.MissingPort;
    return `MissingPort\0${p.edge_id}\0${p.node_id}\0${p.port_id}\0${p.direction}`;
  }
  if ('IncompatiblePortTypes' in error) {
    const p = error.IncompatiblePortTypes;
    return `IncompatiblePortTypes\0${p.edge_id}\0${p.source_type}\0${p.target_type}`;
  }
  if ('InvalidLoopBackTarget' in error) {
    const p = error.InvalidLoopBackTarget;
    return `InvalidLoopBackTarget\0${p.edge_id}\0${p.target_node}\0${p.target_port}`;
  }
  if ('InvalidEndConnection' in error) {
    const p = error.InvalidEndConnection;
    return `InvalidEndConnection\0${p.edge_id}\0${p.node_id}`;
  }
  if ('UnguardedCycle' in error) {
    return `UnguardedCycle\0${error.UnguardedCycle.nodes.join('\0')}`;
  }
  if ('AgentNotChosen' in error) {
    return `AgentNotChosen\0${error.AgentNotChosen.node_id}`;
  }
  if ('UnknownAgent' in error) {
    return `UnknownAgent\0${error.UnknownAgent.node_id}\0${error.UnknownAgent.agent_id}`;
  }
  if ('AgentNotRunnable' in error) {
    const p = error.AgentNotRunnable;
    return `AgentNotRunnable\0${p.node_id}\0${p.agent_id}\0${agentNotRunnableReasonKey(p.reason)}`;
  }
  if ('RawCommandNode' in error) {
    return `RawCommandNode\0${error.RawCommandNode.node_id}`;
  }
  if ('InvalidOutputGlob' in error) {
    const p = error.InvalidOutputGlob;
    return `InvalidOutputGlob\0${p.node_id}\0${p.pattern}`;
  }
  if ('InvalidStopsYolo' in error) {
    return `InvalidStopsYolo\0${error.InvalidStopsYolo.node_id}`;
  }
  return error satisfies never;
}

/** The flow's meta with the patch applied; `null` when the patch changes nothing. */
function applySessionDefaults(uiMeta: FlowGraphUiMeta | null, patch: FlowSessionDefaultsPatch): FlowGraphUiMeta | null {
  const { default_pins: pins, default_responder_agent_id: responder, question_policy: policy, max_questions_per_asking: cap } = patch;
  if (pins === undefined && responder === undefined && policy === undefined && cap === undefined) return null;
  const next = editableFlowUiMeta(uiMeta);
  if (pins !== undefined) {
    if (pins !== null && pins.length > 0) next.default_pins = normalizeDefaultPins(pins); else delete next.default_pins;
  }
  if (responder !== undefined) {
    if (responder !== null) next.default_responder_agent_id = responder; else delete next.default_responder_agent_id;
  }
  if (policy !== undefined) {
    if (policy !== null) next.question_policy = policy; else delete next.question_policy;
  }
  if (cap !== undefined) {
    if (cap !== null) next.max_questions_per_asking = cap; else delete next.max_questions_per_asking;
  }
  // Defaults the flow already has change nothing: no undo step, not dirty.
  const unchanged =
    sameDefaultPins(uiMeta?.default_pins, next.default_pins) &&
    uiMeta?.default_responder_agent_id === next.default_responder_agent_id &&
    uiMeta?.question_policy === next.question_policy &&
    uiMeta?.max_questions_per_asking === next.max_questions_per_asking;
  return unchanged ? null : next;
}

/** The step with its own `question_policy` set, or its key removed for `null`; unchanged for `undefined`. */
function withStepQuestionPolicy(step: FlowTurnDef, policy: QuestionAskingPolicy | null | undefined): FlowTurnDef {
  if (policy === undefined) return step;
  const next = { ...step };
  if (policy !== null) next.question_policy = policy; else delete next.question_policy;
  return next;
}

/** The steps in their order (`order_index`, then as listed). */
function orderedSteps(turns: readonly FlowTurnDef[]): FlowTurnDef[] {
  return [...turns].sort((a, b) => a.order_index - b.order_index);
}

/** Where a step stands for the before and after rules: before, the rounds (every card step), after each round, at session end. */
function mixedRank(step: FlowTurnDef): number {
  if (isCardWorkStep(step)) return 1;
  const segment = stepSegment(step);
  switch (segment) {
    case 'before':
      return 0;
    case 'main':
      return 1;
    case 'after':
      return stepAfterCadence(step) === 'session_end' ? 3 : 2;
    default:
      return segment satisfies never;
  }
}

/**
 * The steps renumbered 1..n with `stepId` moved to the edge of the rounds that its mark asks for:
 * ahead of the first step it must precede (before), or behind the last step it must follow (after,
 * and an at-session-end step behind every after-each-round one). `null` when it already stands
 * where it may, or stands with the rounds.
 */
function placeMarkedStep(turns: readonly FlowTurnDef[], stepId: StepId): FlowTurnDef[] | null {
  const ordered = orderedSteps(turns);
  const from = ordered.findIndex((turn) => turn.id === stepId);
  const moving = ordered[from];
  if (moving === undefined || mixedRank(moving) === 1) return null;
  const rank = mixedRank(moving);
  const fits = ordered.every((turn, i) => i === from || (i < from ? mixedRank(turn) <= rank : mixedRank(turn) >= rank));
  if (fits) return null;
  const others = ordered.filter((turn) => turn.id !== stepId);
  const firstLater = others.findIndex((turn) => mixedRank(turn) > rank);
  const at = rank === 0 ? (firstLater < 0 ? others.length : firstLater) : others.findLastIndex((turn) => mixedRank(turn) < rank) + 1;
  others.splice(at, 0, moving);
  return others.map((turn, i) => (turn.order_index === i + 1 ? turn : { ...turn, order_index: i + 1 }));
}

function sameStepGate(
  a: StepGateDef | null | undefined,
  b: StepGateDef | null | undefined,
): boolean {
  const left = a ?? null;
  const right = b ?? null;
  if (left === right) return true;
  if (left === null || right === null) return false;
  return left.kind === right.kind && (left.prompt ?? null) === (right.prompt ?? null);
}

/** Changes to the talk line between two nodes; a field left out keeps its value. */
export interface TalkLinePatch {
  readonly enabled?: boolean | null | undefined;
  readonly direction?: TalkDirection | null | undefined;
  readonly max_messages?: number | null | undefined;
  readonly purpose?: string | null | undefined;
  readonly step_overrides?: readonly TalkLineStepOverride[] | null | undefined;
  /** The one step the line works in; null for every step. */
  readonly turn_id?: string | null | undefined;
}

/** The talk line joining two nodes, in either direction. */
export function findTalkLineBetween(
  talkLines: readonly FlowTalkLineDef[] | null | undefined,
  a: NodeId,
  b: NodeId,
): FlowTalkLineDef | undefined {
  return (talkLines ?? []).find(
    (t) => (t.from_node === a && t.to_node === b) || (t.from_node === b && t.to_node === a),
  );
}

function normalizeMaxMessages(value: number | null): number | null {
  return value !== null && Number.isFinite(value) && value >= 1 ? Math.floor(value) : null;
}

/** Applies a patch to a talk line: blank purpose and non-positive limits become null. */
export function applyTalkLinePatch(line: FlowTalkLineDef, patch: TalkLinePatch): FlowTalkLineDef {
  const overrides = patch.step_overrides === undefined
    ? line.step_overrides
    : patch.step_overrides === null
      ? null
      : patch.step_overrides
          .map((o) => ({ ...o, max_messages: normalizeMaxMessages(o.max_messages ?? null) }))
          .filter((o) => (o.enabled ?? null) !== null || o.max_messages !== null);
  return {
    ...line,
    ...(patch.enabled !== undefined ? { enabled: patch.enabled } : {}),
    ...(patch.direction !== undefined ? { direction: patch.direction } : {}),
    ...(patch.turn_id !== undefined ? { turn_id: patch.turn_id } : {}),
    ...(patch.max_messages !== undefined ? { max_messages: normalizeMaxMessages(patch.max_messages) } : {}),
    ...(patch.purpose !== undefined
      ? { purpose: patch.purpose !== null && patch.purpose.trim().length > 0 ? patch.purpose : null }
      : {}),
    ...(overrides !== undefined ? { step_overrides: overrides !== null && overrides.length > 0 ? overrides : null } : {}),
  };
}

export interface FlowGraphStoreState {
  readonly flowId: FlowId;
  readonly name: string;
  readonly description: string;
  readonly flowUiMeta: FlowGraphUiMeta | null;
  readonly nodes: readonly FlowNode[];
  readonly edges: readonly FlowEdge[];
  readonly selectedNodeId: NodeId | null;
  readonly validationErrors: readonly ValidationError[];
  readonly validationDiagnostics: readonly ValidationDiagnostic[];
  /** O(1) count of `'error'`-severity entries in `validationDiagnostics`, kept strictly in sync on every store update. */
  readonly validationErrorCount: number;
  readonly validationWarnings: readonly ValidationDiagnostic[];
  /** The latest local check as findings: what each diagnostic says as data, for the screen's language. */
  readonly validationFindings?: readonly ValidationFinding[];
  readonly isValidatingDraft: boolean;
  readonly validationContext: SemanticValidationContext | null;
  readonly lastConnectionError: string | null;
  /** `lastConnectionError` as data, while it is that same text (`text`); the screen says it in the person's language. */
  readonly lastConnectionErrorNote?: ConnectionErrorNote | null;
  readonly isDirty: boolean;
  readonly loadedRevision: number | null;
  readonly revisionsByFlowId: Readonly<Record<FlowId, number>>;
  readonly undoStack: readonly FlowGraph[];
  readonly redoStack: readonly FlowGraph[];
  readonly loadFlow: (graph: FlowGraph, revision?: number | null) => void;
  readonly setFlowRevision: (flowId: FlowId, revision: number | null) => void;
  readonly setMetadata: (name: string, description: string) => void;
  readonly setDefaultPins: (pins: readonly FlowDefaultPinDef[] | null) => void;
  /** Who answers a session chat message that mentions nobody; `null` removes the key (the app's orchestrator answers). */
  readonly setDefaultResponder: (agentId: AgentId | null) => void;
  /** Applies one Save of the flow's session defaults as one undo step; a patch that names nothing changes nothing. */
  readonly setSessionDefaults: (patch: FlowSessionDefaultsPatch) => void;
  /** Sets how the flow repeats (`ui_meta.repeat`); `null`, or once with nothing else set, removes it. Undo puts it back. */
  readonly setFlowRepeat: (repeat: FlowRepeat | null) => void;
  /** Sets what the flow takes and returns (`ui_meta.interface`); `null`, or one with neither, removes it. Undo puts it back. */
  readonly setFlowInterface: (def: FlowInterfaceDef | null) => void;
  /** Adds a step at the end; a name the rule refuses or another step has gives the next free "n Step n". */
  readonly addFlowTurn: (title: string, description?: string) => FlowTurnDef;
  /** Renames a step, never its id; a refused name changes nothing and its sentence is returned. */
  readonly renameFlowTurn: (turnId: string, title: string) => string | null;
  readonly updateFlowStep: (stepId: string, patch: FlowStepPatch) => void;
  /** Moves a step to the 0-based place `toIndex` of the step order and renumbers `order_index` 1..n. */
  readonly moveFlowTurn: (turnId: string, toIndex: number) => void;
  /** Deletes a step with the nodes only it holds, their edges and the other steps' entries for them; undoable. */
  readonly removeFlowTurn: (turnId: string) => void;
  readonly updateTalkLine: (fromNode: NodeId, toNode: NodeId, patch: TalkLinePatch) => void;
  /** Takes the talk line `lineId` out of the flow. */
  readonly removeTalkLine: (lineId: string) => void;
  readonly assignNodeToTurn: (nodeId: NodeId, turnId: string | null) => void;
  readonly moveTurnNodes: (turnId: string, dx: number, dy: number) => void;
  readonly autoLayoutGraph: () => void;
  readonly addFlowRound: (
    title?: string,
    turnIds?: readonly string[],
  ) => FlowRoundDef;
  readonly updateFlowRound: (roundId: string, patch: FlowRoundPatch) => void;
  readonly removeFlowRound: (roundId: string) => void;
  readonly setActiveFlowRound: (roundId: string | null) => void;
  readonly ensureStartAndEndNodes: () => void;
  readonly addAgentProfileNode: (
    agent: AgentProfile,
    position: NodePosition,
    turnId?: string | null,
  ) => FlowNode;
  readonly quickConnectNewAgent: (
    sourceNodeId: NodeId,
    agent?: AgentProfile,
  ) => FlowNode | null;
  readonly addNode: (node: FlowNode) => void;
  /** Adds a flow step that runs `flow` (returning Any) in step `turnId`, as one undo step. */
  readonly addSubFlowNode: (flow: { readonly flow_id: FlowId; readonly name: string }, position: NodePosition, turnId?: StepId | null) => FlowNode;
  /** Changes a flow step node as one undo step; another flow drops the pinned version unless the patch names one. */
  readonly updateSubFlowNode: (nodeId: NodeId, patch: SubFlowNodePatch) => void;
  readonly updateNode: (updated: FlowNode) => void;
  readonly setNodeEnabled: (nodeId: NodeId, enabled: boolean) => void;
  readonly setNodeStopsYolo: (nodeId: NodeId, stops: boolean) => void;
  readonly updateNodePosition: (nodeId: NodeId, position: NodePosition) => void;
  readonly updateNodePositions: (
    updates: readonly NodePositionUpdate[],
  ) => void;
  readonly duplicateNode: (nodeId: NodeId) => FlowNode | null;
  readonly removeNode: (nodeId: NodeId) => void;
  readonly removeNodes: (nodeIds: readonly NodeId[]) => number;
  readonly undoGraphMutation: () => boolean;
  readonly redoGraphMutation: () => boolean;
  readonly moveNodeInstanceToTurn: (
    nodeId: NodeId,
    targetTurnId: StepId | null,
    sourceTurnId?: StepId | null,
    position?: NodePosition,
  ) => void;
  readonly setNodeLoopMembership: (
    nodeId: NodeId,
    loopNodeId: NodeId | null,
  ) => void;
  readonly groupSelectionAsLoop: (
    nodeIds: readonly NodeId[],
    label?: string,
  ) => NodeId | null;
  readonly toggleNodeConsultPartner: (
    nodeId: NodeId,
    partnerName: string,
    partnerAgentId?: AgentId | null,
  ) => void;
  readonly clearNodeConsultPartners: (nodeId: NodeId) => void;
  /** Adds a handoff from `sourceNodeId` to `targetNodeId`; never removes one (a second is refused). */
  readonly addDataLink: (sourceNodeId: NodeId, targetNodeId: NodeId) => ConnectEdgeResult;
  readonly toggleWirelessDataLink: (
    sourceNodeId: NodeId,
    targetNodeId: NodeId,
  ) => ConnectEdgeResult;
  readonly connectEdge: (params: ConnectEdgeParams) => ConnectEdgeResult;
  readonly updateEdgeModeAndInteraction: (
    edgeId: string,
    kind: EdgeKind,
    interaction?: EdgeInteraction,
  ) => ConnectEdgeResult;
  readonly removeEdge: (edgeId: string) => void;
  readonly setEdgesHandoffMode: (edgeIds: readonly string[], mode: HandoffMode) => void;
  readonly addStepInsideLoop: (
    loopControllerId: NodeId,
    newNode: FlowNode,
  ) => ConnectEdgeResult;
  readonly applyNodeReplacement: (
    replacementNode: FlowNode,
    remappedEdges: readonly FlowEdge[],
  ) => ConnectEdgeResult;
  readonly replaceNode: (
    targetNodeId: NodeId,
    candidateId: string,
    rosterAgents: readonly AgentProfile[],
    registry: PluginRegistry,
  ) => ConnectEdgeResult;
  readonly setValidationContext: (context: SemanticValidationContext | null) => void;
  readonly setValidationResponse: (response: ValidateFlowResponse) => void;
  readonly syncDraftValidation: (client: Pick<FlowApiClient, 'validateFlowDraft'>, flowIdOverride?: FlowId, graphSnapshot?: FlowGraph) => Promise<ValidateFlowResponse | null>;
  readonly selectNode: (nodeId: NodeId | null) => void;
  /**
   * The flow frames the person opened (`true`) or folded (`false`), per flow, kept across loads: the
   * `openFrames` of `composeExpandedPipeline`.
   */
  readonly frameFoldsByFlowId: Readonly<Record<FlowId, Readonly<Record<string, boolean>>>>;
  /** The frame the canvas puts at full strength, or `null` for the whole flow; a load clears it. */
  readonly focusedFrameId: string | null;
  /** Opens or folds frames of the loaded flow: one for its chevron, every frame for Open all and Fold all. */
  readonly setFramesOpen: (frameIds: readonly string[], open: boolean) => void;
  readonly focusFrame: (frameId: string | null) => void;
  readonly clearConnectionError: () => void;
  readonly toFlowGraph: () => FlowGraph;
}

const GRID_SNAP_PX = 20;
const LOOP_STEP_HORIZONTAL_GAP = 50;
const LOOP_FIRST_STEP_OFFSET_X = LOOP_PACKAGE_ROUTER_LANE_WIDTH;
const LOOP_FIRST_STEP_OFFSET_Y = LOOP_PACKAGE_HEADER_HEIGHT + 20;

function snapToGrid(value: number): number {
  return Math.round(value / GRID_SNAP_PX) * GRID_SNAP_PX;
}

function isValidationErrorForStep(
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

function generateUniqueNodeId(
  existingNodes: readonly FlowNode[],
  base: string,
): NodeId {
  const existingIds = new Set<NodeId>(existingNodes.map((node) => node.id));
  if (!existingIds.has(base)) {
    return base;
  }
  let suffix = 2;
  while (existingIds.has(`${base}-${String(suffix)}`)) {
    suffix += 1;
  }
  return `${base}-${String(suffix)}`;
}

function generateUniqueAgentNodeId(
  existingNodes: readonly FlowNode[],
  agent: AgentProfile,
): NodeId {
  const slug = agent.name
    .trim()
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, '-')
    .replace(/^-+|-+$/g, '');
  const base = slug.length > 0 ? `agent-${slug}` : `agent-${agent.id}`;
  return generateUniqueNodeId(existingNodes, base);
}

function buildAgentProfileNode(
  existingNodes: readonly FlowNode[],
  agent: AgentProfile,
  position: NodePosition,
  turnId: string | null,
  roundId: string | null,
): FlowNode {
  const nodeId = generateUniqueAgentNodeId(existingNodes, agent);
  const outputGlobs =
    agent.output_contract.kind === 'text'
      ? [...agent.output_contract.expected_files]
      : [];
  const kind: NodeKind = {
    Agent: {
      agent_id: agent.id,
      overrides: null,
      output_globs: outputGlobs,
      required_output: null,
    },
  };
  const ports = createDefaultPortsForKind(kind);

  return {
    id: nodeId,
    label: agent.name,
    position: {
      x: snapToGrid(position.x),
      y: snapToGrid(position.y),
    },
    kind,
    inputs: ports.inputs,
    outputs: ports.outputs,
    ui_meta: {
      turn_id: turnId,
      round_id: roundId,
      parent_loop_id: null,
      gate_role: null,
      consult_agent_names: null,
      input_media_kind: null,
      loop_member_ids: null,
    },
  };
}

function buildDefaultQuickConnectAgentNode(
  existingNodes: readonly FlowNode[],
  position: NodePosition,
  turnId: string | null,
  roundId: string | null,
): FlowNode {
  const nodeId = generateUniqueNodeId(existingNodes, 'agent-step');
  const kind: NodeKind = {
    Agent: {
      agent_id: null,
      overrides: null,
      output_globs: [],
      required_output: null,
    },
  };
  const ports = createDefaultPortsForKind(kind);
  return {
    id: nodeId,
    label: 'Agent',
    position: {
      x: snapToGrid(position.x),
      y: snapToGrid(position.y),
    },
    kind,
    inputs: ports.inputs,
    outputs: ports.outputs,
    ui_meta: {
      turn_id: turnId,
      round_id: roundId,
      parent_loop_id: null,
      gate_role: null,
      consult_agent_names: null,
      input_media_kind: null,
      loop_member_ids: null,
    },
  };
}

/**
 * Returns `true` when a non-terminal flow node is disabled via `ui_meta.enabled`,
 * `ui_meta.override_patch.enabled`, or `Agent.overrides.enabled`.
 */
export function isFlowNodeDisabled(node: FlowNode): boolean {
  if ('Start' in node.kind || 'End' in node.kind) {
    return false;
  }
  if (node.ui_meta?.enabled === false) {
    return true;
  }
  if (node.ui_meta?.override_patch?.enabled === false) {
    return true;
  }
  if ('Agent' in node.kind && node.kind.Agent.overrides?.enabled === false) {
    return true;
  }
  return false;
}

function isErrorInvolvingEdge(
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
    'InvalidOutputGlob' in error ||
    'InvalidStopsYolo' in error
  ) {
    return false;
  }
  return error satisfies never;
}

function cloneFlowUiMeta(
  uiMeta: FlowGraphUiMeta | null | undefined,
): FlowGraphUiMeta | null {
  if (uiMeta === undefined || uiMeta === null) {
    return null;
  }
  return {
    turns: uiMeta.turns.map((turn) => ({ ...turn })),
    is_template: uiMeta.is_template,
    template_badge: uiMeta.template_badge ?? null,
    rounds:
      uiMeta.rounds !== undefined && uiMeta.rounds !== null
        ? uiMeta.rounds.map((round) => ({
            ...round,
            turn_ids: [...round.turn_ids],
          }))
        : null,
    active_round_id: uiMeta.active_round_id ?? null,
    engine_class: uiMeta.engine_class ?? null,
    config_file_path: uiMeta.config_file_path ?? null,
    ...(uiMeta.default_yolo !== undefined ? { default_yolo: uiMeta.default_yolo } : {}),
    ...extractGraphMetaExtras(uiMeta),
  };
}

function editableFlowUiMeta(uiMeta: FlowGraphUiMeta | null): FlowGraphUiMeta {
  return cloneFlowUiMeta(uiMeta) ?? { turns: [], is_template: false, template_badge: null, rounds: null, active_round_id: null, engine_class: null, config_file_path: null };
}

function buildFlowGraph(fields: {
  readonly flowId: FlowId;
  readonly name: string;
  readonly description: string;
  readonly flowUiMeta?: FlowGraphUiMeta | null | undefined;
  readonly nodes: readonly FlowNode[];
  readonly edges: readonly FlowEdge[];
}): FlowGraph {
  const base: FlowGraph = {
    id: fields.flowId,
    name: fields.name,
    description: fields.description,
    nodes: [...fields.nodes],
    edges: [...fields.edges],
  };
  if (fields.flowUiMeta !== undefined && fields.flowUiMeta !== null) {
    return {
      ...base,
      ui_meta: cloneFlowUiMeta(fields.flowUiMeta),
    };
  }
  return base;
}

function resolveSortedValidTurnIds(
  turns: readonly FlowTurnDef[],
  candidateTurnIds: readonly string[],
): string[] {
  const orderByTurnId = new Map<string, number>();
  for (const turn of turns) {
    orderByTurnId.set(turn.id, turn.order_index);
  }
  const uniqueValid: string[] = [];
  const seen = new Set<string>();
  for (const id of candidateTurnIds) {
    if (orderByTurnId.has(id) && !seen.has(id)) {
      seen.add(id);
      uniqueValid.push(id);
    }
  }
  uniqueValid.sort(
    (a, b) => (orderByTurnId.get(a) ?? 0) - (orderByTurnId.get(b) ?? 0),
  );
  return uniqueValid;
}

function generateEdgeIdWithSet(
  existingIds: Set<string>,
  params: ConnectEdgeParams,
): string {
  const base = `edge:${params.sourceNode}.${params.sourcePort}->${params.targetNode}.${params.targetPort}:${params.kind}`;
  if (!existingIds.has(base)) {
    existingIds.add(base);
    return base;
  }
  let suffix = 2;
  while (existingIds.has(`${base}#${String(suffix)}`)) {
    suffix += 1;
  }
  const resolved = `${base}#${String(suffix)}`;
  existingIds.add(resolved);
  return resolved;
}

function generateEdgeId(
  existingEdges: readonly FlowEdge[],
  params: ConnectEdgeParams,
): string {
  const existingIds = new Set<string>(existingEdges.map((edge) => edge.id));
  return generateEdgeIdWithSet(existingIds, params);
}

function restoreHistorySnapshot(
  target: FlowGraph,
  undoStack: readonly FlowGraph[],
  redoStack: readonly FlowGraph[],
): Partial<FlowGraphStoreState> {
  return {
    flowId: target.id, name: target.name, description: target.description,
    flowUiMeta: cloneFlowUiMeta(target.ui_meta), nodes: [...target.nodes], edges: [...target.edges],
    selectedNodeId: null,
    lastConnectionError: null, isDirty: true, undoStack, redoStack,
  };
}

function commitNodeGraphMutation(
  state: FlowGraphStoreState,
  nextNodes: readonly FlowNode[],
  snapshot: FlowGraph,
  selectedNodeId?: NodeId | null,
): Partial<FlowGraphStoreState> {
  const nextGraph = stripInvalidStopsYolo(
    buildFlowGraph({
      flowId: state.flowId,
      name: state.name,
      description: state.description,
      flowUiMeta: state.flowUiMeta,
      nodes: nextNodes,
      edges: state.edges,
    }),
  );
  return {
    nodes: [...nextGraph.nodes],
    ...(selectedNodeId !== undefined ? { selectedNodeId } : {}),
    isDirty: true,
    undoStack: [...state.undoStack.slice(-14), snapshot],
    redoStack: [],
  };
}

function stripNodeFromLoopMembers(node: FlowNode, memberId: NodeId): FlowNode {
  const members = node.ui_meta?.loop_member_ids;
  if (!('LoopController' in node.kind) || members === undefined || members === null || !members.includes(memberId)) {
    return node;
  }
  return {
    ...node,
    ui_meta: { ...node.ui_meta, loop_member_ids: members.filter((id) => id !== memberId) },
  };
}

function stripNodesFromLoopMembers(
  node: FlowNode,
  memberIds: ReadonlySet<NodeId>,
): FlowNode {
  const members = node.ui_meta?.loop_member_ids;
  if (!('LoopController' in node.kind) || members === undefined || members === null) {
    return node;
  }
  let hasMember = false;
  for (const id of members) {
    if (memberIds.has(id)) {
      hasMember = true;
      break;
    }
  }
  if (!hasMember) {
    return node;
  }
  return {
    ...node,
    ui_meta: {
      ...node.ui_meta,
      loop_member_ids: members.filter((id) => !memberIds.has(id)),
    },
  };
}

const initialFlow: FlowGraph = createBlankTurnAwareFlow();

function countValidationErrors(
  diagnostics: readonly ValidationDiagnostic[],
): number {
  let count = 0;
  for (const diagnostic of diagnostics) {
    if (diagnostic.severity === 'error') {
      count += 1;
    }
  }
  return count;
}

type FlowGraphSetStateArgs =
  | readonly [
      partial:
        | FlowGraphStoreState
        | Partial<FlowGraphStoreState>
        | ((
            state: FlowGraphStoreState,
          ) => FlowGraphStoreState | Partial<FlowGraphStoreState>),
      replace?: false | undefined,
    ]
  | readonly [
      state:
        | FlowGraphStoreState
        | ((state: FlowGraphStoreState) => FlowGraphStoreState),
      replace: true,
    ];

function withValidationErrorCountPatch(
  state: FlowGraphStoreState,
  nextPatch: FlowGraphStoreState | Partial<FlowGraphStoreState>,
): FlowGraphStoreState | Partial<FlowGraphStoreState> {
  if (Object.is(nextPatch, state)) {
    return state;
  }
  if (
    typeof nextPatch === 'object' &&
    nextPatch !== null &&
    'validationDiagnostics' in nextPatch &&
    nextPatch.validationDiagnostics !== undefined
  ) {
    const nextCount = countValidationErrors(nextPatch.validationDiagnostics);
    if (
      nextCount !== state.validationErrorCount ||
      ('validationErrorCount' in nextPatch &&
        nextPatch.validationErrorCount !== nextCount)
    ) {
      return { ...nextPatch, validationErrorCount: nextCount };
    }
  }
  return nextPatch;
}

function withValidationErrorCountFull(
  nextState: FlowGraphStoreState,
): FlowGraphStoreState {
  const nextCount = countValidationErrors(nextState.validationDiagnostics);
  return nextState.validationErrorCount === nextCount
    ? nextState
    : { ...nextState, validationErrorCount: nextCount };
}

/** The store's validation fields from one local check. */
function diagnosticsPatch(
  found: ValidateFlowFindings,
): Pick<
  FlowGraphStoreState,
  | 'validationDiagnostics'
  | 'validationErrorCount'
  | 'validationWarnings'
  | 'validationFindings'
> {
  const warnings = found.warnings.map((f) => f.diagnostic);
  const validationDiagnostics = [
    ...found.errors.map((f) => f.diagnostic),
    ...warnings,
  ];
  return {
    validationDiagnostics,
    validationErrorCount: countValidationErrors(validationDiagnostics),
    validationWarnings: warnings,
    validationFindings: [...found.errors, ...found.warnings],
  };
}
const initialValidation = validateFlowAll(initialFlow);
const initialDiagnostics = diagnosticsPatch(initialValidation.findings);

function updateFlowRevisionMap(current: Readonly<Record<FlowId, number>>, flowId: FlowId, rev: number | null | undefined): Readonly<Record<FlowId, number>> {
  if (rev === undefined) return current;
  if (rev === null) {
    if (!Object.hasOwn(current, flowId)) return current;
    const next = { ...current };
    delete next[flowId];
    return next;
  }
  return { ...current, [flowId]: rev };
}

export const useFlowGraphStore: UseBoundStore<StoreApi<FlowGraphStoreState>> =
  create<FlowGraphStoreState>((zustandSet, get, api) => {
    let draftValidationSeq = 0;
    function rawSet(
      partial:
        | FlowGraphStoreState
        | Partial<FlowGraphStoreState>
        | ((
            state: FlowGraphStoreState,
          ) => FlowGraphStoreState | Partial<FlowGraphStoreState>),
      replace?: false,
    ): void;
    function rawSet(
      state:
        | FlowGraphStoreState
        | ((state: FlowGraphStoreState) => FlowGraphStoreState),
      replace: true,
    ): void;
    function rawSet(...args: FlowGraphSetStateArgs): void {
      if (args[1] === true) {
        const [nextOrFn] = args;
        zustandSet((state) => {
          const next =
            typeof nextOrFn === 'function' ? nextOrFn(state) : nextOrFn;
          return withValidationErrorCountFull(next);
        }, true);
        return;
      }
      const [partial] = args;
      zustandSet((state) => {
        const nextPatch =
          typeof partial === 'function' ? partial(state) : partial;
        return withValidationErrorCountPatch(state, nextPatch);
      });
    }
    api.setState = rawSet;
    const set = (
      partial: FlowGraphStoreState | Partial<FlowGraphStoreState> | ((state: FlowGraphStoreState) => FlowGraphStoreState | Partial<FlowGraphStoreState>),
    ): void => {
      rawSet((state) => {
        const nextPatch = typeof partial === 'function' ? partial(state) : partial;
        if (Object.is(nextPatch, state)) return state;
        const touchesGraph = 'nodes' in nextPatch || 'edges' in nextPatch || 'flowUiMeta' in nextPatch || 'flowId' in nextPatch;
        if (!touchesGraph || 'validationDiagnostics' in nextPatch) return nextPatch;
        draftValidationSeq += 1;
        const merged = buildFlowGraph({
          flowId: nextPatch.flowId ?? state.flowId, name: nextPatch.name ?? state.name, description: nextPatch.description ?? state.description,
          flowUiMeta: 'flowUiMeta' in nextPatch ? (nextPatch.flowUiMeta ?? null) : state.flowUiMeta,
          nodes: nextPatch.nodes ?? state.nodes, edges: nextPatch.edges ?? state.edges,
        });
        const precomputedBaseErrors = 'validationErrors' in nextPatch ? nextPatch.validationErrors : undefined;
        const validated = validateFlowAll(merged, state.validationContext ?? undefined, precomputedBaseErrors);
        return { ...nextPatch, validationErrors: validated.baseErrors, ...diagnosticsPatch(validated.findings) };
      });
    };
    return {
    flowId: initialFlow.id,
    name: initialFlow.name,
    description: initialFlow.description,
    flowUiMeta: cloneFlowUiMeta(initialFlow.ui_meta),
    nodes: [...initialFlow.nodes],
    edges: [...initialFlow.edges],
    selectedNodeId: null,
    validationErrors: initialValidation.baseErrors,
    ...initialDiagnostics,
    isValidatingDraft: false,
    validationContext: null,
    lastConnectionError: null,
    isDirty: false,
    loadedRevision: null,
    revisionsByFlowId: {},
    frameFoldsByFlowId: {},
    focusedFrameId: null,
    undoStack: [],
    redoStack: [],

    loadFlow(graph: FlowGraph, revision?: number | null): void {
      const nodes = [...graph.nodes];
      const edges = [...graph.edges];
      const flowUiMeta = cloneFlowUiMeta(graph.ui_meta);
      const nextRevisions = updateFlowRevisionMap(
        get().revisionsByFlowId,
        graph.id,
        revision,
      );
      set({
        flowId: graph.id,
        name: graph.name,
        description: graph.description,
        flowUiMeta,
        nodes,
        edges,
        selectedNodeId: null,
        lastConnectionError: null,
        isDirty: false,
        revisionsByFlowId: nextRevisions,
        loadedRevision: nextRevisions[graph.id] ?? null,
        focusedFrameId: null,
        undoStack: [],
        redoStack: [],
      });
    },

    setFlowRevision(flowId: FlowId, revision: number | null): void {
      set((state) => {
        const nextRevisions = updateFlowRevisionMap(state.revisionsByFlowId, flowId, revision);
        return { revisionsByFlowId: nextRevisions, loadedRevision: state.flowId === flowId ? (nextRevisions[flowId] ?? null) : state.loadedRevision };
      });
    },

    setMetadata(name: string, description: string): void {
      set({
        name,
        description,
        isDirty: true,
      });
    },

    setDefaultPins(pins: readonly FlowDefaultPinDef[] | null): void {
      get().setSessionDefaults({ default_pins: pins });
    },

    setDefaultResponder(agentId: AgentId | null): void {
      get().setSessionDefaults({ default_responder_agent_id: agentId });
    },

    setSessionDefaults(patch: FlowSessionDefaultsPatch): void {
      const state = get();
      const nextMeta = applySessionDefaults(state.flowUiMeta, patch);
      if (nextMeta === null) return;
      set({ flowUiMeta: nextMeta, isDirty: true, undoStack: [...state.undoStack.slice(-14), buildFlowGraph(state)], redoStack: [] });
    },

    setFlowRepeat(repeat: FlowRepeat | null): void {
      const state = get();
      const snapshot = buildFlowGraph(state);
      const base: FlowGraphUiMeta = cloneFlowUiMeta(state.flowUiMeta) ?? { turns: [], is_template: false, template_badge: null, rounds: null, active_round_id: null, engine_class: null, config_file_path: null };
      const { repeat: _old, ...rest } = base;
      const nextMeta: FlowGraphUiMeta = repeat === null || repeatSaysNothing(repeat)
        ? rest
        : { ...rest, repeat: { ...repeat, mode: { ...repeat.mode }, ...(repeat.rules != null ? { rules: repeat.rules.map((rule) => ({ ...rule })) } : {}) } };
      set({ flowUiMeta: nextMeta, isDirty: true, undoStack: [...state.undoStack.slice(-14), snapshot], redoStack: [] });
    },

    setFlowInterface(def: FlowInterfaceDef | null): void {
      const state = get();
      const snapshot = buildFlowGraph(state);
      const base: FlowGraphUiMeta = cloneFlowUiMeta(state.flowUiMeta) ?? { turns: [], is_template: false, template_badge: null, rounds: null, active_round_id: null, engine_class: null, config_file_path: null };
      const { interface: _old, ...rest } = base;
      const [takes, returns] = [def?.takes ?? [], def?.returns ?? []];
      const nextMeta: FlowGraphUiMeta = takes.length === 0 && returns.length === 0
        ? rest
        : { ...rest, interface: { takes: takes.map((t) => ({ ...t })), returns: returns.map((r) => ({ ...r })) } };
      set({ flowUiMeta: nextMeta, isDirty: true, undoStack: [...state.undoStack.slice(-14), snapshot], redoStack: [] });
    },

    addFlowTurn(title: string, description?: string): FlowTurnDef {
      const state = get();
      const existingTurns = state.flowUiMeta?.turns ?? [];
      let maxOrder = 0;
      for (const turn of existingTurns) {
        if (turn.order_index > maxOrder) {
          maxOrder = turn.order_index;
        }
      }
      const nextOrder = maxOrder + 1;
      const existingIds = new Set<string>(existingTurns.map((turn) => turn.id));
      let candidateId = `turn_${String(nextOrder)}`;
      let suffix = 2;
      while (existingIds.has(candidateId)) {
        candidateId = `turn_${String(nextOrder)}_${String(suffix)}`;
        suffix += 1;
      }
      const otherTitles = existingTurns.map((turn) => turn.title);
      let resolvedTitle = trimStepText(title);
      for (let n = nextOrder; stepNameRefusal(resolvedTitle, otherTitles) !== null; n += 1) {
        resolvedTitle = `${String(n)} Step ${String(n)}`;
      }
      const newTurn: FlowTurnDef = {
        id: candidateId,
        order_index: nextOrder,
        title: resolvedTitle,
        description: description?.trim() ?? '',
        output_name: deriveDefaultStepOutputName(resolvedTitle, nextOrder),
        output_kind: 'Text',
        conversation_turns: null,
      };
      const snapshot = buildFlowGraph(state);
      const nextMeta: FlowGraphUiMeta = {
        turns: [...existingTurns, newTurn],
        is_template: state.flowUiMeta?.is_template ?? false,
        template_badge: state.flowUiMeta?.template_badge ?? null,
        rounds: state.flowUiMeta?.rounds
          ? state.flowUiMeta.rounds.map((round) => ({
              ...round,
              turn_ids: [...round.turn_ids],
            }))
          : null,
        active_round_id: state.flowUiMeta?.active_round_id ?? null,
        engine_class: state.flowUiMeta?.engine_class ?? null,
        config_file_path: state.flowUiMeta?.config_file_path ?? null,
        ...extractGraphMetaExtras(state.flowUiMeta),
      };
      set({
        flowUiMeta: nextMeta,
        isDirty: true,
        undoStack: [...state.undoStack.slice(-14), snapshot],
        redoStack: [],
      });
      return newTurn;
    },

    renameFlowTurn(turnId: string, title: string): string | null {
      const state = get();
      const meta = state.flowUiMeta;
      const existingTurn = meta?.turns.find((turn) => turn.id === turnId);
      if (meta === null || existingTurn === undefined) {
        return null;
      }
      const others = meta.turns.filter((turn) => turn.id !== turnId).map((turn) => turn.title);
      const refusal = stepNameRefusal(title, others);
      const trimmedTitle = trimStepText(title);
      if (refusal !== null || existingTurn.title === trimmedTitle) {
        return refusal;
      }
      set({
        flowUiMeta: {
          ...meta,
          turns: meta.turns.map((turn) =>
            turn.id === turnId ? { ...turn, title: trimmedTitle } : turn,
          ),
        },
        isDirty: true,
        undoStack: [...state.undoStack.slice(-14), buildFlowGraph(state)],
        redoStack: [],
      });
      return null;
    },

    moveFlowTurn(turnId: string, toIndex: number): void {
      const state = get();
      const steps = orderedSteps(state.flowUiMeta?.turns ?? []);
      const from = steps.findIndex((turn) => turn.id === turnId);
      const [moving] = from >= 0 ? steps.splice(from, 1) : [];
      if (state.flowUiMeta === null || moving === undefined || !Number.isInteger(toIndex) || toIndex < 0 || toIndex > steps.length || toIndex === from) {
        return;
      }
      steps.splice(toIndex, 0, moving);
      set({
        flowUiMeta: {
          ...state.flowUiMeta,
          turns: steps.map((turn, i) => (turn.order_index === i + 1 ? turn : { ...turn, order_index: i + 1 })),
        },
        isDirty: true,
        undoStack: [...state.undoStack.slice(-14), buildFlowGraph(state)],
        redoStack: [],
      });
    },

    updateFlowStep(stepId: string, patch: FlowStepPatch): void {
      set((state) => {
        if (state.flowUiMeta === null) {
          return state;
        }
        const existing = state.flowUiMeta.turns.find(
          (turn) => turn.id === stepId,
        );
        if (existing === undefined) {
          return state;
        }

        const otherTitles = state.flowUiMeta.turns.filter((turn) => turn.id !== stepId).map((turn) => turn.title);
        const nextTitle =
          patch.title !== undefined && stepNameRefusal(patch.title, otherTitles) === null
            ? trimStepText(patch.title)
            : existing.title;
        const nextDescription =
          patch.description !== undefined
            ? patch.description.trim()
            : existing.description;
        const nextOutputName =
          patch.output_name !== undefined
            ? patch.output_name !== null && cleanOutputName(patch.output_name).length > 0
              ? cleanOutputName(patch.output_name)
              : null
            : (existing.output_name ?? null);
        const nextOutputKind =
          patch.output_kind !== undefined
            ? patch.output_kind
            : (existing.output_kind ?? null);
        const nextConversationTurns =
          patch.conversation_turns !== undefined
            ? clampConversationTurns(patch.conversation_turns)
            : (existing.conversation_turns ?? null);
        const nextOptional = patch.optional !== undefined ? (patch.optional === true ? true : null) : (existing.optional ?? null);
        const nextWait = patch.wait_for_me !== undefined ? (patch.wait_for_me === true ? true : null) : (existing.wait_for_me ?? null);
        const dropsOldWait = patch.gate === undefined && nextWait === null && existing.gate?.kind === 'pre_turn_wait_for_me' && patch.wait_for_me !== undefined;
        const nextInputs = patch.inputs !== undefined ? (patch.inputs !== null && patch.inputs.length > 0 ? [...patch.inputs] : null) : (existing.inputs ?? null);
        const nextGate =
          patch.gate !== undefined
            ? patch.gate !== null
              ? { ...patch.gate }
              : null
            : dropsOldWait ? null : (existing.gate ?? null);
        const nextStepMode =
          patch.step_mode !== undefined
            ? patch.step_mode
            : (existing.step_mode ?? null);
        const marks = patch.segment !== undefined || patch.after_cadence !== undefined;
        const nextSegment = patch.segment !== undefined ? (patch.segment === 'main' ? null : patch.segment) : (existing.segment ?? null);
        const askedCadence = patch.after_cadence !== undefined ? patch.after_cadence : (existing.after_cadence ?? null);
        const nextCadence = !marks ? (existing.after_cadence ?? null) : nextSegment === 'after' && askedCadence !== 'each_round' ? askedCadence : null;
        const nextAllowSubflow = patch.allow_subflow !== undefined ? (patch.allow_subflow === false ? false : null) : (existing.allow_subflow ?? null);

        if (
          nextSegment === (existing.segment ?? null) &&
          nextCadence === (existing.after_cadence ?? null) &&
          nextWait === (existing.wait_for_me ?? null) &&
          sameStepInputs(nextInputs, existing.inputs) &&
          nextTitle === existing.title &&
          nextDescription === existing.description &&
          nextOutputName === (existing.output_name ?? null) &&
          nextOutputKind === (existing.output_kind ?? null) &&
          nextOptional === (existing.optional ?? null) &&
          nextConversationTurns === (existing.conversation_turns ?? null) &&
          (patch.conversations_allowed === undefined ||
            patch.conversations_allowed === (existing.conversations_allowed ?? null)) &&
          sameStepGate(nextGate, existing.gate) &&
          nextStepMode === (existing.step_mode ?? null) &&
          (nextAllowSubflow === false) === (existing.allow_subflow === false) &&
          (patch.question_policy === undefined || patch.question_policy === (existing.question_policy ?? null))
        ) {
          return state;
        }

        const snapshot = buildFlowGraph(state);
        const editedMeta: FlowGraphUiMeta = {
          ...state.flowUiMeta,
          turns: state.flowUiMeta.turns.map((turn) =>
            turn.id === stepId
              ? withStepQuestionPolicy({
                  ...turn,
                  title: nextTitle,
                  description: nextDescription,
                  output_name: nextOutputName,
                  output_kind: nextOutputKind,
                  ...(patch.optional !== undefined ? { optional: nextOptional } : {}),
                  conversation_turns: nextConversationTurns,
                  ...(patch.conversations_allowed !== undefined
                    ? { conversations_allowed: patch.conversations_allowed }
                    : {}),
                  ...(patch.gate !== undefined || dropsOldWait ? { gate: nextGate } : {}),
                  ...(patch.wait_for_me !== undefined ? { wait_for_me: nextWait } : {}),
                  ...(patch.inputs !== undefined ? { inputs: nextInputs } : {}),
                  ...(patch.step_mode !== undefined
                    ? { step_mode: nextStepMode }
                    : {}),
                  ...(marks ? { segment: nextSegment, after_cadence: nextCadence } : {}),
                  ...(patch.allow_subflow !== undefined ? { allow_subflow: nextAllowSubflow } : {}),
                }, patch.question_policy)
              : turn,
          ),
        };
        // A step marked before or after moves in the same undo entry.
        const placed = marks && nextSegment !== null ? placeMarkedStep(editedMeta.turns, stepId) : null;
        const nextMeta: FlowGraphUiMeta = placed === null ? editedMeta : { ...editedMeta, turns: placed };
        const candidateGraph = buildFlowGraph({
          flowId: state.flowId,
          name: state.name,
          description: state.description,
          flowUiMeta: nextMeta,
          nodes: state.nodes,
          edges: state.edges,
        });
        const cleanedGraph = stripInvalidStopsYolo(candidateGraph);
        return {
          flowUiMeta: nextMeta,
          ...(cleanedGraph !== candidateGraph
            ? {
                nodes: [...cleanedGraph.nodes],
              }
            : {}),
          isDirty: true,
          undoStack: [...state.undoStack.slice(-14), snapshot],
          redoStack: [],
        };
      });
    },

    updateTalkLine(fromNode: NodeId, toNode: NodeId, patch: TalkLinePatch): void {
      set((state) => {
        if (state.flowUiMeta === null || fromNode === toNode) {
          return state;
        }
        const lines = state.flowUiMeta.talk_lines ?? [];
        const existing = findTalkLineBetween(lines, fromNode, toNode);
        const base: FlowTalkLineDef = existing ?? {
          id: `talk_${fromNode}_${toNode}`,
          from_node: fromNode,
          to_node: toNode,
        };
        const next = applyTalkLinePatch(base, patch);
        const snapshot = buildFlowGraph(state);
        return {
          flowUiMeta: {
            ...state.flowUiMeta,
            talk_lines: existing !== undefined
              ? lines.map((line) => (line === existing ? next : line))
              : [...lines, next],
          },
          isDirty: true,
          undoStack: [...state.undoStack.slice(-14), snapshot],
          redoStack: [],
        };
      });
    },

    removeTalkLine(lineId: string): void {
      set((state) => {
        const lines = state.flowUiMeta?.talk_lines ?? [];
        if (state.flowUiMeta === null || !lines.some((line) => line.id === lineId)) {
          return state;
        }
        const kept = lines.filter((line) => line.id !== lineId);
        return {
          flowUiMeta: { ...state.flowUiMeta, talk_lines: kept.length > 0 ? kept : null },
          isDirty: true,
          undoStack: [...state.undoStack.slice(-14), buildFlowGraph(state)],
          redoStack: [],
        };
      });
    },

    removeFlowTurn(turnId: string): void {
      set((state) => {
        const hadTurn =
          state.flowUiMeta?.turns.some((turn) => turn.id === turnId) ?? false;
        const members = state.nodes.filter((node) => nodeInStep(node, turnId));
        if (!hadTurn && members.length === 0) {
          return state;
        }
        // A node goes with the step unless another step holds it too; then it only leaves this one.
        const elsewhere = (node: FlowNode): boolean =>
          [node.ui_meta?.turn_id, ...(node.ui_meta?.turn_tasks ?? []).map((task) => task.turn_id)].some((id) => id != null && id !== turnId);
        const gone = new Set(members.filter((node) => !elsewhere(node) && !('Start' in node.kind) && !('End' in node.kind)).map((node) => node.id));
        const nextNodes = state.nodes.filter((node) => !gone.has(node.id)).map((node) => (!nodeInStep(node, turnId) ? node : {
          ...node,
          ui_meta: {
            ...node.ui_meta,
            turn_id: node.ui_meta?.turn_id === turnId ? null : (node.ui_meta?.turn_id ?? null),
            turn_tasks: node.ui_meta?.turn_tasks?.filter((task) => task.turn_id !== turnId) ?? null,
          },
        }));
        const nextEdges = state.edges.filter((edge) => !gone.has(edge.source_node) && !gone.has(edge.target_node));
        const keepInputs = (turn: FlowTurnDef): FlowTurnDef => {
          const kept = turn.inputs?.filter((input) => !gone.has(input.source));
          return kept === undefined || kept.length === turn.inputs?.length ? turn : { ...turn, inputs: kept.length > 0 ? kept : null };
        };

        const nextMeta: FlowGraphUiMeta | null =
          state.flowUiMeta !== null
            ? {
                ...state.flowUiMeta,
                turns: state.flowUiMeta.turns.filter((turn) => turn.id !== turnId).map(keepInputs),
                ...(state.flowUiMeta.talk_lines != null
                  ? { talk_lines: state.flowUiMeta.talk_lines.filter((t) => t.turn_id !== turnId && !gone.has(t.from_node) && !gone.has(t.to_node)) }
                  : {}),
                rounds:
                  state.flowUiMeta.rounds !== undefined &&
                  state.flowUiMeta.rounds !== null
                    ? state.flowUiMeta.rounds.map((round) => ({
                        ...round,
                        turn_ids: round.turn_ids.filter((id) => id !== turnId),
                      }))
                    : null,
              }
            : null;

        const cleanedGraph = stripInvalidStopsYolo(
          buildFlowGraph({
            flowId: state.flowId,
            name: state.name,
            description: state.description,
            flowUiMeta: nextMeta,
            nodes: nextNodes,
            edges: nextEdges,
          }),
        );
        return {
          flowUiMeta: nextMeta,
          nodes: [...cleanedGraph.nodes],
          edges: nextEdges,
          ...(state.selectedNodeId !== null && gone.has(state.selectedNodeId) ? { selectedNodeId: null } : {}),
          isDirty: true,
          undoStack: [...state.undoStack.slice(-14), buildFlowGraph(state)],
          redoStack: [],
        };
      });
    },

    assignNodeToTurn(nodeId: NodeId, turnId: string | null): void {
      set((state) => {
        const target = state.nodes.find((node) => node.id === nodeId);
        if (
          target === undefined ||
          'Start' in target.kind ||
          'End' in target.kind
        ) {
          return state;
        }
        const currentTurnId = target.ui_meta?.turn_id ?? null;
        if (currentTurnId === turnId) {
          return state;
        }
        const nextNodes = state.nodes.map((node) => {
          if (node.id !== nodeId) {
            return node;
          }
          const nextUiMeta =
            node.ui_meta !== undefined && node.ui_meta !== null
              ? {
                  ...node.ui_meta,
                  turn_id: turnId,
                }
              : {
                  turn_id: turnId,
                  input_media_kind: null,
                  loop_member_ids: null,
                };
          return {
            ...node,
            ui_meta: nextUiMeta,
          };
        });
        const nextGraph = stripInvalidStopsYolo(
          buildFlowGraph({
            flowId: state.flowId,
            name: state.name,
            description: state.description,
            flowUiMeta: state.flowUiMeta,
            nodes: nextNodes,
            edges: state.edges,
          }),
        );
        return {
          nodes: [...nextGraph.nodes],
          isDirty: true,
        };
      });
    },

    moveTurnNodes(turnId: string, dx: number, dy: number): void {
      const snappedDx = snapToGrid(dx);
      const snappedDy = snapToGrid(dy);
      if (snappedDx === 0 && snappedDy === 0) {
        return;
      }
      rawSet((state) => {
        const directMembers = state.nodes.filter(
          (node) => node.ui_meta?.turn_id === turnId,
        );
        if (directMembers.length === 0) {
          return state;
        }

        const loopGroups = detectLoopExecutionGroups(state.nodes, state.edges);
        const loopGroupById = new Map(
          loopGroups.map((group) => [group.loopNodeId, group] as const),
        );

        const affectedIds = new Set<NodeId>();
        for (const node of directMembers) {
          affectedIds.add(node.id);
          if ('LoopController' in node.kind) {
            const group = loopGroupById.get(node.id);
            if (group !== undefined) {
              for (const memberId of group.memberNodeIds) {
                affectedIds.add(memberId);
              }
            }
          }
        }

        const nextNodes = state.nodes.map((node) => {
          if (!affectedIds.has(node.id)) {
            return node;
          }
          return {
            ...node,
            position: {
              x: snapToGrid(node.position.x + snappedDx),
              y: snapToGrid(node.position.y + snappedDy),
            },
          };
        });

        return {
          nodes: nextNodes,
          isDirty: true,
        };
      });
    },

    autoLayoutGraph(): void {
      set((state) => {
        const currentGraph = buildFlowGraph(state);
        const laidOut = turnRoundFlowEngine.autoLayoutFlowGraph(currentGraph);
        return {
          nodes: [...laidOut.nodes],
          isDirty: true,
        };
      });
    },

    addFlowRound(title?: string, turnIds?: readonly string[]): FlowRoundDef {
      const state = get();
      const existingTurns = state.flowUiMeta?.turns ?? [];
      const existingRounds = state.flowUiMeta?.rounds ?? [];
      let maxOrder = 0;
      for (const round of existingRounds) {
        if (round.order_index > maxOrder) {
          maxOrder = round.order_index;
        }
      }
      const nextOrder = maxOrder + 1;
      const existingIds = new Set<string>(
        existingRounds.map((round) => round.id),
      );
      let candidateId = `round_${String(nextOrder)}`;
      let suffix = 2;
      while (existingIds.has(candidateId)) {
        candidateId = `round_${String(nextOrder)}_${String(suffix)}`;
        suffix += 1;
      }
      const trimmedTitle = title?.trim() ?? '';
      const resolvedTurnIds =
        turnIds !== undefined && turnIds.length > 0
          ? resolveSortedValidTurnIds(existingTurns, turnIds)
          : [];
      const newRound: FlowRoundDef = {
        id: candidateId,
        order_index: nextOrder,
        short_label: `R${String(nextOrder)}`,
        title:
          trimmedTitle.length > 0
            ? trimmedTitle
            : `Round ${String(nextOrder)}`,
        turn_ids: resolvedTurnIds,
        auto_advance: true,
      };
      const baseMeta = cloneFlowUiMeta(state.flowUiMeta) ?? {
        turns: [],
        is_template: false,
        template_badge: null,
        rounds: [],
        active_round_id: null,
        engine_class: turnRoundFlowEngine.className,
        config_file_path: null,
      };
      const nextMeta: FlowGraphUiMeta = {
        ...baseMeta,
        rounds: [...existingRounds, newRound],
        active_round_id: newRound.id,
      };
      set({
        flowUiMeta: nextMeta,
        isDirty: true,
      });
      return newRound;
    },

    updateFlowRound(roundId: string, patch: FlowRoundPatch): void {
      set((state) => {
        if (state.flowUiMeta === null) {
          return state;
        }
        const existingRounds = state.flowUiMeta.rounds ?? [];
        const target = existingRounds.find((round) => round.id === roundId);
        if (target === undefined) {
          return state;
        }

        const nextTitle =
          patch.title !== undefined && patch.title.trim().length > 0
            ? patch.title.trim()
            : target.title;
        const nextShortLabel =
          patch.short_label !== undefined &&
          patch.short_label.trim().length > 0
            ? patch.short_label.trim()
            : target.short_label;
        const nextTurnIds =
          patch.turn_ids !== undefined
            ? resolveSortedValidTurnIds(state.flowUiMeta.turns, patch.turn_ids)
            : [...target.turn_ids];
        const nextAutoAdvance =
          patch.auto_advance !== undefined
            ? patch.auto_advance
            : target.auto_advance;

        const turnIdsUnchanged =
          nextTurnIds.length === target.turn_ids.length &&
          nextTurnIds.every((id, idx) => id === target.turn_ids[idx]);
        if (
          nextTitle === target.title &&
          nextShortLabel === target.short_label &&
          nextAutoAdvance === target.auto_advance &&
          turnIdsUnchanged
        ) {
          return state;
        }

        const nextRounds = existingRounds.map((round) =>
          round.id === roundId
            ? {
                ...round,
                title: nextTitle,
                short_label: nextShortLabel,
                turn_ids: nextTurnIds,
                auto_advance: nextAutoAdvance,
              }
            : round,
        );

        return {
          flowUiMeta: {
            ...state.flowUiMeta,
            rounds: nextRounds,
          },
          isDirty: true,
        };
      });
    },

    removeFlowRound(roundId: string): void {
      set((state) => {
        const existingRounds = state.flowUiMeta?.rounds ?? [];
        const hadRound = existingRounds.some((round) => round.id === roundId);
        let nodesChanged = false;
        const nextNodes = state.nodes.map((node) => {
          if (node.ui_meta?.round_id === roundId) {
            nodesChanged = true;
            return {
              ...node,
              ui_meta: {
                ...node.ui_meta,
                round_id: null,
              },
            };
          }
          return node;
        });

        if (!hadRound && !nodesChanged) {
          return state;
        }

        const remainingRounds = existingRounds.filter(
          (round) => round.id !== roundId,
        );
        const nextActiveRoundId =
          state.flowUiMeta?.active_round_id === roundId
            ? (remainingRounds[remainingRounds.length - 1]?.id ?? null)
            : (state.flowUiMeta?.active_round_id ?? null);

        const nextMeta: FlowGraphUiMeta | null =
          state.flowUiMeta !== null
            ? {
                ...state.flowUiMeta,
                rounds: remainingRounds,
                active_round_id: nextActiveRoundId,
              }
            : null;

        return {
          flowUiMeta: nextMeta,
          nodes: nodesChanged ? nextNodes : state.nodes,
          isDirty: true,
        };
      });
    },

    setActiveFlowRound(roundId: string | null): void {
      set((state) => {
        const currentActive = state.flowUiMeta?.active_round_id ?? null;
        if (currentActive === roundId && state.flowUiMeta !== null) {
          return state;
        }
        const baseMeta = cloneFlowUiMeta(state.flowUiMeta) ?? {
          turns: [],
          is_template: false,
          template_badge: null,
          rounds: [],
          active_round_id: null,
          engine_class: turnRoundFlowEngine.className,
          config_file_path: null,
        };
        return {
          flowUiMeta: {
            ...baseMeta,
            active_round_id: roundId,
          },
          isDirty: true,
        };
      });
    },

    ensureStartAndEndNodes(): void {
      set((state) => {
        const currentGraph = buildFlowGraph(state);
        const updatedGraph =
          turnRoundFlowEngine.ensureStartAndEndNodes(currentGraph);
        if (updatedGraph === currentGraph) {
          return state;
        }
        return {
          nodes: updatedGraph.nodes,
          isDirty: true,
        };
      });
    },

    addAgentProfileNode(
      agent: AgentProfile,
      position: NodePosition,
      turnId?: string | null,
    ): FlowNode {
      const state = get();
      const newNode = buildAgentProfileNode(
        state.nodes,
        agent,
        position,
        turnId ?? null,
        state.flowUiMeta?.active_round_id ?? null,
      );

      // The first node of a step takes, by default, the output of the step before.
      const steps = orderedSteps(state.flowUiMeta?.turns ?? []);
      const at = steps.findIndex((turn) => turn.id === turnId);
      const before = at > 0 && turnId != null && !state.nodes.some((node) => nodeInStep(node, turnId)) ? steps[at - 1] : undefined;
      const sources = before === undefined ? [] : stepLastNodes(state, before.id, isFlowNodeDisabled)
        .filter((node) => node.outputs.some((port) => port.id === CANONICAL_PORTS.HARNESS_OUT_TEXT));
      let nextEdges: FlowEdge[] = [...state.edges];
      if (sources.length > 0) {
        const existingEdgeIds = new Set<string>(nextEdges.map((edge) => edge.id));
        for (const source of sources) {
          const params: ConnectEdgeParams = {
            sourceNode: source.id,
            sourcePort: CANONICAL_PORTS.HARNESS_OUT_TEXT,
            targetNode: newNode.id,
            targetPort: CANONICAL_PORTS.HARNESS_IN_PROMPT,
            kind: 'Forward',
          };
          const id = generateEdgeIdWithSet(existingEdgeIds, params);
          nextEdges.push({
            id,
            source_node: source.id,
            source_port: params.sourcePort,
            target_node: newNode.id,
            target_port: params.targetPort,
            kind: 'Forward',
            interaction: 'OutputHandoff',
          });
        }
      }

      const nextNodes = [...state.nodes, newNode];
      set({
        nodes: nextNodes,
        ...(sources.length > 0 ? { edges: nextEdges } : {}),
        selectedNodeId: newNode.id,
        isDirty: true,
      });
      return newNode;
    },

    quickConnectNewAgent(
      sourceNodeId: NodeId,
      agent?: AgentProfile,
    ): FlowNode | null {
      const state = get();
      const sourceNode = state.nodes.find((node) => node.id === sourceNodeId);
      if (sourceNode === undefined || 'End' in sourceNode.kind) {
        return null;
      }

      let sourcePort: PortId;
      let targetPort: PortId;
      if ('Start' in sourceNode.kind) {
        sourcePort = CANONICAL_PORTS.START_OUT;
        targetPort = CANONICAL_PORTS.HARNESS_IN_FEEDBACK;
      } else if ('Input' in sourceNode.kind) {
        const outPort = sourceNode.outputs[0];
        sourcePort = outPort?.id ?? CANONICAL_PORTS.INPUT_OUT;
        if (outPort?.data_type === 'Workspace') {
          targetPort = CANONICAL_PORTS.HARNESS_IN_WORKSPACE;
        } else if (outPort?.data_type === 'Asset') {
          targetPort = CANONICAL_PORTS.HARNESS_IN_ASSET;
        } else {
          targetPort = CANONICAL_PORTS.HARNESS_IN_PROMPT;
        }
      } else if ('LoopController' in sourceNode.kind) {
        sourcePort = CANONICAL_PORTS.LOOP_EXIT;
        targetPort = CANONICAL_PORTS.HARNESS_IN_FEEDBACK;
      } else if ('Agent' in sourceNode.kind || 'Code' in sourceNode.kind || 'Harness' in sourceNode.kind || 'SubFlow' in sourceNode.kind) {
        sourcePort = CANONICAL_PORTS.HARNESS_OUT_TEXT;
        targetPort = CANONICAL_PORTS.HARNESS_IN_PROMPT;
      } else if ('Router' in sourceNode.kind) {
        sourcePort = sourceNode.outputs[0]?.id ?? CANONICAL_PORTS.ROUTER_OUT;
        targetPort = CANONICAL_PORTS.HARNESS_IN_PROMPT;
      } else {
        return sourceNode.kind satisfies never;
      }

      const targetX = snapToGrid(sourceNode.position.x + 380);
      let targetY = snapToGrid(sourceNode.position.y);
      const isOccupied = (x: number, y: number): boolean =>
        state.nodes.some(
          (node) =>
            Math.abs(node.position.x - x) < 120 &&
            Math.abs(node.position.y - y) < 120,
        );
      let guard = 0;
      while (isOccupied(targetX, targetY) && guard < 32) {
        targetY = snapToGrid(targetY + 260);
        guard += 1;
      }

      const turnId =
        sourceNode.ui_meta?.turn_id ?? state.flowUiMeta?.turns[0]?.id ?? null;
      const roundId =
        sourceNode.ui_meta?.round_id ??
        state.flowUiMeta?.active_round_id ??
        null;

      const newNode =
        agent !== undefined
          ? buildAgentProfileNode(
              state.nodes,
              agent,
              { x: targetX, y: targetY },
              turnId,
              roundId,
            )
          : buildDefaultQuickConnectAgentNode(
              state.nodes,
              { x: targetX, y: targetY },
              turnId,
              roundId,
            );

      const edgeParams: ConnectEdgeParams = {
        sourceNode: sourceNode.id,
        sourcePort,
        targetNode: newNode.id,
        targetPort,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      };
      const newEdge: FlowEdge = {
        id: generateEdgeId(state.edges, edgeParams),
        source_node: edgeParams.sourceNode,
        source_port: edgeParams.sourcePort,
        target_node: edgeParams.targetNode,
        target_port: edgeParams.targetPort,
        kind: edgeParams.kind,
        interaction: 'OutputHandoff',
      };

      const nextNodes = [...state.nodes, newNode];
      const nextEdges = [...state.edges, newEdge];
      set({
        nodes: nextNodes,
        edges: nextEdges,
        selectedNodeId: newNode.id,
        lastConnectionError: null,
        isDirty: true,
      });
      return newNode;
    },

    addNode(node: FlowNode): void {
      set((state) => {
        const nextGraph = stripInvalidStopsYolo(
          buildFlowGraph({
            flowId: state.flowId,
            name: state.name,
            description: state.description,
            flowUiMeta: state.flowUiMeta,
            nodes: [...state.nodes, node],
            edges: state.edges,
          }),
        );
        return {
          nodes: [...nextGraph.nodes],
          isDirty: true,
        };
      });
    },

    addSubFlowNode(flow: { readonly flow_id: FlowId; readonly name: string }, position: NodePosition, turnId?: StepId | null): FlowNode {
      const state = get();
      const kind: NodeKind = { SubFlow: { flow_id: flow.flow_id, output_kind: 'Any' } };
      const ports = createDefaultPortsForKind(kind);
      const node: FlowNode = {
        id: generateUniqueNodeId(state.nodes, 'flow-step'),
        label: trimStepText(flow.name) || flow.flow_id,
        position: { x: snapToGrid(position.x), y: snapToGrid(position.y) },
        kind,
        inputs: ports.inputs,
        outputs: ports.outputs,
        ui_meta: { turn_id: turnId ?? null, round_id: state.flowUiMeta?.active_round_id ?? null, parent_loop_id: null },
      };
      set(commitNodeGraphMutation(state, [...state.nodes, node], buildFlowGraph(state), node.id));
      return node;
    },

    updateSubFlowNode(nodeId: NodeId, patch: SubFlowNodePatch): void {
      set((state) => {
        const target = state.nodes.find((node) => node.id === nodeId);
        if (target === undefined || !('SubFlow' in target.kind)) return state;
        const { label, ...fields } = patch;
        const own = target.kind.SubFlow;
        const otherFlow = fields.flow_id !== undefined && fields.flow_id !== own.flow_id && fields.pinned_version === undefined;
        const next: FlowNode = {
          ...target,
          label: label ?? target.label,
          kind: { SubFlow: { ...own, ...fields, ...(otherFlow ? { pinned_version: null } : {}) } },
        };
        if (JSON.stringify(next) === JSON.stringify(target)) return state;
        return commitNodeGraphMutation(state, state.nodes.map((node) => (node.id === nodeId ? next : node)), buildFlowGraph(state));
      });
    },

    updateNode(updated: FlowNode): void {
      set((state) => {
        const exists = state.nodes.some((node) => node.id === updated.id);
        if (!exists) {
          return state;
        }
        const nextNodes = state.nodes.map((node) =>
          node.id === updated.id ? updated : node,
        );
        const nextGraph = stripInvalidStopsYolo(
          buildFlowGraph({
            flowId: state.flowId,
            name: state.name,
            description: state.description,
            flowUiMeta: state.flowUiMeta,
            nodes: nextNodes,
            edges: state.edges,
          }),
        );
        return {
          nodes: [...nextGraph.nodes],
          isDirty: true,
        };
      });
    },

    setNodeEnabled(nodeId: NodeId, enabled: boolean): void {
      set((state) => {
        const target = state.nodes.find((node) => node.id === nodeId);
        if (
          target === undefined ||
          'Start' in target.kind ||
          'End' in target.kind
        ) {
          return state;
        }
        const alreadySame =
          target.ui_meta?.enabled === enabled &&
          (target.ui_meta?.override_patch?.enabled === undefined ||
            target.ui_meta?.override_patch?.enabled === null ||
            target.ui_meta.override_patch.enabled === enabled) &&
          (!('Agent' in target.kind) ||
            target.kind.Agent.overrides?.enabled === undefined ||
            target.kind.Agent.overrides?.enabled === null ||
            target.kind.Agent.overrides.enabled === enabled);
        if (alreadySame) {
          return state;
        }
        const snapshot = buildFlowGraph(state);
        const nextNodes = state.nodes.map((node) => {
          if (node.id !== nodeId) {
            return node;
          }
          const nextOverridePatch =
            node.ui_meta?.override_patch !== undefined &&
            node.ui_meta.override_patch !== null &&
            node.ui_meta.override_patch.enabled !== undefined &&
            node.ui_meta.override_patch.enabled !== null
              ? { ...node.ui_meta.override_patch, enabled }
              : node.ui_meta?.override_patch;
          const nextUiMeta = {
            ...(node.ui_meta ?? {}),
            enabled,
            ...(nextOverridePatch !== undefined
              ? { override_patch: nextOverridePatch }
              : {}),
          };
          const nextKind =
            'Agent' in node.kind &&
            node.kind.Agent.overrides !== undefined &&
            node.kind.Agent.overrides !== null &&
            node.kind.Agent.overrides.enabled !== undefined &&
            node.kind.Agent.overrides.enabled !== null
              ? {
                  Agent: {
                    ...node.kind.Agent,
                    overrides: { ...node.kind.Agent.overrides, enabled },
                  },
                }
              : node.kind;
          return {
            ...node,
            kind: nextKind,
            ui_meta: nextUiMeta,
          };
        });
        return {
          nodes: nextNodes,
          isDirty: true,
          undoStack: [...state.undoStack.slice(-14), snapshot],
          redoStack: [],
        };
      });
    },

    setNodeStopsYolo(nodeId: NodeId, stops: boolean): void {
      set((state) => {
        const target = state.nodes.find((node) => node.id === nodeId);
        if (target === undefined || !('Agent' in target.kind)) {
          return state;
        }
        const snapshot = buildFlowGraph(state);
        if (!mayCarryStopsYolo(snapshot, target)) {
          return state;
        }
        if (target.ui_meta?.stops_yolo === stops) {
          return state;
        }
        const nextNodes = state.nodes.map((node) =>
          node.id === nodeId
            ? {
                ...node,
                ui_meta: {
                  ...(node.ui_meta ?? {}),
                  stops_yolo: stops,
                },
              }
            : node,
        );
        return commitNodeGraphMutation(state, nextNodes, snapshot);
      });
    },

    updateNodePosition(nodeId: NodeId, position: NodePosition): void {
      rawSet((state) => {
        const idx = state.nodes.findIndex((node) => node.id === nodeId);
        const target = idx >= 0 ? state.nodes[idx] : undefined;
        if (
          target === undefined ||
          (target.position.x === position.x && target.position.y === position.y)
        ) {
          return state;
        }
        const nextNodes = state.nodes.slice();
        nextNodes[idx] = {
          ...target,
          position: { x: position.x, y: position.y },
        };
        return {
          nodes: nextNodes,
          isDirty: true,
        };
      });
    },

    updateNodePositions(updates: readonly NodePositionUpdate[]): void {
      if (updates.length === 0) {
        return;
      }
      rawSet((state) => {
        const updatesById = new Map<NodeId, NodePosition>();
        for (const update of updates) {
          updatesById.set(update.nodeId, {
            x: update.position.x,
            y: update.position.y,
          });
        }

        let changed = false;
        const nextNodes = state.nodes.map((node) => {
          const nextPosition = updatesById.get(node.id);
          if (
            nextPosition === undefined ||
            (node.position.x === nextPosition.x &&
              node.position.y === nextPosition.y)
          ) {
            return node;
          }
          changed = true;
          return {
            ...node,
            position: nextPosition,
          };
        });

        if (!changed) {
          return state;
        }

        return {
          nodes: nextNodes,
          isDirty: true,
        };
      });
    },

    duplicateNode(nodeId: NodeId): FlowNode | null {
      const state = get();
      const source = state.nodes.find((node) => node.id === nodeId);
      if (
        source === undefined ||
        'Start' in source.kind ||
        'End' in source.kind
      ) {
        return null;
      }
      const nextId = generateUniqueNodeId(state.nodes, `${source.id}-copy`);
      const candX = snapToGrid(source.position.x);
      let candY = snapToGrid(source.position.y + 140);
      let dupGuard = 0;
      while (
        dupGuard < 24 &&
        state.nodes.some(
          (node) =>
            Math.abs(node.position.x - candX) < 220 &&
            Math.abs(node.position.y - candY) < 120,
        )
      ) {
        candY = snapToGrid(candY + 140);
        dupGuard += 1;
      }
      const clonedNode: FlowNode = {
        id: nextId,
        label: `${source.label} (Copy)`,
        position: {
          x: candX,
          y: candY,
        },
        kind: structuredClone(source.kind),
        inputs: structuredClone(source.inputs),
        outputs: structuredClone(source.outputs),
        ...(source.ui_meta !== undefined
          ? {
              ui_meta: {
                ...structuredClone(source.ui_meta),
                loop_member_ids: null,
              },
            }
          : {}),
      };
      const snapshot = buildFlowGraph(state);
      const nextNodes = [...state.nodes, clonedNode];
      set(commitNodeGraphMutation(state, nextNodes, snapshot, nextId));
      return clonedNode;
    },

    removeNode(nodeId: NodeId): void {
      set((state) => {
        const target = state.nodes.find((node) => node.id === nodeId);
        if (
          target === undefined ||
          'Start' in target.kind ||
          'End' in target.kind
        ) {
          return state;
        }
        const nextNodes = state.nodes.filter((node) => node.id !== nodeId);
        if (nextNodes.length === state.nodes.length) {
          return state;
        }
        const snapshot = buildFlowGraph(state);
        const nextEdges = state.edges.filter(
          (edge) => edge.source_node !== nodeId && edge.target_node !== nodeId,
        );
        const nextGraph = stripInvalidStopsYolo(
          buildFlowGraph({
            flowId: state.flowId,
            name: state.name,
            description: state.description,
            flowUiMeta: state.flowUiMeta,
            nodes: nextNodes,
            edges: nextEdges,
          }),
        );
        return {
          nodes: [...nextGraph.nodes],
          edges: nextEdges,
          selectedNodeId:
            state.selectedNodeId === nodeId ? null : state.selectedNodeId,
          isDirty: true,
          undoStack: [...state.undoStack.slice(-14), snapshot],
          redoStack: [],
        };
      });
    },

    removeNodes(nodeIds: readonly NodeId[]): number {
      if (nodeIds.length === 0) {
        return 0;
      }
      const state = get();
      const nodeById = new Map<NodeId, FlowNode>();
      for (const node of state.nodes) {
        nodeById.set(node.id, node);
      }
      const targetIds = new Set<NodeId>();
      for (const id of nodeIds) {
        const node = nodeById.get(id);
        if (
          node !== undefined &&
          !('Start' in node.kind) &&
          !('End' in node.kind)
        ) {
          targetIds.add(id);
        }
      }
      if (targetIds.size === 0) {
        return 0;
      }
      const snapshot = buildFlowGraph(state);
      const nextNodes = state.nodes.filter((node) => !targetIds.has(node.id));
      const nextEdges = state.edges.filter(
        (edge) =>
          !targetIds.has(edge.source_node) && !targetIds.has(edge.target_node),
      );
      const nextGraph = stripInvalidStopsYolo(
        buildFlowGraph({
          flowId: state.flowId,
          name: state.name,
          description: state.description,
          flowUiMeta: state.flowUiMeta,
          nodes: nextNodes,
          edges: nextEdges,
        }),
      );
      set({
        nodes: [...nextGraph.nodes],
        edges: nextEdges,
        selectedNodeId:
          state.selectedNodeId !== null && targetIds.has(state.selectedNodeId)
            ? null
            : state.selectedNodeId,
        isDirty: true,
        undoStack: [...state.undoStack.slice(-14), snapshot],
        redoStack: [],
      });
      return targetIds.size;
    },

    undoGraphMutation(): boolean {
      const state = get();
      const previous = state.undoStack[state.undoStack.length - 1];
      if (previous === undefined) return false;
      set(restoreHistorySnapshot(previous, state.undoStack.slice(0, -1), [...state.redoStack.slice(-14), buildFlowGraph(state)]));
      return true;
    },

    redoGraphMutation(): boolean {
      const state = get();
      const next = state.redoStack[state.redoStack.length - 1];
      if (next === undefined) return false;
      set(restoreHistorySnapshot(next, [...state.undoStack.slice(-14), buildFlowGraph(state)], state.redoStack.slice(0, -1)));
      return true;
    },

    moveNodeInstanceToTurn(
      nodeId: NodeId,
      targetTurnId: StepId | null,
      sourceTurnId?: StepId | null,
      position?: NodePosition,
    ): void {
      set((state) => {
        const target = state.nodes.find((n) => n.id === nodeId);
        if (target === undefined || 'Start' in target.kind || 'End' in target.kind) return state;

        const currentTurnId = target.ui_meta?.turn_id ?? null;
        const srcTurnId = sourceTurnId !== undefined ? sourceTurnId : currentTurnId;
        const existingTasks = target.ui_meta?.turn_tasks ?? [];
        const snappedPos = position !== undefined ? { x: snapToGrid(position.x), y: snapToGrid(position.y) } : undefined;

        let nextPrimaryTurnId: StepId | null = currentTurnId;
        let nextTurnTasks: FlowNodeTurnTask[] | null = existingTasks.length > 0 ? existingTasks.map((t) => ({ ...t })) : null;
        let nextPosition = target.position;
        let movedPrimary = false;

        if (existingTasks.length === 0) {
          if (currentTurnId === targetTurnId && snappedPos === undefined) return state;
          nextPrimaryTurnId = targetTurnId;
          movedPrimary = currentTurnId !== targetTurnId;
          if (snappedPos !== undefined) nextPosition = snappedPos;
        } else if (targetTurnId === null) {
          const filtered = srcTurnId !== null ? existingTasks.filter((t) => t.turn_id !== srcTurnId).map((t) => ({ ...t })) : [];
          nextTurnTasks = filtered.length > 0 ? filtered : null;
          if (srcTurnId === null || currentTurnId === srcTurnId) {
            nextPrimaryTurnId = filtered[0]?.turn_id ?? null;
            movedPrimary = currentTurnId !== nextPrimaryTurnId;
          }
        } else if (srcTurnId !== null && existingTasks.some((t) => t.turn_id === srcTurnId)) {
          const deduped: FlowNodeTurnTask[] = [];
          const seen = new Set<StepId>();
          for (const task of existingTasks) {
            if (task.turn_id === srcTurnId) {
              if (!seen.has(targetTurnId)) {
                seen.add(targetTurnId);
                deduped.push({
                  ...task,
                  turn_id: targetTurnId,
                  position: snappedPos ?? task.position ?? null,
                  parent_loop_id: targetTurnId === srcTurnId ? (task.parent_loop_id ?? null) : null,
                });
              }
            } else if (!seen.has(task.turn_id)) {
              seen.add(task.turn_id);
              deduped.push({ ...task });
            }
          }
          nextTurnTasks = deduped;
          if (currentTurnId === srcTurnId) {
            nextPrimaryTurnId = targetTurnId;
            movedPrimary = currentTurnId !== targetTurnId;
            if (snappedPos !== undefined) nextPosition = snappedPos;
          }
        } else {
          nextPrimaryTurnId = targetTurnId;
          movedPrimary = currentTurnId !== targetTurnId;
          if (snappedPos !== undefined) nextPosition = snappedPos;
        }

        const oldParentLoopId = target.ui_meta?.parent_loop_id ?? null;
        const oldLoopTurnId = oldParentLoopId !== null ? (state.nodes.find((n) => n.id === oldParentLoopId)?.ui_meta?.turn_id ?? null) : null;
        const shouldDetachLoop = oldParentLoopId !== null && (movedPrimary || nextPrimaryTurnId !== oldLoopTurnId) && nextPrimaryTurnId !== oldLoopTurnId;
        const nextParentLoopId = shouldDetachLoop ? null : oldParentLoopId;

        const snapshot = buildFlowGraph(state);
        const nextNodes = state.nodes.map((node) => {
          if (node.id === nodeId) {
            return {
              ...node,
              position: nextPosition,
              ui_meta: { ...(node.ui_meta ?? {}), turn_id: nextPrimaryTurnId, parent_loop_id: nextParentLoopId, turn_tasks: nextTurnTasks },
            };
          }
          return (node.ui_meta?.turn_id ?? null) !== nextPrimaryTurnId ? stripNodeFromLoopMembers(node, nodeId) : node;
        });
        return commitNodeGraphMutation(state, nextNodes, snapshot);
      });
    },

    setNodeLoopMembership(nodeId: NodeId, loopNodeId: NodeId | null): void {
      set((state) => {
        const target = state.nodes.find((n) => n.id === nodeId);
        if (target === undefined || !isLoopMemberEligible(target)) return state;

        if (loopNodeId === null) {
          const oldLoopId = target.ui_meta?.parent_loop_id ?? null;
          const listed = state.nodes.some((n) => 'LoopController' in n.kind && (n.ui_meta?.loop_member_ids?.includes(nodeId) ?? false));
          if (oldLoopId === null && !listed) return state;
          const snapshot = buildFlowGraph(state);
          const nextNodes = state.nodes.map((node) =>
            node.id === nodeId
              ? { ...node, ui_meta: { ...(node.ui_meta ?? {}), parent_loop_id: null } }
              : stripNodeFromLoopMembers(node, nodeId),
          );
          return commitNodeGraphMutation(state, nextNodes, snapshot);
        }

        const targetLoop = state.nodes.find((n) => n.id === loopNodeId);
        if (targetLoop === undefined || !('LoopController' in targetLoop.kind)) return state;
        const loopTurnId = targetLoop.ui_meta?.turn_id ?? null;
        if (
          target.ui_meta?.parent_loop_id === loopNodeId &&
          (target.ui_meta?.turn_id ?? null) === loopTurnId &&
          (targetLoop.ui_meta?.loop_member_ids?.includes(nodeId) ?? false)
        ) {
          return state;
        }

        const snapshot = buildFlowGraph(state);
        const nextNodes = state.nodes.map((node) => {
          if (node.id === nodeId) {
            return { ...node, ui_meta: { ...(node.ui_meta ?? {}), turn_id: loopTurnId, parent_loop_id: loopNodeId } };
          }
          if (node.id === loopNodeId) {
            const members = node.ui_meta?.loop_member_ids ?? [];
            return {
              ...node,
              ui_meta: { ...(node.ui_meta ?? {}), loop_member_ids: members.includes(nodeId) ? members : [...members, nodeId] },
            };
          }
          return stripNodeFromLoopMembers(node, nodeId);
        });
        return commitNodeGraphMutation(state, nextNodes, snapshot);
      });
    },

    groupSelectionAsLoop(nodeIds: readonly NodeId[], label?: string): NodeId | null {
      const state = get();
      const nodeById = new Map<NodeId, FlowNode>(state.nodes.map((n) => [n.id, n]));
      const seen = new Set<NodeId>();
      const eligible: FlowNode[] = [];
      for (const id of nodeIds) {
        if (seen.has(id)) continue;
        seen.add(id);
        const node = nodeById.get(id);
        if (node !== undefined && isLoopMemberEligible(node)) eligible.push(node);
      }
      const first = eligible[0];
      if (first === undefined) return null;
      const commonTurnId = first.ui_meta?.turn_id ?? null;
      if (eligible.some((n) => (n.ui_meta?.turn_id ?? null) !== commonTurnId)) return null;

      const eligibleIds = eligible.map((n) => n.id);
      const eligibleSet = new Set<NodeId>(eligibleIds);
      const loopNodeId = generateUniqueNodeId(state.nodes, 'loop-group');
      const loopKind: NodeKind = {
        LoopController: {
          policy: { max_iterations: 3, max_duration_ms: null, max_loop_tokens: null, max_run_tokens: null, break_on_quota_warning: true, until_data: [], exit_when: null },
        },
      };
      const ports = createDefaultPortsForKind(loopKind);
      const loopNode: FlowNode = {
        id: loopNodeId,
        label: label !== undefined && label.trim().length > 0 ? label.trim() : 'Iteration Loop',
        position: {
          x: snapToGrid(Math.min(...eligible.map((n) => n.position.x)) - LOOP_PACKAGE_ROUTER_LANE_WIDTH),
          y: snapToGrid(Math.min(...eligible.map((n) => n.position.y)) - LOOP_PACKAGE_HEADER_HEIGHT - 20),
        },
        kind: loopKind,
        inputs: ports.inputs,
        outputs: ports.outputs,
        ui_meta: {
          turn_id: commonTurnId,
          round_id: first.ui_meta?.round_id ?? null,
          parent_loop_id: null,
          gate_role: null,
          consult_agent_names: null,
          input_media_kind: null,
          loop_member_ids: eligibleIds,
        },
      };

      const snapshot = buildFlowGraph(state);
      const updated = state.nodes.map((node) => {
        if (eligibleSet.has(node.id)) {
          return { ...node, ui_meta: { ...(node.ui_meta ?? {}), parent_loop_id: loopNodeId } };
        }
        return stripNodesFromLoopMembers(node, eligibleSet);
      });
      set(commitNodeGraphMutation(state, [...updated, loopNode], snapshot, loopNodeId));
      return loopNodeId;
    },

    toggleNodeConsultPartner(
      nodeId: NodeId,
      partnerName: string,
      partnerAgentId?: AgentId | null,
    ): void {
      const trimmed = partnerName.trim();
      const trimmedAgentId = partnerAgentId?.trim() ?? '';
      if (trimmed.length === 0 && trimmedAgentId.length === 0) {
        return;
      }
      const trimmedLower = trimmed.toLowerCase();
      const trimmedAgentIdLower = trimmedAgentId.toLowerCase();

      set((state) => {
        const target = state.nodes.find((node) => node.id === nodeId);
        if (
          target === undefined ||
          'Start' in target.kind ||
          'End' in target.kind ||
          'LoopController' in target.kind
        ) {
          return state;
        }

        const nodeById = new Map<NodeId, FlowNode>();
        for (const node of state.nodes) {
          nodeById.set(node.id, node);
        }

        const existingNames = target.ui_meta?.consult_agent_names ?? [];
        const matchesDeclarativeEntry = (entry: string): boolean => {
          const lower = entry.trim().toLowerCase();
          return (
            (trimmedLower.length > 0 && lower === trimmedLower) ||
            (trimmedAgentIdLower.length > 0 && lower === trimmedAgentIdLower)
          );
        };
        const hasDeclarativeMatch = existingNames.some(matchesDeclarativeEntry);

        const matchesPartnerNode = (other: FlowNode | undefined): boolean => {
          if (other === undefined) {
            return false;
          }
          const otherAgentId = getFlowNodeAgentId(other);
          if (otherAgentId !== null) {
            return trimmedAgentId.length > 0 && otherAgentId === trimmedAgentId;
          }
          return (
            trimmedLower.length > 0 &&
            other.label.trim().toLowerCase() === trimmedLower
          );
        };

        const matchingConvEdgeIds = new Set<string>();
        for (const edge of state.edges) {
          if (edge.kind !== 'Forward' || edge.interaction !== 'Conversation') {
            continue;
          }
          if (
            edge.source_node === nodeId &&
            matchesPartnerNode(nodeById.get(edge.target_node))
          ) {
            matchingConvEdgeIds.add(edge.id);
          } else if (
            edge.target_node === nodeId &&
            matchesPartnerNode(nodeById.get(edge.source_node))
          ) {
            matchingConvEdgeIds.add(edge.id);
          }
        }

        const isCurrentlyActive =
          hasDeclarativeMatch || matchingConvEdgeIds.size > 0;
        const snapshot = buildFlowGraph(state);

        let nextConsultNames: string[];
        let nextEdges: readonly FlowEdge[];

        if (isCurrentlyActive) {
          nextConsultNames = existingNames.filter(
            (entry) => !matchesDeclarativeEntry(entry),
          );
          nextEdges =
            matchingConvEdgeIds.size > 0
              ? state.edges.filter((edge) => !matchingConvEdgeIds.has(edge.id))
              : state.edges;
        } else {
          nextConsultNames = [
            ...existingNames,
            trimmed.length > 0 ? trimmed : trimmedAgentId,
          ];
          nextEdges = state.edges;
        }

        const nextNodes = state.nodes.map((node) =>
          node.id === nodeId
            ? {
                ...node,
                ui_meta: {
                  ...(node.ui_meta ?? {}),
                  turn_id: node.ui_meta?.turn_id ?? null,
                  round_id: node.ui_meta?.round_id ?? null,
                  parent_loop_id: node.ui_meta?.parent_loop_id ?? null,
                  gate_role: node.ui_meta?.gate_role ?? null,
                  consult_agent_names:
                    nextConsultNames.length > 0 ? nextConsultNames : null,
                  input_media_kind: node.ui_meta?.input_media_kind ?? null,
                  loop_member_ids: node.ui_meta?.loop_member_ids ?? null,
                  override_patch: node.ui_meta?.override_patch ?? null,
                  enabled: node.ui_meta?.enabled ?? null,
                },
              }
            : node,
        );

        return {
          nodes: nextNodes,
          edges: nextEdges,
          isDirty: true,
          undoStack: [...state.undoStack.slice(-14), snapshot],
          redoStack: [],
        };
      });
    },

    clearNodeConsultPartners(nodeId: NodeId): void {
      set((state) => {
        const target = state.nodes.find((node) => node.id === nodeId);
        if (
          target === undefined ||
          'Start' in target.kind ||
          'End' in target.kind ||
          'LoopController' in target.kind
        ) {
          return state;
        }

        const hadDeclarative =
          (target.ui_meta?.consult_agent_names?.length ?? 0) > 0;
        const nextEdges = state.edges.filter(
          (edge) =>
            !(
              edge.kind === 'Forward' &&
              edge.interaction === 'Conversation' &&
              (edge.source_node === nodeId || edge.target_node === nodeId)
            ),
        );
        if (!hadDeclarative && nextEdges.length === state.edges.length) {
          return state;
        }

        const snapshot = buildFlowGraph(state);
        const nextNodes = state.nodes.map((node) =>
          node.id === nodeId
            ? {
                ...node,
                ui_meta: {
                  ...(node.ui_meta ?? {}),
                  turn_id: node.ui_meta?.turn_id ?? null,
                  round_id: node.ui_meta?.round_id ?? null,
                  parent_loop_id: node.ui_meta?.parent_loop_id ?? null,
                  gate_role: node.ui_meta?.gate_role ?? null,
                  consult_agent_names: null,
                  input_media_kind: node.ui_meta?.input_media_kind ?? null,
                  loop_member_ids: node.ui_meta?.loop_member_ids ?? null,
                  override_patch: node.ui_meta?.override_patch ?? null,
                  enabled: node.ui_meta?.enabled ?? null,
                },
              }
            : node,
        );

        return {
          nodes: nextNodes,
          edges: nextEdges,
          isDirty: true,
          undoStack: [...state.undoStack.slice(-14), snapshot],
          redoStack: [],
        };
      });
    },

    toggleWirelessDataLink(
      sourceNodeId: NodeId,
      targetNodeId: NodeId,
    ): ConnectEdgeResult {
      const state = get();
      if (sourceNodeId === targetNodeId) {
        return { ok: false, errors: [] };
      }

      const existingDataEdgeIds = new Set<string>(
        state.edges
          .filter(
            (edge) =>
              edge.source_node === sourceNodeId &&
              edge.target_node === targetNodeId &&
              edge.kind === 'Forward' &&
              edge.interaction !== 'Conversation' &&
              edge.interaction !== 'NextRound',
          )
          .map((edge) => edge.id),
      );

      if (existingDataEdgeIds.size > 0) {
        const snapshot = buildFlowGraph(state);
        const nextEdges = state.edges.filter(
          (edge) => !existingDataEdgeIds.has(edge.id),
        );
        set({
          edges: nextEdges,
          lastConnectionError: null,
          isDirty: true,
          undoStack: [...state.undoStack.slice(-14), snapshot],
          redoStack: [],
        });
        return { ok: true, errors: [] };
      }

      return get().addDataLink(sourceNodeId, targetNodeId);
    },

    addDataLink(sourceNodeId: NodeId, targetNodeId: NodeId): ConnectEdgeResult {
      const state = get();
      if (sourceNodeId === targetNodeId) {
        return { ok: false, errors: [] };
      }
      const twin = state.edges.some(
        (edge) =>
          edge.source_node === sourceNodeId &&
          edge.target_node === targetNodeId &&
          edge.kind === 'Forward' &&
          edge.interaction !== 'Conversation' &&
          edge.interaction !== 'NextRound',
      );
      if (twin) {
        return { ok: false, errors: [] };
      }
      const sourceNode = state.nodes.find((node) => node.id === sourceNodeId);
      const targetNode = state.nodes.find((node) => node.id === targetNodeId);
      if (
        sourceNode === undefined ||
        targetNode === undefined ||
        'End' in sourceNode.kind ||
        'End' in targetNode.kind ||
        'Start' in targetNode.kind
      ) {
        return { ok: false, errors: [] };
      }

      const picked = pickCodeFeedbackPorts(sourceNode, targetNode) ?? pickLinkPorts(sourceNode, targetNode);
      const chosenSourcePort = picked?.sourcePort ?? null;
      const chosenTargetPort = picked?.targetPort ?? null;

      if (chosenSourcePort === null || chosenTargetPort === null) {
        set({
          ...connectionError(`No compatible data ports between "${sourceNode.label}" and "${targetNode.label}".`, [
            { code: 'no_compatible_ports', source: sourceNode.label, target: targetNode.label },
          ]),
        });
        return { ok: false, errors: [] };
      }

      const currentGraph = buildFlowGraph(state);
      const params: ConnectEdgeParams = {
        sourceNode: sourceNodeId,
        sourcePort: chosenSourcePort,
        targetNode: targetNodeId,
        targetPort: chosenTargetPort,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      };
      const proposedEdge: FlowEdge = {
        id: generateEdgeId(state.edges, params),
        source_node: sourceNodeId,
        source_port: chosenSourcePort,
        target_node: targetNodeId,
        target_port: chosenTargetPort,
        kind: 'Forward',
        interaction: 'OutputHandoff',
      };
      const errors = validateProposedEdge(currentGraph, proposedEdge);
      if (errors.length > 0) {
        set(validationConnectionError(errors));
        return { ok: false, errors };
      }

      const nextEdges = [...state.edges, proposedEdge];
      set({
        edges: nextEdges,
        lastConnectionError: null,
        isDirty: true,
        undoStack: [...state.undoStack.slice(-14), currentGraph],
        redoStack: [],
      });
      return { ok: true, errors: [] };
    },

    connectEdge(params: ConnectEdgeParams): ConnectEdgeResult {
      const state = get();
      const currentGraph = buildFlowGraph(state);
      const proposedEdge: FlowEdge = {
        id: generateEdgeId(state.edges, params),
        source_node: params.sourceNode,
        source_port: params.sourcePort,
        target_node: params.targetNode,
        target_port: params.targetPort,
        kind: params.kind,
        ...(params.interaction !== undefined
          ? { interaction: params.interaction }
          : {}),
      };
      const errors = validateProposedEdge(currentGraph, proposedEdge);
      if (errors.length > 0) {
        set(validationConnectionError(errors));
        return { ok: false, errors };
      }

      const nextEdges = [...state.edges, proposedEdge];
      const nextGraph = stripInvalidStopsYolo(
        buildFlowGraph({
          flowId: state.flowId,
          name: state.name,
          description: state.description,
          flowUiMeta: state.flowUiMeta,
          nodes: state.nodes,
          edges: nextEdges,
        }),
      );
      set({
        nodes: [...nextGraph.nodes],
        edges: nextEdges,
        lastConnectionError: null,
        isDirty: true,
      });
      return { ok: true, errors: [] };
    },

    updateEdgeModeAndInteraction(
      edgeId: string,
      kind: EdgeKind,
      interaction?: EdgeInteraction,
    ): ConnectEdgeResult {
      const state = get();
      const existingEdge = state.edges.find((edge) => edge.id === edgeId);
      if (existingEdge === undefined) {
        return { ok: false, errors: [] };
      }

      const resolvedInteraction: EdgeInteraction | undefined =
        interaction !== undefined
          ? interaction
          : kind === 'LoopBack'
            ? undefined
            : (existingEdge.interaction ?? undefined);

      // Rebuild from the fields that survive a kind change; handoff_mode is kept.
      const baseEdge: FlowEdge = {
        id: existingEdge.id,
        source_node: existingEdge.source_node,
        source_port: existingEdge.source_port,
        target_node: existingEdge.target_node,
        target_port: existingEdge.target_port,
        kind,
        ...(existingEdge.handoff_mode != null
          ? { handoff_mode: existingEdge.handoff_mode }
          : {}),
      };
      const updatedEdge: FlowEdge =
        resolvedInteraction !== undefined
          ? { ...baseEdge, interaction: resolvedInteraction }
          : baseEdge;

      const currentGraph = buildFlowGraph(state);
      const beforeErrorKeys = new Set<string>(
        validateFlowGraph(currentGraph).map(validationErrorKey),
      );

      const nextEdges = state.edges.map((edge) =>
        edge.id === edgeId ? updatedEdge : edge,
      );
      const candidateGraph = buildFlowGraph({
        flowId: state.flowId,
        name: state.name,
        description: state.description,
        flowUiMeta: state.flowUiMeta,
        nodes: state.nodes,
        edges: nextEdges,
      });

      const afterErrors = validateFlowGraph(candidateGraph);
      const newEdgeErrors = afterErrors.filter(
        (error) =>
          isErrorInvolvingEdge(error, updatedEdge) &&
          !beforeErrorKeys.has(validationErrorKey(error)),
      );

      if (newEdgeErrors.length > 0) {
        set(validationConnectionError(newEdgeErrors));
        return { ok: false, errors: newEdgeErrors };
      }

      const cleanedGraph = stripInvalidStopsYolo(candidateGraph);
      set({
        nodes: [...cleanedGraph.nodes],
        edges: nextEdges,
        ...(cleanedGraph === candidateGraph ? { validationErrors: afterErrors } : {}),
        lastConnectionError: null,
        isDirty: true,
      });
      return { ok: true, errors: [] };
    },

    removeEdge(edgeId: string): void {
      set((state) => {
        const nextEdges = state.edges.filter((edge) => edge.id !== edgeId);
        if (nextEdges.length === state.edges.length) {
          return state;
        }
        const snapshot = buildFlowGraph(state);
        const nextGraph = stripInvalidStopsYolo(
          buildFlowGraph({
            flowId: state.flowId,
            name: state.name,
            description: state.description,
            flowUiMeta: state.flowUiMeta,
            nodes: state.nodes,
            edges: nextEdges,
          }),
        );
        return {
          nodes: [...nextGraph.nodes],
          edges: nextEdges,
          isDirty: true,
          undoStack: [...state.undoStack.slice(-14), snapshot],
          redoStack: [],
        };
      });
    },

    setEdgesHandoffMode(edgeIds: readonly string[], mode: HandoffMode): void {
      set((state) => {
        const targets = new Set<string>(edgeIds);
        if (!state.edges.some((edge) => targets.has(edge.id) && edge.handoff_mode !== mode)) {
          return state;
        }
        const snapshot = buildFlowGraph(state);
        return {
          edges: state.edges.map((edge) => (targets.has(edge.id) ? { ...edge, handoff_mode: mode } : edge)),
          isDirty: true,
          undoStack: [...state.undoStack.slice(-14), snapshot],
          redoStack: [],
        };
      });
    },

    addStepInsideLoop(
      loopControllerId: NodeId,
      newNode: FlowNode,
    ): ConnectEdgeResult {
      const state = get();
      const nodeById = new Map<NodeId, FlowNode>();
      for (const node of state.nodes) {
        nodeById.set(node.id, node);
      }

      const loopNode = nodeById.get(loopControllerId);
      if (loopNode === undefined || !('LoopController' in loopNode.kind)) {
        const missingError: ValidationError = {
          MissingNode: {
            edge_id: `loop-step:${loopControllerId}->${newNode.id}`,
            node_id: loopControllerId,
          },
        };
        set(validationConnectionError([missingError]));
        return { ok: false, errors: [missingError] };
      }

      if (nodeById.has(newNode.id)) {
        const duplicateError: ValidationError = {
          DuplicateNodeId: { node_id: newNode.id },
        };
        set(validationConnectionError([duplicateError]));
        return { ok: false, errors: [duplicateError] };
      }

      const groups = detectLoopExecutionGroups(state.nodes, state.edges);
      const loopGroup = groups.find(
        (group) => group.loopNodeId === loopControllerId,
      );
      const memberNodes: FlowNode[] = [];
      if (loopGroup !== undefined) {
        for (const memberId of loopGroup.memberNodeIds) {
          const member = nodeById.get(memberId);
          if (member !== undefined) {
            memberNodes.push(member);
          }
        }
      }

      let placedPosition: NodePosition;
      if (memberNodes.length === 0) {
        placedPosition = {
          x: snapToGrid(loopNode.position.x + LOOP_FIRST_STEP_OFFSET_X),
          y: snapToGrid(loopNode.position.y + LOOP_FIRST_STEP_OFFSET_Y),
        };
      } else {
        let maxMemberX = Number.NEGATIVE_INFINITY;
        let minMemberY = Number.POSITIVE_INFINITY;
        for (const member of memberNodes) {
          if (member.position.x > maxMemberX) {
            maxMemberX = member.position.x;
          }
          if (member.position.y < minMemberY) {
            minMemberY = member.position.y;
          }
        }
        const minContentY = snapToGrid(
          loopNode.position.y + LOOP_FIRST_STEP_OFFSET_Y,
        );
        placedPosition = {
          x: snapToGrid(
            maxMemberX + ESTIMATED_NODE_CARD_WIDTH + LOOP_STEP_HORIZONTAL_GAP,
          ),
          y: snapToGrid(Math.max(minContentY, minMemberY)),
        };
      }

      const placedNode: FlowNode = {
        ...newNode,
        position: placedPosition,
      };

      const accumulatedEdges: FlowEdge[] = [...state.edges];
      const existingEdgeIds = new Set<string>(accumulatedEdges.map((edge) => edge.id));
      const createdEdgeIds = new Set<string>();

      const pushEdge = (params: ConnectEdgeParams): void => {
        const edge: FlowEdge = {
          id: generateEdgeIdWithSet(existingEdgeIds, params),
          source_node: params.sourceNode,
          source_port: params.sourcePort,
          target_node: params.targetNode,
          target_port: params.targetPort,
          kind: params.kind,
        };
        accumulatedEdges.push(edge);
        createdEdgeIds.add(edge.id);
      };

      // 1. Forward edge: loopController.continue -> newNode.feedback (or first Any input port)
      const continuePort = loopNode.outputs.find(
        (port) => port.id === CANONICAL_PORTS.LOOP_CONTINUE,
      );
      const continueTargetPort =
        placedNode.inputs.find(
          (port) => port.id === CANONICAL_PORTS.HARNESS_IN_FEEDBACK,
        ) ?? placedNode.inputs.find((port) => port.data_type === 'Any');
      if (
        continuePort !== undefined &&
        continueTargetPort !== undefined &&
        isPortCompatible(continuePort.data_type, continueTargetPort.data_type)
      ) {
        pushEdge({
          sourceNode: loopNode.id,
          sourcePort: continuePort.id,
          targetNode: placedNode.id,
          targetPort: continueTargetPort.id,
          kind: 'Forward',
        });
      }

      // 2. LoopBack edge: newNode.result -> loopController.feedback
      const resultPort = placedNode.outputs.find(
        (port) => port.id === CANONICAL_PORTS.HARNESS_OUT_RESULT,
      );
      const feedbackPort =
        loopNode.inputs.find(
          (port) =>
            port.id === CANONICAL_PORTS.LOOP_FEEDBACK && port.is_loop_feedback,
        ) ?? loopNode.inputs.find((port) => port.is_loop_feedback);
      const hasExistingLoopBackFromNode = accumulatedEdges.some(
        (edge) =>
          edge.kind === 'LoopBack' && edge.source_node === placedNode.id,
      );
      if (
        resultPort !== undefined &&
        feedbackPort !== undefined &&
        !hasExistingLoopBackFromNode &&
        isPortCompatible(resultPort.data_type, feedbackPort.data_type)
      ) {
        pushEdge({
          sourceNode: placedNode.id,
          sourcePort: resultPort.id,
          targetNode: loopNode.id,
          targetPort: feedbackPort.id,
          kind: 'LoopBack',
        });
      }

      // 3. Upstream Workspace Input feeding loopController.in -> newNode.workspace
      const workspaceInPort = placedNode.inputs.find(
        (port) => port.id === CANONICAL_PORTS.HARNESS_IN_WORKSPACE,
      );
      if (workspaceInPort !== undefined) {
        for (const edge of state.edges) {
          if (
            edge.kind !== 'Forward' ||
            edge.target_node !== loopNode.id ||
            edge.target_port !== CANONICAL_PORTS.LOOP_IN
          ) {
            continue;
          }
          const upstreamNode = nodeById.get(edge.source_node);
          if (
            upstreamNode === undefined ||
            !('Input' in upstreamNode.kind) ||
            upstreamNode.kind.Input.value === 'Skip' ||
            !('Workspace' in upstreamNode.kind.Input.value)
          ) {
            continue;
          }
          const upstreamOutPort =
            upstreamNode.outputs.find((port) => port.id === edge.source_port) ??
            upstreamNode.outputs.find(
              (port) => port.id === CANONICAL_PORTS.INPUT_OUT,
            );
          if (
            upstreamOutPort !== undefined &&
            isPortCompatible(
              upstreamOutPort.data_type,
              workspaceInPort.data_type,
            )
          ) {
            pushEdge({
              sourceNode: upstreamNode.id,
              sourcePort: upstreamOutPort.id,
              targetNode: placedNode.id,
              targetPort: workspaceInPort.id,
              kind: 'Forward',
            });
            break;
          }
        }
      }

      const nextNodes = [...state.nodes, placedNode];
      const nextGraph = stripInvalidStopsYolo(
        buildFlowGraph({
          flowId: state.flowId,
          name: state.name,
          description: state.description,
          flowUiMeta: state.flowUiMeta,
          nodes: nextNodes,
          edges: accumulatedEdges,
        }),
      );
      const allValidationErrors = validateFlowGraph(nextGraph);
      const stepErrors = allValidationErrors.filter((error) =>
        isValidationErrorForStep(error, placedNode.id, createdEdgeIds),
      );
      if (stepErrors.length > 0) {
        set(validationConnectionError(stepErrors));
        return { ok: false, errors: stepErrors };
      }

      set({
        nodes: [...nextGraph.nodes],
        edges: accumulatedEdges,
        selectedNodeId: placedNode.id,
        validationErrors: allValidationErrors,
        lastConnectionError: null,
        isDirty: true,
      });
      return { ok: true, errors: [] };
    },

    applyNodeReplacement(
      replacementNode: FlowNode,
      remappedEdges: readonly FlowEdge[],
    ): ConnectEdgeResult {
      const state = get();
      const targetNode = state.nodes.find(
        (node) => node.id === replacementNode.id,
      );
      if (
        targetNode === undefined ||
        'Start' in targetNode.kind ||
        'End' in targetNode.kind
      ) {
        set(targetNode === undefined
          ? connectionError(`Node "${replacementNode.id}" was not found.`, [{ code: 'node_missing', node: replacementNode.id }])
          : connectionError('Start and End are flow boundary anchors and cannot be replaced.', [{ code: 'boundary' }]));
        return { ok: false, errors: [] };
      }

      if ('Start' in replacementNode.kind || 'End' in replacementNode.kind) {
        set(connectionError('Cannot replace a node with a Start or End boundary anchor.', [{ code: 'replace_with_boundary' }]));
        return { ok: false, errors: [] };
      }

      const currentGraph = buildFlowGraph(state);
      const beforeErrorKeys = new Set<string>(
        validateFlowGraph(currentGraph).map(validationErrorKey),
      );

      const nextNodes = state.nodes.map((node) =>
        node.id === replacementNode.id ? replacementNode : node,
      );
      const nonIncidentEdges = state.edges.filter(
        (edge) =>
          edge.source_node !== replacementNode.id &&
          edge.target_node !== replacementNode.id,
      );
      const remappedIds = new Set<string>(remappedEdges.map((edge) => edge.id));
      const nextEdges = [
        ...nonIncidentEdges.filter((edge) => !remappedIds.has(edge.id)),
        ...remappedEdges,
      ];

      const candidateGraph = buildFlowGraph({
        flowId: state.flowId,
        name: state.name,
        description: state.description,
        flowUiMeta: state.flowUiMeta,
        nodes: nextNodes,
        edges: nextEdges,
      });

      const afterErrors = validateFlowGraph(candidateGraph);
      const introducedErrors = afterErrors.filter(
        (error) =>
          isValidationErrorForStep(error, replacementNode.id, remappedIds) &&
          !beforeErrorKeys.has(validationErrorKey(error)),
      );
      if (introducedErrors.length > 0) {
        set(validationConnectionError(introducedErrors));
        return { ok: false, errors: introducedErrors };
      }

      const cleanedGraph = stripInvalidStopsYolo(candidateGraph);
      set({
        nodes: [...cleanedGraph.nodes],
        edges: nextEdges,
        selectedNodeId: replacementNode.id,
        ...(cleanedGraph === candidateGraph ? { validationErrors: afterErrors } : {}),
        lastConnectionError: null,
        isDirty: true,
      });
      return { ok: true, errors: [] };
    },

    replaceNode(
      targetNodeId: NodeId,
      candidateId: string,
      rosterAgents: readonly AgentProfile[],
      registry: PluginRegistry,
    ): ConnectEdgeResult {
      const state = get();
      const currentGraph = buildFlowGraph(state);
      const evaluation = evaluateNodeReplacements({
        graph: currentGraph,
        targetNodeId,
        rosterAgents,
        registry,
      });

      if (!evaluation.isReplaceable) {
        set(connectionError(
          evaluation.nonReplaceableReason ?? `Node "${targetNodeId}" cannot be replaced.`,
          [evaluation.nonReplaceableMessage ?? { code: 'cannot_replace', node: targetNodeId }],
        ));
        return { ok: false, errors: [] };
      }

      const allCandidates = [
        ...evaluation.compatible,
        ...evaluation.incompatible,
      ];
      const matched = allCandidates.find(
        (candidate) =>
          candidate.candidateId === candidateId ||
          candidate.candidateId === `agent:${candidateId}`,
      );
      if (matched === undefined) {
        set(connectionError(`Replacement candidate "${candidateId}" was not found.`, [{ code: 'candidate_missing', candidate: candidateId }]));
        return { ok: false, errors: [] };
      }

      if (!matched.compatible) {
        set(connectionError(matched.incompatibilityReasons.join(' '), matched.incompatibilityMessages ?? []));
        return { ok: false, errors: [] };
      }

      return get().applyNodeReplacement(
        matched.replacementNode,
        matched.remappedEdges,
      );
    },

    setValidationContext(context: SemanticValidationContext | null): void {
      draftValidationSeq += 1;
      rawSet({ validationContext: context, ...diagnosticsPatch(validateFlowFindings(buildFlowGraph(get()), context ?? undefined)) });
    },

    setValidationResponse(response: ValidateFlowResponse): void {
      rawSet({ validationDiagnostics: [...response.errors, ...response.warnings], validationWarnings: [...response.warnings], isValidatingDraft: false });
    },

    async syncDraftValidation(client: Pick<FlowApiClient, 'validateFlowDraft'>, flowIdOverride?: FlowId, graphSnapshot?: FlowGraph): Promise<ValidateFlowResponse | null> {
      if (client.validateFlowDraft === undefined) return null;
      const state = get();
      const targetFlowId = flowIdOverride ?? state.flowId;
      const requestSeq = draftValidationSeq;
      rawSet({ isValidatingDraft: true });
      try {
        const res = await client.validateFlowDraft(targetFlowId, graphSnapshot ?? buildFlowGraph(state));
        if (draftValidationSeq !== requestSeq || get().flowId !== targetFlowId) return null;
        rawSet({ validationDiagnostics: [...res.errors, ...res.warnings], validationWarnings: [...res.warnings], isValidatingDraft: false });
        return res;
      } catch {
        if (draftValidationSeq === requestSeq) rawSet({ isValidatingDraft: false });
        return null;
      }
    },

    selectNode(nodeId: NodeId | null): void {
      set({ selectedNodeId: nodeId });
    },

    setFramesOpen(frameIds: readonly string[], open: boolean): void {
      set((state) => ({
        frameFoldsByFlowId: {
          ...state.frameFoldsByFlowId,
          [state.flowId]: { ...state.frameFoldsByFlowId[state.flowId], ...Object.fromEntries(frameIds.map((id) => [id, open])) },
        },
      }));
    },

    focusFrame(frameId: string | null): void {
      set({ focusedFrameId: frameId });
    },

    clearConnectionError(): void {
      set({ lastConnectionError: null });
    },

    toFlowGraph(): FlowGraph {
      return stripInvalidStopsYolo(buildFlowGraph(get()));
    },
    };
  });
