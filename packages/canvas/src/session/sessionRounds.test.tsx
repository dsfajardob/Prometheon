import type { ReactElement } from 'react';
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { FlowConfigFile, FlowRepeat, Session, SessionRoundsResponse, SessionStop, SessionViewProps, TurnOutputRecord } from '@prometheon/contracts';
import { createSpec003ApiClient, createStarterAgents, turnRoundFlowEngine, useSessionStore } from '@prometheon/domain';
import { makeSession, makeTurn } from '@prometheon/domain/testing';
import { HomeOverviewPage } from '../home/HomeOverviewPage';
import { SessionRoundsBar } from './SessionRoundsBar';
import { SessionTurnLine } from './SessionTurnLine';
import { SessionWorkspace } from './SessionWorkspace';
import { STARTER_SESSION_VIEW_PLUGINS } from './sessionViews';
import { SummaryView } from './SummaryView';
import { setLocale } from '@prometheon/ui';
import { breakRuleDiagnostics, formatRepeatProblem } from './repeatProblemWords';

const RAW_UI_SOURCES = import.meta.glob<string>(['./SessionRoundsBar.tsx', './RoundsList.tsx'], { query: '?raw', import: 'default', eager: true });
const FORBIDDEN_TOKENS = /#[0-9a-fA-F]{3,8}\b|\b(?:bg|text|border|ring)-(?:zinc|slate|gray|neutral|black|white)(?:-\d+)?\b|\bdark:|\btransition-all\b/;
const NOW = Date.UTC(2026, 11, 24, 12, 0, 0);
const UNTIL_20: FlowRepeat = { mode: { kind: 'until_stopped', max_rounds: 20 }, delay_secs: 42, max_duration_ms: 3_600_000, max_tokens: 100_000 };
const WAIT_ONLY: FlowRepeat = { mode: { kind: 'until_stopped', max_rounds: 20 }, delay_secs: 42 };

function flow(repeat: FlowRepeat | null): FlowConfigFile {
  return {
    schema_version: 1, flow_id: 'flw_rounds', name: 'Rounds', description: '', is_template: false, engine_class: turnRoundFlowEngine.className,
    start_node: { node_id: 'start', label: 'Start', position: { x: 0, y: 0 } },
    end_node: { node_id: 'end', label: 'End', position: { x: 900, y: 0 } },
    turns: [{ id: 's_exec', order_index: 1, title: 'Execute', description: '' }],
    inputs: [], agents: [], loops: [], connections: [],
    ...(repeat !== null ? { repeat } : {}),
  };
}

/** A session of a flow with `repeat` (null: none), started with `start` when given. */
function repeating(over: Partial<Session> = {}, repeat: FlowRepeat | null = UNTIL_20, start?: FlowRepeat): Session {
  return makeSession({
    id: 'ses_r', status: 'Running', current_round: 3, created_at_utc_ms: NOW - 12 * 60_000,
    launch_snapshot: { flow: flow(repeat), skipped_step_ids: [], launched_at_utc_ms: NOW, ...(start !== undefined ? { repeat: start } : {}) },
    turns: [makeTurn({ id: 'trn_exec', session_id: 'ses_r', step_id: 's_exec', title: 'Execute', tokens: { input_tokens: 30_000, output_tokens: 10_000 } })],
    ...over,
  });
}

function bar(session: Session): { readonly onStartNow: ReturnType<typeof vi.fn>; readonly onStop: ReturnType<typeof vi.fn> } {
  const onStartNow = vi.fn();
  const onStop = vi.fn();
  render(<SessionRoundsBar session={session} busy={false} onStartNow={onStartNow} onStop={onStop} />);
  return { onStartNow, onStop };
}

const barText = (): string | null => screen.getByTestId('session-rounds-text').textContent;

function Live(props: { readonly fallback: Session }): ReactElement {
  const session = useSessionStore((s) => s.sessions[0]) ?? props.fallback;
  return <SessionWorkspace session={session} activeTab="summary" agents={createStarterAgents(1)} onChangeTab={() => {}} onBackToHome={() => {}} />;
}

const summaryProps = (session: Session): SessionViewProps => ({
  session, agents: [], flows: [], selectedTurnId: null, visibleViewIds: ['summary'], onSelectTurn: vi.fn(), onOpenView: vi.fn(), onAddTurn: vi.fn(),
});

