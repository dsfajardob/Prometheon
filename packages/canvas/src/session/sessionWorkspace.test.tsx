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
import { DEFAULT_CORE_INSTRUCTION, SESSION_VIEW_TABS } from '@prometheon/contracts';
import type { Project, Session, SessionViewTab } from '@prometheon/contracts';
import {
  createStarterAgents,
  useSessionStore,
} from '@prometheon/domain';
import { NewSessionModal, SessionWorkspace } from './index';

function makeStarterProject(): Project {
  return {
    id: 'prj_01JCALCULADORA',
    name: 'calculadora',
    description: 'Scientific web calculator with 2D function plotter',
    root_path: '/Users/dev/calculadora',
    asset_output_subdir: 'artifacts',
    linked_folders: [],
    core_instruction: DEFAULT_CORE_INSTRUCTION,
    created_at_utc_ms: 1_760_000_000_000,
    updated_at_utc_ms: 1_760_000_100_000,
  };
}

function Harness(props: {
  readonly initialSessionId: string;
  readonly initialTab?: SessionViewTab;
  readonly onBackToHome?: () => void;
  readonly onOpenGlobalDashboard?: () => void;
}): ReactElement {
  const {
    initialSessionId,
    initialTab = 'summary',
    onBackToHome = () => {},
    onOpenGlobalDashboard,
  } = props;
  const [activeTab, setActiveTab] = useState<SessionViewTab>(initialTab);
  const sessions = useSessionStore((state) => state.sessions);
  const session =
    sessions.find((s) => s.id === initialSessionId) ?? sessions[0];
  const agents = createStarterAgents(1_765_000_000_000);

  if (session === undefined) {
    return <div>No session</div>;
  }

  return (
    <SessionWorkspace
      session={session}
      activeTab={activeTab}
      agents={agents}
      onChangeTab={setActiveTab}
      onBackToHome={onBackToHome}
      onOpenGlobalDashboard={onOpenGlobalDashboard}
    />
  );
}

