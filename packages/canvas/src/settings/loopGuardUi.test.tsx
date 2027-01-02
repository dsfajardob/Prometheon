import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { ReactFlowProvider } from '@xyflow/react';
import type { AppSettings, InvocationRecord, RunEvent } from '@prometheon/contracts';
import { selectNodeRuntime, useRunTelemetryStore } from '@prometheon/domain';
import type { WorkerApiClient } from '@prometheon/domain';
import { NodeInspectorDrawer } from '@prometheon/inspectors/drawer';
import { agentNodePlugin } from '@prometheon/nodes';
import { GeneralGuardSettings } from './GeneralGuardSettings';

type Client = Pick<WorkerApiClient, 'getSettings' | 'patchSettings'>;
const FORBIDDEN_CLASSES = /#[0-9a-f]{3,8}\b|\b(bg|text|border)-(zinc|slate|gray|neutral)-\d|\bbg-(black|white)\b|\bdark:|transition-all/i;
/** Every rendered class is a DESIGN.md token: no hex, gray scales, dark: or transition-all. */
function expectTokensOnly(): void {
  const classes = Array.from(document.querySelectorAll('[class]')).flatMap((el) => (el.getAttribute('class') ?? '').split(/\s+/));
  expect(classes.filter((c) => FORBIDDEN_CLASSES.test(c))).toEqual([]);
}
const node = agentNodePlugin.createDefaultNode('agent_1', { x: 0, y: 0 });
const AgentCard = agentNodePlugin.CardComponent;

function LiveCard(): React.ReactElement {
  const runtime = useRunTelemetryStore(selectNodeRuntime(node.id));
  return <AgentCard node={node} selected={false} runtime={runtime} />;
}

const warning = (reason: 'repeated_calls' | 'silence', count: number, limit: number): RunEvent => ({
  GuardWarning: { run_id: 'run_1', node_id: node.id, invocation_id: 'inv_1', reason, count, limit, at_utc_ms: 1 },
});

