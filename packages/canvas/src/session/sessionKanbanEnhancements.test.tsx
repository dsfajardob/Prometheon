import { useState } from 'react';
import type { ReactElement } from 'react';
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import {
  ALL_BOARD_COLUMNS,
  DEFAULT_CORE_INSTRUCTION,
} from '@prometheon/contracts';
import type {
  AgentProfile,
  OutputContract,
  Project,
  Session,
  SessionTemplateConfigFile,
  SessionTemplateDocument,
  SessionViewTab,
} from '@prometheon/contracts';
import {
  createSpec003ApiClient,
  createStarterAgents,
  defaultDefinitionRegistry,
  useSessionStore,
} from '@prometheon/domain';
import type { Spec003ApiClient } from '@prometheon/domain';
import { NewSessionModal, SessionWorkspace } from './index';

const NOW_MS = 1_765_000_000_000;

function makeProject(): Project {
  return {
    id: 'prj_kanban_ui_test',
    name: 'prometheon-test',
    description: 'Test project for conditional Kanban and session templates',
    root_path: '/Users/dev/prometheon-test',
    asset_output_subdir: 'artifacts',
    linked_folders: [
      {
        id: 'fld_kanban_primary',
        path: '/Users/dev/prometheon-test',
        label: 'Primary Repo',
        is_primary_output: true,
        access: 'ReadWrite',
        is_writable_on_disk: true,
        git_branch: 'main',
        description: 'Primary repository',
        is_git_repo: true,
        link_status: 'Ready',
      },
    ],
    core_instruction: DEFAULT_CORE_INSTRUCTION,
    created_at_utc_ms: NOW_MS - 10_000,
    updated_at_utc_ms: NOW_MS,
  };
}

function makeCustomAgent(params: {
  readonly id: string;
  readonly name: string;
  readonly role: string;
  readonly outputContract: OutputContract;
}): AgentProfile {
  return {
    id: params.id,
    project_id: null,
    name: params.name,
    role: params.role,
    avatar_cas_hash: null,
    runtime: {
      runtime_kind: 'cli_harness',
      provider: 'ClaudeCode',
      model: 'claude-sonnet-4-6',
      effort: 'High',
      system_prompt: 'Follow contracts strictly.',
      main_prompt: '{{brief}}',
      tools: {
        read: true,
        edit: false,
        shell: false,
        web: false,
        library_item_ids: [],
      },
    },
    output_contract: params.outputContract,
    budgets: {
      timeout_secs: 180,
      max_turns: 8,
      max_consults: 2,
    },
    ui_meta: {
      category: 'Product',
      archived: false,
      icon_glyph: 'AG',
      icon_color: '#38bdf8',
      brain_write: true,
      stop_on_repeat: true,
      fallback_models: [],
      fallback_when_judging: false,
      quota_windows: [],
      backing_kind: 'ConfigFile',
      harness_class: 'ClaudeCodeHarness',
      config_file_path: `agents/${params.id}.json`,
      capabilities: ['slash-commands'],
    },
    created_at_utc_ms: NOW_MS,
    updated_at_utc_ms: NOW_MS,
  };
}

function makeSession(params: {
  readonly id: string;
  readonly title: string;
  readonly flowId?: string | null;
  readonly status?: Session['status'];
  readonly turns: Session['turns'];
}): Session {
  return {
    id: params.id,
    project_id: 'prj_kanban_ui_test',
    flow_id: params.flowId ?? null,
    project_name: 'prometheon-test',
    title: params.title,
    brief: `Brief for ${params.title}`,
    status: params.status ?? 'Running',
    yolo_enabled: false,
    delivered_round: 0,
    current_round: 1,
    delivery_policy: 'AfterEachRoundIntegration',
    commit_author_mode: 'KeepAgentName',
    active_turn_id: params.turns[0]?.id ?? null,
    linked_run_id: null,
    turns: params.turns,
    cards: [],
    timeline: [],
    assets: [],
    created_at_utc_ms: NOW_MS - 5_000,
    updated_at_utc_ms: NOW_MS,
  };
}

