import { describe, expect, it } from 'vitest';
import type { InvocationRecord } from '@prometheon/contracts';
import { agentRunTotalsOf } from './agentRunTotals';

function run(id: string, over: Partial<InvocationRecord> = {}): InvocationRecord {
  return {
    id, run_id: 'run_1', node_id: 'agent-qa', agent_id: 'agt_qa', iteration: 1, is_demo: false, succeeded: true,
    started_at_utc_ms: 1_000, duration_ms: 1_000, input_tokens: 100, output_tokens: 10, incomplete_metrics: false,
    kind: 'work', turn_id: 'trn_spec', ...over,
  };
}
const QA = new Set(['agent-qa', 'agt_qa']);

describe('an agent\'s own time and tokens in a step (FINDINGS #42)', () => {
  it('adds up its runs, not the step\'s wall time, and leaves other agents, steps and consultations out', () => {
    const records = [
      run('inv_qa', { started_at_utc_ms: 3_000, duration_ms: 24_000, input_tokens: 15_600, output_tokens: 2_700 }),
      run('inv_pm', { node_id: 'agent-pm', agent_id: 'agt_pm', duration_ms: 29_000 }),
      run('inv_qa_other_step', { turn_id: 'trn_build', duration_ms: 5_000 }),
      run('inv_qa_consult', { kind: 'consult', duration_ms: 7_000 }),
    ];
    expect(agentRunTotalsOf(records, 'trn_spec', QA)).toMatchObject({ durationMs: 24_000, inputTokens: 15_600, outputTokens: 2_700, invocationIds: ['inv_qa'] });
    expect(agentRunTotalsOf(records, 'trn_review', QA)).toBeNull();
  });

  it('counts each card and round once, the latest try of each; a run after one that waited for answers goes on with it', () => {
    const records = [
      run('inv_c1_try1', { card_id: 'crd_1', succeeded: false, error_class: 'timeout', duration_ms: 9_000 }),
      run('inv_c1_try2', { card_id: 'crd_1', started_at_utc_ms: 20_000, duration_ms: 4_000 }),
      run('inv_c2_asked', { card_id: 'crd_2', started_at_utc_ms: 2_000, succeeded: false, error_class: 'cancelled', duration_ms: 3_000 }),
      run('inv_c2_after', { card_id: 'crd_2', started_at_utc_ms: 30_000, duration_ms: 5_000 }),
      run('inv_round2', { iteration: 2, started_at_utc_ms: 40_000, duration_ms: 1_000 }),
    ];
    const totals = agentRunTotalsOf(records, 'trn_spec', QA);
    expect(totals?.durationMs).toBe(4_000 + 3_000 + 5_000 + 1_000);
    expect(totals?.invocationIds).toEqual(['inv_c2_asked', 'inv_c1_try2', 'inv_c2_after', 'inv_round2']);
  });

  it('drops the later rounds of an earlier attempt once a round runs again, and keeps each node apart', () => {
    // The first attempt ran rounds 1 to 3; the retry passes in round 1. Another node of the agent ran its own round 1.
    const records = [
      run('inv_a1_r1', { started_at_utc_ms: 1_000, duration_ms: 1_000 }),
      run('inv_a1_r2', { iteration: 2, started_at_utc_ms: 2_000, duration_ms: 2_000 }),
      run('inv_a1_r3', { iteration: 3, started_at_utc_ms: 4_000, duration_ms: 4_000, succeeded: false, error_class: 'timeout' }),
      run('inv_a2_r1', { started_at_utc_ms: 10_000, duration_ms: 500 }),
      run('inv_other_node', { node_id: 'agent-qa-2', started_at_utc_ms: 5_000, duration_ms: 300 }),
    ];
    const totals = agentRunTotalsOf(records, 'trn_spec', QA);
    expect(totals?.invocationIds).toEqual(['inv_other_node', 'inv_a2_r1']);
    expect(totals?.durationMs).toBe(800);
  });

  it('says "not reported" only when every counted run counted none and never reported it', () => {
    const silent = run('inv_silent', { input_tokens: 0, output_tokens: 0, reported_tokens: { input_tokens: null, output_tokens: null } });
    expect(agentRunTotalsOf([silent], 'trn_spec', QA)).toMatchObject({ reportedInput: null, reportedOutput: null });
    expect(agentRunTotalsOf([silent, run('inv_loud', { iteration: 2 })], 'trn_spec', QA)).toMatchObject({ inputTokens: 100, reportedInput: undefined });
  });
});
