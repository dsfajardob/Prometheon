import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { FailureInfo } from '@prometheon/contracts';
import { useRunTelemetryStore } from '@prometheon/domain';
import { makeExec, makeTurn } from '@prometheon/domain/testing';
import { StepCardBack, stepCardBackFromTurn } from './StepCardBack';

// The back of a step card on the Graph (UIFIX-CARDSB): what this step did, at 1440x900.

const TOKEN_VIOLATION = /#[0-9a-f]{3,6}|-(zinc|slate|gray|neutral)-|-(black|white)\b|dark:|transition-all/;
const FAILURE: FailureInfo = { kind: 'cli_exit', summary: 'claude exited with status 1', retryable: true, at_utc_ms: 1 };

const real = useRunTelemetryStore.getState();
let watchInside = vi.fn((): (() => void) => vi.fn());

beforeEach(() => {
  watchInside = vi.fn((): (() => void) => vi.fn());
  useRunTelemetryStore.setState({ watchInvocationInside: watchInside, watchLiveInvocation: vi.fn(() => vi.fn()), insideByInvocationId: {}, liveInsideByInvocationId: {} });
});
afterEach(() => {
  cleanup();
  useRunTelemetryStore.setState({
    watchInvocationInside: real.watchInvocationInside, watchLiveInvocation: real.watchLiveInvocation, insideByInvocationId: {}, liveInsideByInvocationId: {},
  });
});

const done = makeTurn({
  id: 'trn_spec',
  title: 'Write the spec',
  status: 'Done',
  agents: [
    makeExec({ agent_id: 'agt_coder', agent_name: 'Coder', model_label: 'opus', status: 'Done', duration_ms: 192_000, tokens: { input_tokens: 48_000, output_tokens: 3_200 } }),
    makeExec({ agent_id: 'agt_rev', agent_name: 'Reviewer', model_label: 'gpt-5', status: 'Done', duration_ms: 31_000, tokens: { input_tokens: 9_000, output_tokens: 800 } }),
  ],
  outputs: [{ id: 'out_1', label: 'spec', kind: 'Text', summary: 'A one-page spec.\nSecond line is not shown.', status_badge: 'Ready', created_at_utc_ms: 1 }],
});

