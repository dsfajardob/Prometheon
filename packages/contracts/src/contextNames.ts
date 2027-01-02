import type {
  AgentId, AgentProfile, ContextRef, DataFieldDef, FlowContextSnapshot, FlowGraph, FlowNode, NodeId, OutputContract, OutputKind, Value,
} from './bindings';
import { isValidDataFieldName } from './agentProfileRules';
import { buildAgentOutputContract, getOutputContractKind } from './projectsAgents';
import { FLOW_INPUT_SOURCE, trimStepText } from './stepRules';

// The names a step, a pin or a rule gives to the values of a flow: twin of the engine's
// `flow_engine::flow_context` and of the constants of `flow_contracts::flow_context`, with the same
// answers and the same sentences. Both sides run `tests/fixtures/context-name-cases.json`.
// Characters are Unicode code points, as Rust's `chars()` counts them.

/** The most characters of a name of the flow context (`CONTEXT_NAME_MAX_CHARS`). */
export const CONTEXT_NAME_MAX_CHARS: number = 200;
/** The name of the round's number (`CONTEXT_ROOT_ROUND`). */
export const CONTEXT_ROOT_ROUND: string = 'round';
/** What opens a name of what a node returned in the round before (`CONTEXT_ROOT_PREVIOUS`). */
export const CONTEXT_ROOT_PREVIOUS: string = 'previous';
/** The root of a value the flow takes: `given.<name>`. */
const GIVEN = 'given';
/** The words a name of the flow context opens with: a node with one of them as its id cannot be named. */
export const CONTEXT_ROOTS: readonly string[] = [FLOW_INPUT_SOURCE, CONTEXT_ROOT_ROUND, CONTEXT_ROOT_PREVIOUS, GIVEN];
/** The parts of a node that returns code: what it said, and what it changed (`ContextNodeValue` `changes`). */
const CODE_PARTS: readonly string[] = ['text', 'summary', 'files', 'lines', 'commit'];

/** Why a text is no name, or why a name points at nothing (the engine's `ContextRefProblem`). */
export type ContextRefProblem =
  | { readonly code: 'empty' }
  | { readonly code: 'too_long' }
  | { readonly code: 'no_part' }
  | { readonly code: 'root_has_no_part'; readonly root: string }
  | { readonly code: 'bad_part'; readonly part: string }
  | { readonly code: 'reserved'; readonly name: string }
  | { readonly code: 'unknown_node'; readonly node_id: NodeId }
  | { readonly code: 'no_such_part'; readonly node_id: NodeId; readonly part: string; readonly kind: OutputKind }
  | { readonly code: 'undeclared_field'; readonly node_id: NodeId; readonly field: string }
  | { readonly code: 'undeclared_given'; readonly name: string };

/** A text read as a name, or why it is none. */
export type ParsedContextRef =
  | { readonly ok: true; readonly ref: ContextRef }
  | { readonly ok: false; readonly problem: ContextRefProblem };

/** What a flow knows of a name: it points at a part that exists, at data with no declared fields, or at nothing. */
export type ContextRefCheck =
  | { readonly check: 'known' }
  | { readonly check: 'unchecked' }
  | { readonly check: 'refused'; readonly problem: ContextRefProblem };

/** A text as a sentence quotes it: at most `CONTEXT_NAME_MAX_CHARS` characters. */
export function quotedName(text: string): string {
  return Array.from(text).slice(0, CONTEXT_NAME_MAX_CHARS).join('');
}

/**
 * Text to name. `input` and `round` stand alone; `previous.` is taken off once; `given.<name>` is a
 * value the flow takes (not after `previous.`); then the node id is everything before the last dot
 * and the part everything after it, in the shape of a field name.
 */
