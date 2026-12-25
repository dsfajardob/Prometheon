import type {
  AgentId, AgentProfile, DataFieldDef, FlowAgentBindingDef, FlowCodeBindingDef, FlowGraph, FlowId, FlowInterfaceDef, FlowNode,
  FlowSubFlowBindingDef, FlowTurnDef, NodeId, OutputContract, StepId, SubFlowGiven, ValidationDiagnostic,
} from './bindings';
import { isValidDataFieldName } from './agentProfileRules';
import { contextRefProblemText, nodeContracts, parseContextRef, quotedName } from './contextNames';
import {
  BROKEN_RETURN_REF, contextNameProblem, MISSING_REQUIRED_GIVEN, returnKindOk, stepBreakages, templateNames, validateFlowInterface,
} from './handoverRules';
import { trimStepText } from './stepRules';

// The rules of flow steps, the nodes that run another flow: twin of the engine's
// `flow_engine::subflow_validation` and of the constants of `flow_contracts::child_sessions`, with the
// same answers and the same sentences. Both sides run `tests/fixtures/subflow-validation-cases.json`.

/** The most levels of flows below a top flow (`MAX_CHILD_DEPTH`). */
export const MAX_CHILD_DEPTH: number = 3;
/** The most different `(flow, pinned version)` a tree runs below its top flow (`MAX_TREE_FLOWS`). */
export const MAX_TREE_FLOWS: number = 16;
/** The most values a flow step hands its flow (`MAX_GIVEN_BINDINGS`). */
export const MAX_GIVEN_BINDINGS: number = 32;
/** The most characters of the text a flow step hands its flow (`SUBFLOW_INPUT_TEMPLATE_MAX_CHARS`). */
export const SUBFLOW_INPUT_TEMPLATE_MAX_CHARS: number = 8000;
/** The most UTF-8 bytes of a fixed text a flow step hands its flow (`SUBFLOW_GIVEN_VALUE_MAX_BYTES`). */
export const SUBFLOW_GIVEN_VALUE_MAX_BYTES: number = 16384;
/** The sentence of a talk line that ends in a flow step (`TALK_LINE_INTO_SUBFLOW`). */
export const TALK_LINE_INTO_SUBFLOW: string = 'A talk line cannot end in a flow step: nobody asks a flow.';

/** The parts of a flow step these rules read. */
export type SubflowStepDef = Pick<
  FlowSubFlowBindingDef, 'node_id' | 'label' | 'flow_id' | 'pinned_version' | 'output_kind' | 'turn_id' | 'enabled' | 'input_template' | 'given_bindings'
>;
type FlowStepDef = SubflowStepDef;

/** The parts of a flow file these rules read; a `FlowConfigFile` is one. */
export interface SubflowRulesFlow {
  readonly flow_id: FlowId;
  readonly name: string;
  readonly turns: readonly Pick<FlowTurnDef, 'id' | 'order_index' | 'output_kind' | 'step_mode'>[];
  readonly agents: readonly Pick<FlowAgentBindingDef, 'turn_id' | 'output_kind' | 'enabled' | 'turn_tasks'>[];
  readonly code_nodes?: readonly Pick<FlowCodeBindingDef, 'turn_id' | 'output_kind' | 'enabled'>[] | null | undefined;
  readonly subflow_nodes?: readonly FlowStepDef[] | null | undefined;
  readonly interface?: FlowInterfaceDef | null | undefined;
}

/** Finds a flow by id and pinned version (`null`: the flow as it is when the top session starts). */
export type LoadSubflow = (flowId: FlowId, pinnedVersion: number | null) => SubflowRulesFlow | undefined;

/** One flow a flow runs: the flow step's node, the flow and the version it is pinned to. */
export interface FlowUse {
  readonly node_id: NodeId;
  readonly flow_id: FlowId;
  readonly pinned_version: number | null;
}

/** One flow a launch shows inside its top flow (`collectNestedFlowPreview`). */
export interface NestedFlowPreviewRow {
  /** 1 for a flow a step of the top flow runs. */
  readonly depth: number;
  readonly node_id: NodeId;
  readonly step_label: string;
  readonly flow_id: FlowId;
  /** `null`: the flow as it is when the top session starts. */
  readonly pinned_version: number | null;
  /** `null` when the flow was not found. */
  readonly flow_name: string | null;
}

function enabledSteps(flow: SubflowRulesFlow): readonly FlowStepDef[] {
  return (flow.subflow_nodes ?? []).filter((step) => step.enabled !== false);
}