describe('Loop and stall guard UI (1440x900, DESIGN.md tokens)', () => {
  beforeEach(() => {
    Object.defineProperty(window, 'innerWidth', { writable: true, value: 1440 });
    Object.defineProperty(window, 'innerHeight', { writable: true, value: 900 });
    useRunTelemetryStore.getState().reset();
    useRunTelemetryStore.getState().beginRun('run_1');
  });
  afterEach(() => { cleanup(); });

  it('node cards show the live pre-trip counter and drop it when the node stops', () => {
    render(<ReactFlowProvider><LiveCard /></ReactFlowProvider>);
    const apply = (event: RunEvent): void => { act(() => { useRunTelemetryStore.getState().applyRunEvent(event); }); };
    apply({ NodeStateChanged: { run_id: 'run_1', node_id: node.id, status: 'Running', iteration: 1, timestamp_unix_ms: 1 } });
    expect(screen.queryByTestId(`agent-node-guard-badge-${node.id}`)).toBeNull();
    for (const [event, text] of [
      [warning('repeated_calls', 4, 6), 'Repeated the same call 4 times'],
      [warning('repeated_calls', 5, 6), 'Repeated the same call 5 times'],
      [{ GuardWarning: { run_id: 'run_1', node_id: node.id, invocation_id: 'inv_1', reason: 'repeated_calls', count: 4, limit: 6, at_utc_ms: 1, tool_name: 'read_file' } }, 'Repeating read_file'],
      [warning('silence', 5, 15), 'Quiet for 5 minutes'],
    ] as const) {
      apply(event);
      expect(screen.getByTestId(`agent-node-guard-badge-${node.id}`).textContent).toBe(text);
    }
    apply({ NodeLogChunk: { run_id: 'run_1', node_id: node.id, stream: 'Stdout', text: 'back', timestamp_unix_ms: 2 } });
    expect(screen.queryByTestId(`agent-node-guard-badge-${node.id}`)).toBeNull();
    // A warning is withdrawn with `count: 0`, and an output ends it too.
    const badge = (): HTMLElement | null => screen.queryByTestId(`agent-node-guard-badge-${node.id}`);
    apply(warning('repeated_calls', 4, 6));
    apply(warning('repeated_calls', 0, 6));
    expect(badge()).toBeNull();
    apply(warning('repeated_calls', 4, 6));
    apply({ NodeOutputProduced: { run_id: 'run_1', node_id: node.id, port_id: 'out', value: { Text: 'done' } } });
    expect(badge()).toBeNull();
    apply(warning('repeated_calls', 4, 6));
    expectTokensOnly();
    apply({ NodeStateChanged: { run_id: 'run_1', node_id: node.id, status: 'Failed', iteration: 1, timestamp_unix_ms: 1 } });
    expect(screen.queryByTestId(`agent-node-guard-badge-${node.id}`)).toBeNull();
  });

  it('the inspector shows the live counter, the stuck reason and the repeated calls', () => {
    act(() => {
      const store = useRunTelemetryStore.getState();
      store.applyRunEvent({ NodeStateChanged: { run_id: 'run_1', node_id: node.id, status: 'Running', iteration: 1, timestamp_unix_ms: 1 } });
      store.applyRunEvent(warning('silence', 5, 15));
    });
    const invocation: InvocationRecord = {
      id: 'inv_1', run_id: 'run_1', node_id: node.id, agent_id: 'agt_1', iteration: 1, is_demo: false, succeeded: false,
      started_at_utc_ms: 1, duration_ms: 10, input_tokens: 0, output_tokens: 0, incomplete_metrics: false,
      stuck: { reason: 'repeated_calls', repeated_calls: [{ name: 'Read', summary: 'src/main.rs', count: 4 }] },
    };
    render(
      <NodeInspectorDrawer node={node} runtime={selectNodeRuntime(node.id)(useRunTelemetryStore.getState())}
        logs={[]} apiBaseUrl="http://127.0.0.1:0" onClose={vi.fn()} invocation={invocation} />,
    );
    expect(screen.getByTestId('inspector-guard-warning').textContent).toBe('Quiet for 5 of 15 minutes');
    expect(screen.getByTestId('inspector-stuck-reason').textContent).toContain('repeated the same calls');
    expect(screen.getByTestId('inspector-stuck-call').textContent).toContain('src/main.rs');
    expect(screen.getByTestId('inspector-stuck-call').textContent).toContain('4 times');
    expectTokensOnly();
  });

  it.each([
    { saved: {}, warn: '5', stop: '15', typed: ['7', '20'], patch: { stall_warn_minutes: 7, stall_stop_minutes: 20 } },
    { saved: { stall_warn_minutes: 2, stall_stop_minutes: 9 }, warn: '2', stop: '9', typed: ['3', '9'], patch: { stall_warn_minutes: 3, stall_stop_minutes: 9 } },
  ])('settings read stall minutes (defaults 5 and 15) and save them with PATCH', async ({ saved, warn, stop, typed, patch }) => {
    const client: Client = {
      getSettings: vi.fn<Client['getSettings']>().mockResolvedValue(saved satisfies AppSettings),
      patchSettings: vi.fn<Client['patchSettings']>((p) => Promise.resolve(p)),
    };
    render(<GeneralGuardSettings workerClient={client} />);
    await waitFor(() => { expect(client.getSettings).toHaveBeenCalled(); });
    const warnInput = screen.getByTestId<HTMLInputElement>('stall-warn-minutes');
    const stopInput = screen.getByTestId<HTMLInputElement>('stall-stop-minutes');
    await waitFor(() => { expect([warnInput.value, stopInput.value]).toEqual([warn, stop]); });
    expect(screen.queryByTestId('stall-guard-save')).toBeNull();
    fireEvent.change(warnInput, { target: { value: typed[0] } });
    fireEvent.change(stopInput, { target: { value: typed[1] } });
    expectTokensOnly();
    fireEvent.click(screen.getByTestId('stall-guard-save'));
    await waitFor(() => { expect(client.patchSettings).toHaveBeenCalledWith(patch); });
    await waitFor(() => { expect(screen.queryByTestId('stall-guard-save')).toBeNull(); });
  });

  it('rejects a stop time that does not come after the warning', () => {
    const client: Client = { getSettings: vi.fn<Client['getSettings']>().mockResolvedValue({}), patchSettings: vi.fn<Client['patchSettings']>() };
    render(<GeneralGuardSettings workerClient={client} />);
    fireEvent.change(screen.getByTestId('stall-stop-minutes'), { target: { value: '4' } });
    fireEvent.click(screen.getByTestId('stall-guard-save'));
    expect(screen.getByRole('alert').textContent).toContain('after the warning');
    expect(client.patchSettings).not.toHaveBeenCalled();
  });

});