function WorkspaceHarness(props: {
  readonly sessionId: string;
  readonly agents: readonly AgentProfile[];
  readonly initialTab?: SessionViewTab;
  readonly onTabSpy?: (tab: SessionViewTab) => void;
}): ReactElement {
  const { sessionId, agents, initialTab = 'summary', onTabSpy } = props;
  const [activeTab, setActiveTab] = useState<SessionViewTab>(initialTab);
  const sessions = useSessionStore((state) => state.sessions);
  const session = sessions.find((item) => item.id === sessionId);

  if (session === undefined) {
    return <div>Missing session {sessionId}</div>;
  }

  return (
    <SessionWorkspace
      session={session}
      activeTab={activeTab}
      agents={agents}
      flows={[]}
      onChangeTab={(nextTab) => {
        setActiveTab(nextTab);
        onTabSpy?.(nextTab);
      }}
      onBackToHome={() => {}}
    />
  );
}

describe('Conditional Kanban Board, Structured Card Sync & Declarative Session Templates', () => {
  beforeEach(() => {
    defaultDefinitionRegistry.reset();
    useSessionStore.getState().reset();
  });

  afterEach(() => {
    cleanup();
    defaultDefinitionRegistry.reset();
    useSessionStore.getState().reset();
  });

  it('shows or hides the Board tab strictly from Cards contracts with zero hardcoded agent names, and supports Pause/Resume', async () => {
    const starterAgents = createStarterAgents(NOW_MS);

    const softwareFactorySession = makeSession({
      id: 'ses_sf_empty',
      title: 'Software Factory Empty Board',
      status: 'Running',
      turns: [
        {
          id: 'trn_sf_plan',
          session_id: 'ses_sf_empty',
          order_index: 0,
          round: 1,
          title: '2 Planning',
          requires: 'Spec ready',
          output_spec: {
            requirement: 'Required',
            expected_kind: 'Cards',
            description: 'Dependency-ordered Kanban cards',
          },
          human_gate: false,
          loop_label: null,
          status: 'Pending',
          started_at_utc_ms: null,
          ended_at_utc_ms: null,
          duration_ms: 0,
          tokens: { input_tokens: 0, output_tokens: 0 },
          agents: [
            {
              agent_id: 'agt_starter_pm',
              agent_name: 'PM',
              agent_role: 'Product Manager',
              model_label: 'claude-sonnet-4-6',
              status: 'Pending',
              duration_ms: 0,
              tokens: { input_tokens: 0, output_tokens: 0 },
              cached_tokens: 0,
              note: null,
              consult_targets: [],
              incomplete_metrics: false,
            },
          ],
          outputs: [],
          conversation: [],
          activity: [],
        },
      ],
    });

    const codeVerificationSession = makeSession({
      id: 'ses_code_verif',
      title: 'Code Verification Session',
      status: 'Paused',
      turns: [
        {
          id: 'trn_cv_verify',
          session_id: 'ses_code_verif',
          order_index: 0,
          round: 1,
          title: 'Verify Loop',
          requires: 'Workspace',
          output_spec: {
            requirement: 'Required',
            expected_kind: 'Code',
            description: 'Verified backend code',
          },
          human_gate: false,
          loop_label: 'verify-loop',
          status: 'Pending',
          started_at_utc_ms: null,
          ended_at_utc_ms: null,
          duration_ms: 0,
          tokens: { input_tokens: 0, output_tokens: 0 },
          agents: [
            {
              agent_id: 'agt_starter_backend',
              agent_name: 'Backend Dev',
              agent_role: 'Backend Engineer',
              model_label: 'gpt-5.4',
              status: 'Pending',
              duration_ms: 0,
              tokens: { input_tokens: 0, output_tokens: 0 },
              cached_tokens: 0,
              note: null,
              consult_targets: [],
              incomplete_metrics: false,
            },
          ],
          outputs: [],
          conversation: [],
          activity: [],
        },
      ],
    });

    const sprintDecomposerAgent = makeCustomAgent({
      id: 'agt_sprint_decomposer',
      name: 'Sprint Decomposer',
      role: 'Planner',
      outputContract: { kind: 'cards', placeholder_note: null },
    });
    const literalPmWithTextContract = makeCustomAgent({
      id: 'agt_pm_text_only',
      name: 'PM',
      role: 'Product Manager',
      outputContract: { kind: 'text', expected_files: [] },
    });

    const sprintDecomposerSession = makeSession({
      id: 'ses_sprint_decomposer',
      title: 'Custom Sprint Decomposer Session',
      turns: [
        {
          id: 'trn_sd_1',
          session_id: 'ses_sprint_decomposer',
          order_index: 0,
          round: 1,
          title: 'Break Down Tasks',
          requires: 'Brief',
          output_spec: {
            requirement: 'Required',
            expected_kind: 'Text',
            description: 'Turn spec expects Text but agent contract is cards',
          },
          human_gate: false,
          loop_label: null,
          status: 'Pending',
          started_at_utc_ms: null,
          ended_at_utc_ms: null,
          duration_ms: 0,
          tokens: { input_tokens: 0, output_tokens: 0 },
          agents: [
            {
              agent_id: 'agt_sprint_decomposer',
              agent_name: 'Sprint Decomposer',
              agent_role: 'Planner',
              model_label: 'claude-sonnet-4-6',
              status: 'Pending',
              duration_ms: 0,
              tokens: { input_tokens: 0, output_tokens: 0 },
              cached_tokens: 0,
              note: null,
              consult_targets: [],
              incomplete_metrics: false,
            },
          ],
          outputs: [],
          conversation: [],
          activity: [],
        },
      ],
    });

    const literalPmNonCardsSession = makeSession({
      id: 'ses_literal_pm_text',
      title: 'Literal PM Text Only Session',
      turns: [
        {
          id: 'trn_pm_text_1',
          session_id: 'ses_literal_pm_text',
          order_index: 0,
          round: 1,
          title: 'Write Memo',
          requires: 'Brief',
          output_spec: {
            requirement: 'Required',
            expected_kind: 'Text',
            description: 'Written memo only',
          },
          human_gate: false,
          loop_label: null,
          status: 'Pending',
          started_at_utc_ms: null,
          ended_at_utc_ms: null,
          duration_ms: 0,
          tokens: { input_tokens: 0, output_tokens: 0 },
          agents: [
            {
              agent_id: 'agt_pm_text_only',
              agent_name: 'PM',
              agent_role: 'Product Manager',
              model_label: 'claude-sonnet-4-6',
              status: 'Pending',
              duration_ms: 0,
              tokens: { input_tokens: 0, output_tokens: 0 },
              cached_tokens: 0,
              note: null,
              consult_targets: [],
              incomplete_metrics: false,
            },
          ],
          outputs: [],
          conversation: [],
          activity: [],
        },
      ],
    });

    useSessionStore
      .getState()
      .setSessions([
        softwareFactorySession,
        codeVerificationSession,
        sprintDecomposerSession,
        literalPmNonCardsSession,
      ]);

    // 1. Software Factory with cards: [] shows Board tab, empty board state, 6 columns, and Pause/Resume
    render(
      <WorkspaceHarness
        sessionId="ses_sf_empty"
        agents={starterAgents}
        initialTab="board"
      />,
    );
    expect(screen.getByTestId('session-tab-board')).toBeDefined();
    expect(await screen.findByTestId('board-empty-state')).toBeDefined();
    expect(screen.getByTestId('board-empty-open-planning-turn')).toBeDefined();
    for (const column of ALL_BOARD_COLUMNS) {
      expect(screen.getByTestId(`board-col-${column}`)).toBeDefined();
    }

    const pauseToggle = screen.getByTestId('session-pause-resume-toggle');
    expect(pauseToggle.textContent).toContain('Pause');
    fireEvent.click(pauseToggle);
    await waitFor(() => {
      expect(
        screen.getByTestId('session-pause-resume-toggle').textContent,
      ).toContain('Resume');
    });

    // Clicking "Go to card-producing turn" navigates to TurnView with structured cards panel
    fireEvent.click(screen.getByTestId('board-empty-open-planning-turn'));
    expect(await screen.findByTestId('session-view-turn')).toBeDefined();
    expect(screen.getByTestId('turn-structured-cards-panel')).toBeDefined();

    cleanup();

    // 2. Code Verification / Direct CLI Harness hides Board tab and falls back from 'board' to 'summary'
    const onTabSpy = vi.fn();
    render(
      <WorkspaceHarness
        sessionId="ses_code_verif"
        agents={starterAgents}
        initialTab="board"
        onTabSpy={onTabSpy}
      />,
    );
    expect(screen.queryByTestId('session-tab-board')).toBeNull();
    expect(await screen.findByTestId('session-view-summary')).toBeDefined();
    await waitFor(() => {
      expect(onTabSpy).toHaveBeenCalledWith('summary');
    });

    cleanup();

    // 3. Custom agent "Sprint Decomposer" with kind: 'cards' on a Text turn SHOWS Board tab
    render(
      <WorkspaceHarness
        sessionId="ses_sprint_decomposer"
        agents={[sprintDecomposerAgent]}
        initialTab="turn"
      />,
    );
    expect(screen.getByTestId('session-tab-board')).toBeDefined();
    expect(screen.getByTestId('turn-structured-cards-panel')).toBeDefined();

    cleanup();

    // 4. Literal agent named "PM" with kind: 'text' on a Text turn HIDES Board tab
    render(
      <WorkspaceHarness
        sessionId="ses_literal_pm_text"
        agents={[literalPmWithTextContract]}
        initialTab="turn"
      />,
    );
    expect(screen.queryByTestId('session-tab-board')).toBeNull();
    expect(screen.queryByTestId('turn-structured-cards-panel')).toBeNull();

    cleanup();

    // 5. When props.flows is omitted, SessionWorkspace resolves linked flow templates from defaultDefinitionRegistry
    const flowLinkedSession = makeSession({
      id: 'ses_flow_linked_only',
      title: 'Flow Linked Cards Session',
      flowId: 'tpl_software_factory',
      turns: [
        {
          id: 'trn_fl_1',
          session_id: 'ses_flow_linked_only',
          order_index: 0,
          round: 1,
          title: 'Initial Step',
          requires: 'Brief',
          output_spec: {
            requirement: 'Optional',
            expected_kind: 'Text',
            description: 'Notes',
          },
          human_gate: false,
          loop_label: null,
          status: 'Pending',
          started_at_utc_ms: null,
          ended_at_utc_ms: null,
          duration_ms: 0,
          tokens: { input_tokens: 0, output_tokens: 0 },
          agents: [],
          outputs: [],
          conversation: [],
          activity: [],
        },
      ],
    });
    useSessionStore.getState().setSessions([flowLinkedSession]);
    function DefaultFlowsHarness(): ReactElement {
      const [tab, setTab] = useState<SessionViewTab>('summary');
      const liveSession = useSessionStore((s) =>
        s.sessions.find((item) => item.id === 'ses_flow_linked_only'),
      );
      if (liveSession === undefined) {
        return <div>Missing</div>;
      }
      return (
        <SessionWorkspace
          session={liveSession}
          activeTab={tab}
          agents={starterAgents}
          onChangeTab={setTab}
          onBackToHome={() => {}}
        />
      );
    }
    render(<DefaultFlowsHarness />);
    expect(screen.getByTestId('session-tab-board')).toBeDefined();
  });

  it('syncs structured cards in-place, enforces wave dependency guards, supports HumanReview Approve/Send back, and isolates sessions', async () => {
    const starterAgents = createStarterAgents(NOW_MS);

    const sessionA = makeSession({
      id: 'ses_sync_a',
      title: 'Session A Cards Workflow',
      turns: [
        {
          id: 'trn_a_plan',
          session_id: 'ses_sync_a',
          order_index: 0,
          round: 1,
          title: '2 Planning',
          requires: 'Brief',
          output_spec: {
            requirement: 'Required',
            expected_kind: 'Cards',
            description: 'Structured Kanban cards',
          },
          human_gate: false,
          loop_label: null,
          status: 'Running',
          started_at_utc_ms: NOW_MS - 1_000,
          ended_at_utc_ms: null,
          duration_ms: 0,
          tokens: { input_tokens: 0, output_tokens: 0 },
          agents: [
            {
              agent_id: 'agt_starter_pm',
              agent_name: 'PM',
              agent_role: 'Product Manager',
              model_label: 'claude-sonnet-4-6',
              status: 'Running',
              duration_ms: 0,
              tokens: { input_tokens: 0, output_tokens: 0 },
              cached_tokens: 0,
              note: null,
              consult_targets: [],
              incomplete_metrics: false,
            },
          ],
          outputs: [],
          conversation: [],
          activity: [],
        },
      ],
    });

    const sessionB = makeSession({
      id: 'ses_isolated_b',
      title: 'Session B Isolated',
      turns: [
        {
          id: 'trn_b_plan',
          session_id: 'ses_isolated_b',
          order_index: 0,
          round: 1,
          title: 'Planning B',
          requires: 'Brief',
          output_spec: {
            requirement: 'Required',
            expected_kind: 'Cards',
            description: 'Isolated board',
          },
          human_gate: false,
          loop_label: null,
          status: 'Pending',
          started_at_utc_ms: null,
          ended_at_utc_ms: null,
          duration_ms: 0,
          tokens: { input_tokens: 0, output_tokens: 0 },
          agents: [],
          outputs: [],
          conversation: [],
          activity: [],
        },
      ],
    });

    useSessionStore.getState().setSessions([sessionA, sessionB]);

    render(
      <WorkspaceHarness
        sessionId="ses_sync_a"
        agents={starterAgents}
        initialTab="turn"
      />,
    );

    // Invalid JSON shows actionable error
    fireEvent.change(await screen.findByTestId('turn-cards-json-input'), {
      target: { value: '{not valid json' },
    });
    fireEvent.click(screen.getByTestId('turn-sync-cards-submit'));
    expect(screen.getByTestId('turn-cards-sync-error')).toBeDefined();

    // Draft helper populates valid structured JSON
    fireEvent.click(screen.getByTestId('turn-draft-cards-from-brief'));
    expect(
      screen.getByTestId<HTMLTextAreaElement>('turn-cards-json-input').value,
    ).toContain('C-1');

    // Paste structured JSON for C-1 and C-2 (C-2 depends on C-1)
    const initialCardsJson = JSON.stringify({
      cards: [
        {
          code: 'C-1',
          title: 'Implement backend wave engine',
          brief: 'Core backend work',
          acceptance_criteria: 'Unit tests pass',
          tags: ['backend'],
          depends_on_codes: [],
          size: 'M',
        },
        {
          code: 'C-2',
          title: 'Implement frontend board UI',
          brief: 'Board integration',
          acceptance_criteria: 'Pass integration suite',
          tags: ['frontend'],
          depends_on_codes: ['C-1'],
          size: 'M',
        },
      ],
    });

    fireEvent.change(screen.getByTestId('turn-cards-json-input'), {
      target: { value: initialCardsJson },
    });
    fireEvent.click(screen.getByTestId('turn-sync-cards-submit'));

    await waitFor(() => {
      expect(screen.getByTestId('turn-output-open-board')).toBeDefined();
    });
    expect(screen.getByText('Kanban Cards')).toBeDefined();

    // Re-sync C-1 with updated title and acceptance_criteria -> updates in place without duplicate
    const updatedC1Json = JSON.stringify({
      cards: [
        {
          code: 'C-1',
          title: 'Implement backend wave engine v2',
          brief: 'Core backend work updated',
          acceptance_criteria: 'Updated backend AC passes',
          tags: ['backend'],
          depends_on_codes: [],
          size: 'M',
        },
      ],
    });
    fireEvent.change(screen.getByTestId('turn-cards-json-input'), {
      target: { value: updatedC1Json },
    });
    fireEvent.click(screen.getByTestId('turn-sync-cards-submit'));

    await waitFor(() => {
      const updatedSessionA = useSessionStore
        .getState()
        .sessions.find((s) => s.id === 'ses_sync_a');
      expect(updatedSessionA?.cards).toHaveLength(2);
      const c1 = updatedSessionA?.cards.find((c) => c.code === 'C-1');
      expect(c1?.title).toBe('Implement backend wave engine v2');
      expect(c1?.acceptance_criteria).toBe('Updated backend AC passes');
    });

    // Switch to Board via complementary Turn output button
    fireEvent.click(screen.getByTestId('turn-output-open-board'));
    expect(await screen.findByTestId('session-view-board')).toBeDefined();

    expect(screen.getByTestId('board-card-wave-C-1').textContent).toBe(
      'Wave 1',
    );
    expect(screen.getByTestId('board-card-ac-C-1').textContent).toContain(
      'Updated backend AC passes',
    );
    expect(screen.getByTestId('board-card-wave-C-2').textContent).toBe(
      'Wave 2',
    );
    expect(screen.getByTestId('board-card-blocked-deps-C-2').textContent).toBe(
      'Waiting on C-1',
    );
    expect(screen.getByTestId('board-card-ac-C-2').textContent).toContain(
      'Pass integration suite',
    );

    // Attempting to move C-2 to InProgress before C-1 is Done is blocked with banner naming C-1
    fireEvent.change(screen.getByLabelText('Move C-2 stage'), {
      target: { value: 'InProgress' },
    });
    await waitFor(() => {
      expect(screen.getByTestId('board-error-banner').textContent).toContain(
        'C-1',
      );
    });
    fireEvent.click(screen.getByTestId('board-error-dismiss'));
    expect(screen.queryByTestId('board-error-banner')).toBeNull();

    // Start Ready Wave promotes only C-1 (Wave 1) to InProgress
    fireEvent.click(screen.getByTestId('board-promote-ready-wave'));
    await waitFor(() => {
      const current = useSessionStore
        .getState()
        .sessions.find((s) => s.id === 'ses_sync_a');
      expect(current?.cards.find((c) => c.code === 'C-1')?.column).toBe(
        'InProgress',
      );
      expect(current?.cards.find((c) => c.code === 'C-2')?.column).toBe(
        'Backlog',
      );
    });

    // Move C-1 -> HumanReview -> Send back -> InProgress with sent_back_count === 1
    fireEvent.change(screen.getByLabelText('Move C-1 stage'), {
      target: { value: 'HumanReview' },
    });
    await waitFor(() => {
      expect(screen.getByTestId('board-send-back-C-1')).toBeDefined();
      expect(screen.getByTestId('board-approve-C-1')).toBeDefined();
    });
    fireEvent.click(screen.getByTestId('board-send-back-C-1'));
    await waitFor(() => {
      const c1 = useSessionStore
        .getState()
        .sessions.find((s) => s.id === 'ses_sync_a')
        ?.cards.find((c) => c.code === 'C-1');
      expect(c1?.column).toBe('InProgress');
      expect(c1?.sent_back_count).toBe(1);
    });

    // Move C-1 -> HumanReview -> Approve -> Done, unlocking C-2
    fireEvent.change(screen.getByLabelText('Move C-1 stage'), {
      target: { value: 'HumanReview' },
    });
    await waitFor(() => {
      expect(screen.getByTestId('board-approve-C-1')).toBeDefined();
    });
    fireEvent.click(screen.getByTestId('board-approve-C-1'));
    await waitFor(() => {
      const current = useSessionStore
        .getState()
        .sessions.find((s) => s.id === 'ses_sync_a');
      expect(current?.cards.find((c) => c.code === 'C-1')?.column).toBe('Done');
      expect(screen.queryByTestId('board-card-blocked-deps-C-2')).toBeNull();
      expect(screen.getByTestId('board-card-wave-C-2').textContent).toBe(
        'Wave 1',
      );
    });

    // Session B remains strictly isolated with 0 cards
    const isolatedB = useSessionStore
      .getState()
      .sessions.find((s) => s.id === 'ses_isolated_b');
    expect(isolatedB?.cards).toHaveLength(0);

    // Manual + Add card form accepts acceptance criteria and depends_on_codes
    fireEvent.click(screen.getByTestId('board-add-card-toggle'));
    fireEvent.change(screen.getByPlaceholderText('Card title...'), {
      target: { value: 'Manual follow-up check' },
    });
    fireEvent.change(screen.getByTestId('board-add-card-ac'), {
      target: { value: 'Manual AC verified' },
    });
    fireEvent.change(screen.getByTestId('board-add-card-deps'), {
      target: { value: 'C-2' },
    });
    fireEvent.click(screen.getByRole('button', { name: 'Create' }));
    await waitFor(() => {
      expect(screen.getByTestId('board-card-ac-C-3').textContent).toContain(
        'Manual AC verified',
      );
      expect(
        screen.getByTestId('board-card-blocked-deps-C-3').textContent,
      ).toBe('Waiting on C-2');
    });
  });

  it('loads declarative session templates with capability-gated Kanban badges and validates imported template JSON', async () => {
    const project = makeProject();
    const agents = createStarterAgents(NOW_MS);
    const onCreated = vi.fn<(session: Session) => void>();
    const onClose = vi.fn();

    render(
      <NewSessionModal
        isOpen
        projects={[project]}
        defaultProjectId={project.id}
        agents={agents}
        onClose={onClose}
        onCreated={onCreated}
      />,
    );

    // Renders declarative templates in a select; only Software Factory has Kanban Board badge
    const templateSelect = screen.getByTestId('new-session-template-select');
    expect(templateSelect.textContent).toContain('Software Factory Session');
    expect(templateSelect.textContent).toContain('Discovery & Verification Session');
    expect(templateSelect.textContent).toContain('Direct CLI Harness');
    expect(
      screen.getByTestId(
        'new-session-template-kanban-tpl_session_software_factory',
      ),
    ).toBeDefined();

    fireEvent.change(templateSelect, {
      target: { value: 'tpl_session_code_verification' },
    });
    expect(
      screen.queryByTestId(
        'new-session-template-kanban-tpl_session_code_verification',
      ),
    ).toBeNull();

    fireEvent.change(templateSelect, {
      target: { value: 'tpl_session_direct_harness' },
    });
    expect(
      screen.queryByTestId(
        'new-session-template-kanban-tpl_session_direct_harness',
      ),
    ).toBeNull();

    // Expand JSON importer and test secret-bearing / malformed rejection
    fireEvent.click(screen.getByTestId('new-session-import-template-toggle'));
    fireEvent.change(screen.getByTestId('new-session-import-template-input'), {
      target: {
        value: JSON.stringify({
          schema_version: 1,
          template_id: 'tpl_bad_secret',
          name: 'Bad Secret Template',
          description: 'sk-ant-a1a1a1a1a1a1a1a1a1a1-rejected',
          delivery_policy: 'Manual',
          commit_author_mode: 'KeepAgentName',
          yolo_default: false,
          turns: [],
        }),
      },
    });
    fireEvent.click(screen.getByTestId('new-session-import-template-submit'));
    expect(
      screen.getByTestId('new-session-import-template-error').textContent,
    ).toContain('credentials');

    fireEvent.change(screen.getByTestId('new-session-import-template-input'), {
      target: { value: '{broken json' },
    });
    fireEvent.click(screen.getByTestId('new-session-import-template-submit'));
    expect(
      screen.getByTestId('new-session-import-template-error').textContent,
    ).toContain('Invalid JSON');

    // Import valid custom declarative session template JSON with Cards contract
    const validCustomTemplate = {
      schema_version: 1,
      template_id: 'tpl_session_custom_cards',
      name: 'Custom Cards Workflow',
      description: 'Imported declarative template with card planning',
      flow_id: 'tpl_software_factory',
      delivery_policy: 'AfterEachRoundIntegration',
      commit_author_mode: 'KeepAgentName',
      yolo_default: true,
      turns: [
        {
          id: 'trn_custom_plan',
          order_index: 1,
          round: 1,
          title: 'Custom Card Breakdown',
          requires: 'Brief',
          output_spec: {
            requirement: 'Required',
            expected_kind: 'Cards',
            description: 'Emit structured cards JSON',
          },
          human_gate: false,
          loop_label: null,
          agent_ids: ['agt_starter_pm'],
        },
        {
          id: 'trn_custom_build',
          order_index: 2,
          round: 1,
          title: 'Custom Build',
          requires: 'Custom Card Breakdown',
          output_spec: {
            requirement: 'Required',
            expected_kind: 'Code',
            description: 'Build ready wave cards',
          },
          human_gate: false,
          loop_label: 'dev-loop',
          agent_ids: ['agt_starter_backend'],
        },
      ],
    };

    fireEvent.change(screen.getByTestId('new-session-import-template-input'), {
      target: { value: JSON.stringify(validCustomTemplate) },
    });
    fireEvent.click(screen.getByTestId('new-session-import-template-submit'));

    expect(templateSelect.textContent).toContain('Custom Cards Workflow');
    expect(
      screen.getByTestId(
        'new-session-template-kanban-tpl_session_custom_cards',
      ),
    ).toBeDefined();
    // The template's YOLO default chooses no switch, so YOLO stays off.
    expect(screen.getByTestId('new-session-yolo').textContent).toContain(
      'YOLO off',
    );

    fireEvent.change(screen.getByTestId('new-session-title'), {
      target: { value: 'Imported Template Session' },
    });
    fireEvent.click(screen.getByTestId('new-session-submit'));

    await waitFor(() => {
      expect(onCreated).toHaveBeenCalledTimes(1);
    });
    const created = onCreated.mock.calls[0]?.[0];
    expect(created?.title).toBe('Imported Template Session');
    expect(created?.flow_id).toBe('tpl_software_factory');
    expect(created?.yolo_enabled).toBe(false);
    expect(created?.turns).toHaveLength(2);
    expect(created?.turns[0]?.output_spec.expected_kind).toBe('Cards');
  });

  it('reads session templates from the daemon client rather than the bundle and sends imported templates to the daemon', async () => {
    const project = makeProject();
    const daemonTemplateConfig: SessionTemplateConfigFile = {
      schema_version: 1,
      template_id: 'tpl_daemon_only',
      name: 'Daemon Exclusive Template',
      description: 'Served live by daemon',
      flow_id: null,
      delivery_policy: 'Manual',
      commit_author_mode: 'KeepAgentName',
      yolo_default: false,
      turns: [
        {
          id: 'trn_d1',
          order_index: 1,
          round: 1,
          title: 'Daemon Turn',
          requires: 'Brief',
          output_spec: { requirement: 'Optional', expected_kind: 'Text', description: 'Notes' },
          human_gate: false,
          loop_label: null,
          agent_ids: [],
        },
      ],
    };
    const daemonTemplate: SessionTemplateDocument = {
      template_id: daemonTemplateConfig.template_id,
      file_path: 'session-templates/tpl_daemon_only.json',
      has_cards_contract: false,
      config: daemonTemplateConfig,
      raw_json: JSON.stringify(daemonTemplateConfig),
    };
    const importSpy = vi
      .fn<(config: SessionTemplateConfigFile) => Promise<SessionTemplateDocument>>()
      .mockImplementation((config) =>
        Promise.resolve({
          template_id: config.template_id,
          file_path: `session-templates/${config.template_id}.json`,
          has_cards_contract: false,
          config,
          raw_json: JSON.stringify(config),
        }),
      );
    const daemonClient: Spec003ApiClient = {
      ...createSpec003ApiClient('http://127.0.0.1:4310'),
      listSessionTemplates: vi.fn<() => Promise<SessionTemplateDocument[]>>().mockResolvedValue([daemonTemplate]),
      importSessionTemplate: importSpy,
    };

    render(
      <NewSessionModal
        isOpen
        projects={[project]}
        defaultProjectId={project.id}
        agents={[]}
        spec003Client={daemonClient}
        onClose={vi.fn()}
        onCreated={vi.fn()}
      />,
    );

    const select = screen.getByTestId('new-session-template-select');
    await waitFor(() => {
      expect(select.textContent).toContain('Daemon Exclusive Template');
    });
    expect(select.textContent).not.toContain('Software Factory Session');

    const importedConfig: SessionTemplateConfigFile = {
      ...daemonTemplateConfig,
      template_id: 'tpl_imported_live',
      name: 'Live Imported Template',
    };
    fireEvent.click(screen.getByTestId('new-session-import-template-toggle'));
    fireEvent.change(screen.getByTestId('new-session-import-template-input'), {
      target: { value: JSON.stringify(importedConfig) },
    });
    fireEvent.click(screen.getByTestId('new-session-import-template-submit'));

    await waitFor(() => {
      expect(importSpy).toHaveBeenCalledWith(importedConfig);
      expect(select.textContent).toContain('Live Imported Template');
    });

    cleanup();

    // When the daemon fails to load session templates, show the error and do not fall back to the bundle.
    const failingClient: Spec003ApiClient = {
      ...createSpec003ApiClient('http://127.0.0.1:4310'),
      listSessionTemplates: vi
        .fn<() => Promise<SessionTemplateDocument[]>>()
        .mockRejectedValue(new TypeError('session templates offline')),
    };
    render(
      <NewSessionModal
        isOpen
        projects={[project]}
        defaultProjectId={project.id}
        agents={[]}
        spec003Client={failingClient}
        onClose={vi.fn()}
        onCreated={vi.fn()}
      />,
    );
    await waitFor(() => {
      expect(screen.getByTestId('new-session-templates-error').textContent).toContain(
        'session templates offline',
      );
    });
    expect(
      screen.getByTestId('new-session-template-select').textContent,
    ).not.toContain('Software Factory Session');
  });
});
