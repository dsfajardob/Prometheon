import { afterEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import type { ConcurrencySettings, FlowConfigFile, Session } from '@prometheon/contracts';
import { createSpec003ApiClient, defaultDefinitionRegistry, parseSessionEventFrame, useSessionStore } from '@prometheon/domain';
import type { SessionEventHandlers } from '@prometheon/domain';
import { makeExec, makeSession, makeTurn } from '@prometheon/domain/testing';
import { NodeCardShell } from '@prometheon/nodes';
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

describe('concurrency settings', () => {
  it('shows the defaults, a row per harness definition, and keeps a saved cap across a reload', async () => {
    let stored: ConcurrencySettings = {};
    const client = {
      getGeneralSettings: vi.fn(async () => ({ after_restart_policy: 'wait_paused' as const })),
      updateGeneralSettings: vi.fn(async () => ({ after_restart_policy: 'wait_paused' as const })),
      getConcurrencySettings: vi.fn(async () => stored),
      updateConcurrencySettings: vi.fn(async (patch: ConcurrencySettings) => { stored = { ...stored, ...patch }; return stored; }),
    };
    const harnesses = defaultDefinitionRegistry.listHarnesses();
    const first = render(<SettingsGeneralPanel client={client} />);
    const global = await screen.findByTestId<HTMLInputElement>('settings-cap-global');
    await waitFor(() => { expect(global.value).toBe('4'); });
    expect((screen.getByTestId<HTMLInputElement>('settings-cap-local')).value).toBe('1');
    for (const h of harnesses) expect(screen.getByTestId(`settings-cap-harness:${h.harness_id}`)).toBeDefined();
    const harnessId = harnesses[0]?.harness_id ?? '';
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
    render(<SettingsGeneralPanel client={client} />);
    await waitFor(() => { expect((screen.getByTestId<HTMLInputElement>('settings-cap-global')).value).toBe('6'); });
    expect((screen.getByTestId<HTMLInputElement>(`settings-cap-harness:${harnessId}`)).value).toBe('2');
    expect((screen.getByTestId<HTMLInputElement>('settings-cap-local')).value).toBe('3');
  });
});

describe('live queue places', () => {
  it('updates "N before it" from session events and drops it once the node gets its place', async () => {
    const session = queuedSession();
    let handlers: SessionEventHandlers | null = null;
    const client = {
      ...createSpec003ApiClient('http://127.0.0.1:1'),
      getSession: vi.fn(async () => session),
      listAttention: vi.fn(async () => []),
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
      expect(badge()?.querySelector('.tabular-nums')?.textContent).toBe(ahead);
    }
    send(3, { type: 'node_queue_admitted', run_id: 'run_1', node_id: 'n_dev', lane: 'normal', waited_ms: 900 });
    expect(badge()).toBeNull();
    stop();

    render(<NodeCardShell nodeId="n_dev" title="Dev" kindLabel="Agent" kindBadgeTone="neutral" accentClass="" icon={null} selected={false} runtime={undefined} inputs={[]} outputs={[]} queuePosition={4}>{null}</NodeCardShell>);
    expect(screen.getByTestId('node-queue-n_dev').textContent).toBe('Waiting for a place, 3 before it');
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
