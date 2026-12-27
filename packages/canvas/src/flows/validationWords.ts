import type { FlowNode, ValidationDiagnostic, ValidationError } from '@prometheon/contracts';
import type { ValidationFinding, ValidationWords } from '@prometheon/domain';
import { getLocale, translate } from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';
import { breakRuleFindingText, formatRepeatProblem } from '../session/repeatProblemWords';

// The flow checks of `@prometheon/domain` in the language in force: the domain keeps the codes and the
// engine's English sentences, the canvas says them here. Names, ids, port ids and kinds stay as written.

const tr = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);

/** What names the nodes: a flow graph, or only its nodes. */
export interface NodeNames { readonly nodes: readonly FlowNode[] }

const labelOf = (graph: NodeNames | null | undefined, nodeId: string, fallback: string): string =>
  graph?.nodes.find((n) => n.id === nodeId)?.label.trim() || fallback;

/** A graph error (`ValidationError`) in words; `graph` names the nodes by their labels. */
export function validationErrorText(error: ValidationError, graph?: NodeNames | null): string {
  if ('DuplicateNodeId' in error) return tr('validation.base.duplicateNode', { id: error.DuplicateNodeId.node_id });
  if ('DuplicateEdgeId' in error) return tr('validation.base.duplicateEdge', { id: error.DuplicateEdgeId.edge_id });
  if ('MissingNode' in error) return tr('validation.base.missingNode', { edge: error.MissingNode.edge_id, node: error.MissingNode.node_id });
  if ('MissingPort' in error) {
    const { edge_id: edge, port_id: port, node_id: node, direction } = error.MissingPort;
    return tr(direction === 'Input' ? 'validation.base.missingInputPort' : 'validation.base.missingOutputPort', { edge, port, node });
  }
  if ('IncompatiblePortTypes' in error) {
    const { edge_id: edge, source_type: source, target_type: target } = error.IncompatiblePortTypes;
    return tr('validation.base.incompatible', { edge, source, target });
  }
  if ('InvalidLoopBackTarget' in error) {
    const { edge_id: edge, target_node: node, target_port: port } = error.InvalidLoopBackTarget;
    return tr('validation.base.loopBack', { edge, node, port });
  }
  if ('InvalidEndConnection' in error) return tr('validation.base.end', { edge: error.InvalidEndConnection.edge_id, node: error.InvalidEndConnection.node_id });
  if ('UnguardedCycle' in error) return tr('validation.base.cycle', { nodes: error.UnguardedCycle.nodes.join(' -> ') });
  if ('AgentNotChosen' in error) return tr('validation.base.agentNotChosen', { label: labelOf(graph, error.AgentNotChosen.node_id, error.AgentNotChosen.node_id) });
  if ('UnknownAgent' in error) return tr('validation.base.unknownAgent', { agent: error.UnknownAgent.agent_id });
  if ('AgentNotRunnable' in error) {
    const { node_id: nodeId, agent_id: agentId, reason } = error.AgentNotRunnable;
    const agent = labelOf(graph, nodeId, agentId);
    if (reason === 'CustomProgram') return tr('validation.base.customProgram', { agent });
    if ('HarnessNotInstalled' in reason) return tr('validation.base.harnessMissing', { agent, harness: reason.HarnessNotInstalled.harness_id });
    if ('UnknownHarness' in reason) return tr('validation.base.unknownHarness', { agent, harness: reason.UnknownHarness.harness_id });
    return reason satisfies never;
  }
  if ('RawCommandNode' in error) return tr('validation.base.rawCommand', { label: labelOf(graph, error.RawCommandNode.node_id, error.RawCommandNode.node_id) });
  if ('InvalidOutputGlob' in error) {
    const { node_id: nodeId, pattern } = error.InvalidOutputGlob;
    return tr('validation.base.outputGlob', { label: labelOf(graph, nodeId, nodeId), pattern });
  }
  if ('InvalidStopsYolo' in error) return tr('validation.base.stopsYolo');
  return error satisfies never;
}

/** What a finding says, in words; `null` where its module says it itself (the English stays). */
export function validationWordsText(words: ValidationWords, graph?: NodeNames | null): string {
  switch (words.kind) {
    case 'base': return validationErrorText(words.error, graph);
    case 'repeat': return formatRepeatProblem(words.problem);
    case 'break_rule': return breakRuleFindingText(words.finding);
    case 'text': return tr(`validation.${words.key}`, words.params);
    default: return words satisfies never;
  }
}

/**
 * A diagnostic in words: the local finding with the same code, message and place says it (the daemon's
 * twin sentences match it too); any other diagnostic keeps its text as sent.
 */
export function diagnosticText(d: ValidationDiagnostic, findings: readonly ValidationFinding[] | undefined, graph?: NodeNames | null): string {
  const found = findings?.find((f) => f.words !== null && f.diagnostic.code === d.code && f.diagnostic.message === d.message
    && (f.diagnostic.node_id ?? null) === (d.node_id ?? null) && (f.diagnostic.edge_id ?? null) === (d.edge_id ?? null)
    && (f.diagnostic.turn_id ?? null) === (d.turn_id ?? null));
  return found?.words != null ? validationWordsText(found.words, graph) : d.message;
}
