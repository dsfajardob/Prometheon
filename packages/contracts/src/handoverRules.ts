import type {
  DataFieldDef, DataFieldType, FlowAgentBindingDef, FlowCodeBindingDef, FlowContextSnapshot, FlowGraph, FlowId, FlowInterfaceBreakage,
  FlowInterfaceDef, FlowNode, FlowReturnDef, FlowSubFlowBindingDef, FlowTurnDef, FlowUsageRef, NodeId, OutputContract, OutputKind, Value,
} from './bindings';
import { dataFieldFindings, dataFieldFindingText, isValidDataFieldName } from './agentProfileRules';
import type { DataFieldFinding } from './agentProfileRules';
import { checkContextRef, checkContextRefWithTakes, contextRefProblemText, parseContextRef, quotedName, resolveContextRef } from './contextNames';
import type { ContextRefProblem } from './contextNames';
import { trimStepText } from './stepRules';

/** The parts of a flow step the subflow and handover rules read. */
export type SubflowStepDef = Pick<
  FlowSubFlowBindingDef, 'node_id' | 'label' | 'flow_id' | 'pinned_version' | 'output_kind' | 'turn_id' | 'enabled' | 'input_template' | 'given_bindings'
>;

/** The parts of a flow file the subflow and handover rules read; a `FlowConfigFile` is one. */
export interface SubflowRulesFlow {
  readonly flow_id: FlowId;
  readonly name: string;
  readonly turns: readonly Pick<FlowTurnDef, 'id' | 'order_index' | 'output_kind' | 'step_mode'>[];
  readonly agents: readonly Pick<FlowAgentBindingDef, 'turn_id' | 'output_kind' | 'enabled' | 'turn_tasks'>[];
  readonly code_nodes?: readonly Pick<FlowCodeBindingDef, 'turn_id' | 'output_kind' | 'enabled'>[] | null | undefined;
  readonly subflow_nodes?: readonly SubflowStepDef[] | null | undefined;
  readonly interface?: FlowInterfaceDef | null | undefined;
}

// Team handovers: twin of the engine's `flow_engine::handover` (and of `interface_problems` and
// `return_kind_ok` of `flow_engine::subflow_validation`) and of the bounds of
// `flow_contracts::handovers`, with the same answers. Both sides run `tests/fixtures/handover-cases.json`.

/** The bounds of `flow_contracts::handovers`. */
export const FLOW_RETURNS_MAX: number = 40;
export const HANDOVER_ASSETS_MAX: number = 100;
export const HANDOVER_DELIVERIES_MAX: number = 32;
export const HANDOVER_OPEN_ITEMS_MAX: number = 50;
export const HANDOVER_NOTE_MAX_CHARS: number = 32_000;
export const HANDOVER_NOTE_TEXT_MAX_CHARS: number = 12_000;
export const SUBFLOW_INPUT_MAX_CHARS: number = 64_000;
export const HANDOVERS_PAGE_MAX: number = 200;
/** What every flow step returns whatever its flow declares; no return takes these names. */
export const RESERVED_HANDOVER_FIELDS: readonly string[] = ['status', 'reason', 'handover', 'session'];
/** What a flow that works cards returns whatever it declares: `summary` is text, the rest lists. */
export const CARD_FLOW_RETURNS: readonly string[] = ['spec', 'cards', 'delivery', 'summary', 'open', 'assets'];
/** The codes of `stepBreakages`. */
export const MISSING_REQUIRED_GIVEN: string = 'subflow_missing_required_given';
export const INCOMPATIBLE_RETURN_KIND: string = 'subflow_incompatible_return_kind';
export const BROKEN_RETURN_REF: string = 'subflow_broken_return_ref';

/** One problem of what a flow takes and returns. */
export interface FlowInterfaceProblem {
  readonly code: string;
  readonly message: string;
}

/** One problem of what a flow takes and returns, as a code and the names it is about (`name`: shown, quoted). */
export type FlowInterfaceFinding =
  | { readonly code: 'flow_takes_invalid'; readonly why: string; readonly field?: DataFieldFinding }
  | { readonly code: 'flow_returns_too_many'; readonly max: number }
  | { readonly code: 'flow_return_name_invalid' | 'flow_return_name_reserved' | 'flow_return_duplicate'; readonly name: string }
  | { readonly code: 'flow_return_source_invalid'; readonly name: string; readonly problem: ContextRefProblem; readonly text: string };

const shown = (text: string): string => quotedName(trimStepText(text));

/** Whether a flow works cards: one of its steps runs once per card. */
export function isCardFlow(steps: readonly Pick<FlowTurnDef, 'step_mode'>[]): boolean {
  return steps.some((step) => step.step_mode === 'per_card_loop');
}

