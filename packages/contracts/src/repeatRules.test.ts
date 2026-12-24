import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';
import type { FlowRepeat, NodeId, OutputContract, RepeatMode } from './bindings';
import {
  BREAK_RULE_REASON_MAX_CHARS,
  BREAK_RULES_MAX,
  DEFAULT_KEPT_ROUNDS,
  FAILED_ROUNDS_IN_A_ROW_MAX,
  REPEAT_DEFAULT_MAX_ROUNDS,
  REPEAT_MAX_DELAY_SECS,
  REPEAT_MAX_ROUNDS,
  SESSION_ITEMS_KEPT_ROUNDS,
  STOP_REASON_MAX_CHARS,
  breakRuleProblems,
  repeatProblemText,
  repeatProblems,
  resolveRepeat,
  ruleNameTexts,
} from './repeatRules';

// `tests/fixtures/repeat-cases.json` is the one file the engine's `repeat_problems` and
// `resolved_repeat` tests read too: the same bounds, the same problems, the same sentences.

function record(value: unknown): Record<string, unknown> {
  if (typeof value !== 'object' || value === null || Array.isArray(value)) throw new Error(`not an object: ${JSON.stringify(value)}`);
  return Object.fromEntries(Object.entries(value));
}

function list(value: unknown): readonly unknown[] {
  if (!Array.isArray(value)) throw new Error(`not a list: ${JSON.stringify(value)}`);
  return value;
}

function count(value: unknown): number {
  if (typeof value !== 'number') throw new Error(`not a number: ${JSON.stringify(value)}`);
  return value;
}

/** A repeat of the fixture, read field by field. */
function repeatOf(value: unknown): FlowRepeat {
  const rec = record(value);
  const mode = record(rec['mode']);
  const kinds: Record<string, () => RepeatMode> = {
    once: () => ({ kind: 'once' }),
    rounds: () => ({ kind: 'rounds', count: count(mode['count']) }),
    until_stopped: () => ({ kind: 'until_stopped', max_rounds: count(mode['max_rounds']) }),
  };
  const make = kinds[String(mode['kind'])];
  if (make === undefined) throw new Error(`no such mode: ${JSON.stringify(mode)}`);
  const onFailed = rec['on_failed_step'];
  const { delay_secs: delay, max_duration_ms: duration, max_tokens: tokens } = rec;
  return {
    mode: make(),
    ...(delay !== undefined ? { delay_secs: count(delay) } : {}),
    ...(duration !== undefined ? { max_duration_ms: count(duration) } : {}),
    ...(tokens !== undefined ? { max_tokens: count(tokens) } : {}),
    ...(onFailed === 'go_on' || onFailed === 'wait_for_me' ? { on_failed_step: onFailed } : {}),
    ...(rec['rules'] !== undefined ? {
      rules: list(rec['rules']).map((item) => {
        const rule = record(item);
        const ends = rule['ends'] === 'round' ? 'round' : 'session';
        return { when: String(rule['when']), ends, ...(typeof rule['reason'] === 'string' ? { reason: rule['reason'] } : {}) };
      }),
    } : {}),
  };
}

const SHARED = record(JSON.parse(
  readFileSync(join(dirname(fileURLToPath(import.meta.url)), '..', '..', '..', 'tests', 'fixtures', 'repeat-cases.json'), 'utf8'),
));
const PROBLEMS = list(SHARED['problems']).map(record);
const RESOLVE = list(SHARED['resolve']).map(record);
const SENTENCES = record(SHARED['sentences']);

describe('the rules of repeating rounds (twin of flow_engine::session_engine::rounds)', () => {
  it('keeps the bounds of the shared cases', () => {
    expect(record(SHARED['bounds'])).toEqual({
      max_rounds: REPEAT_MAX_ROUNDS, default_max_rounds: REPEAT_DEFAULT_MAX_ROUNDS, max_delay_secs: REPEAT_MAX_DELAY_SECS,
      break_rules_max: BREAK_RULES_MAX, break_rule_reason_max_chars: BREAK_RULE_REASON_MAX_CHARS, stop_reason_max_chars: STOP_REASON_MAX_CHARS,
      failed_rounds_in_a_row_max: FAILED_ROUNDS_IN_A_ROW_MAX, default_kept_rounds: DEFAULT_KEPT_ROUNDS, session_items_kept_rounds: SESSION_ITEMS_KEPT_ROUNDS,
    });
  });

  it.each(PROBLEMS)('finds the problems of case %#, in order and with the sentences of the engine', (item) => {
    const found = repeatProblems(repeatOf(item['repeat']), item['has_per_card_step'] === true);
    expect(found).toEqual(item['problems']);
    for (const problem of found) expect(repeatProblemText(problem)).toBe(SENTENCES[problem.code]);
  });

  it.each(RESOLVE)('takes the start\'s repeat whole when it has one, else the flow\'s (case %#)', (item) => {
    const read = (value: unknown): FlowRepeat | null => (value === null ? null : repeatOf(value));
    expect(resolveRepeat(read(item['flow']), read(item['start']))).toEqual(read(item['resolved']));
  });
});

describe('the names a break rule reads', () => {
  const contracts = new Map<NodeId, OutputContract>([
    ['risk', { kind: 'verdict' }],
    ['execution', { kind: 'data', json_schema: null, fields: [{ name: 'stocks', field_type: 'number' }] }],
    ['scout', { kind: 'data', json_schema: null }],
  ]);
  const problems = (when: string, reason?: string): string[][] =>
    breakRuleProblems([{ when, ends: 'session', ...(reason !== undefined ? { reason } : {}) }], contracts).map((d) => [d.severity, d.code, d.message]);

  it('reads every dotted name outside quotes and no keyword', () => {
    expect(ruleNameTexts('risk.verdict == "fail.x" and not (execution . stocks <= 0.5) or previous.risk.findings contains \'a\' || round >= 2 && true'))
      .toEqual(['risk.verdict', 'execution.stocks', 'previous.risk.findings', 'round']);
  });

  it('accepts what the flow gives, and says what it does not', () => {
    expect(problems('risk.verdict == "fail" and execution.stocks <= 0 and round >= 2', 'Rejected: {risk.findings}')).toEqual([]);
    expect(problems('trader.verdict == "fail"')).toEqual([['error', 'break_rule_name', "Rule 1: No agent or code node 'trader' is in this flow, or it is switched off"]]);
    expect(problems('execution.cash > 0')).toEqual([['error', 'break_rule_name', "Rule 1: 'execution' does not declare a field 'cash'"]]);
    expect(problems('stocks > 0')).toEqual([['error', 'break_rule_invalid', "Rule 1: 'stocks' needs a part after a dot: a field, text, verdict or findings"]]);
    expect(problems('scout.price > 1')).toEqual([['warning', 'break_rule_unchecked_name', "Rule 1 reads 'scout.price', which 'scout' does not declare. The rule is skipped while that value is missing."]]);
    expect(problems('  ')).toEqual([['error', 'break_rule_empty', 'Rule 1: write a condition.']]);
    expect(problems(`round >= ${'1'.repeat(520)}`)).toEqual([['error', 'break_rule_too_long', 'Rule 1: the condition is longer than 512 characters.']]);
    expect(problems('round >= 2', 'x'.repeat(201))).toEqual([['error', 'break_rule_reason_too_long', 'Rule 1: the reason is longer than 200 characters.']]);
    expect(problems('round >= 2', 'Low: {execution.cash}')).toEqual([['error', 'break_rule_reason_name', "Rule 1: the reason names 'execution.cash': 'execution' does not declare a field 'cash'"]]);
  });
});
