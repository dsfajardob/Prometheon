import { act, cleanup, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { CardTimelineResponse } from '@prometheon/contracts';
import { createEventStreamClient, createSpec003ApiClient, useSessionStore } from '@prometheon/domain';
import type { EventWebSocketLike } from '@prometheon/domain';
import { makeCard, makeSession } from '@prometheon/domain/testing';
import { CardTimeline } from './CardTimeline';

const S = 'ses_card_live';
const NOW = 1_765_000_000_000;
const FORBIDDEN_TOKEN_RE = /\b(?:bg|text|border|ring)-(?:zinc|slate|gray|neutral|black|white)-|#[0-9a-fA-F]{3,8}\b|\bdark:|transition-all/;

class LiveSocket implements EventWebSocketLike {
  readyState = 0;
  readonly sent: string[] = [];
  private readonly listeners = new Map<string, Array<(event: unknown) => void>>();
  send(data: string): void { this.sent.push(data); }
  close(): void { this.readyState = 3; }
  addEventListener(type: string, listener: (event: unknown) => void): void {
    this.listeners.set(type, [...(this.listeners.get(type) ?? []), listener]);
  }
  open(): void {
    act(() => { this.readyState = 1; for (const l of this.listeners.get('open') ?? []) l({}); });
    this.emit({ seq: 0, ts_utc_ms: 1, invocation_id: '', session_id: S, payload: { type: 'replay_done' } });
  }
  emit(frame: unknown): void { act(() => { for (const l of this.listeners.get('message') ?? []) l({ data: JSON.stringify(frame) }); }); }
}

const TIMELINE: CardTimelineResponse = {
  card_id: 'crd_L-1',
  iterations: [{ iteration: 1, entries: [
    { seq: 1, at_utc_ms: NOW - 600_000, kind: 'Moved', label: '', column: 'InProgress', reason: 'started' },
    { seq: 2, at_utc_ms: NOW - 400_000, kind: 'Merge', label: 'src/app.ts', succeeded: false },
    { seq: 3, at_utc_ms: NOW - 300_000, kind: 'Limit', label: 'quota' },
    { seq: 4, at_utc_ms: NOW - 250_000, kind: 'Invocation', label: '', agent_name: 'Builder', invocation_id: 'inv_stop', succeeded: false, error_class: 'cancelled' },
    { seq: 5, at_utc_ms: NOW - 240_000, kind: 'HumanAction', label: 'approve' },
    { seq: 6, at_utc_ms: NOW - 200_000, kind: 'Invocation', label: 'Builder worked', agent_name: 'Builder', invocation_id: 'inv_old', succeeded: false },
  ] }],
};

describe('the card timeline while its agent works (1440x900)', () => {
  let sockets: LiveSocket[] = [];
  const socket = (): LiveSocket => { const s = sockets[0]; if (s === undefined) throw new Error('no socket'); return s; };
  // Live frames count up; a follow's catch-up comes with `seq` 0.
  let seq = 0;
  const frame = (payload: Readonly<Record<string, unknown>>, extra: Readonly<Record<string, unknown>> = {}): unknown => ({ seq: (seq += 1), ts_utc_ms: 1, session_id: S, invocation_id: 'inv_live', ...extra, payload });

  beforeEach(() => {
    sockets = [];
    vi.useFakeTimers({ toFake: ['setInterval', 'clearInterval', 'Date'] });
    vi.setSystemTime(NOW);
    useSessionStore.getState().reset();
    useSessionStore.getState().setEventStreamClient(createEventStreamClient({
      baseUrl: 'http://127.0.0.1:4321',
      webSocketFactory: (): EventWebSocketLike => { const s = new LiveSocket(); sockets.push(s); return s; },
    }));
  });
  afterEach(() => { cleanup(); useSessionStore.getState().reset(); vi.useRealTimers(); });

  it('shows who works, what it does and thinks, how long, and says so once it has been quiet; the story newest first in its tones', async () => {
    const card = makeCard({ id: 'crd_L-1', session_id: S, code: 'L-1', column: 'InProgress', assigned_agent_name: 'Builder', column_entered_at_utc_ms: NOW - 600_000 });
    const session = makeSession({ id: S, status: 'Running', cards: [card] });
    const client = { ...createSpec003ApiClient('http://daemon.test'), getCardTimeline: vi.fn(() => Promise.resolve(TIMELINE)) };
    render(<div style={{ width: 1440, height: 900 }}><CardTimeline session={session} card={card} client={client} invocations={[]} onInspect={vi.fn()} /></div>);
    socket().open();
    socket().emit(frame({ stream: 'session', event: { type: 'invocation_started', invocation_id: 'inv_live', kind: 'work', run_id: 'run_l', node_id: 'n_l', agent_id: 'agt_builder', iteration: 1, harness_id: 'claude', card_id: 'crd_L-1' } }, { seq: 1, card_id: 'crd_L-1' }));
    const now = await screen.findByTestId('card-live-now');
    // The panel follows the run, so its thinking streams in.
    expect(socket().sent).toContain('{"follow":"inv_live"}');
    socket().emit(frame({ type: 'progress', state: { kind: 'tool_call', tool_name: 'Bash' }, telemetry: 'not_reported_until_end', elapsed_ms: 65_000, last_action: 'Bash pnpm vitest run',
      recent_tool_calls: [{ seq: 1, name: 'Read', summary: 'src/app.ts', ok: true }, { seq: 2, name: 'Bash', summary: 'pnpm vitest run', ok: null }], tool_calls_total: 2 }));
    socket().emit(frame({ type: 'reasoning_delta', text: 'The form checks its input on submit.\nNext: run the tests.' }));
    expect(within(now).getByTestId('card-live-doing').textContent).toContain('Running tests: pnpm vitest run');
    expect(within(now).getByTestId('card-live-doing').textContent).toContain('Reading src/app.ts');
    expect(within(now).getByTestId('card-live-thinking').textContent).toContain('Next: run the tests.');
    expect(within(now).getByTestId('card-live-elapsed').textContent).toBe('1:05');
    expect(within(now).getByTestId('card-live-indicator').getAttribute('data-status')).toBe('running');
    expect(within(now).getByTestId('card-live-silence').textContent).toBe('Updated just now');

    act(() => { vi.advanceTimersByTime(12_000); });
    expect(within(now).getByTestId('card-live-silence').textContent).toBe('Last update 12 s ago');
    act(() => { vi.advanceTimersByTime(170_000); });
    expect([now.getAttribute('data-quiet'), within(now).getByTestId('card-live-silence').textContent]).toEqual(['true', 'Quiet for 3 min, still running']);
    expect(within(now).getByTestId('card-live-silence').className).toContain('text-status-warning');
    expect(within(now).getByTestId('card-live-elapsed').textContent).toBe('4:07');
    // Only the turn to quiet is read out, not the line that ticks.
    expect(within(now).getByTestId('card-live-announce').textContent).toBe('It has gone quiet, still running');
    // What a follow brings again is no sign of life; a new piece of its answer is.
    socket().emit(frame({ type: 'text_so_far', text: 'Here is the form.' }));
    // A long catch-up sent in pieces: its later pieces (seq 0) are what was said already.
    socket().emit(frame({ type: 'reasoning_delta', text: ' more of before' }, { seq: 0 }));
    expect(within(now).getByTestId('card-live-silence').textContent).toBe('Quiet for 3 min, still running');
    socket().emit(frame({ type: 'text_delta', text: ' It checks on submit.' }));
    expect([now.getAttribute('data-quiet'), within(now).getByTestId('card-live-silence').textContent]).toEqual([null, 'Updated just now']);
    expect(within(now).getByTestId('card-live-announce').textContent).toBe('');
    // Sub-agents at work inside the run: a long silence of the run itself is no alarm.
    socket().emit(frame({ type: 'inside_changed', active_subagents: 3 }));
    act(() => { vi.advanceTimersByTime(180_000); });
    expect([now.getAttribute('data-quiet'), within(now).getByTestId('card-live-silence').textContent]).toEqual([null, '3 sub-agents at work · Last update 3 min ago']);
    // Only a much longer silence is said as one.
    act(() => { vi.advanceTimersByTime(720_000); });
    expect([now.getAttribute('data-quiet'), within(now).getByTestId('card-live-silence').className.includes('text-status-warning')]).toEqual(['true', true]);
    // Asking the person: it waits for them, it is not quiet.
    socket().emit(frame({ type: 'progress', state: { kind: 'waiting_answer' }, telemetry: 'not_reported_until_end', elapsed_ms: 430_000, last_action: 'ask_user',
      recent_tool_calls: [{ seq: 3, name: 'mcp__prometheon__ask_user', summary: 'Which colour?', ok: null }], tool_calls_total: 3 }));
    act(() => { vi.advanceTimersByTime(300_000); });
    expect(within(now).getByTestId('card-live-silence').textContent).toBe('Waiting for your answer');

    // Its checkpoints: passed Backlog, in progress now, the rest to come.
    const marks = screen.getByTestId('card-checkpoints');
    expect(within(marks).getAllByRole('listitem').map((li) => `${li.getAttribute('data-testid') ?? ''}:${li.getAttribute('data-state') ?? ''}`)).toEqual([
      'card-checkpoint-Backlog:done', 'card-checkpoint-InProgress:current', 'card-checkpoint-ToTest:todo', 'card-checkpoint-Done:todo',
    ]);
    // The story newest first: the failed run red, the limit yellow, the conflict orange, the move plain.
    await waitFor(() => { expect(screen.getByTestId('card-timeline-iteration-1')).toBeTruthy(); });
    const lines = within(screen.getByTestId('card-timeline-iteration-1')).getAllByRole('listitem');
    expect(lines.map((li) => `${li.getAttribute('data-kind') ?? ''}:${li.getAttribute('data-tone') ?? ''}`)).toEqual([
      'Invocation:error', 'HumanAction:normal', 'Invocation:warning', 'Limit:warning', 'Merge:caution', 'Moved:normal',
    ]);
    expect(lines.map((li) => li.textContent)).toEqual([
      expect.stringContaining('Builder worked'),
      // The person's approval wears the person's colour, not an alert's.
      expect.stringContaining('Approved'),
      // A run that was stopped is an alert, never a failure.
      expect.stringContaining('The run was stopped'),
      expect.stringContaining("Hit its plan's limit"),
      expect.stringContaining('Not merged: a conflict in src/app.ts'),
      expect.stringContaining('Moved to In progress · Started'),
    ]);
    expect(lines[1]?.querySelector('.bg-status-warning')).toBeNull();
    expect(FORBIDDEN_TOKEN_RE.test(screen.getByTestId('card-timeline').outerHTML)).toBe(false);
  });

  it('shows no live block while nothing of the card runs, and a blocked card\'s stop in red', async () => {
    const card = makeCard({ id: 'crd_L-1', session_id: S, code: 'L-1', column: 'Blocked', column_entered_at_utc_ms: NOW - 1_000 });
    const blocked: CardTimelineResponse = { card_id: 'crd_L-1', iterations: [{ iteration: 1, entries: [
      { seq: 1, at_utc_ms: NOW - 9_000, kind: 'Moved', label: '', column: 'InProgress', reason: 'started' },
      { seq: 2, at_utc_ms: NOW - 1_000, kind: 'Moved', label: '', column: 'Blocked', reason: 'failed' },
    ] }] };
    const client = { ...createSpec003ApiClient('http://daemon.test'), getCardTimeline: () => Promise.resolve(blocked) };
    render(<CardTimeline session={makeSession({ id: S, cards: [card] })} card={card} client={client} invocations={[]} onInspect={vi.fn()} />);
    await waitFor(() => { expect(screen.getByTestId('card-timeline-entry-2').getAttribute('data-tone')).toBe('error'); });
    expect(screen.queryByTestId('card-live-now')).toBeNull();
    const stop = screen.getByTestId('card-checkpoint-Failed');
    expect([stop.getAttribute('data-state'), stop.textContent?.includes('Failed'), stop.querySelector('.text-status-error') !== null]).toEqual(['stopped', true, true]);
  });
});