export function parseContextRef(text: string): ParsedContextRef {
  const refuse = (problem: ContextRefProblem): ParsedContextRef => ({ ok: false, problem });
  if (trimStepText(text).length === 0) return refuse({ code: 'empty' });
  if (Array.from(text).length > CONTEXT_NAME_MAX_CHARS) return refuse({ code: 'too_long' });
  if (text === FLOW_INPUT_SOURCE) return { ok: true, ref: { root: 'input' } };
  if (text === CONTEXT_ROOT_ROUND) return { ok: true, ref: { root: 'round' } };
  const previous = text.startsWith(`${CONTEXT_ROOT_PREVIOUS}.`);
  const rest = previous ? text.slice(CONTEXT_ROOT_PREVIOUS.length + 1) : text;
  const head = rest.split('.')[0] ?? '';
  if (head === GIVEN) {
    if (previous) return refuse({ code: 'reserved', name: GIVEN });
    const name = rest.startsWith(`${GIVEN}.`) ? rest.slice(GIVEN.length + 1) : '';
    if (name.length === 0) return refuse({ code: 'no_part' });
    return isValidDataFieldName(name) ? { ok: true, ref: { root: 'given', name } } : refuse({ code: 'bad_part', part: name });
  }
  if (head === FLOW_INPUT_SOURCE || head === CONTEXT_ROOT_ROUND) return refuse({ code: 'root_has_no_part', root: head });
  const dot = rest.lastIndexOf('.');
  const part = rest.slice(dot + 1);
  if (dot < 0 || part.length === 0) return refuse({ code: 'no_part' });
  if (!isValidDataFieldName(part)) return refuse({ code: 'bad_part', part });
  const node_id = rest.slice(0, dot);
  return { ok: true, ref: previous ? { root: 'previous', node_id, part } : { root: 'node', node_id, part } };
}

/** The one writer of the text form: `parseContextRef(contextRefText(name))` gives `name` back. */
export function contextRefText(name: ContextRef): string {
  switch (name.root) {
    case 'input':
      return FLOW_INPUT_SOURCE;
    case 'round':
      return CONTEXT_ROOT_ROUND;
    case 'node':
      return `${name.node_id}.${name.part}`;
    case 'previous':
      return `${CONTEXT_ROOT_PREVIOUS}.${name.node_id}.${name.part}`;
    case 'given':
      return `given.${name.name}`;
    default:
      return name satisfies never;
  }
}

/** The sentence of a problem; `text` is what the person wrote, quoted when it has no part. */
export function contextRefProblemText(problem: ContextRefProblem, text: string): string {
  switch (problem.code) {
    case 'empty':
      return 'Name a value';
    case 'too_long':
      return `This name is longer than ${String(CONTEXT_NAME_MAX_CHARS)} characters`;
    case 'no_part':
      return `'${quotedName(text)}' needs a part after a dot: a field, text, verdict or findings`;
    case 'root_has_no_part':
      return `'${problem.root}' has no parts`;
    case 'bad_part':
      return `'${quotedName(problem.part)}' is not a field name: small letters, digits and _ only`;
    case 'reserved':
      return `'${CONTEXT_ROOT_PREVIOUS}.${problem.name}' cannot be named: what the flow takes is the same in every round`;
    case 'unknown_node':
      return `No agent or code node '${quotedName(problem.node_id)}' is in this flow, or it is switched off`;
    case 'no_such_part': {
      const [node, part] = [quotedName(problem.node_id), quotedName(problem.part)];
      if (problem.kind === 'Verdict') return `'${node}' returns a verdict: it has verdict and findings, not '${part}'`;
      if (problem.kind === 'Code') return `'${node}' returns code: it has text, summary, files, lines and commit, not '${part}'`;
      return `'${node}' returns text: it has text, not '${part}'`;
    }
    case 'undeclared_field':
      return `'${quotedName(problem.node_id)}' does not declare a field '${quotedName(problem.field)}'`;
    case 'undeclared_given':
      return `This flow does not take a value '${quotedName(problem.name)}'`;
    default:
      return problem satisfies never;
  }
}

/** The plainest contract of an output kind (the daemon's `contract_for`). */
function plainContract(kind: OutputKind): OutputContract {
  return buildAgentOutputContract({ outputKind: kind, expectedFilesText: '', checkCommand: '', acceptedMimesText: '' });
}

/**
 * What each enabled agent and code node of `graph` returns. An agent node: its agent's contract,
 * or the plain one of the kind the node asks when that differs (`node_output_contract`), or the
 * plain one of its step's kind where that gives Any; an agent that is not known counts as Any. A
 * code node: its kind, with its fields when it returns data. A flow step: data of any field (its
 * flow is not in `graph`; `subflowContract` reads that flow). The one answer to "what does it return".
 */
