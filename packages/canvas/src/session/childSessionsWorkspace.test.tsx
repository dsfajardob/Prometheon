import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { FlowConfigFile, FlowGraph, FlowNode, Project, SessionStatus, SessionTreeResponse, SessionTreeRow } from '@prometheon/contracts';
import { createSpec003ApiClient, useNavigationStore, useSessionStore } from '@prometheon/domain';
import type { Spec003ApiClient } from '@prometheon/domain';
import { makeSession, makeTurn } from '@prometheon/domain/testing';
import { NewSessionModal } from './NewSessionModal';
import { SessionWorkspace } from './SessionWorkspace';
import { TurnView } from './TurnView';
import { UsageView } from './UsageView';
import { formatTokensCompact } from './sessionFormatters';
import { formatWorkTime } from './UsageTimes';

const STEPS = ['art', 'sfx', 'music', 'voice', 'qa'] as const;
const FLOW: FlowConfigFile = {
  schema_version: 1, flow_id: 'flw_game', name: 'Game', description: '', is_template: false, engine_class: 'TurnRoundFlowEngine',
  start_node: { node_id: 'start', label: 'Start', position: { x: 0, y: 0 } },
  end_node: { node_id: 'end', label: 'End', position: { x: 0, y: 0 } },
  turns: [], inputs: [], loops: [], connections: [], agents: [],
  subflow_nodes: STEPS.map((id) => ({ node_id: id, label: `Make ${id}`, flow_id: 'flw_part', output_kind: 'Any', turn_id: 'step_make', position: { x: 0, y: 0 } })),
};
const SNAPSHOT = { flow: FLOW, skipped_step_ids: [], launched_at_utc_ms: 1 };

function row(id: string, parent: string | null, extra: Partial<SessionTreeRow> = {}): SessionTreeRow {
  const tokens = { input_tokens: 0, output_tokens: 0 };
  return { session_id: id, depth: parent === null ? 0 : 1, title: id, status: 'Running', waiting_count: 0, cards_count: 0, tokens, active_ms: 0, ...(parent === null ? {} : { parent_session_id: parent }), ...extra };
}

/** A fake daemon that answers `rows` as the tree; `reads` is its tree route. */
function client(rows: SessionTreeRow[], extra: Partial<Spec003ApiClient> = {}): { readonly api: Spec003ApiClient; readonly reads: ReturnType<typeof vi.fn> } {
  const tree: SessionTreeResponse = { top_session_id: rows[0]?.session_id ?? '', rows, waiting_count: 0, cards_count: 0, tokens: { input_tokens: 0, output_tokens: 0 }, active_ms: 0 };
  const reads = vi.fn(async () => tree);
  const api = { ...createSpec003ApiClient('http://127.0.0.1:1'), getSessionTree: reads, getSession: vi.fn(async (id: string) => makeSession({ id })), ...extra };
  return { api, reads };
}

const opened = (): unknown[] => { const nav = useNavigationStore.getState(); return [nav.activeSessionId, nav.activeSessionTab]; };

beforeEach(() => { vi.stubGlobal('fetch', () => Promise.resolve(new Response('[]'))); });
afterEach(() => {
  cleanup();
  useSessionStore.getState().reset();
  useNavigationStore.setState({ activeSessionId: null });
  vi.unstubAllGlobals();
});

