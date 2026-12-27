import type { BreakRule, FlowRepeat, NodeId, OutputContract, RepeatMode, ValidationDiagnostic } from './bindings';
import { checkContextRef, contextRefProblemText, parseContextRef, quotedName } from './contextNames';
import type { ContextRefProblem } from './contextNames';
import { trimStepText } from './stepRules';

// The rules of repeating rounds: twin of `flow_engine::session_engine::rounds` (`repeat_problems`,
// `resolved_repeat`), of the bounds of `flow_contracts::repeat` and of the names a break rule
// reads (`break_rules::break_rule_problems`), with the same answers and the same sentences. Both
// sides run `tests/fixtures/repeat-cases.json`. Characters are Unicode code points.

/** The highest number of rounds a flow file or a start may hold. */
export const REPEAT_MAX_ROUNDS: number = 10_000;
/** The number of rounds "until stopped" starts with in a form. */
export const REPEAT_DEFAULT_MAX_ROUNDS: number = 100;
/** The longest wait between two rounds: 24 hours. */
export const REPEAT_MAX_DELAY_SECS: number = 86_400;
/** The most break rules one flow holds. */
export const BREAK_RULES_MAX: number = 20;
/** The most characters of a break rule's reason, as written. */
export const BREAK_RULE_REASON_MAX_CHARS: number = 200;
/** The most characters of a break rule's condition (`conditions.rs::MAX_CONDITION_LEN`). */
export const BREAK_RULE_CONDITION_MAX_CHARS: number = 512;
/** The most characters of the sentence a stop keeps and shows. */
export const STOP_REASON_MAX_CHARS: number = 500;
/** Failed rounds in a row after which a session that goes on after a failed step waits for the person. */
export const FAILED_ROUNDS_IN_A_ROW_MAX: number = 3;
/** How many rounds keep their details when the settings do not say (`AppSettings.kept_rounds`). */
export const DEFAULT_KEPT_ROUNDS: number = 200;
/** How many rounds of turn items the session itself keeps. */
export const SESSION_ITEMS_KEPT_ROUNDS: number = 20;

/** A limit of a repeat that cannot be 0. */
export type RepeatLimitField = 'max_duration_ms' | 'max_tokens';

/** Why a flow cannot repeat as written (the engine's `RepeatProblem`); `code` is the diagnostic's. */
export type RepeatProblem =
  | { readonly code: 'repeat_rounds_too_many' }
  | { readonly code: 'repeat_delay_too_long' }
  | { readonly code: 'repeat_limit_zero'; readonly field: RepeatLimitField }
  | { readonly code: 'repeat_with_cards' }
  | { readonly code: 'break_rules_too_many' };

const LIMIT_FIELDS: readonly RepeatLimitField[] = ['max_duration_ms', 'max_tokens'];

function roundsOf(mode: RepeatMode): number {
  switch (mode.kind) {
    case 'once':
      return 1;
    case 'rounds':
      return mode.count;
    case 'until_stopped':
      return mode.max_rounds;
    default:
      return mode satisfies never;
  }
}

/** The problems of `repeat`, in this order: rounds, wait, the time limit, the token limit, a per-card step, the number of rules. */
export function repeatProblems(repeat: FlowRepeat, hasPerCardStep: boolean): RepeatProblem[] {
  const found: RepeatProblem[] = [];
  if (roundsOf(repeat.mode) > REPEAT_MAX_ROUNDS) found.push({ code: 'repeat_rounds_too_many' });
  if ((repeat.delay_secs ?? 0) > REPEAT_MAX_DELAY_SECS) found.push({ code: 'repeat_delay_too_long' });
  for (const field of LIMIT_FIELDS) if (repeat[field] === 0) found.push({ code: 'repeat_limit_zero', field });
  if (hasPerCardStep) found.push({ code: 'repeat_with_cards' });
  if ((repeat.rules?.length ?? 0) > BREAK_RULES_MAX) found.push({ code: 'break_rules_too_many' });
  return found;
}

/** The sentence of a problem, the one a flow write or a start refuses with. */
export function repeatProblemText(problem: RepeatProblem): string {
  switch (problem.code) {
    case 'repeat_rounds_too_many':
      return 'A flow repeats at most 10,000 rounds.';
    case 'repeat_delay_too_long':
      return 'The wait between rounds is at most 24 hours.';
    case 'repeat_limit_zero':
      return 'A limit of 0 would stop the session before it starts. Leave it empty for no limit.';
    case 'repeat_with_cards':
      return 'A flow with a step that runs once per card cannot repeat: its rounds already go on while cards are left.';
    case 'break_rules_too_many':
      return 'A flow has at most 20 break rules.';
    default:
      return problem satisfies never;
  }
}

/** The start's repeat when it chose one, else the flow's (`resolved_repeat`); `null`: the session runs once. */
export function resolveRepeat(flow: FlowRepeat | null | undefined, start: FlowRepeat | null | undefined): FlowRepeat | null {
  return start ?? flow ?? null;
}

/** Whether `repeat` says nothing a flow without one does not: once, no wait, no rules and no limits. */
export function repeatSaysNothing(repeat: FlowRepeat): boolean {
  return repeat.mode.kind === 'once' && (repeat.delay_secs ?? 0) === 0 && (repeat.on_failed_step ?? 'wait_for_me') === 'wait_for_me'
    && (repeat.rules?.length ?? 0) === 0 && repeat.max_duration_ms == null && repeat.max_tokens == null;
}