/** What a flow with `def` declares it returns, at most `FLOW_RETURNS_MAX`. */
export function declaredReturns(def: FlowInterfaceDef | null | undefined): readonly FlowReturnDef[] {
  return (def?.returns ?? []).slice(0, FLOW_RETURNS_MAX);
}

const field = (name: string, field_type: DataFieldType): DataFieldDef => ({ name, field_type, required: false });

/**
 * What a flow step running `target` returns: its declared and card fields and `status`, `reason`,
 * `handover`, `session`; any field when `target` is unknown or returns nothing fixed.
 */
export function subflowContract(target: SubflowRulesFlow | undefined): OutputContract {
  const declared = declaredReturns(target?.interface);
  const cards = target !== undefined && isCardFlow(target.turns);
  if (!cards && declared.length === 0) return { kind: 'data', json_schema: null };
  const fields = [
    ...declared.map((r) => field(r.name, r.field_type)),
    ...(cards ? CARD_FLOW_RETURNS.map((n) => field(n, n === 'summary' ? 'text' : 'list')) : []),
    ...RESERVED_HANDOVER_FIELDS.map((n) => field(n, 'text')),
  ];
  return { kind: 'data', json_schema: null, fields };
}

/**
 * What the last step of `flow` may return: the step with the highest `order_index`, the one listed
 * last among equals. Its declared kind, else a kind one of its enabled agents, code nodes or flow
 * steps returns (`Any` when an agent's is unknown). Nothing when the flow has no step.
 */
function lastStepKinds(flow: SubflowRulesFlow): OutputKind[] {
  let last: SubflowRulesFlow['turns'][number] | undefined;
  for (const step of flow.turns) if (last === undefined || step.order_index >= last.order_index) last = step;
  if (last === undefined) return [];
  if (last.output_kind != null) return [last.output_kind];
  const here = last.id;
  const kinds: Array<OutputKind | null | undefined> = [];
  for (const agent of flow.agents) {
    if (agent.enabled === false) continue;
    const task = agent.turn_tasks?.find((t) => t.turn_id === here);
    if (task !== undefined) kinds.push(task.output_kind ?? agent.output_kind);
    else if (agent.turn_id === here) kinds.push(agent.output_kind);
  }
  for (const code of flow.code_nodes ?? []) if (code.enabled !== false && code.turn_id === here) kinds.push(code.output_kind);
  for (const step of flow.subflow_nodes ?? []) if (step.enabled !== false && step.turn_id === here) kinds.push(step.output_kind);
  return kinds.map((kind) => kind ?? 'Any');
}

/**
 * Whether a flow step that runs `flow` can return as `want` (`return_kind_ok`). A flow that works
 * cards never gives a verdict or cards; one that declares returns gives data, and cards when it
 * returns `cards`; any flow gives what its last step returns, and a flow that makes assets fills a
 * place for code: its files are work in the folder.
 */
export function returnKindOk(flow: SubflowRulesFlow, want: OutputKind): boolean {
  const declared = declaredReturns(flow.interface);
  if (isCardFlow(flow.turns)) return want !== 'Verdict' && want !== 'Cards';
  const gives = (kind: OutputKind): boolean => kind === 'Any' || kind === want || (want === 'Code' && kind === 'Asset');
  return want === 'Any' || (want === 'Data' && declared.length > 0) || (want === 'Cards' && declared.some((r) => r.name === 'cards'))
    || lastStepKinds(flow).some(gives);
}

/** Why the text of a name of a flow's context cannot be read there, if it cannot (`ref_problem`). */
export function contextNameProblem(
  text: string,
  contracts: ReadonlyMap<NodeId, OutputContract>,
  takes: readonly Pick<DataFieldDef, 'name'>[],
): ContextRefProblem | undefined {
  const parsed = parseContextRef(text);
  if (!parsed.ok) return parsed.problem;
  const check = checkContextRefWithTakes(parsed.ref, contracts, takes);
  return check.check === 'refused' ? check.problem : undefined;
}

/**
 * What is wrong with what a flow takes and returns (`interface_problems`): a bad value it takes, too
 * many returns, a return named unlike a field, like what every flow step returns or twice, or read
 * from a name of the flow context that cannot be read (`contracts` of its nodes).
 */
