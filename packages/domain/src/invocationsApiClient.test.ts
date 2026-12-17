import { describe, expect, it } from 'vitest';
import { parseInvocationRecord } from './invocationsApiClient';

const BASE = {
  id: 'inv_1', run_id: 'run_1', node_id: 'n1', agent_id: 'a1', iteration: 1, is_demo: false, succeeded: false,
  started_at_utc_ms: 1, duration_ms: 2, input_tokens: 0, output_tokens: 0, incomplete_metrics: false,
};

describe('parseInvocationRecord', () => {
  it('reads a record with an error class it does not know and keeps earlier patches', () => {
    const record = parseInvocationRecord({
      ...BASE,
      error_class: 'from_a_newer_daemon',
      stuck: { reason: 'silence', patch_artifact_id: 'p2', previous_patch_artifact_ids: ['p1'] },
      moved: { meant_harness_id: 'H', meant_model: 'm1', harness_id: 'H2', model: 'm2', reason: 'from_a_newer_daemon' },
    });
    expect(record.error_class).toBeUndefined();
    expect(record.stuck?.previous_patch_artifact_ids).toEqual(['p1']);
    expect(record.moved?.model).toBe('m2');
    expect(parseInvocationRecord({ ...BASE, error_class: 'local_server_unreachable' }).error_class)
      .toBe('local_server_unreachable');
  });
});
