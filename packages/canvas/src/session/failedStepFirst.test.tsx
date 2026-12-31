import type { ReactElement } from 'react';
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { createPluginRegistry } from '@prometheon/contracts';
import type { FailureInfo, Session, SessionTurn, SessionViewPlugin, SessionViewProps } from '@prometheon/contracts';
import { useNavigationStore, useSessionStore } from '@prometheon/domain';
import { makeExec, makeSession, makeTurn } from '@prometheon/domain/testing';
import { STARTER_INSPECTOR_PLUGINS } from '@prometheon/inspectors';
import { STARTER_NODE_PLUGINS } from '@prometheon/nodes';
import { SessionWorkspace } from './SessionWorkspace';

const SESSION_ID = 'ses_failed_first';
const FAILURE: FailureInfo = { kind: 'cli_exit', summary: 'The CLI exited with status 1.', retryable: true, at_utc_ms: 5 };
const turn = (over: Partial<SessionTurn>): SessionTurn => makeTurn({ session_id: SESSION_ID, ...over });
const PLAN = turn({ id: 'trn_plan', order_index: 0, title: '1 Plan', status: 'Done' });
const BUILD = turn({ id: 'trn_build', order_index: 1, title: '2 Build', status: 'Failed', failure: FAILURE, agents: [makeExec({ agent_id: 'agt_coder', status: 'Failed', failure: FAILURE })] });
const SUM = turn({ id: 'trn_sum', order_index: 2, title: '3 Summary', status: 'Pending' });
// The daemon points `active_turn_id` at the next pending step after a failure.
const FAILED: Session = makeSession({ id: SESSION_ID, status: 'Failed', active_turn_id: 'trn_sum', turns: [PLAN, BUILD, SUM] });

// A view that shows the turn the workspace hands every view, and lets the person pick one.
function ProbeView({ selectedTurnId, onSelectTurn }: SessionViewProps): ReactElement {
  return (
    <div>
      <span data-testid="probe-selected">{selectedTurnId ?? 'none'}</span>
      <button type="button" data-testid="probe-pick-sum" onClick={() => { onSelectTurn('trn_sum'); }}>Pick</button>
    </div>
  );
}
const probe: SessionViewPlugin = { id: 'usage', label: 'Usage', isAvailable: () => true, loadComponent: () => Promise.resolve({ default: ProbeView }) };
const registry = createPluginRegistry(STARTER_NODE_PLUGINS, STARTER_INSPECTOR_PLUGINS, { sessionViews: [probe] });

function renderWorkspace(session: Session): ReturnType<typeof render> {
  return render(<SessionWorkspace session={session} activeTab="usage" agents={[]} flows={[]} registry={registry} eventStreamClient={null} onChangeTab={() => {}} onBackToHome={() => {}} />);
}

beforeEach(() => {
  useSessionStore.getState().reset();
  useNavigationStore.getState().resetNavigation();
  useNavigationStore.setState({ activeTurnId: null });
});
afterEach(cleanup);

describe('a session opens on its failed step, not on the next pending one', () => {
  it('every view gets the failed step first; the person\'s own pick still wins', async () => {
    renderWorkspace(FAILED);
    expect((await screen.findByTestId('probe-selected')).textContent).toBe('trn_build');
    fireEvent.click(screen.getByTestId('probe-pick-sum'));
    expect(screen.getByTestId('probe-selected').textContent).toBe('trn_sum');
  });

  it('also when the steps arrive after the session opened', async () => {
    const view = renderWorkspace({ ...FAILED, turns: [] });
    expect((await screen.findByTestId('probe-selected')).textContent).toBe('none');
    act(() => {
      view.rerender(<SessionWorkspace session={FAILED} activeTab="usage" agents={[]} flows={[]} registry={registry} eventStreamClient={null} onChangeTab={() => {}} onBackToHome={() => {}} />);
    });
    expect(screen.getByTestId('probe-selected').textContent).toBe('trn_build');
  });

  it('a session with no failure opens where the daemon points', async () => {
    renderWorkspace(makeSession({ id: SESSION_ID, status: 'Running', active_turn_id: 'trn_sum', turns: [PLAN, { ...BUILD, status: 'Done', failure: null }, SUM] }));
    expect((await screen.findByTestId('probe-selected')).textContent).toBe('trn_sum');
  });
});