describe('sessions inside a session', () => {
  it('lists the flows a launch runs inside, under the step that runs each, with the version it runs', async () => {
    const step = (id: string, flow: string, pinned: number | null): FlowNode => ({
      id, label: `Run ${flow}`, position: { x: 0, y: 0 }, kind: { SubFlow: { flow_id: flow, pinned_version: pinned, output_kind: 'Any' } }, inputs: [], outputs: [], ui_meta: { turn_id: 's0' },
    });
    const graph = (id: string, name: string, nodes: FlowNode[]): FlowGraph => ({ id, name, description: '', nodes, edges: [], ui_meta: { is_template: false, turns: [{ id: 's0', order_index: 1, title: 'Make', description: '' }] } });
    const flows = [graph('flw_top', 'Game', [step('n_art', 'flw_art', 2), step('n_gone', 'flw_gone', null)]), graph('flw_art', 'Art', [step('n_px', 'flw_px', null)]), graph('flw_px', 'Pixels', [])];
    const project: Project = { id: 'prj_a', name: 'A', description: '', root_path: '/a', asset_output_subdir: 'assets', linked_folders: [], core_instruction: '', created_at_utc_ms: 0, updated_at_utc_ms: 0 };
    render(<NewSessionModal isOpen projects={[project]} defaultProjectId="prj_a" agents={[]} flows={flows} spec003Client={createSpec003ApiClient('http://127.0.0.1:1')} onClose={vi.fn()} onCreated={vi.fn()} />);
    fireEvent.change(screen.getByTestId('new-session-flow-select'), { target: { value: 'flw_top' } });
    expect((await screen.findByTestId('new-session-nested-flows')).textContent).toContain('Each version is fixed when the session starts');
    const items = screen.getAllByTestId('new-session-nested-flow');
    expect(items.map((li) => li.textContent)).toEqual(['Run flw_art›Artv2', 'Run flw_px›Pixelslatest version', "Run flw_gone›The flow 'flw_gone' was not foundlatest version"]);
    expect(items.map((li) => li.className.includes('pl-4'))).toEqual([false, true, false]);
  });

  it('shows the path above a session inside, opens a session above, and says its parent step delivers it', async () => {
    const child = makeSession({ id: 'ses_kid', title: 'Child', child_of: { parent_session_id: 'ses_mid', top_session_id: 'ses_top', parent_node_id: 'art', parent_run_key: 'k', attempt: 1, depth: 2, session_path: ['ses_top', 'ses_mid'], start_commits: {} } });
    const top = makeSession({ id: 'ses_top', title: 'Top' });
    for (const [session, isChild] of [[child, true], [top, false]] as const) {
      const { api, reads } = client([row('ses_top', null, { title: 'Top' }), row('ses_mid', 'ses_top', { title: 'Parent' }), row('ses_kid', 'ses_mid', { title: 'Child', depth: 2 })]);
      render(<SessionWorkspace session={session} activeTab="usage" agents={[]} flows={[]} spec003Client={api} onChangeTab={vi.fn()} onBackToHome={vi.fn()} />);
      expect([screen.queryByTestId('session-delivered-by-parent')?.textContent ?? null, screen.queryByTestId('session-delivery-trigger') !== null])
        .toEqual(isChild ? ['Delivered by its parent step', false] : [null, true]);
      if (isChild) {
        await waitFor(() => { expect(screen.getByTestId('session-tree-breadcrumb').textContent).toBe('Top›Parent›Child'); });
        fireEvent.click(screen.getByTestId('session-tree-crumb-ses_top'));
        await waitFor(() => { expect(opened()).toEqual(['ses_top', 'summary']); });
      } else {
        expect(screen.queryByTestId('session-tree-breadcrumb')).toBeNull();
        expect(reads).not.toHaveBeenCalled();
      }
      cleanup();
    }
  });

  it("shows how each flow step's latest session inside stands, its attempt, and the way on", async () => {
    const session = makeSession({ id: 'ses_top', launch_snapshot: SNAPSHOT, turns: [makeTurn({ id: 'trn_make', session_id: 'ses_top', step_id: 'step_make', status: 'Running' })] });
    const voice = makeSession({ id: 'ses_voice', status: 'Stopped', stop: { cause: { cause: 'rule', index: 0 }, round: 1, reason: 'Budget spent', at_utc_ms: 1 } });
    const kid = (node: string, status: SessionStatus, attempt = 1, waiting = 0): SessionTreeRow =>
      row(`ses_${node}${attempt > 1 ? String(attempt) : ''}`, 'ses_top', { parent_node_id: node, status, attempt, waiting_count: waiting });
    const restartSubFlow = vi.fn(async () => makeSession({ id: 'ses_qa3' }));
    const { api, reads } = client(
      [row('ses_top', null), kid('art', 'Running'), kid('sfx', 'NeedsYou', 1, 1), kid('music', 'Paused'), kid('voice', 'Stopped'), kid('qa', 'Failed'), kid('qa', 'Failed', 2)],
      { restartSubFlow },
    );
    useSessionStore.setState({ client: api, sessions: [session, voice] });
    render(<TurnView session={session} agents={[]} flows={[]} selectedTurnId="trn_make" onSelectTurn={vi.fn()} onOpenView={vi.fn()} visibleViewIds={['turn']} onAddTurn={vi.fn()} />);
    await screen.findByTestId('turn-flow-steps');
    expect(STEPS.map((id) => [screen.getByTestId(`turn-flow-step-state-${id}`).textContent, screen.getByTestId(`turn-flow-step-${id}`).firstElementChild?.className.includes('animate-pulse')])).toEqual([
      ['Running inside', true], ['Waits for you inside', false], ['Paused inside', false], ['Stopped: Budget spent · Round 1', false], ['Failed', false],
    ]);
    expect(screen.getByTestId('turn-flow-step-qa').textContent).toContain('Attempt 2');
    expect(screen.queryAllByText('Open session inside').length).toBe(1);
    fireEvent.click(screen.getByTestId('turn-flow-step-restart-qa'));
    await waitFor(() => { expect(reads).toHaveBeenCalledTimes(2); });
    expect(restartSubFlow).toHaveBeenCalledWith('ses_top', 'qa');
    expect(useSessionStore.getState().sessions.map((s) => s.id)).toContain('ses_qa3');
    for (const [button, target] of [['turn-flow-step-open-sfx', 'ses_sfx'], ['turn-flow-step-go-on-qa', 'ses_qa2']] as const) {
      fireEvent.click(screen.getByTestId(button));
      await waitFor(() => { expect(opened()).toEqual([target, 'summary']); });
    }
  });

  it('adds the sessions inside to the totals once each and opens one from its row', async () => {
    const session = makeSession({ id: 'ses_top', launch_snapshot: SNAPSHOT });
    const used = (n: number, ms: number, cards: number): Partial<SessionTreeRow> => ({ tokens: { input_tokens: n, output_tokens: n }, active_ms: ms, cards_count: cards });
    const { api } = client([
      row('ses_top', null, used(999, 999_000, 9)),
      row('ses_a', 'ses_top', { title: 'Art', ...used(100, 60_000, 2) }),
      row('ses_b', 'ses_a', { title: 'Pixels', depth: 2, ...used(50, 30_000, 1) }),
      row('ses_c', 'ses_top', { title: 'Sound', status: 'Completed', ...used(25, 10_000, 0) }),
    ]);
    useSessionStore.setState({ client: api, sessions: [session] });
    render(<UsageView session={session} />);
    await screen.findByTestId('usage-sessions-inside');
    const tile = (id: string): string[] => { const el = screen.getByTestId(id); return [el.textContent ?? '', String(el.classList.contains('tabular-nums'))]; };
    expect([tile('usage-total-tokens'), tile('usage-total-time'), tile('usage-total-cards')]).toEqual([
      [formatTokensCompact(350), 'true'], [formatWorkTime(100_000, 'en'), 'true'], ['0 of 0', 'true'],
    ]);
    expect(screen.getByText('3 more inside')).toBeTruthy();
    expect(['ses_a', 'ses_b', 'ses_c'].map((id) => screen.getByTestId(`usage-session-inside-${id}`).textContent)).toEqual(['Art', 'Pixels', 'Sound']);
    fireEvent.click(screen.getByTestId('usage-session-inside-ses_b'));
    await waitFor(() => { expect(opened()).toEqual(['ses_b', 'usage']); });
  });
});
