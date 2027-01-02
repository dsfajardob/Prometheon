import type { FlowEdge, FlowNode, FlowTurnDef, StepId } from './bindings';

// The rules every step of a flow keeps, twin of the engine's `flow_engine::custom_turns` and of
// the constants beside `FlowTurnDef` in `flow-contracts`: the same answer on the same input,
// with the same sentences. Characters are Unicode code points, as Rust's `chars()` counts them.

/** The longest name a step may have, in code points (`STEP_NAME_MAX_CHARS`). */
export const STEP_NAME_MAX_CHARS: number = 40;

/** Names the flow protocol keeps for itself; no step id is one of them, in any letter case. */
export const RESERVED_STEP_IDS: readonly string[] = [
  'input', 'round', 'previous', 'given', 'none', 'end', 'next_round',
];

/** What the session was asked, as a source a step takes from (`StepInputDef`). */
export const FLOW_INPUT_SOURCE: string = 'input';

/** Why a step name is refused; `character` is the first one that is not allowed. */
export type StepNameProblem =
  | { readonly kind: 'empty' }
  | { readonly kind: 'too_long' }
  | { readonly kind: 'character'; readonly character: string };

/** Why a step id is refused. */
export type StepIdProblem = 'no_leading_letter' | 'reserved';

/** Rust's `str::trim`: Unicode White_Space off both ends (JS `trim` differs on U+FEFF and U+0085). */
export function trimStepText(text: string): string {
  return text.replace(/^\p{White_Space}+|\p{White_Space}+$/gu, '');
}

/**
 * The code points beyond ASCII a step name never holds (the engine's `REFUSED_NON_ASCII`):
 * controls, white space but U+3000, invisible and direction marks, the end of the specials block.
 * Explicit ranges, no Unicode table, so the two sides cannot drift with a Unicode version.
 */
const REFUSED_NON_ASCII: ReadonlyArray<readonly [number, number]> = [
  [0x80, 0x9f], [0xa0, 0xa0], [0xad, 0xad], [0x1680, 0x1680], [0x2000, 0x200b], [0x200e, 0x200f],
  [0x2028, 0x202f], [0x205f, 0x2064], [0x2066, 0x2069], [0xfeff, 0xfeff], [0xfff9, 0xffff],
];

function isNameCharacter(character: string): boolean {
  const code = character.codePointAt(0) ?? 0;
  if (code < 0x80) return /^[A-Za-z0-9 _-]$/.test(character);
  // A lone surrogate: a Rust string cannot hold one.
  if (code >= 0xd800 && code <= 0xdfff) return false;
  return !REFUSED_NON_ASCII.some(([low, high]) => code >= low && code <= high);
}

/**
 * Checks a step name: 1 to 40 code points once trimmed. An ASCII character is a letter, a digit, a
 * space, `_` or `-`; one beyond ASCII may be of any script, an emoji or a mark, unless refused above.
 */
export function stepNameProblem(name: string): StepNameProblem | null {
  // Code points on purpose, as Rust's `chars()`: an emoji of two code points counts two.
  const characters = Array.from(trimStepText(name));
  if (characters.length === 0) return { kind: 'empty' };
  if (characters.length > STEP_NAME_MAX_CHARS) return { kind: 'too_long' };
  const character = characters.find((c) => !isNameCharacter(c));
  return character === undefined ? null : { kind: 'character', character };
}

/**
 * What a person is told when they write a step name that breaks the rule; `null` when it keeps
 * it. An error only where a person writes the name: in a flow as a whole it is a warning.
 */
export function stepNameError(name: string): string | null {
  const problem = stepNameProblem(name);
  if (problem === null) return null;
  switch (problem.kind) {
    case 'empty':
      return 'A step needs a name';
    case 'too_long':
      return `A step name has at most ${String(STEP_NAME_MAX_CHARS)} characters`;
    case 'character':
      return `A step name uses letters, digits, spaces, _ and - only, not '${problem.character}'`;
    default:
      return problem satisfies never;
  }
}

/** The sentence of `step_name_taken`: two steps of one flow share a name in any letter case. */
export function stepNameTakenError(name: string): string {
  return `Two steps are named '${trimStepText(name)}'`;
}

/** Where a person writes a step name: the name rule's sentence, else the taken one, else `null`. */
export function stepNameRefusal(name: string, otherNames: readonly string[]): string | null {
  const folded = trimStepText(name).toLowerCase();
  const taken = otherNames.some((other) => trimStepText(other).toLowerCase() === folded);
  return stepNameError(name) ?? (taken ? stepNameTakenError(name) : null);
}

/** Checks a step id: it starts with a letter and is none of the reserved names, in any ASCII case. */
export function stepIdProblem(id: string): StepIdProblem | null {
  if (!/^\p{Alphabetic}/u.test(id)) return 'no_leading_letter';
  const folded = id.replace(/[A-Z]/g, (c) => c.toLowerCase());
  return RESERVED_STEP_IDS.includes(folded) ? 'reserved' : null;
}

/** Whether the session waits for the person before the step starts: the switch or the old gate spelling. */
export function stepWaitsForMe(step: Pick<FlowTurnDef, 'wait_for_me' | 'gate'>): boolean {
  return step.wait_for_me === true || step.gate?.kind === 'pre_turn_wait_for_me';
}

/** Whether `node` belongs to `step`, by its step or one of its step tasks. */
export function nodeInStep(node: FlowNode, step: StepId): boolean {
  const meta = node.ui_meta;
  return meta?.turn_id === step || (meta?.turn_tasks ?? []).some((task) => task.turn_id === step);
}

/**
 * The nodes a step ends in: its enabled agents, code nodes, CLIs and flow steps from which no forward edge
 * inside the step leads on to another one, directly or through the step's routers and loops; a
 * handoff to the next round leads nowhere this round.
 */
export function stepLastNodes(
  graph: { readonly nodes: readonly FlowNode[]; readonly edges: readonly FlowEdge[] },
  step: StepId,
  disabled: (node: FlowNode) => boolean,
): FlowNode[] {
  const members = graph.nodes.filter((n) => nodeInStep(n, step) && !disabled(n));
  const returns = new Set(
    members.filter((n) => 'Agent' in n.kind || 'Code' in n.kind || 'Harness' in n.kind || 'SubFlow' in n.kind).map((n) => n.id),
  );
  const handoffs = graph.edges.filter((e) => e.kind === 'Forward' && e.interaction !== 'Conversation' && e.interaction !== 'NextRound');
  const leadsOn = (start: string): boolean => {
    const seen = new Set([start]);
    const todo = [start];
    for (let from = todo.pop(); from !== undefined; from = todo.pop()) {
      for (const edge of handoffs) {
        const next = edge.target_node;
        if (edge.source_node !== from || !members.some((n) => n.id === next) || seen.has(next)) continue;
        seen.add(next);
        if (returns.has(next)) return true;
        todo.push(next);
      }
    }
    return false;
  };
  return members.filter((n) => returns.has(n.id) && !leadsOn(n.id));
}
