import { useState } from 'react';
import type { ReactElement } from 'react';
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { AgentProfile, FlowConfigFile, HarnessOverview, Session, StepId, TurnId, UpdateSessionStepRequest } from '@prometheon/contracts';
import { createStarterAgents, useAgentRosterStore, useSessionStore } from '@prometheon/domain';
import { makeExec, makeSession, makeTurn } from '@prometheon/domain/testing';
import { SessionGraphView } from '../SessionGraphView';

const at = { x: 0, y: 0 };
/** Spec (PM) → Plan (Architect, Dev) → Build (Coder). */
const FLOW: FlowConfigFile = {
  schema_version: 1, flow_id: 'flw_step', name: 'Step', description: '', is_template: false, engine_class: 'TurnRoundFlowEngine',
  start_node: { node_id: 'start', label: 'Start', position: at }, end_node: { node_id: 'end', label: 'End', position: at },
  turns: [
    { id: 's1', order_index: 1, title: 'Spec', description: '', output_name: 'spec', output_kind: 'Text' },
    { id: 's2', order_index: 2, title: 'Plan', description: '', output_name: 'plan', output_kind: 'Data' },
    { id: 's3', order_index: 3, title: 'Build', description: '', output_name: 'code', output_kind: 'Code' },
  ],
  inputs: [], loops: [],
  agents: [
    { node_id: 'n_pm', label: 'PM', agent_id: 'agt_pm', turn_id: 's1', position: at },
    { node_id: 'n_arch', label: 'Architect', agent_id: 'agt_arch', turn_id: 's2', position: at },
    { node_id: 'n_dev', label: 'Dev', agent_id: 'agt_dev', turn_id: 's2', position: at },
    { node_id: 'n_code', label: 'Coder', agent_id: 'agt_code', turn_id: 's3', position: at },
  ],
  connections: [
    { id: 'e0', from_node: 'start', from_port: 'out', to_node: 'n_pm', to_port: 'prompt', kind: 'Forward', interaction: 'OutputHandoff' },
    { id: 'e1', from_node: 'n_pm', from_port: 'text', to_node: 'n_arch', to_port: 'prompt', kind: 'Forward', interaction: 'OutputHandoff' },
    { id: 'e2', from_node: 'n_arch', from_port: 'text', to_node: 'n_code', to_port: 'prompt', kind: 'Forward', interaction: 'OutputHandoff' },
  ],
};

/** A finished, a running and a pending step. */
function session(status: Session['status'] = 'Running'): Session {
  return makeSession({
    id: 'ses_step', status,
    launch_snapshot: { flow: FLOW, skipped_step_ids: [], launched_at_utc_ms: 1 },
    turns: [
      makeTurn({ id: 'trn_1', session_id: 'ses_step', step_id: 's1', order_index: 0, title: 'Spec', status: 'Done', started_at_utc_ms: 2, duration_ms: 92_000, agents: [makeExec({ agent_id: 'agt_pm', agent_name: 'PM', status: 'Done' })] }),
      makeTurn({ id: 'trn_2', session_id: 'ses_step', step_id: 's2', order_index: 1, title: 'Plan', status: 'Running', started_at_utc_ms: 3, agents: [
        makeExec({ agent_id: 'agt_arch', agent_name: 'Architect', status: 'Running', model_label: '' }),
        makeExec({ agent_id: 'agt_dev', agent_name: 'Dev', status: 'Running', model_label: 'opus' }),
      ] }),
      makeTurn({ id: 'trn_3', session_id: 'ses_step', step_id: 's3', order_index: 2, title: 'Build', status: 'Pending', started_at_utc_ms: null, agents: [makeExec({ agent_id: 'agt_code', agent_name: 'Coder', status: 'Pending' })] }),
    ],
  });
}

function Harness(props: { readonly session: Session; readonly first: TurnId }): ReactElement {
  const [selected, setSelected] = useState<TurnId | null>(props.first);
  return <SessionGraphView session={props.session} selectedTurnId={selected} onSelectTurn={setSelected} onOpenTurnTab={vi.fn()} onOpenAddTurn={vi.fn()} />;
}

