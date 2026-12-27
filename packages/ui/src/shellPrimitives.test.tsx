import type { ReactElement } from 'react';
import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import {
  ErrorBoundary,
  ErrorState,
  NodeStatusBadge,
  RelativeTime,
  RunStatusBadge,
} from './index';
import type { StatusShape, UiNodeStatus, UiRunStatus } from './index';

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe('status shapes (SHELL-02)', () => {
  it('gives every state its own shape beside its token color, pulsing only for running', () => {
    const runs: readonly (readonly [UiRunStatus, StatusShape, string])[] = [
      ['Queued', 'waiting', 'text-status-idle'],
      ['Running', 'running', 'text-status-running'],
      ['Succeeded', 'done', 'text-status-success'],
      ['Failed', 'failed', 'text-status-error'],
      ['Cancelled', 'skipped', 'text-status-idle'],
      ['Interrupted', 'stuck', 'text-status-warning'],
    ];
    const nodes: readonly (readonly [UiNodeStatus, StatusShape, string])[] = [
      ['Pending', 'idle', 'text-status-idle'],
      ['Skipped', 'skipped', 'text-status-idle'],
      ['RolledBack', 'blocked', 'text-status-warning'],
    ];
    render(
      <div>
        {runs.map(([status]) => (
          <RunStatusBadge key={status} status={status} testId={`run-${status}`} />
        ))}
        {nodes.map(([status]) => (
          <NodeStatusBadge key={status} status={status} testId={`node-${status}`} />
        ))}
      </div>,
    );
    const art = new Map<StatusShape, string>();
    const check = (testId: string, shape: StatusShape, color: string): void => {
      const svg = screen.getByTestId(testId).querySelector('svg');
      expect(svg?.getAttribute('data-shape')).toBe(shape);
      expect(svg?.getAttribute('class')).toContain(color);
      expect(svg?.getAttribute('class')?.includes('animate-pulse')).toBe(shape === 'running');
      art.set(shape, svg?.innerHTML ?? '');
    };
    for (const [status, shape, color] of runs) check(`run-${status}`, shape, color);
    for (const [status, shape, color] of nodes) check(`node-${status}`, shape, color);
    expect(art.size).toBe(8);
    expect(new Set(art.values()).size).toBe(8);
  });
});

describe('RelativeTime and ErrorState (SHELL-02)', () => {
  it('shows a relative time in <time dateTime> and the exact moment on hover and focus', () => {
    const now = Date.UTC(2026, 11, 26, 12, 0, 0);
    const at = now - 5 * 60_000;
    render(<RelativeTime utcMs={at} nowUtcMs={now} locale="en-US" testId="rt" />);
    const time = screen.getByTestId('rt');
    expect(time.tagName).toBe('TIME');
    expect(time.getAttribute('dateTime')).toBe(new Date(at).toISOString());
    expect(time.textContent).toBe('5 minutes ago');
    expect(time.className).toContain('tabular-nums');
    expect(screen.queryByRole('tooltip')).toBeNull();
    const exact = new Intl.DateTimeFormat('en-US', { dateStyle: 'medium', timeStyle: 'medium' }).format(at);
    fireEvent.mouseEnter(time);
    expect(screen.getByRole('tooltip').textContent).toBe(exact);
    fireEvent.mouseLeave(time);
    expect(screen.queryByRole('tooltip')).toBeNull();
    fireEvent.focus(time);
    expect(screen.getByRole('tooltip').textContent).toBe(exact);
  });

  it('renders a failed load with Try again', () => {
    const onRetry = vi.fn();
    render(<ErrorState title="Runs did not load." onRetry={onRetry} />);
    expect(screen.getByText('Runs did not load.')).toBeDefined();
    fireEvent.click(screen.getByRole('button', { name: 'Try again' }));
    expect(onRetry).toHaveBeenCalledTimes(1);
  });
});

describe('ErrorBoundary (SHELL-02)', () => {
  it('catches a crash: one sentence, Try again, Home, copyable details, console only', async () => {
    const consoleError = vi.spyOn(console, 'error').mockImplementation(() => undefined);
    const fetchSpy = vi.spyOn(globalThis, 'fetch');
    const beacon = vi.fn(() => true);
    Object.defineProperty(navigator, 'sendBeacon', { configurable: true, value: beacon });
    const writeText = vi.fn(() => Promise.resolve());
    Object.defineProperty(navigator, 'clipboard', { configurable: true, value: { writeText } });
    const onHome = vi.fn();
    let broken = true;
    function Screen(): ReactElement {
      if (broken) throw new Error('board exploded');
      return <p>Board ready</p>;
    }
    render(
      <ErrorBoundary onHome={onHome}>
        <Screen />
      </ErrorBoundary>,
    );
    expect(screen.getByText('Something went wrong on this screen.')).toBeDefined();
    expect(screen.getByText('Details').closest('details')?.textContent).toContain('board exploded');
    fireEvent.click(screen.getByRole('button', { name: 'Copy details' }));
    expect(writeText).toHaveBeenCalledWith(expect.stringContaining('board exploded'));
    expect(consoleError.mock.calls.some((call) => call[0] === 'Prometheon screen crashed')).toBe(true);

    fireEvent.click(screen.getByRole('button', { name: 'Try again' }));
    expect(screen.getByText('Something went wrong on this screen.')).toBeDefined();
    fireEvent.click(screen.getByRole('button', { name: 'Home' }));
    expect(onHome).toHaveBeenCalledTimes(1);

    broken = false;
    fireEvent.click(screen.getByRole('button', { name: 'Try again' }));
    expect(await screen.findByText('Board ready')).toBeDefined();
    expect(fetchSpy).not.toHaveBeenCalled();
    expect(beacon).not.toHaveBeenCalled();
  });

  it('a panel boundary offers its own way out in place of Home, and a new reset key lets a crash go', () => {
    vi.spyOn(console, 'error').mockImplementation(() => undefined);
    const onHome = vi.fn(), onClose = vi.fn();
    function Panel(props: { readonly id: string }): ReactElement {
      if (props.id === 'a') throw new Error('panel broke');
      return <p>Panel {props.id}</p>;
    }
    const panel = (id: string): ReactElement => (
      <ErrorBoundary onHome={onHome} title="This panel stopped working." secondary={{ label: 'Close panel', onClick: onClose }} resetKey={id}>
        <Panel id={id} />
      </ErrorBoundary>
    );
    const { rerender } = render(panel('a'));
    expect(screen.getByText('This panel stopped working.').tagName).toBe('H3');
    expect(screen.queryByRole('button', { name: 'Home' })).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: 'Close panel' }));
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(onHome).not.toHaveBeenCalled();
    rerender(panel('a'));
    rerender(panel('b'));
    expect(screen.getByText('Panel b')).toBeDefined();
  });
});