function makeWorkspaceFixtureSessions(nowUtcMs: number): readonly Session[] {
  const t0 = nowUtcMs - 40 * 60_000;
  const min = 60_000;

  const cardSession: Session = {
    id: 'ses_01JCALC_ROUND3',
    project_id: 'prj_01JCALCULADORA',
    flow_id: null,
    project_name: 'calculadora',
    title: 'create a simple web calculator with graphics plot feature',
    brief: 'Build a scientific calculator.',
    status: 'NeedsYou',
    yolo_enabled: false,
    delivered_round: 2,
    current_round: 3,
    delivery_policy: 'AfterEachRoundIntegration',
    commit_author_mode: 'KeepAgentName',
    active_turn_id: 'trn_calc_4',
    linked_run_id: null,
    turns: [
      {
        id: 'trn_calc_1',
        session_id: 'ses_01JCALC_ROUND3',
        order_index: 0,
        round: 1,
        title: '1 Spec',
        requires: 'Brief',
        output_spec: {
          requirement: 'Required',
          expected_kind: 'Text',
          description: 'Spec output',
        },
        human_gate: false,
        loop_label: null,
        status: 'Done',
        started_at_utc_ms: t0,
        ended_at_utc_ms: t0 + 10 * min,
        duration_ms: 10 * min,
        tokens: { input_tokens: 8_000, output_tokens: 2_000 },
        agents: [
          {
            agent_id: 'agt_starter_pm',
            agent_name: 'PM',
            agent_role: 'Product',
            model_label: 'claude-sonnet-4-6',
            status: 'Done',
            duration_ms: 10 * min,
            tokens: { input_tokens: 8_000, output_tokens: 2_000 },
            cached_tokens: 500,
            note: null,
            consult_targets: ['Architect'],
            incomplete_metrics: false,
          },
        ],
        outputs: [],
        conversation: [],
        activity: [],
      },
      {
        id: 'trn_calc_4',
        session_id: 'ses_01JCALC_ROUND3',
        order_index: 1,
        round: 3,
        title: '4 Review',
        requires: '1 Spec',
        output_spec: {
          requirement: 'Required',
          expected_kind: 'Verdict',
          description: 'Review gate',
        },
        human_gate: true,
        loop_label: null,
        status: 'WaitingForYou',
        started_at_utc_ms: t0 + 10 * min,
        ended_at_utc_ms: null,
        duration_ms: 5 * min,
        tokens: { input_tokens: 2_000, output_tokens: 600 },
        agents: [
          {
            agent_id: 'agt_starter_qa',
            agent_name: 'QA',
            agent_role: 'Qa',
            model_label: 'claude-sonnet-4-6',
            status: 'WaitingForYou',
            duration_ms: 5 * min,
            tokens: { input_tokens: 2_000, output_tokens: 600 },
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
    cards: [
      {
        id: 'crd_calc_1',
        session_id: 'ses_01JCALC_ROUND3',
        code: 'C-1',
        title: 'Parser core',
        brief: 'Implement parser',
        column: 'Done',
        group_name: 'Core',
        tags: [],
        depends_on_codes: [],
        assigned_agent_name: 'Backend Dev',
        author_name: 'PM',
        round: 1,
        iteration: 1,
        max_iterations: 3,
        size: 'M',
        branch_name: null,
        commits_count: 1,
        passed_qa_first_try: true,
        sent_back_count: 0,
        total_tokens: 2_000,
        updated_at_utc_ms: t0 + 8 * min,
      },
      {
        id: 'crd_calc_2',
        session_id: 'ses_01JCALC_ROUND3',
        code: 'C-20',
        title: 'Verify plot contrast',
        brief: 'Check export contrast',
        column: 'HumanReview',
        group_name: 'QA',
        tags: [],
        depends_on_codes: ['C-1'],
        assigned_agent_name: 'QA',
        author_name: 'PM',
        round: 3,
        iteration: 1,
        max_iterations: 3,
        size: 'S',
        branch_name: null,
        commits_count: 1,
        passed_qa_first_try: false,
        sent_back_count: 1,
        total_tokens: 1_200,
        updated_at_utc_ms: t0 + 30 * min,
      },
    ],
    timeline: [
      {
        id: 'spn_1',
        agent_name: 'PM',
        turn_id: 'trn_calc_1',
        card_code: 'C-1',
        kind: 'Work',
        label: 'Draft spec',
        start_utc_ms: t0,
        end_utc_ms: t0 + 10 * min,
      },
      {
        id: 'spn_2',
        agent_name: 'QA',
        turn_id: 'trn_calc_4',
        card_code: 'C-20',
        kind: 'GateWait',
        label: 'Review gate',
        start_utc_ms: t0 + 10 * min,
        end_utc_ms: nowUtcMs,
      },
    ],
    assets: [],
    created_at_utc_ms: t0,
    updated_at_utc_ms: nowUtcMs,
  };

  const personalizedSession: Session = {
    id: 'ses_01JPERSONALIZED_TURNS',
    project_id: 'prj_01JPROMETHEON',
    flow_id: null,
    project_name: 'Prometheon',
    title: 'design sober asset pipeline & personalized turns',
    brief: 'Prototype personalized turns.',
    status: 'Paused',
    yolo_enabled: true,
    delivered_round: 0,
    current_round: 1,
    delivery_policy: 'AfterFinalTurn',
    commit_author_mode: 'UseGitConfig',
    active_turn_id: 'trn_pers_1',
    linked_run_id: null,
    turns: [
      {
        id: 'trn_pers_1',
        session_id: 'ses_01JPERSONALIZED_TURNS',
        order_index: 0,
        round: 1,
        title: '1 Discovery',
        requires: 'Brief',
        output_spec: {
          requirement: 'Optional',
          expected_kind: 'Asset',
          description: 'Optional visual concept',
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
    cards: [],
    timeline: [],
    assets: [
      {
        id: 'ast_pers_img',
        filename: 'sober-shell-concept.png',
        kind: 'Image',
        mime: 'image/png',
        size_bytes: 142_000,
        turn_id: 'trn_pers_1',
        producer_agent: 'Concept Artist',
        blake3_hash: 'blake3_concept_img_01',
        preview_url_or_path: 'assets/sober-shell-concept.png',
        created_at_utc_ms: t0 + 5 * min,
      },
      {
        id: 'ast_pers_glb',
        filename: 'viewport-gizmo.glb',
        kind: 'Model3d',
        mime: 'model/gltf-binary',
        size_bytes: 318_400,
        turn_id: 'trn_pers_1',
        producer_agent: 'Concept Artist',
        blake3_hash: 'blake3_concept_glb_02',
        preview_url_or_path: 'assets/viewport-gizmo.glb',
        created_at_utc_ms: t0 + 8 * min,
      },
    ],
    created_at_utc_ms: t0,
    updated_at_utc_ms: nowUtcMs - 5 * min,
  };

  return [cardSession, personalizedSession];
}

describe('SessionWorkspace & 9 Views', () => {
  beforeEach(() => {
    useSessionStore.getState().reset();
    const fixtures = makeWorkspaceFixtureSessions(1_765_000_000_000);
    useSessionStore.getState().setSessions(fixtures);
  });

  afterEach(() => {
    cleanup();
    useSessionStore.getState().reset();
  });

  it('renders all 9 views cleanly at 1440x900 and NEVER renders Retrospective', () => {
    const onBackToHome = vi.fn();
    render(
      <Harness
        initialSessionId="ses_01JCALC_ROUND3"
        onBackToHome={onBackToHome}
      />,
    );

    const tabBar = screen.getByTestId('session-menu-tabs');
    expect(tabBar.querySelectorAll('button')).toHaveLength(9);
    expect(screen.queryByText(/retrospective/i)).toBeNull();

    for (const tab of SESSION_VIEW_TABS) {
      fireEvent.click(screen.getByTestId(`session-tab-${tab}`));
      expect(screen.getByTestId(`session-view-${tab}`)).toBeDefined();
      expect(screen.queryByText(/retrospective/i)).toBeNull();
    }

    fireEvent.click(screen.getByTestId('session-back-home'));
    expect(onBackToHome).toHaveBeenCalledTimes(1);
  });

  it('supports header rename, YOLO toggle, and delivery controls', async () => {
    render(<Harness initialSessionId="ses_01JCALC_ROUND3" />);

    fireEvent.click(screen.getByTestId('session-yolo-toggle'));
    await waitFor(() => {
      expect(
        screen.getByTestId('session-yolo-toggle').textContent,
      ).toContain('YOLO on');
    });

    fireEvent.click(screen.getByTestId('session-rename-button'));
    const titleInput = screen.getByTestId('session-title-input');
    fireEvent.change(titleInput, {
      target: { value: 'Calculator Plotter v2' },
    });
    const form = titleInput.closest('form');
    expect(form).not.toBeNull();
    if (form !== null) {
      fireEvent.submit(form);
    }

    await waitFor(() => {
      expect(screen.getByTestId('session-title').textContent).toBe(
        'Calculator Plotter v2',
      );
    });

    fireEvent.click(screen.getByTestId('session-delivery-trigger'));
    fireEvent.click(screen.getByTestId('session-deliver-now'));
    await waitFor(() => {
      expect(screen.getByText(/Delivered, round 3/)).toBeDefined();
    });
  });

  it('adds personalized turns with None/Optional output and completes with no output or with output', async () => {
    render(
      <Harness
        initialSessionId="ses_01JPERSONALIZED_TURNS"
        initialTab="turn"
      />,
    );

    // Add a personalized turn with Requirement = None
    fireEvent.click(screen.getByTestId('session-add-turn-button'));
    expect(screen.getByTestId('personalized-turn-dialog')).toBeDefined();

    fireEvent.change(screen.getByTestId('turn-dialog-title'), {
      target: { value: 'Silent Audit' },
    });
    fireEvent.click(screen.getByTestId('turn-dialog-req-None'));
    fireEvent.click(screen.getByTestId('turn-dialog-submit'));

    await waitFor(() => {
      expect(screen.getByRole('heading', { name: 'Silent Audit' })).toBeDefined();
    });

    // Complete the 'None' turn without output
    fireEvent.click(screen.getByTestId('turn-complete-no-output'));
    await waitFor(() => {
      const updated = useSessionStore
        .getState()
        .sessions.find((s) => s.id === 'ses_01JPERSONALIZED_TURNS');
      const auditTurn = updated?.turns.find((t) => t.title === 'Silent Audit');
      expect(auditTurn?.status).toBe('Done');
      expect(auditTurn?.outputs).toHaveLength(0);
    });

    // Now add an 'Optional' output turn and complete it WITH an output
    fireEvent.click(screen.getByTestId('session-add-turn-button'));
    fireEvent.change(screen.getByTestId('turn-dialog-title'), {
      target: { value: 'Spike Prototype' },
    });
    fireEvent.click(screen.getByTestId('turn-dialog-req-Optional'));
    fireEvent.click(screen.getByTestId('turn-dialog-submit'));

    await waitFor(() => {
      expect(
        screen.getByRole('heading', { name: 'Spike Prototype' }),
      ).toBeDefined();
    });

    fireEvent.change(screen.getByTestId('turn-output-label-input'), {
      target: { value: 'Prototype Canvas' },
    });
    fireEvent.change(screen.getByTestId('turn-output-summary-input'), {
      target: { value: 'Built lightweight prototype sketch' },
    });
    fireEvent.click(screen.getByTestId('turn-complete-with-output'));

    await waitFor(() => {
      const updated = useSessionStore
        .getState()
        .sessions.find((s) => s.id === 'ses_01JPERSONALIZED_TURNS');
      const spikeTurn = updated?.turns.find(
        (t) => t.title === 'Spike Prototype',
      );
      expect(spikeTurn?.status).toBe('Done');
      expect(spikeTurn?.outputs).toHaveLength(1);
      expect(spikeTurn?.outputs[0]?.label).toBe('Prototype Canvas');
    });
  });

  it('creates a new session with custom personalized turns via NewSessionModal', async () => {
    const onCreated = vi.fn();
    const onClose = vi.fn();
    const projects = [makeStarterProject()];
    const agents = createStarterAgents(1_765_000_000_000);

    render(
      <NewSessionModal
        isOpen
        projects={projects}
        defaultProjectId={projects[0]?.id}
        agents={agents}
        onClose={onClose}
        onCreated={onCreated}
      />,
    );

    fireEvent.change(screen.getByTestId('new-session-title'), {
      target: { value: 'Custom 3D Asset Flow' },
    });
    fireEvent.change(screen.getByTestId('new-session-brief'), {
      target: { value: 'Experiment with optional outputs per turn' },
    });
    fireEvent.click(screen.getByTestId('new-session-preset-custom'));
    fireEvent.click(screen.getByTestId('new-session-add-turn'));
    fireEvent.click(screen.getByTestId('new-session-yolo'));
    fireEvent.click(screen.getByTestId('new-session-submit'));

    await waitFor(() => {
      expect(onCreated).toHaveBeenCalledTimes(1);
    });
    const createdSession: Session | undefined = onCreated.mock.calls[0]?.[0];
    expect(createdSession?.title).toBe('Custom 3D Asset Flow');
    expect(createdSession?.yolo_enabled).toBe(true);
    expect(createdSession?.turns).toHaveLength(2);
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it('renders Graph view controls, talk lines toggle, and List mode', () => {
    render(
      <Harness initialSessionId="ses_01JCALC_ROUND3" initialTab="graph" />,
    );

    expect(screen.getByTestId('session-graph-canvas')).toBeDefined();
    fireEvent.click(screen.getByTestId('graph-filter-turn-trn_calc_4'));
    expect(screen.getByTestId('graph-inspector-strip').textContent).toContain(
      '4 Review',
    );

    fireEvent.click(screen.getByTestId('session-graph-view-options'));
    const talkBtn = screen.getByTestId('graph-toggle-talk-lines');
    expect(talkBtn.textContent).toBe('Hide talk lines');
    fireEvent.click(talkBtn);
    expect(talkBtn.textContent).toBe('Show talk lines');

    fireEvent.click(screen.getByRole('button', { name: 'List' }));
    expect(screen.getByTestId('session-graph-list')).toBeDefined();
  });

  it('updates Replay snapshot with scrubber and renders Assets empty & populated states', () => {
    // Session 1: Replay scrubber & Assets empty state when filtered to Video (or empty assets session)
    render(
      <Harness initialSessionId="ses_01JCALC_ROUND3" initialTab="replay" />,
    );

    const clockBefore = screen.getByTestId('replay-clock').textContent;
    const scrubber = screen.getByTestId('replay-scrubber');
    fireEvent.change(scrubber, { target: { value: '25' } });
    const clockAfter = screen.getByTestId('replay-clock').textContent;
    expect(clockAfter).not.toBe(clockBefore);

    // Filter Assets on session 1 to Video to verify empty state
    fireEvent.click(screen.getByTestId('session-tab-assets'));
    fireEvent.change(screen.getByTestId('assets-kind-select'), {
      target: { value: 'Video' },
    });
    expect(screen.getByTestId('assets-empty-state')).toBeDefined();
    expect(
      screen.getByText(/Pictures and other files that are not text/),
    ).toBeDefined();

    cleanup();

    // Session 2: Populated Assets (Image + Model3d)
    render(
      <Harness
        initialSessionId="ses_01JPERSONALIZED_TURNS"
        initialTab="assets"
      />,
    );
    expect(screen.getByText('sober-shell-concept.png')).toBeDefined();
    expect(screen.getByText('viewport-gizmo.glb')).toBeDefined();
  });
});
