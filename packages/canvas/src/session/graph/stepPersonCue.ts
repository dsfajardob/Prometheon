import type { TurnStatus } from '@prometheon/contracts';

/**
 * What a step card on the session Graph says about the person (FINDINGS #20):
 * - `waits`: the "Waits for you" well, in place of the agents;
 * - `needs-line`: the agents, then one warning line that the step needs the person;
 * - `auto-gate`: the agents, then "YOLO decides";
 * - `asks-line`: the agents, then the quiet "Asks you at this step";
 * - `null`: the agents alone.
 */
export type StepPersonCue = 'waits' | 'needs-line' | 'auto-gate' | 'asks-line' | null;

export interface StepPersonInput {
  /** An open gate of the session names this step. */
  readonly needsYou: boolean;
  /** The step has a gate of its own (it asks the person before it hands on). */
  readonly humanGate: boolean;
  readonly status: TurnStatus;
  /** YOLO decides this step's gate. */
  readonly autoGate: boolean;
  /** One of its agents runs now (its row, a live run or cards in hand). */
  readonly agentsRunning: boolean;
}

/**
 * The well replaces the agents only while the step waits for the person and nothing in it runs:
 * a step whose agent still works shows that agent, with one line that the person is needed.
 * Pure.
 */
export function stepPersonCue(input: StepPersonInput): StepPersonCue {
  const { needsYou, humanGate, status, autoGate, agentsRunning } = input;
  const waits = needsYou || (humanGate && status === 'WaitingForYou' && !autoGate);
  if (waits && !agentsRunning) return 'waits';
  if (needsYou) return 'needs-line';
  if (autoGate) return 'auto-gate';
  return humanGate ? 'asks-line' : null;
}
