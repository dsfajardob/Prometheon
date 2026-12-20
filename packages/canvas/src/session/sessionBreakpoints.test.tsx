import { afterEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import type { ReactElement } from 'react';
import type { AttentionItem, BreakpointActionRequest, FlowConfigFile, FlowGraph, HeldBreakpoint, OutputKind, Project, RunOverrideAudit, SessionViewProps } from '@prometheon/contracts';
import { createSpec003ApiClient, parseSession, parseSessionEventFrame, useSessionStore } from '@prometheon/domain';
import type { SessionEventHandlers } from '@prometheon/domain';
import { makeCard, makeExec, makeSession, makeTurn } from '@prometheon/domain/testing';
import { HomeOverviewPage } from '../home/HomeOverviewPage';
import { BreakpointInspectorDrawer } from './BreakpointInspectorDrawer';
import { NewSessionModal } from './NewSessionModal';
import { SessionGraphView } from './SessionGraphView';
import { SummaryView } from './SummaryView';
import { TimelineView } from './TimelineView';

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  useSessionStore.getState().reset();
});

const FLOW: FlowConfigFile = {
  schema_version: 1, flow_id: 'flw_b', name: 'B', description: '', is_template: false, template_badge: null, engine_class: 'TurnRoundFlowEngine',
  start_node: { node_id: 'start', label: 'Start', position: { x: 0, y: 0 } },
  end_node: { node_id: 'end', label: 'End', position: { x: 0, y: 0 } },
  turns: [], inputs: [], loops: [], connections: [],
  agents: [{ node_id: 'n_dev', label: 'Dev', agent_id: 'agt_dev', turn_id: 'step_build', position: { x: 0, y: 0 } }],
};

function heldAt(kind: OutputKind, canReplace = kind !== 'Code'): HeldBreakpoint {
  return {
    breakpoint_id: 'bkp_1', run_id: 'run_1',
    held: {
      session_id: 'ses_b', target: { target: 'node', node_id: 'n_dev' }, node_id: 'n_dev', brief: 'Build it',
      named_values: { goal: 'ship' }, resolved_prompt: 'Build it\ngoal: ship', expected_output_kind: kind,
      can_manual_replace: canReplace, held_at_utc_ms: 1,
    },
  };
}

function LiveGraph(): ReactElement | null {
  const session = useSessionStore((s) => s.sessions[0]);
  return session === undefined ? null : (
    <SessionGraphView session={session} selectedTurnId={null} onSelectTurn={vi.fn()} onOpenTurnTab={vi.fn()} onOpenAddTurn={vi.fn()} />
  );
}

