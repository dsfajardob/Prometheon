import {
  BREAK_RULE_CONDITION_MAX_CHARS, BREAK_RULE_REASON_MAX_CHARS, BREAK_RULES_MAX, CONTEXT_NAME_MAX_CHARS, CONTEXT_ROOT_PREVIOUS,
  REPEAT_MAX_ROUNDS, breakRuleFindings, quotedName,
} from '@prometheon/contracts';
import type {
  BreakRule, BreakRuleFinding, ContextRefProblem, NodeId, OutputContract, RepeatProblem, ValidationDiagnostic,
} from '@prometheon/contracts';
import { formatNumber, getLocale, translate } from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';

// The repeat and break rule problems of `@prometheon/contracts` in the language in force: the
// contracts keep the codes and the engine's English sentences, the canvas says them here.

const tr = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);
const count = (n: number): string => formatNumber(n, getLocale());

/** The sentence of a repeat problem, as a flow write or a start refuses with it. */
export function formatRepeatProblem(problem: RepeatProblem): string {
  switch (problem.code) {
    case 'repeat_rounds_too_many': return tr('repeatProblem.rounds', { n: count(REPEAT_MAX_ROUNDS) });
    case 'repeat_delay_too_long': return tr('repeatProblem.delay');
    case 'repeat_limit_zero': return tr('repeatProblem.limitZero');
    case 'repeat_with_cards': return tr('repeatProblem.withCards');
    case 'break_rules_too_many': return tr('repeatProblem.rules', { n: BREAK_RULES_MAX });
    default: return problem satisfies never;
  }
}

/** Why `text` names no value of the flow. */
export function formatContextRefProblem(problem: ContextRefProblem, text: string): string {
  switch (problem.code) {
    case 'empty': return tr('contextRef.empty');
    case 'too_long': return tr('contextRef.tooLong', { n: CONTEXT_NAME_MAX_CHARS });
    case 'no_part': return tr('contextRef.noPart', { name: quotedName(text) });
    case 'root_has_no_part': return tr('contextRef.rootNoPart', { root: problem.root });
    case 'bad_part': return tr('contextRef.badPart', { part: quotedName(problem.part) });
    case 'reserved': return tr('contextRef.reserved', { name: `${CONTEXT_ROOT_PREVIOUS}.${problem.name}` });
    case 'unknown_node': return tr('contextRef.unknownNode', { node: quotedName(problem.node_id) });
    case 'no_such_part': {
      const params = { node: quotedName(problem.node_id), part: quotedName(problem.part) };
      if (problem.kind === 'Verdict') return tr('contextRef.partOfVerdict', params);
      return tr(problem.kind === 'Code' ? 'contextRef.partOfCode' : 'contextRef.partOfText', params);
    }
    case 'undeclared_field': return tr('contextRef.undeclaredField', { node: quotedName(problem.node_id), field: quotedName(problem.field) });
    case 'undeclared_given': return tr('contextRef.undeclaredGiven', { name: quotedName(problem.name) });
    default: return problem satisfies never;
  }
}

/** One break rule finding in words. */
export function breakRuleFindingText(f: BreakRuleFinding): string {
  const rule = { n: f.rule };
  switch (f.code) {
    case 'break_rule_empty': return tr('breakRule.empty', rule);
    case 'break_rule_too_long': return tr('breakRule.tooLong', { ...rule, max: BREAK_RULE_CONDITION_MAX_CHARS });
    case 'break_rule_reason_too_long': return tr('breakRule.reasonTooLong', { ...rule, max: BREAK_RULE_REASON_MAX_CHARS });
    case 'break_rule_invalid':
    case 'break_rule_name': return tr('breakRule.name', { ...rule, problem: formatContextRefProblem(f.problem, f.text) });
    case 'break_rule_reason_name':
      return tr('breakRule.reasonName', { ...rule, name: quotedName(f.text), problem: formatContextRefProblem(f.problem, f.text) });
    case 'break_rule_unchecked_name': return tr('breakRule.unchecked', { ...rule, name: quotedName(f.text), node: quotedName(f.node_id) });
    default: return f satisfies never;
  }
}

/** The problems of a flow's break rules in words, each with the number of its rule (from 1). */
export function breakRuleDiagnostics(
  rules: readonly BreakRule[],
  contracts: ReadonlyMap<NodeId, OutputContract>,
): (ValidationDiagnostic & { readonly rule: number })[] {
  return breakRuleFindings(rules, contracts).map((f) => ({
    rule: f.rule, code: f.code, severity: f.code === 'break_rule_unchecked_name' ? 'warning' : 'error', message: breakRuleFindingText(f),
  }));
}
