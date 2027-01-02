import { afterEach, describe, expect, it, vi } from 'vitest';
import { PROCESS_COMMAND_UNREAD, createInsideApiClient } from './insideApiClient';
import { useRunTelemetryStore } from './runTelemetryStore';

afterEach(() => { vi.unstubAllGlobals(); });

const MARKER = 'only-in-the-popover-7c1';
const answer = (status: number, body: unknown): Response =>
  new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } });

describe('the command of a running process, read on demand', () => {
  it('posts the stored row, asks for no cache, and gives the arguments back without keeping them', async () => {
    const fetchMock = vi.fn(async (): Promise<Response> => answer(200, { arguments: ['node', MARKER], cut: true, more: 1 }));
    vi.stubGlobal('fetch', fetchMock);
    const read = await createInsideApiClient('http://127.0.0.1:1/').readProcessCommand('inv 1', { pid: 42, first_seen_utc_ms: 7 });
    expect(read).toEqual({ status: 'shown', command: { arguments: ['node', MARKER], cut: true, more: 1 } });
    expect(fetchMock).toHaveBeenCalledWith('http://127.0.0.1:1/api/invocations/inv%201/processes/command', expect.objectContaining({
      method: 'POST', cache: 'no-store', body: JSON.stringify({ pid: 42, first_seen_utc_ms: 7 }),
    }));
    expect(JSON.stringify(useRunTelemetryStore.getState())).not.toContain(MARKER);
  });

  it.each([
    [404, 'This process is no longer running, or can no longer be told apart, so its command is not read.'],
    [403, 'The command of this process is never shown.'],
    [422, 'The command of this process cannot be read on this system.'],
    [429, 'The command of this process is being read already.'],
    [503, 'The command of this process could not be read in time.'],
    [500, PROCESS_COMMAND_UNREAD],
  ] as const)('answers %i with one calm sentence and never throws', async (status, sentence) => {
    vi.stubGlobal('fetch', vi.fn(async (): Promise<Response> => answer(status, { error: 'refused', detail: 'x' })));
    const read = await createInsideApiClient('').readProcessCommand('inv_1', { pid: 42, first_seen_utc_ms: 7 });
    expect(read).toEqual({ status: 'refused', sentence });
  });

  it('reads a wrong shape or an unreachable daemon as a failed read', async () => {
    vi.stubGlobal('fetch', vi.fn(async (): Promise<Response> => answer(200, { arguments: 'node' })));
    expect(await createInsideApiClient('').readProcessCommand('inv_1', { pid: 42, first_seen_utc_ms: 7 })).toEqual({ status: 'refused', sentence: PROCESS_COMMAND_UNREAD });
    vi.stubGlobal('fetch', vi.fn(async (): Promise<Response> => { throw new TypeError('offline'); }));
    expect(await createInsideApiClient('').readProcessCommand('inv_1', { pid: 42, first_seen_utc_ms: 7 })).toEqual({ status: 'refused', sentence: PROCESS_COMMAND_UNREAD });
  });
});