export function flowInterfaceFindings(def: FlowInterfaceDef, contracts: ReadonlyMap<NodeId, OutputContract>): FlowInterfaceFinding[] {
  const [takes, returns] = [def.takes ?? [], def.returns ?? []];
  const found: FlowInterfaceFinding[] = [];
  if (takes.length > 0) {
    for (const taken of dataFieldFindings(takes)) found.push({ code: 'flow_takes_invalid', why: dataFieldFindingText(taken), field: taken });
  }
  if (returns.length > FLOW_RETURNS_MAX) return [{ code: 'flow_returns_too_many', max: FLOW_RETURNS_MAX }];
  const names = new Set<string>();
  for (const one of returns) {
    const name = shown(one.name);
    const wrong = !isValidDataFieldName(one.name)
      ? 'flow_return_name_invalid'
      : RESERVED_HANDOVER_FIELDS.includes(one.name)
        ? 'flow_return_name_reserved'
        : names.has(one.name) ? 'flow_return_duplicate' : undefined;
    names.add(one.name);
    if (wrong !== undefined) found.push({ code: wrong, name });
    const problem = contextNameProblem(one.source, contracts, takes);
    if (problem !== undefined) found.push({ code: 'flow_return_source_invalid', name, problem, text: one.source });
  }
  return found;
}

/** A finding of `flowInterfaceFindings` in the engine's words. */
export function flowInterfaceFindingText(f: FlowInterfaceFinding): string {
  switch (f.code) {
    case 'flow_takes_invalid': return `What this flow takes: ${f.why}`;
    case 'flow_returns_too_many': return `This flow returns more than ${String(f.max)} values.`;
    case 'flow_return_name_invalid': return `This flow returns '${f.name}': it is not a field name.`;
    case 'flow_return_name_reserved': return `This flow returns '${f.name}': every flow step returns it.`;
    case 'flow_return_duplicate': return `This flow returns '${f.name}': it is returned twice.`;
    case 'flow_return_source_invalid': return `This flow returns '${f.name}': ${contextRefProblemText(f.problem, f.text)}.`;
    default: return f satisfies never;
  }
}

/** `flowInterfaceFindings` in the engine's words. */
export function validateFlowInterface(def: FlowInterfaceDef, contracts: ReadonlyMap<NodeId, OutputContract>): FlowInterfaceProblem[] {
  return flowInterfaceFindings(def, contracts).map((f) => ({ code: f.code, message: flowInterfaceFindingText(f) }));
}

/** Each `{name}` of `template` shaped like a name of the flow context: its braces' range and the name. */
export function templateNames(template: string): Array<readonly [start: number, end: number, name: string]> {
  const found: Array<readonly [number, number, string]> = [];
  let at = 0;
  for (;;) {
    const open = template.indexOf('{', at);
    if (open < 0) break;
    const close = template.indexOf('}', open + 1);
    if (close < 0) break;
    const inner = template.slice(open + 1, close);
    const again = inner.lastIndexOf('{');
    at = again < 0 ? close + 1 : open + 1 + again;
    if (again < 0 && /^[A-Za-z0-9_.-]+$/.test(inner)) found.push([open, close + 1, inner]);
  }
  return found;
}

/** At most `max` characters (code points) of `text`. */
const cut = (text: string, max: number): string => {
  const chars = Array.from(text);
  return chars.length > max ? chars.slice(0, max).join('') : text;
};
const textOf = (value: Value): string => (typeof value === 'string' ? value : JSON.stringify(value));

