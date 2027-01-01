import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { FailureInfo, Session } from '@prometheon/contracts';
import { createSpec003ApiClient, useAttentionStore, useSessionStore } from '@prometheon/domain';
import { makeExec, makeSession, makeTurn } from '@prometheon/domain/testing';
import { NeedsYouSection } from '../home/NeedsYouSection';
import { WhatHappenedSection } from '../home/WhatHappenedSection';
import { SessionFailureBanner, invocationFailure } from './SessionFailureBanner';
import { SessionTurnLine } from './SessionTurnLine';
import { TurnView } from './TurnView';

const FORBIDDEN_CLASSES = /#[0-9a-f]{3,8}\b|\b(bg|text|border|ring|fill)-(zinc|slate|gray|neutral|black|white)\b|\bdark:|transition-all/i;

const REFUSED: FailureInfo = {
  kind: 'integration_refused',
  summary: "The run's work does not follow prometheon/session-adb7a3bd, so it was not put on it",
  hint: 'prometheon/session-adb7a3bd',
  retryable: true,
  at_utc_ms: 1_700_000_000_000,
};

const CRASH: FailureInfo = {
  kind: 'cli_exit',
  summary: 'Error: the build tool crashed',
  exit_code: 3,
  retryable: true,
  run_id: 'run_1',
  node_id: 'n_pm',
  agent_name: 'PM',
  at_utc_ms: 1_700_000_000_000,
};

/** The user's "Pepito web page": its Spec step failed; PM crashed, Architect ran, QA never did. */
function pepito(): Session {
  const spec = makeTurn({
    id: 'trn_spec', session_id: 'ses_p', title: 'Spec', order_index: 0, status: 'Failed', failure: REFUSED,
    agents: [
      makeExec({ agent_id: 'agt_pm', agent_name: 'PM', status: 'Failed', tokens: { input_tokens: 900, output_tokens: 200 }, failure: CRASH }),
      makeExec({ agent_id: 'agt_arch', agent_name: 'Architect', status: 'Failed', tokens: { input_tokens: 1200, output_tokens: 300 } }),
      makeExec({ agent_id: 'agt_qa', agent_name: 'QA', status: 'Pending' }),
    ],
  });
  const build = makeTurn({ id: 'trn_build', session_id: 'ses_p', title: 'Build', order_index: 1, status: 'Pending' });
  return makeSession({ id: 'ses_p', title: 'Pepito web page', status: 'Failed', turns: [spec, build] });
}