describe('session breakpoints', () => {
  it('keeps every launch snapshot field, YOLO included, when a session is read', () => {
    const snapshot = { flow: FLOW, skipped_step_ids: ['step_spec'], yolo: { auto_resolve_gates: ['approve_output' as const], auto_answer_questions: true }, max_rounds: 3, cards_by: 'user' as const, input_is_spec: null, named_inputs: { goal: 'ship' }, disabled_node_ids: ['n_off'], launched_at_utc_ms: 1 };
    const parsed = parseSession(JSON.parse(JSON.stringify(makeSession({ breakpoints: [{ target: 'node', node_id: 'n_dev' }], step_mode: true, launch_snapshot: snapshot }))));
    expect(parsed.launch_snapshot).toMatchObject(snapshot);
    expect(parsed.breakpoints).toEqual([{ target: 'node', node_id: 'n_dev' }]);
  });

  it('toggles pauses on graph nodes and cards, and opens a held node in the drawer', async () => {
    const session = makeSession({ id: 'ses_b', launch_snapshot: { flow: FLOW, skipped_step_ids: [], launched_at_utc_ms: 1 }, cards: [makeCard({ code: 'C-1', title: 'Login' })] });
    const puts: unknown[] = [];
    let resolveStatus = 409;
    vi.stubGlobal('fetch', (url: string, init?: RequestInit): Promise<Response> => {
      const body: unknown = typeof init?.body === 'string' ? JSON.parse(init.body) : null;
      if (url.endsWith('/breakpoints') && init?.method === 'PUT') {
        puts.push(body);
        const breakpoints = typeof body === 'object' && body !== null && 'breakpoints' in body ? body.breakpoints : [];
        return Promise.resolve(new Response(JSON.stringify({ ...session, breakpoints })));
      }
      if (url.endsWith('/breakpoints/held')) return Promise.resolve(new Response(JSON.stringify(resolveStatus === 204 ? [] : [heldAt('Text')])));
      if (url.endsWith('/resolve')) return Promise.resolve(new Response(resolveStatus === 204 ? null : '{"status":409,"detail":"paused"}', { status: resolveStatus }));
      return Promise.resolve(new Response(url.includes('/api/sessions/') ? JSON.stringify(session) : '[]'));
    });
    useSessionStore.setState({ sessions: [session] });
    useSessionStore.getState().setClient(createSpec003ApiClient('http://127.0.0.1:4999'));
    render(<LiveGraph />);

    fireEvent.click(screen.getByTestId('graph-pauses'));
    const steps: ReadonlyArray<[string, unknown]> = [
      ['graph-pause-node-n_dev', [{ target: 'node', node_id: 'n_dev' }]],
      ['graph-pause-card-crd_C-1', [{ target: 'node', node_id: 'n_dev' }, { target: 'card', card_id: 'crd_C-1' }]],
    ];
    for (const [testId, breakpoints] of steps) {
      fireEvent.click(await screen.findByTestId(testId));
      await waitFor(() => { expect(puts.at(-1)).toEqual({ breakpoints }); });
    }

    fireEvent.click(await screen.findByTestId('graph-held-inspect-bkp_1'));
    const drawer = await screen.findByTestId('breakpoint-drawer');
    expect(drawer.textContent).toContain('Paused before Dev');
    expect(screen.getByTestId<HTMLTextAreaElement>('breakpoint-brief').value).toBe('Build it');
    expect(screen.getByTestId<HTMLInputElement>('breakpoint-value-goal').value).toBe('ship');
    expect(screen.getByTestId('breakpoint-prompt').textContent).toContain('goal: ship');

    // A decision that comes after the hold stopped waiting is a calm line, never a crash.
    fireEvent.click(screen.getByTestId('breakpoint-run'));
    expect((await screen.findByTestId('breakpoint-notice')).textContent).toContain('no longer waiting');
    resolveStatus = 204;
    fireEvent.click(screen.getByTestId('breakpoint-run'));
    await waitFor(() => { expect(screen.queryByTestId('breakpoint-drawer')).toBeNull(); });
  });

  it('runs, steps, skips with a checked output or continues without pausing', async () => {
    const cases: ReadonlyArray<[OutputKind, (onResolve: ReturnType<typeof vi.fn>) => void, BreakpointActionRequest | null, string | null]> = [
      ['Text', () => { fireEvent.change(screen.getByTestId('breakpoint-brief'), { target: { value: 'Build less' } }); fireEvent.click(screen.getByTestId('breakpoint-run')); }, { action: 'run', brief: 'Build less' }, null],
      ['Text', () => { fireEvent.click(screen.getByTestId('breakpoint-step')); }, { action: 'step' }, null],
      ['Text', () => { fireEvent.click(screen.getByTestId('breakpoint-continue')); }, { action: 'continue_removing_breakpoint' }, null],
      ['Text', () => { fireEvent.click(screen.getByTestId('breakpoint-skip-toggle')); fireEvent.change(screen.getByTestId('breakpoint-output'), { target: { value: 'by hand' } }); fireEvent.click(screen.getByTestId('breakpoint-skip-send')); }, { action: 'skip_with_manual_output', output: { Text: 'by hand' } }, null],
      ['Data', () => { fireEvent.click(screen.getByTestId('breakpoint-skip-toggle')); fireEvent.change(screen.getByTestId('breakpoint-output'), { target: { value: 'not json' } }); fireEvent.click(screen.getByTestId('breakpoint-skip-send')); }, null, 'not valid JSON'],
      ['Data', (onResolve) => { onResolve.mockResolvedValue('The manual output does not meet the Data output contract'); fireEvent.click(screen.getByTestId('breakpoint-skip-toggle')); fireEvent.change(screen.getByTestId('breakpoint-output'), { target: { value: '{}' } }); fireEvent.click(screen.getByTestId('breakpoint-skip-send')); }, { action: 'skip_with_manual_output', output: { Json: {} } }, 'does not meet the Data output contract'],
    ];
    for (const [kind, trigger, sent, error] of cases) {
      const onResolve = vi.fn().mockResolvedValue(null);
      render(<BreakpointInspectorDrawer held={heldAt(kind)} label="Dev" notice={null} onResolve={onResolve} onClose={vi.fn()} />);
      trigger(onResolve);
      if (sent !== null) await waitFor(() => { expect(onResolve).toHaveBeenCalledWith(sent); });
      else expect(onResolve).not.toHaveBeenCalled();
      if (error !== null) expect((await screen.findByTestId('breakpoint-error')).textContent).toContain(error);
      cleanup();
    }
    render(<BreakpointInspectorDrawer held={heldAt('Code')} label="Dev" notice={null} onResolve={vi.fn()} onClose={vi.fn()} />);
    fireEvent.click(screen.getByTestId('breakpoint-skip-toggle'));
    expect(screen.getByTestId('breakpoint-skip-refusal').textContent).toContain('Code changes through commits');
    expect(screen.queryByTestId('breakpoint-skip-send')).toBeNull();
  });

  it('offers to reuse the previous session pauses at launch and sends the choice', async () => {
    const project: Project = { id: 'prj_a', name: 'A', description: '', root_path: '/a', asset_output_subdir: 'assets', linked_folders: [], core_instruction: '', created_at_utc_ms: 0, updated_at_utc_ms: 0 };
    const flow: FlowGraph = { id: 'flw_b', name: 'B', description: '', nodes: [], edges: [], ui_meta: { is_template: false, turns: [] } };
    // Only the step pauses of the latest session a person started carry over: never its cards,
    // never a later trigger's session.
    const trigger = { trigger_id: 'trg_a', trigger_name: 'Nightly', idempotency_key: 'k', fired_at_utc_ms: 3 };
    useSessionStore.setState({ sessions: [
      makeSession({ id: 'ses_old', project_id: 'prj_a', flow_id: 'flw_b', created_at_utc_ms: 1, breakpoints: [{ target: 'node', node_id: 'n_a' }, { target: 'node', node_id: 'n_b' }] }),
      makeSession({ id: 'ses_mine', project_id: 'prj_a', flow_id: 'flw_b', created_at_utc_ms: 2, breakpoints: [{ target: 'node', node_id: 'n_dev' }, { target: 'card', card_id: 'crd_1' }] }),
      makeSession({ id: 'ses_trg', project_id: 'prj_a', flow_id: 'flw_b', created_at_utc_ms: 3, trigger_attribution: trigger, breakpoints: [{ target: 'node', node_id: 'n_a' }, { target: 'node', node_id: 'n_b' }] }),
    ] });
    const created: unknown[] = [];
    vi.stubGlobal('fetch', (url: string, init?: RequestInit): Promise<Response> => {
      if (url.endsWith('/api/sessions/preflight')) {
        return Promise.resolve(new Response(JSON.stringify({ report: { can_launch: true, skipped_step_ids: [], checks: [] }, defaults: { title: '', brief: '', yolo_enabled: false, turns: [] }, inputs: [] })));
      }
      if (url.endsWith('/api/sessions') && init?.method === 'POST') {
        created.push(typeof init.body === 'string' ? JSON.parse(init.body) : null);
        return Promise.resolve(new Response('{"detail":"stop"}', { status: 422 }));
      }
      return Promise.resolve(new Response('[]'));
    });
    render(
      <NewSessionModal isOpen projects={[project]} defaultProjectId="prj_a" agents={[]} flows={[flow]}
        spec003Client={createSpec003ApiClient('http://127.0.0.1:4999')} onClose={vi.fn()} onCreated={vi.fn()} />,
    );
    fireEvent.change(screen.getByTestId('new-session-title'), { target: { value: 'Launch' } });
    fireEvent.change(screen.getByTestId('new-session-flow-select'), { target: { value: 'flw_b' } });
    const reuse = await screen.findByTestId<HTMLInputElement>('new-session-reuse-breakpoints');
    expect(reuse.checked).toBe(true);
    expect(reuse.parentElement?.textContent).toContain('· 1');
    fireEvent.click(reuse);
    await waitFor(() => { expect(screen.getByTestId('new-session-submit').hasAttribute('disabled')).toBe(false); });
    fireEvent.click(screen.getByTestId('new-session-submit'));
    await waitFor(() => { expect(created).toHaveLength(1); });
    expect(created[0]).toMatchObject({ flow_id: 'flw_b', carry_over_breakpoints: false });
  });

  it('opens a held step from Needs you in the Graph view inspector', async () => {
    const item: AttentionItem = {
      id: 'att_bkp_1', kind: 'BreakpointReached', breakpoint_id: 'bkp_1', session_id: 'ses_b', session_title: 'B', project_id: null,
      project_name: 'A', sentence: 'Paused before Dev', action_label: 'Inspect', waiting_since_utc_ms: Date.now(),
    };
    vi.stubGlobal('fetch', (url: string): Promise<Response> =>
      Promise.resolve(new Response(url.endsWith('/breakpoints/held') ? JSON.stringify([heldAt('Text')]) : '[]')));
    useSessionStore.getState().setClient({ ...createSpec003ApiClient('http://127.0.0.1:4999'), listAttention: async () => [item] });
    await useSessionStore.getState().loadGates();
    const onOpenSession = vi.fn();
    render(<HomeOverviewPage sessions={[]} agents={[]} projects={[]} onOpenSession={onOpenSession} onOpenProject={vi.fn()} onCreateProject={vi.fn().mockResolvedValue(null)} onDeleteProject={vi.fn()} />);
    expect(screen.queryByTestId('attention-open-session-att_bkp_1')).toBeNull();
    fireEvent.click(screen.getByTestId('attention-inspect-breakpoint-att_bkp_1'));
    expect(onOpenSession).toHaveBeenCalledWith('ses_b', 'graph');
    // A released hold leaves Needs you on its event, with no refresh.
    let handlers: SessionEventHandlers | null = null;
    useSessionStore.getState().setClient({
      ...createSpec003ApiClient('http://127.0.0.1:4999'), listAttention: async () => [], getSession: async () => makeSession({ id: 'ses_b' }),
      connectSessionEvents: (_id: string, h: SessionEventHandlers): (() => void) => { handlers = h; return (): void => {}; },
    });
    const stop = useSessionStore.getState().watchSession('ses_b');
    act(() => { handlers?.onEvent(parseSessionEventFrame({ seq: 1, payload: { stream: 'session', event: { type: 'breakpoint_resolved', breakpoint_id: 'bkp_1', run_id: 'run_1', node_id: 'n_dev', by: { kind: 'system' }, released: 'stopped' } } })); });
    await waitFor(() => { expect(screen.queryByTestId('attention-item-att_bkp_1')).toBeNull(); });
    stop();
    cleanup();
    // The session no longer pauses anywhere (its breakpoint was removed while the node was
    // held), yet the held node still opens.
    useSessionStore.setState({ heldBreakpoints: {}, sessions: [makeSession({ id: 'ses_b', launch_snapshot: { flow: FLOW, skipped_step_ids: [], launched_at_utc_ms: 1 } })] });
    render(<LiveGraph />);
    expect((await screen.findByTestId('breakpoint-drawer')).textContent).toContain('Paused before Dev');
  });

  it('marks runs a person changed at a breakpoint, and never a released hold', () => {
    const audit = (...overrides: RunOverrideAudit['overrides']): RunOverrideAudit => ({ overrides, by: { kind: 'user' }, at_utc_ms: 1 });
    const span = (override_audit: RunOverrideAudit | null) => ({ id: 's1', agent_name: 'Dev', kind: 'Work' as const, label: 'Build', start_utc_ms: 1, end_utc_ms: 2, override_audit });
    const turn = (override_audit: RunOverrideAudit | null) => makeTurn({ id: 't1', agents: [makeExec({ override_audit })] });
    const view = (session: SessionViewProps['session']): SessionViewProps => ({ session, agents: [], flows: [], selectedTurnId: null, onSelectTurn: vi.fn(), onOpenView: vi.fn(), visibleViewIds: [], onAddTurn: vi.fn() });
    const cases: ReadonlyArray<[() => ReactElement, string, readonly string[]]> = [
      [() => <TimelineView {...view(makeSession({ timeline: [span(audit('edited_brief', 'manual_output'))] }))} />, 'timeline-table-override-s1', ['edited-inputs', 'manual-output']],
      [() => <TimelineView {...view(makeSession({ timeline: [span(null)] }))} />, 'timeline-table-override-s1', []],
      [() => <SummaryView {...view(makeSession({ turns: [turn(audit('edited_inputs'))] }))} />, 'summary-override-t1', ['edited-inputs']],
      [() => <SummaryView {...view(makeSession({ turns: [turn(audit())] }))} />, 'summary-override-t1', []],
    ];
    for (const [element, prefix, shown] of cases) {
      const { container } = render(element());
      const badges = [...container.querySelectorAll(`[data-testid^="${prefix}-"]`)];
      expect(badges.map((b) => b.getAttribute('data-testid'))).toEqual(shown.map((s) => `${prefix}-${s}`));
      for (const b of badges) expect(b.className).not.toMatch(/#[0-9a-f]{3,6}|-(zinc|slate|gray|neutral)-|-(black|white)\b|transition-all/);
      cleanup();
    }
  });
});
