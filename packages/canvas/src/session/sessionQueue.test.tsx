import { afterEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import type { ConcurrencySettings, FlowConfigFile, Session } from '@prometheon/contracts';
import { createSpec003ApiClient, parseSessionEventFrame, useSessionStore } from '@prometheon/domain';
import type { SessionEventHandlers } from '@prometheon/domain';
import { makeExec, makeHarnessOverviewsFromDefinitions, makeSession, makeTurn } from '@prometheon/domain/testing';
import { SettingsGeneralPanel } from '../pages/SettingsGeneralPanel';
import { SessionGraphView } from './SessionGraphView';
import { TimelineView } from './TimelineView';

afterEach(() => {
  cleanup();
  useSessionStore.getState().reset();
});

const FLOW: FlowConfigFile = {
  schema_version: 1, flow_id: 'flw_q', name: 'Q', description: '', is_template: false, engine_class: 'TurnRoundFlowEngine',
  start_node: { node_id: 'start', label: 'Start', position: { x: 0, y: 0 } },
  end_node: { node_id: 'end', label: 'End', position: { x: 0, y: 0 } },
  turns: [], inputs: [], loops: [], connections: [],
  agents: [{ node_id: 'n_dev', label: 'Dev', agent_id: 'agt_dev', turn_id: 'step_build', position: { x: 0, y: 0 } }],
};

function queuedSession(): Session {
  return makeSession({
    id: 'ses_q',
    launch_snapshot: { flow: FLOW, skipped_step_ids: [], launched_at_utc_ms: 1 },
    turns: [makeTurn({ id: 'trn_build', session_id: 'ses_q', step_id: 'step_build', status: 'Running', agents: [makeExec({ agent_id: 'agt_dev', agent_name: 'Dev', status: 'Pending' })] })],
  });
}

function sessionEvent(seq: number, event: Record<string, unknown>): ReturnType<typeof parseSessionEventFrame> {
  return parseSessionEventFrame({ seq, payload: { stream: 'session', event } });
}

function capsClient(answer: (stored: ConcurrencySettings) => Promise<ConcurrencySettings> = async (s) => s) {
  let stored: ConcurrencySettings = {};
  return {
    getGeneralSettings: vi.fn(async () => ({ after_restart_policy: 'wait_paused' as const })),
    updateGeneralSettings: vi.fn(async () => ({ after_restart_policy: 'wait_paused' as const })),
    getConcurrencySettings: vi.fn(async () => stored),
    updateConcurrencySettings: vi.fn(async (patch: ConcurrencySettings) => { stored = { ...stored, ...patch }; return answer(stored); }),
  };
}

const HARNESSES = makeHarnessOverviewsFromDefinitions().slice(0, 2);

describe('concurrency settings', () => {
  it('shows the defaults, a row per harness the daemon knows, and keeps a saved cap across a reload', async () => {
    const client = capsClient();
    const first = render(<SettingsGeneralPanel client={client} harnesses={HARNESSES} />);
    const global = await screen.findByTestId<HTMLInputElement>('settings-cap-global');
    await waitFor(() => { expect(global.value).toBe('4'); });
    expect((screen.getByTestId<HTMLInputElement>('settings-cap-local')).value).toBe('1');
    expect(screen.getAllByTestId(/^settings-cap-harness:/).map((e) => e.getAttribute('data-testid'))).toEqual(HARNESSES.map((h) => `settings-cap-harness:${h.descriptor.harness_id}`));
    const harnessId = HARNESSES[0]?.descriptor.harness_id ?? '';
    for (const [testId, value, patch] of [
      ['settings-cap-global', '6', { global_max_workers: 6 }],
      [`settings-cap-harness:${harnessId}`, '2', { per_harness_caps: { [harnessId]: 2 } }],
      ['settings-cap-local', '3', { local_model_max_workers: 3 }],
    ] as const) {
      const input = screen.getByTestId(testId);
      fireEvent.change(input, { target: { value } });
      fireEvent.blur(input);
      await waitFor(() => { expect(client.updateConcurrencySettings).toHaveBeenLastCalledWith(patch); });
    }
    first.unmount();
    render(<SettingsGeneralPanel client={client} harnesses={HARNESSES} />);
    await waitFor(() => { expect((screen.getByTestId<HTMLInputElement>('settings-cap-global')).value).toBe('6'); });
    expect((screen.getByTestId<HTMLInputElement>(`settings-cap-harness:${harnessId}`)).value).toBe('2');
    expect((screen.getByTestId<HTMLInputElement>('settings-cap-local')).value).toBe('3');
  });

  it('keeps the first of two quick CLI caps when the second is saved before the first is answered', async () => {
    const answers: (() => void)[] = [];
    const client = capsClient((s) => new Promise((resolve) => { answers.push(() => { resolve(s); }); }));
    render(<SettingsGeneralPanel client={client} harnesses={HARNESSES} />);
    await waitFor(() => { expect(screen.getByTestId<HTMLInputElement>('settings-cap-global').value).toBe('4'); });
    const [a, b] = HARNESSES.map((h) => h.descriptor.harness_id);
    for (const [id, value] of [[a, '2'], [b, '3']] as const) {
      const input = screen.getByTestId(`settings-cap-harness:${id ?? ''}`);
      fireEvent.change(input, { target: { value } });
      fireEvent.blur(input);
    }
    expect(client.updateConcurrencySettings).toHaveBeenLastCalledWith({ per_harness_caps: { [a ?? '']: 2, [b ?? '']: 3 } });
    await act(async () => { for (const answer of answers) answer(); });
    expect(screen.getByTestId<HTMLInputElement>(`settings-cap-harness:${a ?? ''}`).value).toBe('2');
  });
});

describe('live queue places', () => {
  it('updates "N before it" from session events and drops it once the node gets its place', async () => {
    const session = queuedSession();
    let handlers: SessionEventHandlers | null = null;
    const client = {
      ...createSpec003ApiClient('http://127.0.0.1:1'),
      getSession: vi.fn(async () => session),
      listAttention: vi.fn(async () => ({ items: [], notices: [], activity: [] })),
      connectSessionEvents: (_id: string, h: SessionEventHandlers): (() => void) => { handlers = h; return (): void => {}; },
    };
    useSessionStore.setState({ client, sessions: [session] });
    const stop = useSessionStore.getState().watchSession('ses_q');
    render(<SessionGraphView session={session} agents={[]} selectedTurnId={null} onSelectTurn={vi.fn()} onOpenTurnTab={vi.fn()} onOpenAddTurn={vi.fn()} />);
    const send = (seq: number, event: Record<string, unknown>): void => { act(() => { handlers?.onEvent(sessionEvent(seq, event)); }); };
    const badge = (): HTMLElement | null => screen.queryByTestId('graph-agent-queue-trn_build-agt_dev');

    for (const [seq, position, ahead] of [[1, 3, '2'], [2, 1, '0']] as const) {
      send(seq, { type: 'node_queue_updated', run_id: 'run_1', node_id: 'n_dev', position, lane: 'normal' });
      expect(badge()?.textContent).toBe(`Waiting for a place, ${ahead} before it`);
      expect(badge()?.querySelector('.tabular-nums')?.textContent).toBe(`Waiting for a place, ${ahead} before it`);
    }
    send(3, { type: 'node_queue_admitted', run_id: 'run_1', node_id: 'n_dev', lane: 'normal', waited_ms: 900 });
    expect(badge()).toBeNull();
    send(4, { type: 'node_queue_updated', run_id: 'run_1', node_id: 'n_dev', position: 2, lane: 'normal' });
    expect(badge()?.textContent).toBe('Waiting for a place, 1 before it');
    // Asking for a pause takes every waiting node out of the line, with no event per node.
    send(5, { type: 'session_pausing', reason: { reason: 'user' }, finishing_runs_count: 0 });
    expect(badge()).toBeNull();
    stop();
  });
});

describe('QueueWait timeline spans', () => {
  it('draws a wait in line apart from work, with its own label', () => {
    const span = { agent_name: 'Dev', turn_id: null, card_code: null, label: 'x', start_utc_ms: 1_700_000_000_000, end_utc_ms: 1_700_000_010_000 };
    const session = makeSession({ timeline: [{ ...span, id: 'spn_q', kind: 'QueueWait' }, { ...span, id: 'spn_w', kind: 'Work', start_utc_ms: 1_700_000_010_000, end_utc_ms: 1_700_000_020_000 }] });
    render(<TimelineView session={session} agents={[]} flows={[]} selectedTurnId={null} visibleViewIds={['timeline']} onSelectTurn={vi.fn()} onAddTurn={vi.fn()} onOpenView={vi.fn()} />);
    const wait = screen.getByTestId('timeline-span-spn_q');
    const work = screen.getByTestId('timeline-span-spn_w');
    expect(wait.className).toContain('ring-status-idle');
    expect(work.className).toContain('bg-status-success');
    expect(wait.className).not.toContain('bg-status-success');
    expect(wait.getAttribute('aria-label')).toContain('In line for a place');
  });
});