describe('A failed session explains itself (1440x900)', () => {
  beforeEach(() => {
    Object.defineProperty(window, 'innerWidth', { configurable: true, writable: true, value: 1440 });
    Object.defineProperty(window, 'innerHeight', { configurable: true, writable: true, value: 900 });
    useSessionStore.getState().reset();
  });
  afterEach(() => {
    cleanup();
    useSessionStore.getState().reset();
    useAttentionStore.setState({ items: [], notices: [], activity: [], loaded: false });
  });

  it('the banner under the header names the failed step, why and what to do, and retries it', async () => {
    const retrySessionTurn = vi.fn(async () => undefined);
    const getSession = vi.fn(async () => pepito());
    useSessionStore.setState({ client: { ...createSpec003ApiClient('http://127.0.0.1:1'), retrySessionTurn, getSession } });
    const onOpenStep = vi.fn();
    const { container } = render(<SessionFailureBanner session={pepito()} onOpenStep={onOpenStep} onOpenLog={vi.fn()} />);
    expect(screen.getByTestId('session-failure-banner-title').textContent).toBe("Step 'Spec' failed: The step's work could not be put on the session branch");
    expect(screen.getByTestId('session-failure-banner-next').textContent).toBe('What to do: Retry the step to redo it on top of prometheon/session-adb7a3bd.');
    expect(screen.getByTestId('session-failure-banner-said').textContent).toContain('does not follow prometheon/session-adb7a3bd');
    // The step's failure names no run: there is no log to open from the banner.
    expect(screen.queryByTestId('session-failure-open-log')).toBeNull();
    fireEvent.click(screen.getByTestId('session-failure-open-step'));
    expect(onOpenStep).toHaveBeenCalledWith('trn_spec');
    // The main action is Home's own retry, in the same words as everywhere a step can be retried.
    expect(screen.getByTestId('session-failure-retry').textContent).toBe('Try again');
    // No try of it was saved: Try again does not claim to keep files.
    expect(screen.getByTestId('session-failure-retry').getAttribute('title')).toBeNull();
    fireEvent.click(screen.getByTestId('session-failure-retry'));
    await waitFor(() => { expect(retrySessionTurn).toHaveBeenCalledWith('ses_p', 'trn_spec'); });
    expect(container.innerHTML).not.toMatch(FORBIDDEN_CLASSES);
  });


  it('Try again says it continues from the files the failed agent wrote only when they were kept', () => {
    const kept = pepito();
    const spec = kept.turns[0];
    if (spec === undefined) throw new Error('no spec turn');
    const session = { ...kept, turns: [{ ...spec, failure: { ...REFUSED, keeps_files: true } }, ...kept.turns.slice(1)] };
    render(<SessionFailureBanner session={session} onOpenStep={vi.fn()} />);
    expect(screen.getByTestId('session-failure-retry').getAttribute('title')).toBe('Try again continues from the files it already wrote.');
  });
  it('the banner\'s Details close when another view of the session opens', () => {
    const { rerender } = render(<SessionFailureBanner session={pepito()} view="summary" onOpenStep={vi.fn()} />);
    fireEvent.click(screen.getByTestId('session-failure-banner-details-toggle'));
    expect(screen.getByTestId('session-failure-banner-details')).toBeTruthy();
    rerender(<SessionFailureBanner session={pepito()} view="summary" onOpenStep={vi.fn()} />);
    expect(screen.getByTestId('session-failure-banner-details')).toBeTruthy();
    rerender(<SessionFailureBanner session={pepito()} view="turn" onOpenStep={vi.fn()} />);
    expect(screen.queryByTestId('session-failure-banner-details')).toBeNull();
    expect(screen.getByTestId('session-failure-banner-details-toggle').getAttribute('aria-pressed')).toBe('false');
  });

  it('a session with no failed step shows no banner', () => {
    const fine = makeSession({ id: 'ses_ok', turns: [makeTurn({ id: 'trn_ok', status: 'Done' })] });
    render(<SessionFailureBanner session={fine} onOpenStep={vi.fn()} />);
    expect(screen.queryByTestId('session-failure-banner')).toBeNull();
  });

  it('the turn line marks the failed step with a short reason and the whole one on hover and focus', () => {
    render(<SessionTurnLine session={pepito()} selectedTurnId={null} onSelectTurn={vi.fn()} />);
    expect(screen.getByTestId('turn-line-reason-trn_spec').textContent).toBe('Work not put on the branch');
    expect(screen.queryByTestId('turn-line-facts-trn_spec')).toBeNull();
    expect(screen.getByTestId('turn-line-facts-trn_build')).toBeTruthy();
    expect(screen.queryByTestId('turn-line-reason-tip-trn_spec')).toBeNull();
    fireEvent.focus(screen.getByTestId('turn-line-node-trn_spec'));
    expect(screen.getByTestId('turn-line-reason-tip-trn_spec').textContent).toContain('Retry the step to redo it on top of prometheon/session-adb7a3bd.');
  });

  it('the Turn view says why each agent stands where it does: its own reason, ran before the failure, or not run', () => {
    const props = { agents: [], flows: [], onSelectTurn: vi.fn(), onOpenView: vi.fn(), visibleViewIds: ['turn'] as const, onAddTurn: vi.fn() };
    const { container } = render(<TurnView {...props} session={pepito()} selectedTurnId="trn_spec" />);
    expect(screen.getByTestId('turn-agent-PM').getAttribute('data-failure-state')).toBe('failed');
    expect(screen.getByTestId('turn-agent-reason-PM').textContent).toBe('The CLI stopped with an error · Error: the build tool crashed');
    expect(screen.getByTestId('turn-agent-reason-Architect').textContent).toBe('Ran; the step failed after it');
    expect(screen.getByTestId('turn-agent-reason-QA').textContent).toBe('Not run (an earlier problem stopped this step)');
    expect(within(screen.getByTestId('turn-agent-QA')).getByText('Not run')).toBeTruthy();
    // The session's banner speaks for this step: the Turn view does not say it twice.
    expect(screen.queryByTestId('turn-failure-notice')).toBeNull();
    expect(container.innerHTML).not.toMatch(FORBIDDEN_CLASSES);
  });

  it('the inspect drawer finds the failure of the run it shows', () => {
    expect(invocationFailure(pepito(), { run_id: 'run_1', node_id: 'n_pm', turn_id: 'trn_spec' })).toEqual(CRASH);
    expect(invocationFailure(pepito(), { run_id: 'run_2', node_id: 'n_pm', turn_id: 'trn_spec' })).toBeNull();
  });

  it('Home says why in plain words in "Needs you" and "What happened", linked to the session', () => {
    const onOpenSession = vi.fn();
    useAttentionStore.setState({
      items: [{
        id: 'att_turn_failed_trn_spec', kind: 'FailedTurn', session_id: 'ses_p', session_title: 'Pepito web page', project_name: 'pepito',
        sentence: "Turn 'Spec' failed", action_label: 'Retry', waiting_since_utc_ms: Date.now(), turn_id: 'trn_spec', failure: REFUSED,
      }],
      notices: [],
      // Oldest first, as a feed may come: the section shows the newest on top.
      activity: [{
        id: 'act_0', kind: 'delivered', sentence: "Session 'Pepito web page' delivered a first try", session_title: 'Pepito web page', project_name: 'pepito',
        at_utc_ms: Date.now() - 60_000, session_id: 'ses_p',
      }, {
        id: 'act_1', kind: 'session_ended', sentence: "Session 'Pepito web page' failed", session_title: 'Pepito web page', project_name: 'pepito',
        at_utc_ms: Date.now(), session_id: 'ses_p', failure: REFUSED,
      }],
      loaded: true,
    });
    render(
      <>
        <NeedsYouSection sessions={[pepito()]} onOpenSession={onOpenSession} onOpenProject={vi.fn()} />
        <WhatHappenedSection onOpenSession={onOpenSession} />
      </>,
    );
    expect(screen.getByTestId('attention-item-reason-att_turn_failed_trn_spec').textContent)
      .toBe("The step's work could not be put on the session branch · The run's work does not follow prometheon/session-adb7a3bd, so it was not put on it");
    // Newest first, whatever order the feed comes in.
    expect(Array.from(screen.getByTestId('home-section-what-happened').querySelectorAll('li')).map((li) => li.dataset['testid'])).toEqual(['activity-item-act_1', 'activity-item-act_0']);
    const happened = screen.getByTestId('activity-item-act_1');
    expect(happened.textContent).toContain("Session 'Pepito web page' failed: The step's work could not be put on the session branch");
    fireEvent.click(within(happened).getByRole('button'));
    expect(onOpenSession).toHaveBeenCalledWith('ses_p');
    expect(document.body.innerHTML).not.toMatch(FORBIDDEN_CLASSES);
  });
});