/** The flows `flow` runs: one per enabled flow step, in the order of the file (`flow_uses`). */
export function flowUses(flow: SubflowRulesFlow): FlowUse[] {
  return enabledSteps(flow).map((step) => ({ node_id: step.node_id, flow_id: step.flow_id, pinned_version: step.pinned_version ?? null }));
}

/** A text for a sentence: trimmed, at most `CONTEXT_NAME_MAX_CHARS` characters. */
const shown = (text: string): string => quotedName(trimStepText(text));
/** A label or title for a sentence, the id when it is empty. */
const named = (text: string, id: string): string => shown(text) || id;
const flowName = (flow: SubflowRulesFlow): string => named(flow.name, flow.flow_id);
const flowKey = (flowId: FlowId, pinned: number | null): string => JSON.stringify([flowId, pinned]);

function diagnostic(code: string, message: string, node: NodeId, turn: StepId | null = null): ValidationDiagnostic {
  return { severity: 'error', code, message, node_id: node, ...(turn !== null ? { turn_id: turn } : {}) };
}

/**
 * Every problem of the tree of flows below `top`, each reported on the step of `top` it is found
 * under (`validate_subflow_tree`): a step that runs its own flow, a flow that runs itself through
 * others, more than `MAX_CHILD_DEPTH` levels, more than `MAX_TREE_FLOWS` different flows, a flow
 * `load` does not find, a flow that cannot return what its step needs, a value it requires that the
 * step does not hand and a value this flow reads of the step that it does not return. Each
 * `(flow, pinned version)` is read once, so the walk ends after at most `MAX_TREE_FLOWS + 1` flows.
 */
export function validateSubflowTree(top: SubflowRulesFlow, load: LoadSubflow): ValidationDiagnostic[] {
  const found: ValidationDiagnostic[] = [];
  /** The flows from the top down to the one being read, by the id they were asked for by. */
  const path: Array<readonly [FlowId, SubflowRulesFlow]> = [[top.flow_id, top]];
  /** Every flow a step runs, read or being read, and the levels below each one read to its end. */
  const tree = { seen: new Set<string>(), levels: new Map<string, number>(), full: false };
  const report = (code: string, message: string, entry: NodeId): void => { found.push(diagnostic(code, message, entry)); };
  const walk = (step: FlowStepDef, entry: NodeId): number => {
    const own = path[path.length - 1];
    if (own === undefined) return 0;
    if (step.flow_id === own[0]) {
      report('subflow_self_cycle', 'A step cannot run its own flow.', entry);
      return 0;
    }
    const at = path.findIndex(([id]) => id === step.flow_id);
    if (at >= 0) {
      const name = (i: number): string => {
        const flow = path[i];
        return flow === undefined ? '' : flowName(flow[1]);
      };
      const [outer, inner] = [name(at), name(at + 1)];
      report('subflow_cycle', `'${outer}' runs '${inner}', which runs '${outer}' again: a flow cannot contain itself.`, entry);
      return 0;
    }
    const pinned = step.pinned_version ?? null;
    const target = load(step.flow_id, pinned);
    if (target === undefined) {
      report('subflow_target_missing', `The flow '${shown(step.flow_id)}' that '${named(step.label, step.node_id)}' runs was not found.`, entry);
      return 0;
    }
    if (!returnKindOk(target, step.output_kind)) {
      report('subflow_output_mismatch', `'${flowName(target)}' cannot return ${step.output_kind}, which this place needs.`, entry);
    }
    const [label, to] = [named(step.label, step.node_id), flowName(target)];
    for (const [code, name] of stepBreakages(own[1], step, target)) {
      if (code === MISSING_REQUIRED_GIVEN) report(code, `'${label}' does not hand '${name}', which '${to}' requires.`, entry);
      if (code === BROKEN_RETURN_REF) report(code, `This flow reads '${name}' of '${label}': '${to}' does not return it.`, entry);
    }
    const key = flowKey(step.flow_id, pinned);
    if (tree.seen.has(key)) return 1 + (tree.levels.get(key) ?? 0);
    tree.seen.add(key);
    if (tree.seen.size > MAX_TREE_FLOWS) {
      tree.full = true;
      const most = String(MAX_TREE_FLOWS);
      report('subflow_tree_too_large', `This flow runs more than ${most} different flows inside it; at most ${most} are allowed.`, entry);
      return 1;
    }
    path.push([step.flow_id, target]);
    let deepest = 0;
    for (const inner of enabledSteps(target)) {
      if (tree.full) break;
      deepest = Math.max(deepest, walk(inner, entry));
    }
    path.pop();
    tree.levels.set(key, deepest);
    return 1 + deepest;
  };
  let deepest: { readonly levels: number; readonly node: NodeId } | undefined;
  for (const step of enabledSteps(top)) {
    if (tree.full) break;
    const levels = walk(step, step.node_id);
    if (levels > (deepest?.levels ?? MAX_CHILD_DEPTH)) deepest = { levels, node: step.node_id };
  }
  if (deepest !== undefined) {
    report('subflow_max_depth', `This flow nests ${String(deepest.levels)} levels of flows; at most ${String(MAX_CHILD_DEPTH)} are allowed.`, deepest.node);
  }
  return found;
}

