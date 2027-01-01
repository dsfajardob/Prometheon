import { act, cleanup, render, screen } from '@testing-library/react';
import type { ReactElement } from 'react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { useRunTelemetryStore } from '@prometheon/domain';
import { makeSession } from '@prometheon/domain/testing';
import { SessionDuration } from '../components/SessionDuration';
import { useLiveClock } from './useLiveClock';

function Clock(props: { readonly id: number }): ReactElement {
  return <span data-testid={`clock-${String(props.id)}`}>{String(useLiveClock(true))}</span>;
}

function setVisibility(state: DocumentVisibilityState): void {
  Object.defineProperty(document, 'visibilityState', { value: state, configurable: true });
  document.dispatchEvent(new Event('visibilitychange'));
}

afterEach(() => {
  cleanup();
  useRunTelemetryStore.setState({ liveUnreachableBySession: {} });
  setVisibility('visible');
  vi.useRealTimers();
});

describe('the shared live clock (W7-LIVE)', () => {
  it('moves forty times on screen with one timer, once a second', () => {
    vi.useFakeTimers({ toFake: ['setInterval', 'clearInterval', 'Date'] });
    const setIntervalSpy = vi.spyOn(globalThis, 'setInterval');
    render(<>{Array.from({ length: 40 }, (_, i) => <Clock key={i} id={i} />)}</>);
    expect(setIntervalSpy).toHaveBeenCalledTimes(1);
    expect(vi.getTimerCount()).toBe(1);
    const before = Number(screen.getByTestId('clock-0').textContent);
    act(() => { vi.advanceTimersByTime(1_000); });
    const after = Number(screen.getByTestId('clock-0').textContent);
    expect(after - before).toBe(1_000);
    // Every reader shows the same second.
    expect(new Set(Array.from({ length: 40 }, (_, i) => screen.getByTestId(`clock-${String(i)}`).textContent)).size).toBe(1);
    setIntervalSpy.mockRestore();
  });

  it('rests while the tab is hidden and catches up at once when it shows again', () => {
    vi.useFakeTimers({ toFake: ['setInterval', 'clearInterval', 'Date'] });
    render(<Clock id={1} />);
    const start = Number(screen.getByTestId('clock-1').textContent);
    act(() => { setVisibility('hidden'); });
    expect(vi.getTimerCount()).toBe(0);
    act(() => { vi.advanceTimersByTime(5_000); });
    expect(Number(screen.getByTestId('clock-1').textContent)).toBe(start);
    act(() => { setVisibility('visible'); });
    expect(vi.getTimerCount()).toBe(1);
    expect(Number(screen.getByTestId('clock-1').textContent)).toBe(start + 5_000);
  });

  it('ticks a session going on each second and leaves an ended one at the time it took', () => {
    vi.useFakeTimers({ toFake: ['setInterval', 'clearInterval', 'Date'] });
    const now = Date.now();
    render(
      <>
        <SessionDuration testId="going" session={makeSession({ id: 'ses_a', status: 'Running', created_at_utc_ms: now - 65_000 })} />
        <SessionDuration testId="done" session={makeSession({ id: 'ses_b', status: 'Completed', created_at_utc_ms: now - 3_725_000, updated_at_utc_ms: now - 100_000 })} />
        <SessionDuration testId="days" session={makeSession({ id: 'ses_c', status: 'Stopped', created_at_utc_ms: 0, updated_at_utc_ms: 2 * 86_400_000 + 3_723_000 })} />
      </>,
    );
    expect(screen.getByTestId('going').textContent).toBe('1:05');
    expect(screen.getByTestId('done').textContent).toBe('1:00:25');
    expect(screen.getByTestId('days').textContent).toBe('2 d 1:02:03');
    act(() => { vi.advanceTimersByTime(1_000); });
    expect(screen.getByTestId('going').textContent).toBe('1:06');
    expect(screen.getByTestId('done').textContent).toBe('1:00:25');
    expect(screen.getByTestId('going').className).toContain('tabular-nums');
    // The tooltip says it in its two largest units, past an hour and past a day.
    expect(screen.getByTestId('done').getAttribute('title')).toBe('Took 1 h 0 min');
    expect(screen.getByTestId('days').getAttribute('title')).toBe('Took 2 d 1 h');
    expect(screen.getByTestId('going').getAttribute('title')).toBe('Going for 1 min 6 s');
  });

  it('stops a paused session at its pause, without reading the clock', () => {
    vi.useFakeTimers({ toFake: ['setInterval', 'clearInterval', 'Date'] });
    const now = Date.now();
    render(<SessionDuration testId="paused" session={makeSession({ id: 'ses_p', status: 'Paused', created_at_utc_ms: now - 900_000, paused_at_utc_ms: now - 180_000, updated_at_utc_ms: now })} />);
    const paused = screen.getByTestId('paused');
    expect([paused.textContent, paused.getAttribute('data-live'), paused.getAttribute('title')]).toEqual(['12:00', 'false', 'Paused · ran 12 min 0 s']);
    expect(vi.getTimerCount()).toBe(0);
    act(() => { vi.advanceTimersByTime(5_000); });
    expect(paused.textContent).toBe('12:00');
  });

  it('keeps a running session\'s time where it was last heard while its daemon cannot be reached', () => {
    vi.useFakeTimers({ toFake: ['setInterval', 'clearInterval', 'Date'] });
    const now = Date.now();
    const session = makeSession({ id: 'ses_u', status: 'Running', created_at_utc_ms: now - 10_000 });
    // Another clock runs on the whole time.
    render(<Clock id={3} />);
    const view = render(<SessionDuration testId="going" session={session} />);
    expect(screen.getByTestId('going').textContent).toBe('0:10');
    act(() => { useRunTelemetryStore.setState({ liveUnreachableBySession: { ses_u: true } }); });
    act(() => { vi.advanceTimersByTime(3_000); });
    view.rerender(<SessionDuration testId="going" session={session} className="again" />);
    expect(screen.getByTestId('going').textContent).toBe('0:10');
    expect(screen.getByTestId('going').getAttribute('title')).toBe('Ran 10 s when last heard from');
    act(() => { useRunTelemetryStore.setState({ liveUnreachableBySession: {} }); });
    expect(screen.getByTestId('going').textContent).toBe('0:13');
  });

  it('shows the time now on the first frame after the clock rested, not the last tick\'s', () => {
    vi.useFakeTimers({ toFake: ['setInterval', 'clearInterval', 'Date'] });
    const start = Date.now();
    const first = render(<Clock id={7} />);
    first.unmount();
    // Nothing reads the clock for 5 s: no tick moves it.
    vi.setSystemTime(start + 5_000);
    render(<SessionDuration testId="fresh" session={makeSession({ id: 'ses_f', status: 'Running', created_at_utc_ms: start })} />);
    expect(screen.getByTestId('fresh').textContent).toBe('0:05');
  });
});
