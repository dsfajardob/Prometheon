import type { InvocationRecord, TurnId } from '@prometheon/contracts';

// What one agent of a step spent there, read from its own runs (FINDINGS #42): the turn's row of
// an agent carries the step's wall time and may miss tokens, so the Graph adds up the agent's runs
// instead. Pure.

/** The time and tokens of an agent's runs in a step, and which runs they count. */
export interface AgentRunTotals {
  readonly durationMs: number;
  readonly inputTokens: number;
  readonly outputTokens: number;
  /** `null` when every counted run counted no input and says the CLI never reported it ("not reported"). */
  readonly reportedInput: null | undefined;
  readonly reportedOutput: null | undefined;
  /** The runs counted, oldest first. */
  readonly invocationIds: readonly string[];
}

/** A run stopped to wait for the person's answers: the run after it goes on with the same try. */
const waitedForAnswers = (run: InvocationRecord): boolean => !run.succeeded && run.error_class === 'cancelled';

/**
 * The agent's work runs in `turnId` (by node or agent id in `refs`), the latest try of each piece
 * of work: per node, card and loop round, a run after one that ended (done or failed) starts a new
 * try, a run after one that stopped for answers goes on with it. A round tried again after later
 * rounds ran starts a new attempt of the step: those later rounds were the earlier attempt's and
 * no longer count. The pieces add up; consultations are other agents' questions and do not count.
 * `null` when no run of the agent is recorded there.
 */
export function agentRunTotalsOf(records: readonly InvocationRecord[], turnId: TurnId, refs: ReadonlySet<string>): AgentRunTotals | null {
  /** Per node and card, the latest try of each round. */
  const works = new Map<string, Map<number, InvocationRecord[]>>();
  const runs = records
    .filter((r) => r.kind !== 'consult' && r.turn_id === turnId && (refs.has(r.node_id) || refs.has(r.agent_id)))
    .toSorted((a, b) => a.started_at_utc_ms - b.started_at_utc_ms);
  for (const run of runs) {
    const workKey = `${run.node_id}|${run.card_id ?? ''}`;
    const rounds = works.get(workKey) ?? new Map<number, InvocationRecord[]>();
    works.set(workKey, rounds);
    const tried = rounds.get(run.iteration);
    const last = tried?.at(-1);
    if (tried !== undefined && last !== undefined && waitedForAnswers(last)) {
      tried.push(run);
      continue;
    }
    for (const round of [...rounds.keys()]) if (round > run.iteration) rounds.delete(round);
    rounds.set(run.iteration, [run]);
  }
  const counted = [...works.values()].flatMap((rounds) => [...rounds.values()].flat())
    .toSorted((a, b) => a.started_at_utc_ms - b.started_at_utc_ms);
  if (counted.length === 0) return null;
  const neverReported = (side: 'input_tokens' | 'output_tokens'): null | undefined =>
    counted.every((r) => r[side] === 0 && r.reported_tokens != null && r.reported_tokens[side] == null) ? null : undefined;
  return {
    durationMs: counted.reduce((sum, r) => sum + r.duration_ms, 0),
    inputTokens: counted.reduce((sum, r) => sum + r.input_tokens, 0),
    outputTokens: counted.reduce((sum, r) => sum + r.output_tokens, 0),
    reportedInput: neverReported('input_tokens'),
    reportedOutput: neverReported('output_tokens'),
    invocationIds: counted.map((r) => r.id),
  };
}