function utf8Bytes(text: string): number {
  let bytes = 0;
  for (const character of text) {
    const code = character.codePointAt(0) ?? 0;
    bytes += code < 0x80 ? 1 : code < 0x800 ? 2 : code < 0x10000 ? 3 : 4;
  }
  return bytes;
}

/** Why a flow step cannot read the name `text` (`Reads::problem`): it is no name, points at nothing, or at a node of a later step. */
type ReadProblem = (text: string) => string | undefined;

/**
 * What one flow step of the step `own` may read: the names `contracts` and `takes` allow, of the
 * nodes of `graph` that run in its own step or an earlier one (by `order_index`, then the file).
 */
function readsOf(graph: Pick<FlowGraph, 'nodes' | 'ui_meta'>, contracts: ReadonlyMap<NodeId, OutputContract>, takes: readonly DataFieldDef[], own: StepId | null): ReadProblem {
  const steps = graph.ui_meta?.turns ?? [];
  const rank = (id: StepId | null | undefined): number => steps.findIndex((s) => s.id === id);
  const later = (a: number, b: number): boolean => {
    const [x, y] = [steps[a], steps[b]];
    return x !== undefined && y !== undefined && (x.order_index > y.order_index || (x.order_index === y.order_index && a > b));
  };
  return (text) => {
    const problem = contextNameProblem(text, contracts, takes);
    if (problem !== undefined) return contextRefProblemText(problem, text);
    const parsed = parseContextRef(text);
    if (!parsed.ok || parsed.ref.root !== 'node') return undefined;
    const { node_id: id } = parsed.ref;
    const theirs = rank(graph.nodes.find((n) => n.id === id)?.ui_meta?.turn_id);
    const step = steps[theirs];
    if (step === undefined || !later(theirs, rank(own))) return undefined;
    return `'${shown(id)}' runs in a later step, '${named(step.title, step.id)}', so it has returned nothing yet`;
  };
}

/**
 * What is wrong with the values a flow step hands its flow, each sentence after the step's name:
 * too many, a name the flow cannot read or names twice, a text too long, or a name of the flow
 * context that cannot be read where the step runs (`reads`).
 */
function givenProblems(given: readonly SubFlowGiven[], reads: ReadProblem): string[] {
  if (given.length > MAX_GIVEN_BINDINGS) {
    return [`hands ${String(given.length)} values to its flow; at most ${String(MAX_GIVEN_BINDINGS)} are allowed.`];
  }
  const names = new Set<string>();
  const found: string[] = [];
  for (const one of given) {
    const name = shown(one.name);
    if (!isValidDataFieldName(one.name)) found.push(`hands a value named '${name}': a name has small letters, digits and _ only.`);
    else if (names.has(one.name)) found.push(`hands '${name}' twice.`);
    names.add(one.name);
    const { value } = one;
    switch (value.from) {
      case 'text':
        if (utf8Bytes(value.text) > SUBFLOW_GIVEN_VALUE_MAX_BYTES) {
          found.push(`hands '${name}' a text longer than ${String(SUBFLOW_GIVEN_VALUE_MAX_BYTES)} bytes.`);
        }
        break;
      case 'context': {
        const problem = reads(value.source);
        if (problem !== undefined) found.push(`hands '${name}': ${problem}.`);
        break;
      }
      default:
        throw new Error(`Unknown given value: ${String(value satisfies never)}`);
    }
  }
  return found;
}

/**
 * The rules of each enabled flow step of `graph` inside its own graph (`subflow_node_problems`): its
 * step allows a flow inside it (`step_disallows_subflow`), the text it hands its flow is at most
 * `SUBFLOW_INPUT_TEMPLATE_MAX_CHARS` characters (`subflow_input_too_long`) with each `{name}` readable
 * (`subflow_input_ref_invalid`) and the values it hands its flow can be read (`subflow_given_invalid`),
 * each name of a node of its own step or an earlier one; then what the flow takes and returns
 * (`validateFlowInterface`).
 */