describe('StepCardBack', () => {
  it('says per agent what runs it and what it spent, cost only when reported, then the outputs and the last two talk lines', () => {
    const onOpenTalk = vi.fn();
    const onCard = vi.fn();
    const props = stepCardBackFromTurn(done, (_exec, key) => (key === 'agt_coder'
      ? { cli: 'Claude Code', effort: 'high', tries: 2, costUsd: 0.42 }
      : { cli: 'Codex', costUsd: null }));
    render(
      <div style={{ width: 1440, height: 900 }} onClick={onCard}>
        <StepCardBack
          {...props}
          talk={[
            { id: 'c1', speaker: { agentId: 'agt_coder', name: 'Coder' }, text: 'Is the API part of it?' },
            { id: 'c2', speaker: { agentId: 'agt_rev', name: 'Reviewer' }, text: 'Yes, the public one.\nAnd the CLI.' },
            { id: 'c3', text: 'Keep it to one page.' },
          ]}
          onOpenTalk={onOpenTalk}
        />
      </div>,
    );
    const back = screen.getByTestId('graph-back-trn_spec');
    expect(back.getAttribute('aria-label')).toBe('What Write the spec did');
    expect(within(back).getByText('What it did')).toBeTruthy();
    expect(screen.getByTestId('graph-back-trn_spec-agent-agt_coder-runs').textContent).toBe('Claude Code · opus · high');
    expect(screen.getByTestId('graph-back-trn_spec-agent-agt_coder-spent').textContent).toBe('48k in · 3.2k out · 3 min 12 s · 2 tries · $0.42');
    expect(screen.getByTestId('graph-back-trn_spec-agent-agt_coder-spent').className).toContain('tabular-nums');
    expect(screen.getByTestId('graph-back-trn_spec-agent-agt_rev-runs').textContent).toBe('Codex · gpt-5');
    expect(screen.getByTestId('graph-back-trn_spec-agent-agt_rev-spent').textContent).toBe('9k in · 800 out · 31 s');
    const output = screen.getByTestId('graph-back-trn_spec-output-out_1');
    expect(output.textContent).toBe('spec · TextReadyA one-page spec.');
    // The last two lines, the person's with no agent face.
    expect(screen.queryByTestId('graph-back-trn_spec-talk-c1')).toBeNull();
    expect(screen.getByTestId('graph-back-trn_spec-talk-c2').textContent).toBe('ReviewerYes, the public one.');
    expect(screen.getByTestId('graph-back-trn_spec-talk-c3').textContent).toBe('YouKeep it to one page.');
    fireEvent.click(screen.getByTestId('graph-back-trn_spec-open-talk'));
    expect(onOpenTalk).toHaveBeenCalledTimes(1);
    // Read in place: a click on the back never opens the card around it.
    fireEvent.click(back);
    expect(onCard).not.toHaveBeenCalled();
    expect(back.outerHTML).not.toMatch(TOKEN_VIOLATION);
  });

  it('shows the plan of a step that has not run: who runs it and what it should hand on', () => {
    const pending = makeTurn({
      id: 'trn_next', title: 'Review', status: 'Pending',
      output_spec: { requirement: 'Required', expected_kind: 'Verdict', description: 'Approve or send back' },
      agents: [makeExec({ agent_id: 'agt_rev', agent_name: 'Reviewer', model_label: 'gpt-5', status: 'Pending' })],
    });
    render(<StepCardBack {...stepCardBackFromTurn(pending, () => ({ cli: 'Codex', effort: 'medium' }))} />);
    const back = screen.getByTestId('graph-back-trn_next');
    expect(back.getAttribute('data-plan')).toBe('true');
    expect(within(back).getByText('The plan')).toBeTruthy();
    expect(screen.getByTestId('graph-back-trn_next-agent-agt_rev-runs').textContent).toBe('Codex · gpt-5 · medium');
    expect(screen.queryByTestId('graph-back-trn_next-agent-agt_rev-spent')).toBeNull();
    expect(screen.getByTestId('graph-back-trn_next-expected').textContent).toBe('Verdict: Approve or send back');
    expect(screen.queryByTestId('graph-back-trn_next-no-outputs')).toBeNull();
  });

  it('opens a failed step with why it failed, and says which agent failed and which never ran', () => {
    const failed = makeTurn({
      id: 'trn_bad', title: 'Build', status: 'Failed', failure: FAILURE,
      agents: [
        makeExec({ agent_id: 'agt_coder', agent_name: 'Coder', status: 'Failed', failure: FAILURE, tokens: { input_tokens: 10, output_tokens: 2 } }),
        makeExec({ agent_id: 'agt_rev', agent_name: 'Reviewer', status: 'Pending' }),
      ],
    });
    render(<StepCardBack {...stepCardBackFromTurn(failed)} />);
    const back = screen.getByTestId('graph-back-trn_bad');
    const failure = screen.getByTestId('graph-back-trn_bad-failure');
    // First under the title.
    expect(back.children[1]).toBe(failure);
    expect(failure.getAttribute('data-failure-kind')).toBe('cli_exit');
    expect(screen.getByTestId('graph-back-trn_bad-agent-agt_coder-reason').getAttribute('data-failure-kind')).toBe('cli_exit');
    expect(screen.getByTestId('graph-back-trn_bad-agent-agt_rev-reason').textContent).toBe('Not run');
    expect(screen.getByTestId('graph-back-trn_bad-no-outputs').textContent).toBe('No recorded outputs yet.');
  });

  it('says "3 sub-agents · 1 running" from what the store holds and opens the lanes in place, reading only then', () => {
    act(() => {
      useRunTelemetryStore.setState({ liveInsideByInvocationId: { inv_1: { active_subagents: 1, total_subagents: 3, failed_subagents: 0, working: [] } } });
    });
    const running = makeTurn({ id: 'trn_run', status: 'Running', agents: [makeExec({ agent_id: 'agt_coder', agent_name: 'Coder', status: 'Running' })] });
    render(<StepCardBack {...stepCardBackFromTurn(running, () => ({ invocationId: 'inv_1', running: true }))} />);
    const badge = screen.getByTestId('graph-back-trn_run-agent-agt_coder-subagents');
    expect(badge.textContent).toBe('3 sub-agents · 1 running');
    expect(watchInside).not.toHaveBeenCalled();
    expect(screen.queryByTestId('graph-back-trn_run-agent-agt_coder-lanes')).toBeNull();
    fireEvent.click(badge);
    expect(badge.getAttribute('aria-expanded')).toBe('true');
    expect(screen.getByTestId('graph-back-trn_run-agent-agt_coder-lanes')).toBeTruthy();
    expect(watchInside).toHaveBeenCalledWith('ses_fixture_1', 'inv_1');
  });

  it('draws no sub-agents line for a run that started none', () => {
    render(<StepCardBack {...stepCardBackFromTurn(done, () => ({ invocationId: 'inv_none', subAgents: { count: 0 } }))} />);
    expect(screen.queryByTestId('graph-back-trn_spec-agent-agt_coder-subagents')).toBeNull();
  });
});
