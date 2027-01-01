import { describe, expect, it } from 'vitest';
import { loopConditionLooksBroken } from './loopConditionCheck';

describe('loopConditionLooksBroken', () => {
  it('reads what the daemon reads, and names what it refuses', () => {
    for (const ok of ['', 'output.step > 5', "verdict == 'pass' && output.total >= -2.5", 'not (output.done) or len(output.items) > 0', "tag in ['a', 'b']", 'approved == true'])
      expect(loopConditionLooksBroken(ok)).toBe(false);
    for (const bad of ['output.step = 5', 'output.step >', '> 5', "verdict == 'pass", '(output.step > 5', 'output.step > 5)', 'output.step 5', 'output. > 5', 'output.step > 5;', 'a & b'])
      expect(loopConditionLooksBroken(bad)).toBe(true);
  });
});
