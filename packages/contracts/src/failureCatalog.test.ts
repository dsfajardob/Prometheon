import { describe, expect, it } from 'vitest';
import type { FailureInfo, SessionTurn, TurnAgentExecution } from './bindings';
import { agentFailureState, describeFailure, failureDetailsText, refusedPermission, sessionFailure } from './failureCatalog';

const AT = 1_700_000_000_000;

function failure(overrides: Partial<FailureInfo> = {}): FailureInfo {
  return { kind: 'cli_exit', summary: 'Error: the build tool crashed', retryable: true, at_utc_ms: AT, ...overrides };
}

function agent(name: string, overrides: Partial<TurnAgentExecution> = {}): TurnAgentExecution {
  return {
    agent_id: null, agent_name: name, agent_role: 'Dev', model_label: 'm', status: 'Failed', duration_ms: 0,
    tokens: { input_tokens: 0, output_tokens: 0 }, cached_tokens: 0, note: null, consult_targets: [], incomplete_metrics: false,
    ...overrides,
  };
}

function turn(id: string, overrides: Partial<SessionTurn> = {}): SessionTurn {
  return {
    id, session_id: 'ses_1', order_index: 0, round: 1, title: id, requires: '', human_gate: false, loop_label: null,
    output_spec: { requirement: 'None', expected_kind: null, description: '' }, status: 'Failed',
    started_at_utc_ms: null, ended_at_utc_ms: null, duration_ms: 0, tokens: { input_tokens: 0, output_tokens: 0 },
    agents: [], outputs: [], conversation: [], activity: [],
    ...overrides,
  };
}

describe('failure catalog', () => {
  it('describes a failure by its kind, keeps the problem\'s own words and names the next step\'s detail', () => {
    const crashed = describeFailure(failure({ exit_code: 3, run_id: 'run_1', node_id: 'n_build' }));
    expect(crashed.keys).toEqual({ short: 'failure.cli_exit.short', title: 'failure.cli_exit.title', why: 'failure.cli_exit.why', next: 'failure.cli_exit.next' });
    expect(crashed.said).toBe('Error: the build tool crashed');
    expect(crashed.nextWith).toBeNull();
    expect(crashed.hasDetails).toBe(true);
    expect(crashed.log).toEqual({ runId: 'run_1', nodeId: 'n_build' });

    // The app's own stock summary is not "what it said"; nothing raw is left to show.
    const stock = describeFailure(failure({ kind: 'internal', summary: "The step's run did not succeed." }));
    expect(stock.said).toBeNull();
    expect(stock.hasDetails).toBe(false);
    expect(stock.log).toBeNull();

    expect(describeFailure(failure({ kind: 'integration_refused', hint: 'prometheon/session-adb7a3bd' })).nextWith)
      .toEqual({ key: 'failure.integration_refused.nextWith', params: { branch: 'prometheon/session-adb7a3bd' } });
    expect(describeFailure(failure({ kind: 'cli_not_found', hint: 'claude' })).nextWith)
      .toEqual({ key: 'failure.cli_not_found.nextWith', params: { program: 'claude' } });
    expect(describeFailure(failure({ kind: 'rate_limit', reset_at_utc_ms: AT + 3_600_000 })).nextWith)
      .toEqual({ key: 'failure.rate_limit.nextWith', params: { time: AT + 3_600_000 } });
    expect(describeFailure(failure({ kind: 'rate_limit' })).nextWith).toBeNull();
  });

  it('names the permission a CLI stopped on, from its own words, and says to allow it rather than retry as it is', () => {
    // The record of the Antigravity run in the background that could not ask to use read_file.
    const refused = failure({
      summary: 'Antigravity stopped without an answer: it was not allowed to use read_file, and a run in the background cannot ask you to allow it.',
      log_tail: ['a tool required the "read_file" permission but no one could answer, so it was auto-denied. Add an allow-rule under permissions.allow in settings.json'],
    });
    expect(refusedPermission(refused)).toBe('read_file');
    const described = describeFailure(refused);
    expect(described.keys.why).toBe('failure.cli_exit.permissionWhy');
    expect(described.keys.title).toBe('failure.cli_exit.title');
    expect(described.nextWith).toEqual({ key: 'failure.cli_exit.permissionWith', params: { tool: 'read_file' } });
    // Only the CLI's own line: still found.
    expect(refusedPermission(failure({ summary: 'stopped', log_tail: ['the `Bash` permission was auto-denied'] }))).toBe('Bash');
    expect(refusedPermission(failure({ summary: 'Codex was not allowed to use shell.' }))).toBe('shell');
    // A crash names no permission; another kind keeps its own words even when one is named.
    expect(refusedPermission(failure())).toBeNull();
    expect(describeFailure(failure()).keys.why).toBe('failure.cli_exit.why');
    expect(describeFailure(failure({ kind: 'timeout', summary: 'it was not allowed to use read_file' })).keys.why).toBe('failure.timeout.why');
  });

  it('copies the raw words, exit status, ids and log tail as one text', () => {
    const text = failureDetailsText(failure({ exit_code: 3, agent_name: 'Builder', run_id: 'run_1', node_id: 'n_b', log_tail: ['line 1', 'line 2'] }));
    expect(text).toBe(['kind: cli_exit', 'Error: the build tool crashed', 'exit status: 3', 'agent: Builder', 'run: run_1', 'node: n_b', '', 'line 1', 'line 2'].join('\n'));
  });

  it('tells an agent whose run failed from one that never ran and one that ran before the step failed', () => {
    const own = agent('PM', { failure: failure() });
    const never = agent('QA');
    const ran = agent('Architect', { tokens: { input_tokens: 1200, output_tokens: 300 } });
    const failed = turn('trn_spec', { agents: [own, never, ran] });
    expect(agentFailureState(failed, own)).toBe('failed');
    expect(agentFailureState(failed, never)).toBe('not_run');
    expect(agentFailureState(failed, ran)).toBe('ran');
    // The engine puts an agent of a failed step that never started back to Pending.
    expect(agentFailureState(failed, agent('Reviewer', { status: 'Pending' }))).toBe('not_run');
    expect(agentFailureState(turn('trn_next', { status: 'Pending' }), agent('Dev', { status: 'Pending' }))).toBe('none');
    expect(agentFailureState(turn('trn_ok', { status: 'Done' }), agent('Dev', { status: 'Done' }))).toBe('none');
  });

  it('speaks for the session with its first failed step in step order', () => {
    const later = turn('trn_build', { order_index: 2, failure: failure({ summary: 'later' }) });
    const first = turn('trn_spec', { order_index: 1, failure: failure({ summary: 'first' }) });
    const silent = turn('trn_plan', { order_index: 0 });
    expect(sessionFailure({ turns: [later, silent, first] })?.turn.id).toBe('trn_spec');
    expect(sessionFailure({ turns: [silent] })).toBeNull();
    expect(sessionFailure({ turns: [turn('trn_done', { status: 'Done', failure: failure() })] })).toBeNull();
  });
});
