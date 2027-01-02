import { act, cleanup, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { CompiledThemePack, LiveWorkerState, Session, ThemeSlotValues, WatchActiveInvocation, WatchActiveResponse } from '@prometheon/contracts';
import { RUNNING_LINES_REFRESH_MS, createStarterAgents } from '@prometheon/domain';
import type { EventStreamListener, RunningLinesStream } from '@prometheon/domain';
import { makeExec, makeSession, makeTurn } from '@prometheon/domain/testing';
import { clearActiveThemePack, setActiveThemePack, translate } from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';
import { RunningNowSection } from './RunningNowSection';
import { STARTING_WORD_MS, agentActivity, agentStateWord, runningLine } from './runningLine';

const t = (key: MessageKey, params?: MessageParams): string => translate('en', key, params);
const NOW = Date.now();

const atWork = (n: number, session: string, state: LiveWorkerState | null, lastAction: string | null = null, name = 'Coder'): WatchActiveInvocation => ({
  session_id: session, session_title: session, project_name: 'Site',
  running: { invocation_id: `inv_${session}_${String(n)}`, node_id: 'dev', agent_id: 'agt_starter_backend', started_at_utc_ms: NOW - 60_000 + n },
  agent_name: name, elapsed_ms: 1_000, state, last_action: lastAction,
});

function runningSession(id: string, title: string): Session {
  return makeSession({
    id, title, project_id: 'prj_site', project_name: 'Site', status: 'Running',
    created_at_utc_ms: NOW - 20 * 60_000, updated_at_utc_ms: NOW - 60_000, active_turn_id: `${id}_t1`,
    turns: [makeTurn({
      id: `${id}_t1`, session_id: id, order_index: 0, status: 'Running', started_at_utc_ms: NOW - 60_000,
      agents: [makeExec({ agent_id: 'agt_starter_backend', agent_name: 'Backend Dev', status: 'Running' })],
    })],
  });
}

const pack = (slots: Partial<ThemeSlotValues>): CompiledThemePack => ({
  id: 'test-running-line', version: '1.0.0', modes: ['light', 'dark'], compiled_hash: 'h_live', stylesheet: '', runtime: { slots },
});

function fakeStream(): RunningLinesStream & { readonly global: EventStreamListener[] } {
  const global: EventStreamListener[] = [];
  return { global, subscribeGlobal: vi.fn((l: EventStreamListener) => { global.push(l); return (): void => { global.splice(global.indexOf(l), 1); }; }) };
}

beforeEach(() => { clearActiveThemePack(); });
afterEach(() => { cleanup(); clearActiveThemePack(); vi.useRealTimers(); });

describe('the running line words (UIFIX-LIVE)', () => {
  it('names one agent with its state word and its last action; a running tool is said once', () => {
    const one = runningLine({ agents: [atWork(1, 'ses_a', { kind: 'writing' }, 'Bash {"command":"ls src assets"}')], kept: false }, [], t);
    expect(one).toEqual({ text: 'Coder · Writing · Bash ls src assets', title: 'Coder: Writing · Bash ls src assets', tone: 'live' });
    expect(agentActivity(atWork(1, 'ses_a', { kind: 'tool_call', tool_name: 'Edit' }, 'Edit {"file_path":"src/hero.css"}'), t)).toBe('Edit src/hero.css');
    expect(agentActivity(atWork(1, 'ses_a', null), t)).toBe('Working');
    expect(agentActivity(atWork(1, 'ses_a', { kind: 'thinking' }), t)).toBe('Thinking');
  });

  it('says Starting for the first 10 s of an agent that has not said what it does, then Working', () => {
    const quiet = atWork(1, 'ses_a', null);
    const start = quiet.running.started_at_utc_ms;
    expect(agentStateWord(quiet, start + STARTING_WORD_MS - 1, t)).toBe('Starting');
    expect(agentStateWord(quiet, start + STARTING_WORD_MS, t)).toBe('Working');
    expect(runningLine({ agents: [quiet], kept: false }, [], t, start + 1_000).text).toBe('Coder · Starting');
    expect(runningLine({ agents: [quiet], kept: false }, [], t, start + STARTING_WORD_MS).text).toBe('Coder · Working');
    expect(agentStateWord(atWork(1, 'ses_a', { kind: 'thinking' }), start, t)).toBe('Thinking');
  });

  it('counts several agents and names the stuck one first, in the error tone, with each card in the hover text', () => {
    const agents = [
      { ...atWork(1, 'ses_a', { kind: 'writing' }), active_card_code: 'K-2', active_card_title: 'Download button' },
      atWork(2, 'ses_a', { kind: 'stuck' }, 'Read src/app.ts', 'Tester'),
      atWork(3, 'ses_a', { kind: 'thinking' }, null, 'Reviewer'),
    ];
    const line = runningLine({ agents, kept: false }, [], t);
    expect(line.text).toBe('3 agents · Tester: Stuck · Read src/app.ts');
    expect(line.tone).toBe('alert');
    expect(line.title.split('\n')).toEqual(['Coder on K-2 Download button: Writing', 'Tester: Stuck · Read src/app.ts', 'Reviewer: Thinking']);
  });

  it('keeps the last line seen, dimmed; with nothing read it names the turn agents, else says between steps', () => {
    const kept = runningLine({ agents: [atWork(1, 'ses_a', { kind: 'stuck' }, 'Bash ls')], kept: true }, [], t);
    expect(kept).toMatchObject({ text: 'Coder · Stuck · Bash ls', tone: 'kept' });
    expect(kept.title.split('\n')[0]).toBe('Last seen');
    expect(runningLine(null, ['Backend Dev'], t)).toMatchObject({ text: 'Backend Dev', tone: 'live' });
    expect(runningLine(null, [], t).text).toBe('Between steps');
  });
});

describe('the running line on Home (UIFIX-LIVE)', () => {
  const sessions = [runningSession('ses_a', 'Sound effects'), runningSession('ses_b', 'Hop physics')];
  const agents = createStarterAgents();

  it.each(['rows', 'tiles', 'table'] as const)('shows each running session\'s agent and state under home.sessions=%s, stuck in the error colour', async (mode) => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout', 'Date'] });
    setActiveThemePack(pack({ 'home.sessions': mode, 'tiles.columns': 2 }));
    const getWatchActive = vi.fn((): Promise<WatchActiveResponse> => Promise.resolve({ invocations: [
      atWork(1, 'ses_a', { kind: 'writing' }, 'Bash {"command":"ls src"}'),
      atWork(2, 'ses_b', { kind: 'stuck' }, null, 'Pixel Painter'),
    ] }));
    const stream = fakeStream();
    render(<RunningNowSection sessions={sessions} agents={agents} onOpenSession={vi.fn()} linesReader={{ getWatchActive }} linesStream={stream} />);
    await act(async () => { await vi.advanceTimersByTimeAsync(0); });

    expect(screen.getByTestId('home-running-line-ses_a').textContent).toBe('Coder · Writing · Bash ls src');
    const stuck = screen.getByTestId('home-running-line-ses_b');
    expect(stuck.textContent).toBe('Pixel Painter · Stuck');
    expect(stuck.className).toContain('text-status-error');
    expect(stuck.className).toContain('h-4');
    expect(stuck.className).toContain('truncate');
    expect(screen.getByTestId('home-running-ses_a').querySelector('button')?.getAttribute('aria-describedby')).toBe('running-line-ses_a');
    expect(getWatchActive).toHaveBeenCalledTimes(1);
    expect(stream.subscribeGlobal).toHaveBeenCalledTimes(1);
  });

  it('says Starting for an agent that has not said what it does, and Working once it worked 10 s, by Home\'s next minute', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout', 'setInterval', 'clearInterval', 'Date'] });
    const quiet = atWork(1, 'ses_a', null);
    const list = [{ ...quiet, running: { ...quiet.running, started_at_utc_ms: Date.now() - 2_000 } }];
    const getWatchActive = vi.fn((): Promise<WatchActiveResponse> => Promise.resolve({ invocations: list }));
    render(<RunningNowSection sessions={sessions} agents={agents} onOpenSession={vi.fn()} linesReader={{ getWatchActive }} linesStream={fakeStream()} />);
    await act(async () => { await vi.advanceTimersByTimeAsync(0); });
    expect(screen.getByTestId('home-running-line-ses_a').textContent).toBe('Coder · Starting');
    await act(async () => { await vi.advanceTimersByTimeAsync(60_000); });
    expect(screen.getByTestId('home-running-line-ses_a').textContent).toBe('Coder · Working');
  });

  it('keeps the last line, dimmed, when its agent ended, and stops reading once Home is left', async () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout', 'Date'] });
    let list = [atWork(1, 'ses_a', { kind: 'writing' }, 'Bash ls')];
    const getWatchActive = vi.fn((): Promise<WatchActiveResponse> => Promise.resolve({ invocations: list }));
    const stream = fakeStream();
    const view = render(<RunningNowSection sessions={sessions} agents={agents} onOpenSession={vi.fn()} linesReader={{ getWatchActive }} linesStream={stream} />);
    await act(async () => { await vi.advanceTimersByTimeAsync(0); });
    // Nothing read yet for ses_b: its line names the agent its running turn holds.
    expect(screen.getByTestId('home-running-line-ses_b').textContent).toBe('Backend Dev');

    list = [];
    await act(async () => { await vi.advanceTimersByTimeAsync(RUNNING_LINES_REFRESH_MS); });
    const line = screen.getByTestId('home-running-line-ses_a');
    expect(line.textContent).toBe('Coder · Writing · Bash ls');
    expect(line.getAttribute('data-tone')).toBe('kept');

    view.unmount();
    expect(stream.global).toEqual([]);
    const reads = getWatchActive.mock.calls.length;
    await act(async () => { await vi.advanceTimersByTimeAsync(RUNNING_LINES_REFRESH_MS * 3); });
    expect(getWatchActive).toHaveBeenCalledTimes(reads);
  });
});