/** `text` in a block fenced by more backticks than it holds in a row, on lines of its own. */
function fenced(out: string, text: string): string {
  let longest = 0;
  for (const run of text.matchAll(/`+/g)) longest = Math.max(longest, run[0].length);
  const fence = '`'.repeat(Math.max(longest, 2) + 1);
  return `${out.length > 0 && !out.endsWith('\n') ? `${out}\n` : out}${fence}\n${text}\n${fence}\n`;
}

/**
 * The brief a flow step hands its flow: each `{name}` of `template` replaced by its value in
 * `context` (fenced unless `input` or `round`; nothing while it has none), bounded.
 */
export function renderSubflowInputTemplate(template: string, context: FlowContextSnapshot): string {
  let [out, at] = ['', 0];
  for (const [start, end, text] of templateNames(template)) {
    out += template.slice(at, start);
    at = end;
    const parsed = parseContextRef(text);
    if (!parsed.ok) {
      out += template.slice(start, end);
      continue;
    }
    const value = resolveContextRef(parsed.ref, context);
    if (value === undefined) continue;
    out = parsed.ref.root === 'input' || parsed.ref.root === 'round' ? out + textOf(value) : fenced(out, textOf(value));
  }
  return cut(out + template.slice(at), SUBFLOW_INPUT_MAX_CHARS);
}

/**
 * The brief of the flow step `nodeId` with no text of its own, so a plain chain needs no setup: the
 * session's input, then the fenced handover of each flow step of the step before, under its label.
 */
export function buildDefaultSubflowInput(
  graph: Pick<FlowGraph, 'nodes' | 'ui_meta'>,
  nodeId: NodeId,
  context: FlowContextSnapshot,
  disabled: (node: FlowNode) => boolean,
): string {
  const steps = graph.ui_meta?.turns ?? [];
  const own = graph.nodes.find((n) => n.id === nodeId)?.ui_meta?.turn_id;
  const order = steps.find((s) => s.id === own)?.order_index;
  let before: FlowTurnDef | undefined;
  for (const step of steps) if (order !== undefined && step.order_index < order && (before === undefined || step.order_index >= before.order_index)) before = step;
  let out = context.input;
  for (const node of graph.nodes) {
    if (before === undefined || node.ui_meta?.turn_id !== before.id || disabled(node) || !('SubFlow' in node.kind)) continue;
    const note = resolveContextRef({ root: 'node', node_id: node.id, part: 'handover' }, context);
    if (note === undefined) continue;
    const label = cut((trimStepText(node.label) || trimStepText(node.id)).replace(/[\n\r]/g, ' '), 200);
    out = fenced(`${out}\n\nFrom ${label}:\n`, textOf(note));
  }
  return cut(out, SUBFLOW_INPUT_MAX_CHARS);
}

/** What the flow step `nodeId` will hand its flow with `context`: its own text filled, else the default brief. */
export function previewSubflowInput(
  graph: Pick<FlowGraph, 'nodes' | 'ui_meta'>,
  nodeId: NodeId,
  context: FlowContextSnapshot,
  disabled: (node: FlowNode) => boolean,
): string {
  const node = graph.nodes.find((n) => n.id === nodeId);
  const template = node !== undefined && 'SubFlow' in node.kind ? node.kind.SubFlow.input_template : null;
  return template != null && trimStepText(template).length > 0
    ? renderSubflowInputTemplate(template, context)
    : buildDefaultSubflowInput(graph, nodeId, context, disabled);
}

function uses(target: FlowId, flows: readonly SubflowRulesFlow[]): Array<readonly [SubflowRulesFlow, SubflowStepDef]> {
  return flows.filter((f) => f.flow_id !== target).flatMap((flow) => (flow.subflow_nodes ?? []).filter((s) => s.flow_id === target).map((s) => [flow, s] as const));
}

const usage = (flow: SubflowRulesFlow, step: SubflowStepDef): FlowUsageRef => ({
  flow_id: flow.flow_id, flow_name: flow.name, node_id: step.node_id, node_label: step.label,
  ...(step.pinned_version != null ? { pinned_version: step.pinned_version } : {}),
});

/** Where the flow `target` is used ("Used by"): every flow step of the other `flows` that runs it. */
export function collectFlowUsages(target: FlowId, flows: readonly SubflowRulesFlow[]): FlowUsageRef[] {
  return uses(target, flows).map(([flow, step]) => usage(flow, step));
}

/** Every unpinned use of `target` in `flows` its interface now breaks (`stepBreakages`). */
export function checkInterfaceBreakage(target: SubflowRulesFlow, flows: readonly SubflowRulesFlow[]): FlowInterfaceBreakage[] {
  return uses(target.flow_id, flows).filter(([, step]) => step.pinned_version == null)
    .flatMap(([flow, step]) => stepBreakages(flow, step, target).map(([code, name]) => ({ usage: usage(flow, step), code, name })));
}

/**
 * What breaks `step` of `parent` that runs `target`, each once and sorted: a required value not
 * handed, a type `target` cannot give, a value of the step `parent` reads that `target` does not return.
 */
export function stepBreakages(parent: SubflowRulesFlow, step: SubflowStepDef, target: SubflowRulesFlow): Array<readonly [code: string, name: string]> {
  const found = new Map<string, readonly [string, string]>();
  const add = (code: string, name: string): void => { found.set(JSON.stringify([code, name]), [code, name]); };
  const handed = new Set((step.given_bindings ?? []).map((g) => g.name));
  for (const take of target.interface?.takes ?? []) if (take.required === true && !handed.has(take.name)) add(MISSING_REQUIRED_GIVEN, take.name);
  if (!returnKindOk(target, step.output_kind)) add(INCOMPATIBLE_RETURN_KIND, step.output_kind);
  const contracts = new Map([[step.node_id, subflowContract(target)]]);
  const names = declaredReturns(parent.interface).map((r) => r.source);
  for (const other of parent.subflow_nodes ?? []) {
    names.push(...templateNames(other.input_template ?? '').map(([, , name]) => name));
    for (const given of other.given_bindings ?? []) if (given.value.from === 'context') names.push(given.value.source);
  }
  for (const text of names) {
    const parsed = parseContextRef(text);
    if (!parsed.ok || (parsed.ref.root !== 'node' && parsed.ref.root !== 'previous') || parsed.ref.node_id !== step.node_id) continue;
    if (checkContextRef(parsed.ref, contracts).check === 'refused') add(BROKEN_RETURN_REF, parsed.ref.part);
  }
  return [...found.entries()].sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0)).map(([, item]) => item);
}