const spyUpdateStep = (): ReturnType<typeof vi.fn<(sessionId: string, stepId: StepId, req: UpdateSessionStepRequest) => Promise<string | null>>> => {
  const spy = vi.fn<(sessionId: string, stepId: StepId, req: UpdateSessionStepRequest) => Promise<string | null>>().mockResolvedValue(null);
  useSessionStore.setState({ updateStep: spy });
  return spy;
};

describe('the step panel of a session\'s Graph (W7-STEP, 1440x900)', () => {
  afterEach(() => {
    cleanup();
    useSessionStore.getState().reset();
    useAgentRosterStore.setState({ agents: [], harnesses: [] });
  });

  it('opens the step panel on a step and the agent panel on an agent, and the Step chip goes back', () => {
    render(<Harness session={session()} first="trn_1" />);
    fireEvent.click(screen.getByTestId('graph-node-trn_3'));
    const strip = screen.getByTestId('graph-inspector-strip');
    expect(within(strip).getByTestId('graph-step-panel').getAttribute('data-editable')).toBe('true');
    expect(within(strip).queryByTestId('graph-agent-detail-panel')).toBeNull();
    expect(within(strip).getByTestId('graph-inspector-step-chip').getAttribute('aria-pressed')).toBe('true');

    fireEvent.click(screen.getByTestId('graph-turn-agent-trn_2-agt_arch'));
    expect(within(strip).getByTestId('graph-agent-detail-panel').textContent).toContain('Architect');
    expect(within(strip).queryByTestId('graph-step-panel')).toBeNull();
    expect(within(strip).getByTestId('graph-inspector-step-chip').getAttribute('aria-pressed')).toBe('false');

    fireEvent.click(within(strip).getByTestId('graph-inspector-step-chip'));
    expect(within(strip).getByTestId('graph-step-panel-locked').textContent).toBe('This step is running; only steps that have not started can change.');
    // Its neighbourhood opens to read, and says why nothing there changes.
    fireEvent.click(within(strip).getByTestId('graph-step-relations-expand'));
    expect(screen.getByTestId('graph-step-relations-dialog-locked').textContent).toContain('This step is running');
    expect(screen.queryByTestId('graph-step-relations-dialog-in-add')).toBeNull();
    fireEvent.keyDown(screen.getByTestId('graph-step-relations-dialog'), { key: 'Escape' });
    // The step's name, status, round and time head the panel.
    fireEvent.click(screen.getByTestId('graph-node-trn_1'));
    expect(strip.textContent).toContain('Took 1 min 32 s');
  });

  it('changes a step that has not started through the daemon, and says why a started one does not change', async () => {
    const updateStep = spyUpdateStep();
    render(<Harness session={session()} first="trn_3" />);
    const panel = screen.getByTestId('graph-step-panel');
    // What it takes, named and typed, and where it comes from.
    expect(within(panel).getByTestId('graph-step-panel-take-n_arch').textContent).toContain('plan · Data from Plan');
    fireEvent.change(within(panel).getByTestId('graph-step-panel-output-name'), { target: { value: 'notes' } });
    fireEvent.click(within(panel).getByRole('button', { name: 'Optional' }));
    // Build has one agent: the engine would hold no conversation, so no talking turns are offered.
    expect(within(panel).getByRole('button', { name: 'Turns' }).hasAttribute('disabled')).toBe(true);
    expect(within(panel).getByTestId('graph-step-panel-turns-why').textContent).toContain('two of the step\'s agents joined by a talk line');
    fireEvent.click(within(panel).getByTestId('graph-step-panel-save'));
    await waitFor(() => { expect(updateStep).toHaveBeenCalledTimes(1); });
    expect(updateStep).toHaveBeenCalledWith('ses_step', 's3', { output_name: 'notes', output_optional: true });
    await waitFor(() => { expect(within(panel).queryByTestId('graph-step-panel-save')).toBeNull(); });

    // A refusal from the daemon stays on the panel with the change.
    updateStep.mockResolvedValueOnce('Step \'Plan\' already names its output \'plan\'');
    fireEvent.change(within(panel).getByTestId('graph-step-panel-output-name'), { target: { value: 'plan' } });
    fireEvent.click(within(panel).getByTestId('graph-step-panel-save'));
    expect(await within(panel).findByText('Step \'Plan\' already names its output \'plan\'')).toBeTruthy();
    expect(within(panel).getByTestId('graph-step-panel-save')).toBeTruthy();
    cleanup();

    render(<Harness session={session()} first="trn_1" />);
    const done = screen.getByTestId('graph-step-panel');
    expect(within(done).getByTestId('graph-step-panel-locked').textContent).toBe('This step has finished; only steps that have not started can change.');
    expect(within(done).queryByTestId('graph-step-panel-output-name')).toBeNull();
    expect(within(done).getByTestId('graph-step-panel-output-text').textContent).toBe('spec · Text · Required');
    cleanup();

    render(<Harness session={session('Completed')} first="trn_3" />);
    expect(screen.getByTestId('graph-step-panel-locked').textContent).toBe('The session has ended; its steps no longer change.');
  });

  it('adds a handoff from an earlier step in the neighbourhood editor, and refuses one that is already there', async () => {
    const updateStep = spyUpdateStep();
    render(<Harness session={session()} first="trn_3" />);
    expect(screen.getByTestId('graph-step-relations-takes').textContent).toBe('Plan');
    fireEvent.click(screen.getByTestId('graph-step-relations-expand'));
    const dialog = screen.getByTestId('graph-step-relations-dialog');
    const from = within(dialog).getByTestId('graph-step-relations-dialog-in-from');
    fireEvent.change(from, { target: { value: 'n_arch' } });
    fireEvent.click(within(dialog).getByTestId('graph-step-relations-dialog-in-add'));
    expect(within(dialog).getByText('That handoff is already there.')).toBeTruthy();
    expect(updateStep).not.toHaveBeenCalled();
    fireEvent.change(from, { target: { value: 'n_pm' } });
    fireEvent.click(within(dialog).getByTestId('graph-step-relations-dialog-in-add'));
    await waitFor(() => { expect(updateStep).toHaveBeenCalledWith('ses_step', 's3', { add_links: [{ from_node: 'n_pm', to_node: 'n_code' }] }); });
    fireEvent.click(within(dialog).getByTestId('graph-step-relations-remove-e2'));
    await waitFor(() => { expect(updateStep).toHaveBeenLastCalledWith('ses_step', 's3', { remove_link_ids: ['e2'] }); });
  });

  it('keeps a step\'s unsaved changes across a look at one of its agents, takes a second field, and offers turns where its agents can talk', async () => {
    const updateStep = spyUpdateStep();
    const talking: FlowConfigFile = { ...FLOW, talk_lines: [{ id: 'tl_plan', from_node: 'n_arch', to_node: 'n_dev' }] };
    const base = session();
    const waiting: Session = {
      ...base,
      launch_snapshot: { flow: talking, skipped_step_ids: [], launched_at_utc_ms: 1 },
      turns: base.turns.map((turn) => (turn.id !== 'trn_2' ? turn : {
        ...turn, status: 'Pending', started_at_utc_ms: null, agents: turn.agents.map((a) => ({ ...a, status: 'Pending' })),
      })),
    };
    render(<Harness session={waiting} first="trn_2" />);
    const panel = (): HTMLElement => screen.getByTestId('graph-step-panel');
    fireEvent.change(within(panel()).getByTestId('graph-step-panel-take-n_pm-mode'), { target: { value: 'selected_fields' } });
    const fields = within(panel()).getByTestId('graph-step-panel-take-n_pm-fields');
    // The comma and the space stay while the person types; the list is read on Enter.
    fireEvent.change(fields, { target: { value: 'summary, ' } });
    expect(within(panel()).getByTestId<HTMLInputElement>('graph-step-panel-take-n_pm-fields').value).toBe('summary, ');
    fireEvent.change(fields, { target: { value: 'summary, risks' } });
    fireEvent.keyDown(fields, { key: 'Enter' });
    fireEvent.click(within(panel()).getByRole('button', { name: 'Turns' }));
    expect(within(panel()).queryByTestId('graph-step-panel-turns-why')).toBeNull();
    // A look at an agent and back keeps what was not saved yet.
    fireEvent.click(screen.getByTestId('graph-inspector-agent-chip-agt_arch'));
    expect(screen.queryByTestId('graph-step-panel')).toBeNull();
    fireEvent.click(screen.getByTestId('graph-inspector-step-chip'));
    fireEvent.click(within(panel()).getByTestId('graph-step-panel-save'));
    await waitFor(() => { expect(updateStep).toHaveBeenCalledTimes(1); });
    expect(updateStep).toHaveBeenCalledWith('ses_step', 's2', {
      conversation_turns: 4,
      inputs: [{ mode: 'selected_fields', source: 'n_pm', fields: ['summary', 'risks'] }],
    });
  });

  it('sends what a step takes only for rows still there, and drops a draft once the step starts', async () => {
    const updateStep = spyUpdateStep();
    const base = session();
    const pending = (flow: FlowConfigFile, status: 'Pending' | 'Running'): Session => ({
      ...base,
      launch_snapshot: { flow, skipped_step_ids: [], launched_at_utc_ms: 1 },
      turns: base.turns.map((turn) => (turn.id !== 'trn_2' ? turn : {
        ...turn, status, started_at_utc_ms: status === 'Pending' ? null : 7, agents: turn.agents.map((a) => ({ ...a, status })),
      })),
    });
    const { rerender } = render(<Harness session={pending(FLOW, 'Pending')} first="trn_2" />);
    const panel = (): HTMLElement => screen.getByTestId('graph-step-panel');
    fireEvent.change(within(panel()).getByTestId('graph-step-panel-take-n_pm-mode'), { target: { value: 'none' } });
    fireEvent.change(within(panel()).getByTestId('graph-step-panel-output-name'), { target: { value: 'notes' } });
    // Spec's handoff to Plan goes meanwhile (through the neighbourhood editor): its row goes with it.
    const unfed: FlowConfigFile = { ...FLOW, connections: FLOW.connections.filter((c) => c.id !== 'e1') };
    rerender(<Harness session={pending(unfed, 'Pending')} first="trn_2" />);
    fireEvent.click(within(panel()).getByTestId('graph-step-panel-save'));
    await waitFor(() => { expect(updateStep).toHaveBeenCalledTimes(1); });
    expect(updateStep).toHaveBeenCalledWith('ses_step', 's2', { output_name: 'notes' });

    // A draft left when the step starts is dropped, said once, and not shown as the step's.
    fireEvent.change(within(panel()).getByTestId('graph-step-panel-output-name'), { target: { value: 'later' } });
    rerender(<Harness session={pending(unfed, 'Running')} first="trn_2" />);
    expect(within(panel()).getByTestId('graph-step-panel-draft-lost')).toBeTruthy();
    expect(within(panel()).getByTestId('graph-step-panel-output-text').textContent).toContain('plan · Data');
    fireEvent.click(screen.getByTestId('graph-inspector-agent-chip-agt_arch'));
    fireEvent.click(screen.getByTestId('graph-inspector-step-chip'));
    expect(within(panel()).queryByTestId('graph-step-panel-draft-lost')).toBeNull();
  });

  it('writes the model next to the CLI and effort, and "default model" when the agent runs the CLI\'s own', () => {
    const base = createStarterAgents(1)[0];
    if (base === undefined) throw new Error('fixture');
    const runtime = base.runtime;
    if (runtime.runtime_kind !== 'cli_harness') throw new Error('fixture');
    const profile = (id: string, model: string): AgentProfile => ({ ...base, id, runtime: { ...runtime, provider: 'ClaudeCode', model, effort: 'high' } });
    const claude: HarnessOverview = {
      descriptor: { harness_id: 'ClaudeCode', harness_class: 'ClaudeCodeHarness', display_name: 'Claude Code', binary_name: 'claude', capabilities: {}, commands: [], models: [] },
      detection: { harness_id: 'ClaudeCode', installed: true, login: 'unknown' },
    };
    useAgentRosterStore.setState({ agents: [profile('agt_arch', ''), profile('agt_dev', 'opus')], harnesses: [claude] });
    render(<Harness session={session()} first="trn_2" />);
    fireEvent.click(screen.getByTestId('graph-inspector-agent-chip-agt_arch'));
    expect(screen.getByTestId('graph-agent-detail-ids').textContent).toBe('Claude Code · default model · high');
    fireEvent.click(screen.getByTestId('graph-inspector-agent-chip-agt_dev'));
    expect(screen.getByTestId('graph-agent-detail-ids').textContent).toBe('Claude Code · opus · high');
  });
});
