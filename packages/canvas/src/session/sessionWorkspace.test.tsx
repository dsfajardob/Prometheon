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
import { DEFAULT_CORE_INSTRUCTION, SESSION_VIEW_TABS, createPluginRegistry } from '@prometheon/contracts';
import type { FlowGraph, Project, Session, SessionViewContext, SessionViewPlugin, SessionViewProps, SessionViewTab } from '@prometheon/contracts';
import { createStarterAgents, useSessionStore } from '@prometheon/domain';
import { makeCard, makeExec, makeSession, makeTurn } from '@prometheon/domain/testing';
import { STARTER_INSPECTOR_PLUGINS } from '@prometheon/inspectors';
import { STARTER_NODE_PLUGINS } from '@prometheon/nodes';
import { createDefaultPluginRegistry } from '../registry';
import { NewSessionModal, SessionWorkspace } from './index';
import { STARTER_SESSION_VIEW_PLUGINS, boardSessionViewPlugin, replaySessionViewPlugin, summarySessionViewPlugin } from './sessionViews';
import { UsageView } from './UsageView';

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

  const cardSession = makeSession({
    id: 'ses_01JCALC_ROUND3',
    project_id: 'prj_01JCALCULADORA',
    project_name: 'calculadora',
    title: 'create a simple web calculator with graphics plot feature',
    status: 'NeedsYou',
    delivered_round: 2,
    current_round: 3,
    active_turn_id: 'trn_calc_4',
    turns: [
      makeTurn({
        id: 'trn_calc_1',
        session_id: 'ses_01JCALC_ROUND3',
        order_index: 0,
        round: 1,
        title: '1 Spec',
        started_at_utc_ms: t0,
        ended_at_utc_ms: t0 + 10 * min,
        duration_ms: 10 * min,
        tokens: { input_tokens: 8_000, output_tokens: 2_000 },
        agents: [
          makeExec({
            agent_id: 'agt_starter_pm',
            agent_name: 'PM',
            agent_role: 'Product',
            duration_ms: 10 * min,
            tokens: { input_tokens: 8_000, output_tokens: 2_000 },
            consult_targets: ['Architect'],
          }),
        ],
      }),
      makeTurn({
        id: 'trn_calc_4',
        session_id: 'ses_01JCALC_ROUND3',
        order_index: 1,
        round: 3,
        title: '4 Review',
        human_gate: true,
        status: 'WaitingForYou',
        started_at_utc_ms: t0 + 10 * min,
        duration_ms: 5 * min,
        agents: [
          makeExec({
            agent_id: 'agt_starter_qa',
            agent_name: 'QA',
            agent_role: 'Qa',
            status: 'WaitingForYou',
          }),
        ],
      }),
    ],
    cards: [
      makeCard({
        id: 'crd_calc_1',
        session_id: 'ses_01JCALC_ROUND3',
        code: 'C-1',
        column: 'Done',
      }),
      makeCard({
        id: 'crd_calc_2',
        session_id: 'ses_01JCALC_ROUND3',
        code: 'C-20',
        column: 'HumanReview',
        round: 3,
      }),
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
    created_at_utc_ms: t0,
    updated_at_utc_ms: nowUtcMs,
  });

  const personalizedSession = makeSession({
    id: 'ses_01JPERSONALIZED_TURNS',
    yolo_enabled: true,
    active_turn_id: 'trn_pers_1',
    turns: [
      makeTurn({
        id: 'trn_pers_1',
        session_id: 'ses_01JPERSONALIZED_TURNS',
        title: '1 Discovery',
        output_spec: {
          requirement: 'Optional',
          expected_kind: 'Asset',
          description: 'Optional visual concept',
        },
        status: 'Pending',
      }),
    ],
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
  });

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

  it('renders an em dash for valid outputs in UsageView when an agent has no measured turns', () => {
    const session = makeSession({
      turns: [
        makeTurn({
          agents: [makeExec({ agent_name: 'Measured Agent', status: 'Done' })],
        }),
      ],
      timeline: [
        {
          id: 'spn_obs',
          agent_name: 'Timeline Only Agent',
          turn_id: null,
          card_code: null,
          kind: 'Work',
          label: 'Observed span',
          start_utc_ms: 1_700_000_000_000,
          end_utc_ms: 1_700_000_060_000,
        },
      ],
    });

    render(<UsageView session={session} />);

    const measuredRow = screen.getByText('Measured Agent').closest('tr');
    const unmeasuredRow = screen.getByText('Timeline Only Agent').closest('tr');
    expect(measuredRow?.querySelectorAll('td')[9]?.textContent).toBe('100%');
    expect(unmeasuredRow?.querySelectorAll('td')[9]?.textContent).toBe('—');
  });

  it('builds the tab bar from registered SessionViewPlugins in the fixed SESSION_VIEW_TABS order', async () => {
    const defaultViews = createDefaultPluginRegistry().listSessionViews();
    expect(defaultViews.map((v) => v.id)).toEqual([...SESSION_VIEW_TABS]);
    expect(defaultViews.map((v) => v.label)).toEqual([
      'Summary', 'Turn', 'Board', 'Plan', 'Graph', 'Usage', 'Assets', 'Timeline', 'Replay',
    ]);

    function CustomTurnView({ session }: SessionViewProps): ReactElement {
      return <div data-testid="custom-plugin-turn">{session.title}</div>;
    }
    const customTurnPlugin: SessionViewPlugin = {
      id: 'turn',
      label: 'Custom Turn',
      isAvailable: () => true,
      loadComponent: () => Promise.resolve({ default: CustomTurnView }),
    };
    const customRegistry = createPluginRegistry(STARTER_NODE_PLUGINS, STARTER_INSPECTOR_PLUGINS, {
      sessionViews: [replaySessionViewPlugin, customTurnPlugin, summarySessionViewPlugin],
    });
    const session = makeSession({ id: 'ses_plugin_order', title: 'Ordered Session' });

    function CustomRegistryHarness(): ReactElement {
      const [tab, setTab] = useState<SessionViewTab>('summary');
      return (
        <SessionWorkspace
          session={session}
          activeTab={tab}
          agents={[]}
          flows={[]}
          registry={customRegistry}
          onChangeTab={setTab}
          onBackToHome={() => {}}
        />
      );
    }

    render(<CustomRegistryHarness />);
    const labels = Array.from(screen.getByTestId('session-menu-tabs').querySelectorAll('button')).map((b) => b.textContent);
    expect(labels).toEqual(['Summary', 'Custom Turn', 'Replay']);

    fireEvent.click(screen.getByTestId('session-tab-turn'));
    expect((await screen.findByTestId('custom-plugin-turn')).textContent).toBe('Ordered Session');
  });

  it('decides Board availability through the registered board plugin from output contracts', () => {
    const starterAgents = createStarterAgents(1_765_000_000_000);
    const cardsAgent = starterAgents.find((a) => a.output_contract.kind === 'cards');
    const textAgent = starterAgents.find((a) => a.output_contract.kind === 'text');
    expect(cardsAgent).toBeDefined();
    expect(textAgent).toBeDefined();

    const cardsFlow: FlowGraph = {
      id: 'flw_cards_contract',
      name: 'Cards Flow',
      description: '',
      nodes: [],
      edges: [],
      ui_meta: {
        is_template: false,
        turns: [{ id: 'turn_1', order_index: 1, title: 'Plan', description: '', output_kind: 'Cards' }],
      },
    };
    const cases: readonly { readonly name: string; readonly context: SessionViewContext; readonly expected: boolean }[] = [
      {
        name: 'text-only session has no cards contract',
        context: {
          session: makeSession({ turns: [makeTurn({ agents: textAgent ? [makeExec({ agent_id: textAgent.id, agent_name: textAgent.name })] : [] })] }),
          agents: textAgent ? [textAgent] : [],
          flows: [],
        },
        expected: false,
      },
      { name: 'existing cards enable board', context: { session: makeSession({ cards: [makeCard()] }), agents: [], flows: [] }, expected: true },
      {
        name: 'turn expecting Cards enables board',
        context: {
          session: makeSession({ turns: [makeTurn({ output_spec: { requirement: 'Required', expected_kind: 'Cards', description: 'Cards' } })] }),
          agents: [],
          flows: [],
        },
        expected: true,
      },
      {
        name: 'agent cards output contract enables board',
        context: {
          session: makeSession({ turns: [makeTurn({ agents: cardsAgent ? [makeExec({ agent_id: cardsAgent.id, agent_name: cardsAgent.name })] : [] })] }),
          agents: cardsAgent ? [cardsAgent] : [],
          flows: [],
        },
        expected: true,
      },
      { name: 'linked flow cards output enables board', context: { session: makeSession({ flow_id: cardsFlow.id }), agents: [], flows: [cardsFlow] }, expected: true },
    ];
    for (const entry of cases) {
      expect(boardSessionViewPlugin.isAvailable(entry.context), entry.name).toBe(entry.expected);
    }

    const boardDisabledRegistry = createPluginRegistry(STARTER_NODE_PLUGINS, STARTER_INSPECTOR_PLUGINS, {
      sessionViews: STARTER_SESSION_VIEW_PLUGINS.map((p) => (p.id === 'board' ? { ...p, isAvailable: () => false } : p)),
    });
    const onChangeTab = vi.fn<(tab: SessionViewTab) => void>();
    render(
      <SessionWorkspace
        session={makeSession({ cards: [makeCard()] })}
        activeTab="board"
        agents={[]}
        flows={[]}
        registry={boardDisabledRegistry}
        onChangeTab={onChangeTab}
        onBackToHome={() => {}}
      />,
    );
    expect(screen.queryByTestId('session-tab-board')).toBeNull();
    expect(onChangeTab).toHaveBeenCalledWith('summary');
  });
});
