import type { AgentTime, StepTime, TimeFigures } from '@prometheon/contracts';

/**
 * The daemon's time figures as they stand at `nowMs`: what still grows when they were counted
 * grows by the time since, at its own pace. The wall time while the session is open, the worked
 * time while a run goes on, the agent time by each running run, an agent by each of its running
 * runs and a step while it goes on. Agents are ranked again, the longest first.
 */
export function timesAt(figures: TimeFigures, nowMs: number): TimeFigures {
  const since = Math.max(0, nowMs - figures.at_utc_ms);
  if (since === 0) return figures;
  const agents: AgentTime[] = figures.agents
    .map((a) => (a.running > 0 ? { ...a, ms: a.ms + a.running * since } : a))
    .sort((a, b) => b.ms - a.ms || (a.agent_id < b.agent_id ? -1 : a.agent_id > b.agent_id ? 1 : 0));
  const steps: StepTime[] = figures.steps.map((s) => (s.running ? { ...s, ms: s.ms + since } : s));
  return {
    ...figures,
    at_utc_ms: nowMs,
    wall_ms: figures.wall_ms == null ? null : figures.wall_ms + (figures.open ? since : 0),
    worked_ms: figures.worked_ms + (figures.running > 0 ? since : 0),
    agent_ms: figures.agent_ms + figures.running * since,
    agents,
    steps,
  };
}

/** Whether the figures still grow: the session is open or a run goes on. */
export function timesGrow(figures: TimeFigures): boolean {
  return figures.open || figures.running > 0 || figures.steps.some((s) => s.running);
}

/** The average time of a step; `null` with no step started. */
export function averageStepMs(steps: readonly StepTime[]): number | null {
  if (steps.length === 0) return null;
  return steps.reduce((sum, s) => sum + s.ms, 0) / steps.length;
}
