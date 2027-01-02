import { afterEach, describe, expect, it, vi } from 'vitest';
import { createInvocationsApiClient, parseInvocationRecord, parseToolCallRecords } from './invocationsApiClient';
import { Spec002ApiError } from './wireHelpers';

afterEach(() => {
  vi.restoreAllMocks();
});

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

  it('keeps the sub-agent count a finished run recorded, and none when it is not recorded', () => {
    expect(parseInvocationRecord({ ...BASE, sub_agent_count: 4 }).sub_agent_count).toBe(4);
    expect('sub_agent_count' in parseInvocationRecord({ ...BASE, sub_agent_count: null })).toBe(false);
  });
});

describe('parseToolCallRecords', () => {
  it('leaves out a call whose tool it does not know and keeps the module, plugin and coordinator names', () => {
    const row = (seq: number, tool: string, extra: Record<string, string>): Record<string, unknown> => ({
      id: `tc_${String(seq)}`, invocation_id: 'inv_1', seq, tool, args_json: '{}', result_preview: '',
      is_error: false, started_at_utc_ms: 1, duration_ms: 2, ...extra,
    });
    const records = parseToolCallRecords([
      row(1, 'plugin_tool', { plugin_tool: 'echo-plugin/echo' }),
      row(2, 'from_a_newer_daemon', {}),
      row(3, 'host_module_tool', { module_tool: 'records/list' }),
      row(4, 'save_asset', {}),
      row(5, 'coordinator_command', { coordinator_command: 'session_state' }),
    ]);
    expect(records.map((r) => r.seq)).toEqual([1, 3, 4, 5]);
    expect(records[0]?.plugin_tool).toBe('echo-plugin/echo');
    expect(records[1]?.module_tool).toBe('records/list');
    expect(records[2]?.tool).toBe('save_asset');
    expect(records[3]?.coordinator_command).toBe('session_state');
  });
});

describe('createInvocationsApiClient session & run invocation list routes', () => {
  it('fetches GET /api/sessions/{id}/invocations and /api/runs/{id}/invocations with AbortSignal and typed error handling', async () => {
    const fetchSpy = vi.spyOn(globalThis, 'fetch').mockImplementation(async (input) => {
      const url = typeof input === 'string' ? input : input instanceof URL ? input.toString() : input.url;
      if (url === 'http://127.0.0.1:4321/api/sessions/ses%201/invocations') {
        return new Response(JSON.stringify([BASE]), { status: 200 });
      }
      if (url === 'http://127.0.0.1:4321/api/runs/run%201/invocations') {
        return new Response(JSON.stringify([{ ...BASE, id: 'inv_run' }]), { status: 200 });
      }
      return new Response(JSON.stringify({ detail: 'Not found' }), { status: 404 });
    });

    const client = createInvocationsApiClient('http://127.0.0.1:4321/');
    const controller = new AbortController();

    const bySession = await client.listSessionInvocations?.('ses 1', { signal: controller.signal });
    expect(bySession?.map((r) => r.id)).toEqual(['inv_1']);
    expect(fetchSpy).toHaveBeenCalledWith(
      'http://127.0.0.1:4321/api/sessions/ses%201/invocations',
      { method: 'GET', signal: controller.signal },
    );

    const byRun = await client.listRunInvocations?.('run 1', { signal: controller.signal });
    expect(byRun?.map((r) => r.id)).toEqual(['inv_run']);
    expect(fetchSpy).toHaveBeenCalledWith(
      'http://127.0.0.1:4321/api/runs/run%201/invocations',
      { method: 'GET', signal: controller.signal },
    );

    await expect(client.listRunInvocations?.('missing')).rejects.toBeInstanceOf(Spec002ApiError);
  });
});
