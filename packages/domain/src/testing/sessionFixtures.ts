import type {
  Session,
  SessionCard,
  SessionTurn,
  TurnAgentExecution,
} from '@prometheon/contracts';

const DEFAULT_FIXTURE_UTC_MS = 1_700_000_000_000;

export function makeExec(
  overrides: Partial<TurnAgentExecution> = {},
): TurnAgentExecution {
  return {
    agent_id: null,
    agent_name: 'Agent',
    agent_role: 'Dev',
    model_label: 'test-model',
    status: 'Done',
    duration_ms: 0,
    tokens: { input_tokens: 0, output_tokens: 0 },
    cached_tokens: 0,
    note: null,
    consult_targets: [],
    incomplete_metrics: false,
    ...overrides,
  };
}

export function makeTurn(
  overrides: Partial<SessionTurn> = {},
): SessionTurn {
  return {
    id: 'trn_fixture_1',
    session_id: 'ses_fixture_1',
    order_index: 0,
    round: 1,
    title: '1 Work',
    requires: 'Brief',
    output_spec: {
      requirement: 'Required',
      expected_kind: 'Text',
      description: '',
    },
    human_gate: false,
    loop_label: null,
    status: 'Done',
    started_at_utc_ms: null,
    ended_at_utc_ms: null,
    duration_ms: 0,
    tokens: { input_tokens: 0, output_tokens: 0 },
    agents: [],
    outputs: [],
    conversation: [],
    activity: [],
    ...overrides,
  };
}

export function makeCard(
  overrides: Partial<SessionCard> = {},
): SessionCard {
  const code = overrides.code ?? 'C-1';
  return {
    id: `crd_${code}`,
    session_id: 'ses_fixture_1',
    code,
    title: `Card ${code}`,
    brief: `Implement ${code}`,
    column: 'Backlog',
    group_name: 'Core',
    tags: [],
    depends_on_codes: [],
    assigned_agent_name: null,
    author_name: 'Author',
    round: 1,
    iteration: 1,
    max_iterations: 3,
    size: 'M',
    branch_name: null,
    commits_count: 0,
    passed_qa_first_try: true,
    sent_back_count: 0,
    total_tokens: 0,
    updated_at_utc_ms: DEFAULT_FIXTURE_UTC_MS,
    ...overrides,
  };
}

export function makeSession(
  overrides: Partial<Session> = {},
): Session {
  const createdAt = overrides.created_at_utc_ms ?? DEFAULT_FIXTURE_UTC_MS;
  return {
    id: 'ses_fixture_1',
    project_id: null,
    flow_id: null,
    project_name: 'Fixture Project',
    title: 'Fixture session',
    brief: '',
    status: 'Paused',
    yolo_enabled: false,
    delivered_round: 0,
    current_round: 1,
    delivery_policy: 'AfterEachRoundIntegration',
    commit_author_mode: 'KeepAgentName',
    active_turn_id: null,
    linked_run_id: null,
    turns: [],
    cards: [],
    timeline: [],
    assets: [],
    created_at_utc_ms: createdAt,
    updated_at_utc_ms: createdAt,
    ...overrides,
  };
}
