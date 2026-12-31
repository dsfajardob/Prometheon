import { describe, expect, it } from 'vitest';
import type { InvocationRecord } from '@prometheon/contracts';
import { makeSession, makeTurn } from '@prometheon/domain/testing';
import { agentTries, consultRunWords, inspectedInvocationFacts } from './inspectorFacts';
import { translate } from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';

const SESSION = 'ses_tries';
function rec(id: string, over: Partial<InvocationRecord> = {}): InvocationRecord {
  return {
    id, run_id: 'run_1', node_id: 'worker', agent_id: 'agt_cli_claude', iteration: 1, is_demo: false, succeeded: true,
    started_at_utc_ms: 1_000, duration_ms: 1_000, input_tokens: 100, output_tokens: 10, incomplete_metrics: false,
    kind: 'work', session_id: SESSION, turn_id: 'trn_exec', ...over,
  };
}

describe('the agent\'s tries in a step (FINDINGS #21)', () => {
  // The run that asked, then the run that went on after the answer: two runs of one step's work.
  const ASKED = rec('inv_ask', { run_id: 'run_a', succeeded: false, error_class: 'cancelled', started_at_utc_ms: 1_000, duration_ms: 3_120, input_tokens: 2_540, output_tokens: 148 });
  const AFTER = rec('inv_after', { run_id: 'run_b', started_at_utc_ms: 13_000, duration_ms: 4_238, input_tokens: 2_724, output_tokens: 319 });

  it('lists every run of the same work oldest first, across the runs that resumed it, and leaves other work out', () => {
    const records = [
      AFTER, ASKED,
      rec('inv_consult', { kind: 'consult', started_at_utc_ms: 5_000 }),
      rec('inv_other_card', { card_id: 'crd_2', started_at_utc_ms: 6_000 }),
      rec('inv_other_step', { turn_id: 'trn_other', started_at_utc_ms: 7_000 }),
      rec('inv_round_2', { iteration: 2, started_at_utc_ms: 8_000 }),
    ];
    expect(agentTries({ id: SESSION }, 'inv_after', records, [])).toEqual([
      { invocationId: 'inv_ask', outcome: 'stopped', durationMs: 3_120, tokens: 2_688 },
      { invocationId: 'inv_after', outcome: 'succeeded', durationMs: 4_238, tokens: 3_043 },
    ]);
    // A run still going comes last; a failed one says so.
    const live = { invocationId: 'inv_live', turnId: 'trn_exec', cardId: null, agentId: 'agt_cli_claude', nodeId: 'worker', kind: 'work' as const };
    expect(agentTries({ id: SESSION }, 'inv_live', [rec('inv_fail', { succeeded: false, error_class: 'timeout' })], [live]).map((t) => t.outcome)).toEqual(['failed', 'running']);
  });

  it('hands the agent\'s own runs as the total only when they are exactly these tries (FINDINGS #42)', () => {
    const session = makeSession({
      id: SESSION,
      turns: [makeTurn({
        id: 'trn_exec', session_id: SESSION, title: 'Execute',
        agents: [{ agent_id: 'agt_cli_claude', agent_name: 'Claude Code', agent_role: 'CLI', model_label: 'claude-sonnet-5-5', status: 'Done', duration_ms: 17_000, tokens: { input_tokens: 5_264, output_tokens: 467 }, cached_tokens: 0, consult_targets: [], incomplete_metrics: false }],
      })],
    });
    const facts = inspectedInvocationFacts(session, 'inv_after', [ASKED, AFTER], []);
    expect(facts.context.tries?.map((t) => t.invocationId)).toEqual(['inv_ask', 'inv_after']);
    // Its runs' time, not the step's 17 s (which held the wait for the answer).
    expect(facts.context.stepTotals).toEqual({ durationMs: 7_358, tokens: 5_731 });
    // Another card's run of the same agent counts in the step too: no step total then (the tries are summed instead).
    const withCard = inspectedInvocationFacts(session, 'inv_after', [ASKED, AFTER, rec('inv_card', { card_id: 'crd_9' })], []);
    expect(withCard.context.stepTotals).toBeNull();
    // A retry after a failed run starts a new try: the Graph counts the latest, the drawer sums both.
    const retried = inspectedInvocationFacts(session, 'inv_after', [rec('inv_failed', { run_id: 'run_a', succeeded: false, error_class: 'timeout' }), AFTER], []);
    expect(retried.context.stepTotals).toBeNull();
  });
});

describe('a consultation in a list of runs', () => {
  const t = (key: MessageKey, params?: MessageParams): string => translate('en', key, params);
  it('says whose question it answered; a work run says nothing here (it keeps its round)', () => {
    expect(consultRunWords({ kind: 'consult' }, 'Writer', t)).toBe('Answered Writer\'s question');
    expect(consultRunWords({ kind: 'consult' }, null, t)).toBe('Answered a question');
    expect(consultRunWords({ kind: 'work' }, 'Writer', t)).toBeNull();
  });
});