const KEYWORDS: ReadonlySet<string> = new Set(['true', 'false', 'null', 'and', 'or', 'not', 'in', 'contains']);
const NAME = /[A-Za-z_][A-Za-z0-9_-]*(?:\s*\.\s*[A-Za-z0-9_-]+)*/y;

/**
 * The names a condition reads, as written: every dotted word outside quotes that is no keyword.
 * Only the names are read here; the daemon's check answers for the rest of the grammar.
 */
export function ruleNameTexts(when: string): string[] {
  const names: string[] = [];
  let i = 0;
  while (i < when.length) {
    const ch = when.charAt(i);
    if (ch === '"' || ch === "'") {
      i += 1;
      while (i < when.length && when.charAt(i) !== ch) i += when.charAt(i) === '\\' ? 2 : 1;
      i += 1;
    } else if (/[0-9]/.test(ch)) {
      while (i < when.length && /[0-9.]/.test(when.charAt(i))) i += 1;
    } else if (/[A-Za-z_]/.test(ch)) {
      NAME.lastIndex = i;
      const word = NAME.exec(when)?.[0] ?? ch;
      i += word.length;
      if (!KEYWORDS.has(word)) names.push(word.replace(/\s+/g, ''));
    } else {
      i += 1;
    }
  }
  return names;
}

const chars = (text: string): number => Array.from(text).length;

/** The problem of a name the flow cannot give a value for, or `null`. */
function nameProblem(text: string, contracts: ReadonlyMap<NodeId, OutputContract>): ContextRefProblem | null {
  const parsed = parseContextRef(text);
  if (!parsed.ok) return parsed.problem;
  const checked = checkContextRef(parsed.ref, contracts);
  return checked.check === 'refused' ? checked.problem : null;
}

/** One problem of a break rule as data (`rule` counts from 1), for a caller to put into words. */
export type BreakRuleFinding = { readonly rule: number } & (
  | { readonly code: 'break_rule_empty' | 'break_rule_too_long' | 'break_rule_reason_too_long' }
  | { readonly code: 'break_rule_invalid' | 'break_rule_name' | 'break_rule_reason_name'; readonly text: string; readonly problem: ContextRefProblem }
  | { readonly code: 'break_rule_unchecked_name'; readonly text: string; readonly node_id: NodeId }
);

/**
 * What is wrong with the break rules of a flow, by rule: an empty or too long condition, a name it
 * reads that no node gives (`contracts` from `nodeContracts`), a too long reason or a name the
 * reason quotes that no node gives. A name of data with no declared fields only warns.
 */
export function breakRuleFindings(rules: readonly BreakRule[], contracts: ReadonlyMap<NodeId, OutputContract>): BreakRuleFinding[] {
  const found: BreakRuleFinding[] = [];
  rules.forEach((rule, idx) => {
    const n = idx + 1;
    const when = trimStepText(rule.when);
    if (when.length === 0) found.push({ rule: n, code: 'break_rule_empty' });
    else if (chars(when) > BREAK_RULE_CONDITION_MAX_CHARS) found.push({ rule: n, code: 'break_rule_too_long' });
    else {
      for (const text of ruleNameTexts(when)) {
        const parsed = parseContextRef(text);
        if (!parsed.ok) {
          found.push({ rule: n, code: 'break_rule_invalid', text, problem: parsed.problem });
          continue;
        }
        const { ref } = parsed;
        const checked = checkContextRef(ref, contracts);
        if (checked.check === 'refused') found.push({ rule: n, code: 'break_rule_name', text, problem: checked.problem });
        else if (checked.check === 'unchecked' && (ref.root === 'node' || ref.root === 'previous')) {
          found.push({ rule: n, code: 'break_rule_unchecked_name', text, node_id: ref.node_id });
        }
      }
    }
    const reason = rule.reason ?? '';
    if (chars(reason) > BREAK_RULE_REASON_MAX_CHARS) found.push({ rule: n, code: 'break_rule_reason_too_long' });
    else {
      for (const [, text = ''] of reason.matchAll(/\{([^{}]*)\}/g)) {
        const problem = nameProblem(text, contracts);
        if (problem !== null) found.push({ rule: n, code: 'break_rule_reason_name', text, problem });
      }
    }
  });
  return found;
}

/** A finding's sentence, the one the engine writes: a warning only for a name of data with no declared fields. */
function breakRuleFindingText(f: BreakRuleFinding): string {
  const n = `Rule ${String(f.rule)}`;
  switch (f.code) {
    case 'break_rule_empty': return `${n}: write a condition.`;
    case 'break_rule_too_long': return `${n}: the condition is longer than 512 characters.`;
    case 'break_rule_reason_too_long': return `${n}: the reason is longer than 200 characters.`;
    case 'break_rule_invalid':
    case 'break_rule_name': return `${n}: ${contextRefProblemText(f.problem, f.text)}`;
    case 'break_rule_reason_name': return `${n}: the reason names '${quotedName(f.text)}': ${contextRefProblemText(f.problem, f.text)}`;
    case 'break_rule_unchecked_name':
      return `${n} reads '${quotedName(f.text)}', which '${quotedName(f.node_id)}' does not declare. The rule is skipped while that value is missing.`;
    default: return f satisfies never;
  }
}

/** `breakRuleFindings` as diagnostics in the engine's words. */
export function breakRuleProblems(rules: readonly BreakRule[], contracts: ReadonlyMap<NodeId, OutputContract>): ValidationDiagnostic[] {
  return breakRuleFindings(rules, contracts).map((f): ValidationDiagnostic => ({
    severity: f.code === 'break_rule_unchecked_name' ? 'warning' : 'error', code: f.code, message: breakRuleFindingText(f),
  }));
}