describe('a session that repeats shows its round, its wait and why it stopped (1440x900)', () => {
  beforeEach(() => {
    window.innerWidth = 1440;
    window.innerHeight = 900;
    useSessionStore.getState().reset();
  });
  afterEach(() => {
    cleanup();
    vi.useRealTimers();
    vi.unstubAllGlobals();
    useSessionStore.getState().reset();
  });

  it.each([
    ['until stopped', UNTIL_20, 'Round 3 of 20 · Time 12 min of 1 h · Tokens 40k of 100k'],
    ['N rounds, the start replacing the flow', { mode: { kind: 'rounds', count: 5 } } satisfies FlowRepeat, 'Round 3 of 5'],
  ])('shows the round and what it used of each limit in tabular numbers: %s', (_name, start, text) => {
    vi.useFakeTimers();
    vi.setSystemTime(NOW);
    bar(repeating({}, null, start));
    expect(barText()).toBe(text);
    expect(screen.getByTestId('session-rounds-text').className).toContain('tabular-nums');
  });

  it('counts down between rounds with Start now and Stop, asking the daemon nothing while it counts', () => {
    vi.useFakeTimers();
    vi.setSystemTime(NOW);
    const fetchMock = vi.fn();
    vi.stubGlobal('fetch', fetchMock);
    const { onStartNow, onStop } = bar(repeating({ status: 'BetweenRounds', repeat_state: { next_round_at_utc_ms: NOW + 42_000 } }, WAIT_ONLY));
    expect(barText()).toBe('Round 4 starts in 0:42');
    act(() => { vi.advanceTimersByTime(3_000); });
    expect(barText()).toBe('Round 4 starts in 0:39');
    expect(fetchMock).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId('session-rounds-start-now'));
    expect(onStartNow).toHaveBeenCalledOnce();
    fireEvent.click(screen.getByTestId('session-rounds-stop'));
    expect(onStop).toHaveBeenCalledWith('after_round');
  });

  it('while a round runs Stop offers After this round and Now, and Now asks first', () => {
    const { onStop } = bar(repeating());
    fireEvent.click(screen.getByTestId('session-rounds-stop'));
    expect(within(screen.getByTestId('session-rounds-stop-menu')).getAllByRole('menuitem').map((b) => b.textContent)).toEqual(['After this round', 'Now']);
    fireEvent.click(screen.getByTestId('session-rounds-stop-now'));
    expect(onStop).not.toHaveBeenCalled();
    expect(screen.getByTestId('session-rounds-stop-confirm').textContent).toContain('Stop this session now?');
    fireEvent.click(screen.getByTestId('session-rounds-stop-go'));
    expect(onStop).toHaveBeenCalledWith('now');
    fireEvent.click(screen.getByTestId('session-rounds-stop'));
    fireEvent.click(screen.getByTestId('session-rounds-stop-after'));
    expect(onStop).toHaveBeenLastCalledWith('after_round');
  });

  it.each([
    ['a rule', 'Stopped', { cause: { cause: 'rule', index: 1 }, round: 3, turn_id: 'trn_exec', reason: 'Nothing left to sell.', at_utc_ms: NOW }, 'Stopped: Nothing left to sell. · Round 3 · Execute'],
    ['a limit', 'StoppedAtLimit', { cause: { cause: 'limit', kind: 'rounds' }, round: 20, reason: 'Limit of 20 rounds reached.', at_utc_ms: NOW }, 'Stopped: Limit of 20 rounds reached. · Round 20'],
    ['the person', 'Stopped', { cause: { cause: 'user', when: 'now' }, round: 2, reason: 'Stopped by you.', at_utc_ms: NOW }, 'Stopped by you. · Round 2'],
  ] satisfies readonly (readonly [string, Session['status'], SessionStop, string])[])('a session stopped by %s says why, in which round and step', (_name, status, stop, text) => {
    bar(repeating({ status, stop }));
    expect(barText()).toBe(text);
    expect(screen.queryByTestId('session-rounds-stop')).toBeNull();
  });

  it.each([
    ['no launch snapshot', makeSession({ status: 'Running' })],
    ['a flow without repeat', repeating({}, null)],
    ['a flow that repeats once', repeating({}, { mode: { kind: 'once' } })],
    ['a start that chose once', repeating({}, UNTIL_20, { mode: { kind: 'once' } })],
  ])('a session that runs once shows none of it: %s', async (_name, plain) => {
    const getSessionRounds = vi.fn(() => Promise.resolve({ rounds: [], kept_rounds: 200 }));
    vi.stubGlobal('fetch', vi.fn(() => Promise.reject(new Error('offline'))));
    useSessionStore.getState().setClient({ ...createSpec003ApiClient('http://daemon.test'), getSessionRounds });
    const { container } = render(<SessionRoundsBar session={plain} busy={false} onStartNow={vi.fn()} onStop={vi.fn()} />);
    expect(container.innerHTML).toBe('');
    render(<SummaryView {...summaryProps(plain)} />);
    expect(screen.queryByTestId('session-rounds-list')).toBeNull();
    await act(async () => { await Promise.resolve(); });
    expect(getSessionRounds).not.toHaveBeenCalled();
  });

  it('the workspace mounts the bar in place of Finish and Cancel, and Start now shows the session the daemon answers', async () => {
    const waiting = repeating({ status: 'BetweenRounds', repeat_state: { next_round_at_utc_ms: Date.now() + 42_000 } });
    const started = repeating({ status: 'Running', current_round: 4 });
    const posts: string[] = [];
    vi.stubGlobal('fetch', vi.fn((url: string, init?: RequestInit): Promise<Response> => {
      if (init?.method === 'POST') posts.push(url);
      return Promise.resolve(url.endsWith('/rounds/start-now') ? new Response(JSON.stringify(started), { status: 202 }) : new Response('{}', { status: 404 }));
    }));
    useSessionStore.getState().setClient(createSpec003ApiClient('http://daemon.test'));
    useSessionStore.getState().setSessions([waiting]);
    render(<Live fallback={waiting} />);
    fireEvent.click(screen.getByTestId('session-controls-trigger'));
    expect(screen.queryByTestId('session-control-finish')).toBeNull();
    fireEvent.keyDown(document.activeElement ?? document.body, { key: 'Escape' });
    fireEvent.click(screen.getByTestId('session-rounds-start-now'));
    await waitFor(() => { expect(barText()).toContain('Round 4 of 20'); });
    expect(posts).toEqual(['http://daemon.test/api/sessions/ses_r/rounds/start-now']);
    cleanup();

    const once = makeSession({ id: 'ses_once', status: 'Running' });
    useSessionStore.getState().setSessions([once]);
    render(<Live fallback={once} />);
    expect(screen.queryByTestId('session-rounds-bar')).toBeNull();
    fireEvent.click(screen.getByTestId('session-controls-trigger'));
    expect(screen.getByTestId('session-control-finish')).not.toBeNull();
    expect(screen.getByTestId('session-control-cancel')).not.toBeNull();
  });

  it('Summary lists the rounds with number, time, ending and reason; an old round shows its one line', async () => {
    const T = NOW - 3_600_000;
    const answer: SessionRoundsResponse = {
      kept_rounds: 200,
      rounds: [
        { number: 1, started_at_utc_ms: T, ended_at_utc_ms: T + 65_000, ending: 'completed', tokens: { input_tokens: 1, output_tokens: 1 }, summary: { outputs: 4, output_bytes: 2_048 } },
        { number: 2, started_at_utc_ms: T + 120_000, ended_at_utc_ms: T + 150_000, ending: 'ended_by_rule', reason: 'Rejected: risk too high', tokens: { input_tokens: 1, output_tokens: 1 } },
        { number: 3, started_at_utc_ms: T + 200_000, tokens: { input_tokens: 0, output_tokens: 0 } },
      ],
    };
    vi.stubGlobal('fetch', vi.fn(() => Promise.reject(new Error('offline'))));
    useSessionStore.getState().setClient({ ...createSpec003ApiClient('http://daemon.test'), getSessionRounds: vi.fn(() => Promise.resolve(answer)) });
    render(<SummaryView {...summaryProps(repeating())} />);
    const list = await screen.findByTestId('session-round-3');
    expect(list.textContent).toContain('Running');
    const ids = within(screen.getByTestId('session-rounds-list')).getAllByRole('listitem').map((li) => li.getAttribute('data-testid'));
    expect(ids).toEqual(['session-round-3', 'session-round-2', 'session-round-1']);
    const second = screen.getByTestId('session-round-2').textContent ?? '';
    expect(second).toContain('30 s');
    expect(second).toContain('Ended by a rule');
    expect(second).toContain('Rejected: risk too high');
    const first = screen.getByTestId('session-round-1').textContent ?? '';
    expect(first).toContain('1 min 5 s');
    expect(first).toContain('Completed');
    expect(first).toContain('4 outputs returned, 2.0 KB');
  });

  it('the step line names the round the bar names, not the round its turns were made in', () => {
    const turns = [
      makeTurn({ id: 'trn_a', session_id: 'ses_r', title: 'Analyse', round: 1 }),
      makeTurn({ id: 'trn_b', session_id: 'ses_r', title: 'Check risk', round: 1 }),
    ];
    render(<SessionTurnLine session={repeating({ current_round: 4, turns })} selectedTurnId={null} onSelectTurn={vi.fn()} />);
    const line = screen.getByTestId('session-turn-line').textContent ?? '';
    expect(line).toContain('Round 4');
    expect(line).not.toContain('Round 1');
  });

  it('Summary shows what the latest finished round returned and says which round, never every round', async () => {
    const T = NOW - 3_600_000;
    const tokens = { input_tokens: 1, output_tokens: 1 };
    const out = (id: string, at: number, label: string): TurnOutputRecord => ({ id, label, kind: 'Text', summary: label, created_at_utc_ms: at });
    const turns = [
      makeTurn({ id: 'trn_a', session_id: 'ses_r', title: 'Analyse', status: 'Running', outputs: [out('o1', T + 10, 'idea'), out('o2', T + 110, 'idea'), out('o3', T + 210, 'idea')] }),
      makeTurn({ id: 'trn_b', session_id: 'ses_r', title: 'Check risk', status: 'Pending', outputs: [out('o4', T + 20, 'risk'), out('o5', T + 120, 'risk')] }),
    ];
    let answer: SessionRoundsResponse = {
      kept_rounds: 200,
      rounds: [
        { number: 1, started_at_utc_ms: T, ended_at_utc_ms: T + 50, ending: 'completed', tokens },
        { number: 2, started_at_utc_ms: T + 100, ended_at_utc_ms: T + 150, ending: 'completed', tokens },
        { number: 3, started_at_utc_ms: T + 200, tokens },
      ],
    };
    vi.stubGlobal('fetch', vi.fn(() => Promise.reject(new Error('offline'))));
    useSessionStore.getState().setClient({ ...createSpec003ApiClient('http://daemon.test'), getSessionRounds: vi.fn(() => Promise.resolve(answer)) });
    render(<SummaryView {...summaryProps(repeating({ turns }))} />);
    const built = await screen.findByTestId('summary-round-outputs');
    expect(built.textContent).toContain('From round 2, the latest that finished.');
    expect(built.textContent).toContain('Analyse · idea (Text)');
    expect(built.textContent).toContain('Check risk · risk (Text)');
    expect(built.textContent?.match(/idea/g)).toHaveLength(1);
    expect(screen.getByTestId('summary-built').textContent).not.toContain('No completed cards');
    cleanup();

    answer = { kept_rounds: 200, rounds: [{ number: 1, started_at_utc_ms: T, tokens }] };
    render(<SummaryView {...summaryProps(repeating({ turns: [], current_round: 1 }))} />);
    await waitFor(() => { expect(screen.getByTestId('summary-built').textContent).toContain('No round has finished yet.'); });
  });

  it("Home's row of a stopped session says where and why", () => {
    const stopped = repeating({ status: 'StoppedAtLimit', stop: { cause: { cause: 'limit', kind: 'rounds' }, round: 20, reason: 'Limit of 20 rounds reached.', at_utc_ms: NOW } });
    render(<HomeOverviewPage sessions={[stopped]} agents={[]} projects={[]} onOpenSession={vi.fn()} onOpenProject={vi.fn()} onCreateProject={vi.fn().mockResolvedValue(null)} onDeleteProject={vi.fn()} />);
    expect(screen.getByTestId('home-continue-card-ses_r').textContent).toContain('Stopped: Limit of 20 rounds reached. · Round 20');
  });

  it('adds no tenth view and keeps to the design tokens', () => {
    expect(STARTER_SESSION_VIEW_PLUGINS.map((v) => v.id)).toEqual(['summary', 'turn', 'board', 'plan', 'graph', 'usage', 'assets', 'timeline', 'replay']);
    for (const [file, source] of Object.entries(RAW_UI_SOURCES)) expect(FORBIDDEN_TOKENS.test(source), file).toBe(false);
  });
});

describe('rounds and repeat problems in Spanish (LANGUAGE-SWEEP11C)', () => {
  afterEach(() => { setLocale(null); });

  it('words the rounds bar, the repeat problems and the break rules', () => {
    setLocale('es');
    bar(repeating());
    const rules = breakRuleDiagnostics([{ when: '', ends: 'session' }, { when: 'nobody.text == "x"', ends: 'session' }], new Map());
    expect([
      barText()?.split(' · ')[0],
      screen.getByTestId('session-rounds-stop').textContent,
      formatRepeatProblem({ code: 'repeat_rounds_too_many' }),
      ...rules.map((d) => [d.rule, d.severity, d.message].join('|')),
    ]).toEqual([
      'Ronda 3 de 20',
      'Detener',
      'Un flujo se repite como máximo 10.000 rondas.',
      '1|error|Regla 1: escribe una condición.',
      "2|error|Regla 2: No hay ningún agente ni nodo de código 'nobody' en este flujo, o está desactivado",
    ]);
  });
});