export function subflowNodeProblems(
  graph: Pick<FlowGraph, 'nodes' | 'ui_meta'>,
  agents: ReadonlyMap<AgentId, Pick<AgentProfile, 'output_contract'>>,
  disabled: (node: FlowNode) => boolean,
): ValidationDiagnostic[] {
  const steps = graph.ui_meta?.turns ?? [];
  const takes = graph.ui_meta?.interface?.takes ?? [];
  const contracts = nodeContracts(graph, agents, disabled);
  const found: ValidationDiagnostic[] = [];
  for (const node of graph.nodes) {
    if (disabled(node) || !('SubFlow' in node.kind)) continue;
    const { input_template: template, given_bindings: given } = node.kind.SubFlow;
    const name = named(node.label, node.id);
    const turn = node.ui_meta?.turn_id ?? null;
    const report = (code: string, message: string): void => { found.push(diagnostic(code, message, node.id, turn)); };
    const reads = readsOf(graph, contracts, takes, turn);
    const step = turn === null ? undefined : steps.find((s) => s.id === turn);
    if (step?.allow_subflow === false) report('step_disallows_subflow', `'${named(step.title, step.id)}' does not allow a flow inside it.`);
    if (template != null && Array.from(template).length > SUBFLOW_INPUT_TEMPLATE_MAX_CHARS) {
      report('subflow_input_too_long', `The text '${name}' hands its flow is longer than ${String(SUBFLOW_INPUT_TEMPLATE_MAX_CHARS)} characters.`);
    } else {
      for (const [, , text] of templateNames(template ?? '')) {
        const problem = reads(text);
        if (problem !== undefined) report('subflow_input_ref_invalid', `'${name}' hands its flow '{${shown(text)}}': ${problem}.`);
      }
    }
    for (const problem of givenProblems(given ?? [], reads)) report('subflow_given_invalid', `'${name}' ${problem}`);
  }
  const iface = graph.ui_meta?.interface;
  for (const { code, message } of iface != null ? validateFlowInterface(iface, contracts) : []) found.push({ severity: 'error', code, message });
  return found;
}

/**
 * The values each enabled flow step of `top` hands that its flow does not take
 * (`subflow_unknown_given`): warnings, the flow reads none of them. A flow `load` does not find is
 * `validateSubflowTree`'s.
 */
export function subflowGivenWarnings(top: SubflowRulesFlow, load: LoadSubflow): ValidationDiagnostic[] {
  const found: ValidationDiagnostic[] = [];
  for (const step of enabledSteps(top)) {
    const target = load(step.flow_id, step.pinned_version ?? null);
    if (target === undefined) continue;
    const takes = new Set((target.interface?.takes ?? []).map((t) => t.name));
    const [label, to] = [named(step.label, step.node_id), flowName(target)];
    for (const name of new Set((step.given_bindings ?? []).map((g) => g.name))) {
      if (takes.has(name)) continue;
      found.push({ ...diagnostic('subflow_unknown_given', `'${label}' hands '${shown(name)}', which '${to}' does not take.`, step.node_id, step.turn_id ?? null), severity: 'warning' });
    }
  }
  return found;
}

/**
 * The flows a session of `top` runs inside, as its launch shows them: one row per enabled flow step,
 * each followed by the rows of the flow it runs, depth first. A flow met again is listed but not
 * opened again, nothing deeper than `MAX_CHILD_DEPTH` is listed and at most `MAX_TREE_FLOWS` flows
 * are opened, so the walk ends whatever the files say; `validateSubflowTree` names what is wrong.
 */
export function collectNestedFlowPreview(top: SubflowRulesFlow, load: LoadSubflow): NestedFlowPreviewRow[] {
  const rows: NestedFlowPreviewRow[] = [];
  const opened = new Set<string>([flowKey(top.flow_id, null)]);
  const walk = (flow: SubflowRulesFlow, depth: number): void => {
    for (const step of enabledSteps(flow)) {
      const pinned = step.pinned_version ?? null;
      const target = load(step.flow_id, pinned);
      rows.push({
        depth, node_id: step.node_id, step_label: named(step.label, step.node_id), flow_id: step.flow_id,
        pinned_version: pinned, flow_name: target === undefined ? null : flowName(target),
      });
      const key = flowKey(step.flow_id, pinned);
      if (target === undefined || depth >= MAX_CHILD_DEPTH || opened.has(key) || opened.size > MAX_TREE_FLOWS) continue;
      opened.add(key);
      walk(target, depth + 1);
    }
  };
  walk(top, 1);
  return rows;
}
