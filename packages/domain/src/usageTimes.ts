import type { AgentTime, StepState, StepTime, TimeFigures } from '@prometheon/contracts';

/** Whether a step's time grows: while it runs or waits for the person, not paused or done. */
export function stepGrows(state: StepState): boolean {
  return state === 'Running' || state === 'WaitingForYou';
}

/**
 * The daemon's time figures `elapsedMs` after they were read (counted on the screen's own clock
 * from the moment the answer came, never against the daemon's): what still grew then grows by
 * that time, at its own pace. The wall time while the session ticks, the worked time while a run
 * works, the agent time by each working run, an agent by each of its working runs and a step
 * while it runs or waits for the person. Agents are ranked again, the longest first.
 */
export function timesAt(figures: TimeFigures, elapsedMs: number): TimeFigures {
  const since = Math.max(0, elapsedMs);
  if (since === 0) return figures;
  const agents: AgentTime[] = figures.agents
    .map((a) => (a.running > 0 ? { ...a, ms: a.ms + a.running * since } : a))
    .sort((a, b) => b.ms - a.ms || (a.agent_id < b.agent_id ? -1 : a.agent_id > b.agent_id ? 1 : 0));
  const steps: StepTime[] = figures.steps.map((s) => (stepGrows(s.state) ? { ...s, ms: s.ms + since } : s));
  return {
    ...figures,
    at_utc_ms: figures.at_utc_ms + since,
    wall_ms: figures.wall_ms == null ? null : figures.wall_ms + (figures.ticking ? since : 0),
    worked_ms: figures.worked_ms + (figures.running > 0 ? since : 0),
    agent_ms: figures.agent_ms + figures.running * since,
    agents,
    steps,
  };
}

/** Whether the figures still grow: the session ticks, a run works or a step goes on. */
export function timesGrow(figures: TimeFigures): boolean {
  return figures.ticking || figures.running > 0 || figures.steps.some((s) => stepGrows(s.state));
}

/** The average time of a step; `null` with no step started. */
export function averageStepMs(steps: readonly StepTime[]): number | null {
  if (steps.length === 0) return null;
  return steps.reduce((sum, s) => sum + s.ms, 0) / steps.length;
}
