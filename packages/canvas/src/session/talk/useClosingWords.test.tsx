import { act, cleanup, renderHook } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { forgetClosingWords, useClosingWords } from './useClosingWords';
import type { LoadClosingWords } from './useClosingWords';

/** A fake daemon: each run answers after 100 ms, a cancelled read fails at once, `bad` runs fail. */
function fakeLoad(bad: ReadonlySet<string> = new Set()): { load: ReturnType<typeof vi.fn<LoadClosingWords>>; signals: AbortSignal[] } {
  const signals: AbortSignal[] = [];
  const load = vi.fn<LoadClosingWords>((id, { signal }) => {
    signals.push(signal);
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        if (bad.has(id)) reject(new Error('read failed'));
        else resolve({ output_text: `said ${id}` });
      }, 100);
      signal.addEventListener('abort', () => { clearTimeout(timer); reject(new Error('cancelled')); });
    });
  });
  return { load, signals };
}

beforeEach(() => { vi.useFakeTimers(); });
afterEach(() => {
  cleanup();
  forgetClosingWords();
  vi.useRealTimers();
});

describe('closing words of a step\'s ended runs', () => {
  it('reads two at a time and keeps what it read for the session: opening the step again reads nothing', async () => {
    const { load } = fakeLoad();
    const ids = ['inv_1', 'inv_2', 'inv_3'];
    const first = renderHook(() => useClosingWords('ses_a', ids, load));
    expect(load).toHaveBeenCalledTimes(2);
    await act(() => vi.advanceTimersByTimeAsync(100));
    expect(load).toHaveBeenCalledTimes(3);
    await act(() => vi.advanceTimersByTimeAsync(100));
    expect([...first.result.current]).toEqual([['inv_1', 'said inv_1'], ['inv_2', 'said inv_2'], ['inv_3', 'said inv_3']]);
    first.unmount();

    // The words show on the first frame of the next mount, with no read.
    const again = renderHook(() => useClosingWords('ses_a', ids, load));
    expect(again.result.current.get('inv_3')).toBe('said inv_3');
    await act(() => vi.advanceTimersByTimeAsync(1_000));
    expect(load).toHaveBeenCalledTimes(3);
  });

  it('stops reading when it closes: what waits is dropped and the reads in flight are cancelled', async () => {
    const { load, signals } = fakeLoad();
    const ids = ['inv_1', 'inv_2', 'inv_3', 'inv_4', 'inv_5'];
    const view = renderHook(() => useClosingWords('ses_a', ids, load));
    expect(load).toHaveBeenCalledTimes(2);
    view.unmount();
    expect(signals.map((s) => s.aborted)).toEqual([true, true]);
    await act(() => vi.advanceTimersByTimeAsync(1_000));
    expect(load).toHaveBeenCalledTimes(2);

    // Nothing finished, so nothing was kept: the next mount reads them.
    const again = renderHook(() => useClosingWords('ses_a', ids, load));
    expect(load).toHaveBeenCalledTimes(4);
    await act(() => vi.advanceTimersByTimeAsync(300));
    expect(again.result.current.size).toBe(5);
  });

  it('keeps no failed read: the run says it ended, and is read again next time', async () => {
    const { load } = fakeLoad(new Set(['inv_bad']));
    const view = renderHook(() => useClosingWords('ses_a', ['inv_ok', 'inv_bad'], load));
    await act(() => vi.advanceTimersByTimeAsync(100));
    expect([...view.result.current]).toEqual([['inv_ok', 'said inv_ok'], ['inv_bad', null]]);
    view.unmount();
    renderHook(() => useClosingWords('ses_a', ['inv_ok', 'inv_bad'], load));
    expect(load.mock.calls.map(([id]) => id)).toEqual(['inv_ok', 'inv_bad', 'inv_bad']);
  });
});