export function nodeContracts(
  graph: Pick<FlowGraph, 'nodes' | 'ui_meta'>,
  agents: ReadonlyMap<AgentId, Pick<AgentProfile, 'output_contract'>>,
  disabled: (node: FlowNode) => boolean,
): ReadonlyMap<NodeId, OutputContract> {
  const found = new Map<NodeId, OutputContract>();
  for (const node of graph.nodes) {
    if (disabled(node)) continue;
    if ('Code' in node.kind) {
      const { output_kind: kind, data_fields: fields } = node.kind.Code;
      found.set(node.id, kind === 'Data' && fields != null ? { kind: 'data', fields } : plainContract(kind));
    } else if ('Agent' in node.kind) {
      const { agent_id: agentId, required_output: asked } = node.kind.Agent;
      const own: OutputContract = (agentId != null ? agents.get(agentId)?.output_contract : undefined) ?? { kind: 'any' };
      const composed = asked != null && asked !== 'Any' && asked !== getOutputContractKind(own) ? plainContract(asked) : own;
      const stepKind = graph.ui_meta?.turns.find((step) => step.id === node.ui_meta?.turn_id)?.output_kind;
      found.set(node.id, composed.kind === 'any' && stepKind != null ? plainContract(stepKind) : composed);
    } else if ('SubFlow' in node.kind) {
      found.set(node.id, { kind: 'data', json_schema: null });
    }
  }
  return found;
}

/**
 * Whether `name` points at something `contracts` (by node id, from `nodeContracts`) holds: data has
 * its declared fields, a verdict `verdict` and `findings`, code `text`, `summary`, `files`,
 * `lines` and `commit`, every other kind `text`.
 */
export function checkContextRef(name: ContextRef, contracts: ReadonlyMap<NodeId, OutputContract>): ContextRefCheck {
  if (name.root === 'input' || name.root === 'round') return { check: 'known' };
  // What the flow takes is not in `contracts`.
  if (name.root === 'given') return { check: 'unchecked' };
  const { node_id, part } = name;
  const contract = contracts.get(node_id);
  if (contract === undefined) return { check: 'refused', problem: { code: 'unknown_node', node_id } };
  if (contract.kind === 'data') {
    if (contract.fields == null) return { check: 'unchecked' };
    if (contract.fields.some((field) => field.name === part)) return { check: 'known' };
    return { check: 'refused', problem: { code: 'undeclared_field', node_id, field: part } };
  }
  const parts = contract.kind === 'verdict' ? ['verdict', 'findings'] : contract.kind === 'code' ? CODE_PARTS : ['text'];
  if (parts.includes(part)) return { check: 'known' };
  return { check: 'refused', problem: { code: 'no_such_part', node_id, part, kind: getOutputContractKind(contract) } };
}

/** `checkContextRef`, and a value the flow takes (`given.<name>`) checked against `takes`: one it does not take is refused. */
export function checkContextRefWithTakes(
  name: ContextRef,
  contracts: ReadonlyMap<NodeId, OutputContract>,
  takes: readonly Pick<DataFieldDef, 'name'>[],
): ContextRefCheck {
  if (name.root !== 'given') return checkContextRef(name, contracts);
  if (takes.some((take) => take.name === name.name)) return { check: 'known' };
  return { check: 'refused', problem: { code: 'undeclared_given', name: name.name } };
}

/** The value behind `name`, or `undefined` while there is none: a verdict reads `pass` or `fail`, its findings one per line. */
export function resolveContextRef(name: ContextRef, snapshot: FlowContextSnapshot): Value | undefined {
  switch (name.root) {
    case 'input':
      return snapshot.input;
    case 'round':
      return snapshot.round;
    case 'given':
      return snapshot.given?.[name.name];
    case 'node':
    case 'previous': {
      const value = (name.root === 'node' ? snapshot.nodes : snapshot.previous)[name.node_id];
      if (value === undefined) return undefined;
      switch (value.kind) {
        case 'data':
          return value.fields[name.part];
        case 'verdict':
          if (name.part === 'verdict') return value.passed ? 'pass' : 'fail';
          return name.part === 'findings' ? value.findings.join('\n') : undefined;
        case 'text':
          return name.part === 'text' ? value.text : undefined;
        case 'changes':
          switch (name.part) {
            case 'text':
              return value.text ?? undefined;
            case 'summary':
              return value.summary;
            case 'files':
              return value.files;
            case 'lines':
              return value.lines;
            case 'commit':
              return value.commit;
            default:
              return undefined;
          }
        default:
          return value satisfies never;
      }
    }
    default:
      return name satisfies never;
  }
}
