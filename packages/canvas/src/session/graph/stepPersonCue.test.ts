import { describe, expect, it } from 'vitest';
import { stepPersonCue } from './stepPersonCue';
import type { StepPersonInput } from './stepPersonCue';

const step = (over: Partial<StepPersonInput>): StepPersonInput => ({
  needsYou: false, humanGate: false, status: 'Running', autoGate: false, agentsRunning: false, ...over,
});

describe('stepPersonCue: "Waits for you" only when nothing in the step runs (FINDINGS #20)', () => {
  it('draws the well for a step that waits with nothing at work', () => {
    expect(stepPersonCue(step({ needsYou: true, status: 'Pending' }))).toBe('waits');
    expect(stepPersonCue(step({ humanGate: true, status: 'WaitingForYou' }))).toBe('waits');
  });

  it('keeps a running agent on the card, with one line that the person is needed', () => {
    expect(stepPersonCue(step({ needsYou: true, agentsRunning: true }))).toBe('needs-line');
    expect(stepPersonCue(step({ humanGate: true, status: 'WaitingForYou', agentsRunning: true }))).toBe('asks-line');
  });

  it('leaves a gate that YOLO decides, or one not reached yet, as a line under the agents', () => {
    expect(stepPersonCue(step({ humanGate: true, status: 'WaitingForYou', autoGate: true }))).toBe('auto-gate');
    expect(stepPersonCue(step({ humanGate: true, agentsRunning: true }))).toBe('asks-line');
    expect(stepPersonCue(step({}))).toBeNull();
  });
});
