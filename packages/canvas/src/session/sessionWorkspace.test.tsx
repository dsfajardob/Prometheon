import { StrictMode, useContext, useState } from 'react';
import type { ComponentType, ReactElement } from 'react';
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { Mock } from 'vitest';
import { DEFAULT_CORE_INSTRUCTION, SESSION_VIEW_TABS, createPluginRegistry } from '@prometheon/contracts';
import type { CopySessionDocsRequest, CopySessionDocsResponse, LinkedFolder, Project, ProjectSpecSummary, Session, SessionDocumentItem, SessionId, SessionViewPlugin, SessionViewProps, SessionViewTab, UpdateProjectRequest } from '@prometheon/contracts';
import { Spec002ApiError, createEventStreamClient, describeSessionStand, createGitDeliveryApiClient, createSpec003ApiClient, createStarterAgents, createTakeBackApiClient, isKanbanBoardAvailable, useAttentionStore, useConnectionStore, useDisclaimerStore, useNavigationStore, useProjectStore, useRunTelemetryStore, useSessionStore } from '@prometheon/domain';
import type { ArtifactsApiClient, EventWebSocketLike, GitDeliveryApiClient } from '@prometheon/domain';
import { makeCard, makeExec, makeSession, makeTurn } from '@prometheon/domain/testing';
import { STARTER_INSPECTOR_PLUGINS } from '@prometheon/inspectors';
import { STARTER_NODE_PLUGINS } from '@prometheon/nodes';
import { DrawerShell } from '@prometheon/ui';
import { createDefaultPluginRegistry } from '../registry';
import { ProjectSessionsTab } from '../workspace/ProjectSessionsTab';
import { FoldersTab } from '../workspace/FoldersTab';
import { NewSessionModal, SessionWorkspace } from './index';
import { SessionInvocationContext } from './SessionWorkspace';
import { STARTER_SESSION_VIEW_PLUGINS, boardSessionViewPlugin, replaySessionViewPlugin, summarySessionViewPlugin } from './sessionViews';
import { TurnView } from './TurnView';
import { BoardView, moveReasonWords } from './BoardView';
import { SessionGraphView } from './SessionGraphView';
import { UsageView } from './UsageView';
import { TimelineView } from './TimelineView';
import { SummaryView } from './SummaryView';
import { formatBreakReasonText, formatDateTimeStamp, formatLastAction, formatLiveElapsed, formatSessionStand } from './sessionFormatters';

function makeStarterProject(): Project {
  return {
    id: 'prj_01JCALCULADORA',
    name: 'calculadora',
    description: 'Scientific web calculator with 2D function plotter',
    root_path: '/Users/dev/calculadora',
    asset_output_subdir: 'artifacts',
    linked_folders: [
      {
        id: 'fld_starter_primary',
        path: '/Users/dev/calculadora',
        label: 'Main Repo',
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
    created_at_utc_ms: 1_760_000_000_000,
    updated_at_utc_ms: 1_760_000_100_000,
  };
}

function Harness(props: {
  readonly initialSessionId: string;
  readonly initialTab?: SessionViewTab;
  readonly onBackToHome?: () => void;
  readonly documentsClient?: GitDeliveryApiClient;
}): ReactElement {
  const {
    initialSessionId,
    initialTab = 'summary',
    onBackToHome = () => {},
    documentsClient,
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
      documentsClient={documentsClient}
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

  it('renders all 9 views cleanly at 1440x900 and NEVER renders Retrospective', async () => {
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
      expect(await screen.findByTestId(`session-view-${tab}`)).toBeDefined();
      expect(screen.queryByText(/retrospective/i)).toBeNull();
    }

    expect(screen.getByTestId('session-back-home').textContent).toBe('Home');
    fireEvent.click(screen.getByTestId('session-back-home'));
    expect(onBackToHome).toHaveBeenCalledTimes(1);
    // Opened from Sessions, the button says so (and goes there).
    act(() => { useNavigationStore.getState().setActivePage('sessions'); useNavigationStore.getState().openSession('ses_01JCALC_ROUND3'); });
    expect(screen.getByTestId('session-back-home').textContent).toBe('Sessions');
  });

  it('words the stand, loop breaks, card moves and the new-session form from the catalog', () => {
    const session = makeSession({ current_round: 2, turns: [makeTurn({ status: 'Running', title: 'Build' })], cards: [makeCard({ id: 'crd_a', code: 'C-1', column: 'Done' }), makeCard({ id: 'crd_b', code: 'C-2', column: 'Backlog' })] });
    expect(describeSessionStand(session)).toBe('Round 2 · Running Build · 1 of 2 cards done');
    render(<NewSessionModal isOpen projects={[]} agents={[]} onClose={vi.fn()} onCreated={vi.fn()} />);
    const cases: readonly (readonly [string, string])[] = [
      [formatSessionStand(session), 'Round 2 · Running Build · 1 of 2 cards done'],
      [formatBreakReasonText('TimeoutReached'), 'Timeout reached'],
      [formatBreakReasonText({ DataConditionMet: { predicate_index: 1 } }), 'Data condition #1 met'],
      [moveReasonWords('returned'), 'Returned to the Backlog'],
      [screen.getByTestId('new-session-brief').getAttribute('placeholder') ?? '', 'What should this session accomplish?'],
      [screen.getByText('Choose a project').tagName, 'OPTION'],
    ];
    for (const [written, expected] of cases) expect(written).toBe(expected);
  });

  it('supports header rename and YOLO toggle', async () => {
    render(<Harness initialSessionId="ses_01JCALC_ROUND3" />);

    fireEvent.click(screen.getByTestId('session-yolo-toggle'));
    fireEvent.click(screen.getByTestId('session-yolo-toggle-switch-approve_output'));
    await waitFor(() => {
      expect(
        screen.getByTestId('session-yolo-toggle').textContent,
      ).toContain('YOLO on');
    });

    const renameButton = screen.getByTestId('session-rename-button');
    expect(renameButton.className).toContain('min-w-6');
    fireEvent.click(renameButton);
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
  });

  it("shows the daemon's refusal of a session name under the field and keeps it open", async () => {
    const updateSession = vi.fn(() => Promise.reject(new Spec002ApiError(409, 'A session named Calculator already exists.')));
    useSessionStore.getState().setClient({ ...createSpec003ApiClient('http://127.0.0.1:1'), updateSession });
    render(<Harness initialSessionId="ses_01JCALC_ROUND3" />);
    const renameButton = screen.getByTestId('session-rename-button');
    expect(renameButton.className).toContain('min-w-6');
    fireEvent.click(renameButton);
    const titleInput = screen.getByTestId('session-title-input');
    fireEvent.change(titleInput, { target: { value: 'Calculator' } });
    const form = titleInput.closest('form');
    if (form !== null) fireEvent.submit(form);
    expect((await screen.findByTestId('session-title-input-error')).textContent).toBe('A session named Calculator already exists.');
    expect(screen.getByTestId('session-title-input')).toBeTruthy();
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
    fireEvent.change(screen.getByTestId('new-session-template-select'), {
      target: { value: 'custom' },
    });
    fireEvent.click(screen.getByTestId('new-session-add-turn'));
    fireEvent.click(screen.getByTestId('new-session-yolo'));
    fireEvent.click(screen.getByTestId('new-session-yolo-switch-approve_card'));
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

  it('requires an available project in NewSessionModal and disables submission with hint until one is chosen', async () => {
    const onCreated = vi.fn<(session: Session) => void>();
    const unavailable: Project = { ...makeStarterProject(), id: 'prj_missing', name: 'Missing', available: false };
    const available: Project = { ...makeStarterProject(), id: 'prj_ready', name: 'Ready', available: true };

    render(
      <NewSessionModal isOpen projects={[unavailable, available]} defaultProjectId={unavailable.id} agents={[]} onClose={vi.fn()} onCreated={onCreated} />,
    );
    fireEvent.change(screen.getByTestId('new-session-title'), { target: { value: 'Blocked Session' } });
    expect(screen.getByTestId('new-session-project-hint').textContent).toBe('Select a project to start');
    expect(screen.getByTestId('new-session-submit').hasAttribute('disabled')).toBe(true);
    expect(screen.getByTestId('new-session-project').textContent).toContain('Folder unavailable');

    fireEvent.change(screen.getByTestId('new-session-project'), { target: { value: 'prj_ready' } });
    expect(screen.queryByTestId('new-session-project-hint')).toBeNull();
    expect(screen.getByTestId('new-session-submit').hasAttribute('disabled')).toBe(false);
    fireEvent.click(screen.getByTestId('new-session-submit'));
    await waitFor(() => {
      expect(onCreated).toHaveBeenCalledTimes(1);
    });
    expect(onCreated.mock.calls[0]?.[0]?.project_id).toBe('prj_ready');
  });

  it('renders Graph view controls, talk lines toggle, and List mode', async () => {
    render(
      <Harness initialSessionId="ses_01JCALC_ROUND3" initialTab="graph" />,
    );

    expect(await screen.findByTestId('session-graph-canvas')).toBeDefined();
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

  it('updates Replay snapshot with scrubber and renders Assets empty & populated states', async () => {
    // Session 1: Replay scrubber & Assets empty state when filtered to Video (or empty assets session)
    render(
      <Harness initialSessionId="ses_01JCALC_ROUND3" initialTab="replay" />,
    );

    const clockBefore = (await screen.findByTestId('replay-clock')).textContent;
    const scrubber = screen.getByTestId('replay-scrubber');
    fireEvent.change(scrubber, { target: { value: '25' } });
    const clockAfter = screen.getByTestId('replay-clock').textContent;
    expect(clockAfter).not.toBe(clockBefore);

    // Filter Assets on session 1 to Video to verify empty state
    fireEvent.click(screen.getByTestId('session-tab-assets'));
    fireEvent.change(await screen.findByTestId('assets-kind-select'), {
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
    expect(await screen.findByText('sober-shell-concept.png')).toBeDefined();
    expect(screen.getByText('viewport-gizmo.glb')).toBeDefined();
    const kindOptions = Array.from(screen.getByTestId('assets-kind-select').querySelectorAll('option'), (o) => o.textContent);
    // Only the kinds the session has.
    expect(kindOptions).toEqual(['Every kind', 'Image', '3D Model']);
    // No artifacts client in the store: the view asks no daemon and shows no Artifacts section.
    expect(screen.queryByTestId('artifacts-section')).toBeNull();
  });

  it('lists artifacts through the artifacts client of the session store', async () => {
    const listArtifacts = vi.fn<ArtifactsApiClient['listArtifacts']>().mockResolvedValue([{
      id: 'art_1', session_id: 'ses_01JPERSONALIZED_TURNS', turn_id: 'trn_1', producer: 'Writer', iteration: 1,
      name: 'plan.md', relative_path: 'docs/plan.md', type: 'plan', mime: 'text/markdown',
      blake3_hash: 'h', size_bytes: 4, created_at_utc_ms: 1_765_000_000_000,
    }]);
    useSessionStore.getState().setArtifactsClient({
      listArtifacts, contentUrl: (id) => `/a/${id}`, loadText: () => Promise.resolve('# Plan'),
    });
    render(<Harness initialSessionId="ses_01JPERSONALIZED_TURNS" initialTab="assets" />);
    expect(await screen.findByTestId('artifact-row-art_1')).toBeDefined();
    expect(listArtifacts).toHaveBeenCalledWith({ session_id: 'ses_01JPERSONALIZED_TURNS' });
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

    function CustomTurnView({ session, onOpenView }: SessionViewProps): ReactElement {
      return (
        <div>
          <div data-testid="custom-plugin-turn">{session.title}</div>
          <button
            type="button"
            data-testid="custom-try-hidden-board"
            onClick={() => {
              onOpenView('board');
            }}
          >
            Try board
          </button>
        </div>
      );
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

    // Calling onOpenView with a hidden/unregistered view id is ignored (stays on Turn)
    fireEvent.click(screen.getByTestId('custom-try-hidden-board'));
    expect(screen.getByTestId('custom-plugin-turn')).toBeDefined();
  });

  it('decides Board availability through the registered board plugin and ignores hidden views', async () => {
    expect(boardSessionViewPlugin.isAvailable).toBe(isKanbanBoardAvailable);

    const boardDisabledRegistry = createPluginRegistry(STARTER_NODE_PLUGINS, STARTER_INSPECTOR_PLUGINS, {
      sessionViews: STARTER_SESSION_VIEW_PLUGINS.map((p) => (p.id === 'board' ? { ...p, isAvailable: () => false } : p)),
    });
    const sessionWithCardsOutput = makeSession({
      cards: [makeCard()],
      active_turn_id: 'trn_cards',
      turns: [
        makeTurn({
          id: 'trn_cards',
          outputs: [
            {
              id: 'out_cards',
              label: 'Kanban Cards',
              kind: 'Cards',
              summary: 'Synced cards',
              card_code: null,
              branch_or_path: null,
              status_badge: 'Ready',
              asset_hash: null,
              created_at_utc_ms: 1_765_000_000_000,
            },
          ],
        }),
      ],
    });
    const onChangeTab = vi.fn<(tab: SessionViewTab) => void>();
    const { rerender } = render(
      <SessionWorkspace
        session={sessionWithCardsOutput}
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

    rerender(
      <SessionWorkspace
        session={sessionWithCardsOutput}
        activeTab="turn"
        agents={[]}
        flows={[]}
        registry={boardDisabledRegistry}
        onChangeTab={onChangeTab}
        onBackToHome={() => {}}
      />,
    );
    expect(await screen.findByTestId('session-view-turn')).toBeDefined();
    expect(screen.queryByTestId('turn-output-open-board')).toBeNull();
  });

  it('renders InstructionUpdated spans in TimelineView with semantic badge and exhaustive label', () => {
    const session = makeSession({
      timeline: [
        {
          id: 'spn_inst_1',
          agent_name: 'Architect',
          turn_id: null,
          card_code: null,
          kind: 'InstructionUpdated',
          label: 'Reloaded project rules',
          start_utc_ms: 1_700_000_010_000,
          end_utc_ms: 1_700_000_025_000,
        },
      ],
    });

    render(
      <TimelineView
        session={session}
        agents={[]}
        flows={[]}
        selectedTurnId={null}
        visibleViewIds={['timeline']}
        onSelectTurn={(): void => undefined}
        onAddTurn={(): void => undefined}
        onOpenView={(): void => undefined}
      />,
    );

    const view = screen.getByTestId('session-view-timeline');
    expect(view.textContent).toContain('Instruction updated');
    expect(screen.getByTestId('timeline-table-kind-spn_inst_1').textContent).toBe(
      'Instruction updated',
    );

    const spanBtn = screen.getByTestId('timeline-span-spn_inst_1');
    expect(spanBtn.getAttribute('data-span-kind')).toBe('InstructionUpdated');
    expect(spanBtn.className).toContain('bg-status-accent');
    fireEvent.click(spanBtn);
    expect(screen.getByTestId('timeline-selected-kind-badge').textContent).toBe(
      'Instruction updated',
    );
  });

  it('scopes linked folders & branches in NewSessionModal, blocks NotFound/non-writable code flows, and permits empty/non-Git for non-code flows', async () => {
    const folders: LinkedFolder[] = [
      { id: 'fld_rw', path: '/repo/app', label: 'App Repo', is_primary_output: true, access: 'ReadWrite', is_writable_on_disk: true, git_branch: 'main', default_target_branch: 'develop', description: 'App', is_git_repo: true, link_status: 'Ready' },
      { id: 'fld_nongit', path: '/repo/docs', label: 'Docs Folder', is_primary_output: false, access: 'ReadOnly', is_writable_on_disk: true, description: 'Docs', is_git_repo: false, link_status: 'NonGit' },
      { id: 'fld_missing', path: '/repo/missing', label: 'Missing Repo', is_primary_output: false, access: 'ReadWrite', is_writable_on_disk: false, description: 'Missing', is_git_repo: true, link_status: 'NotFound' },
    ];
    const multiProject: Project = { ...makeStarterProject(), id: 'prj_multi', name: 'Multi', linked_folders: folders };
    const emptyProject: Project = { ...makeStarterProject(), id: 'prj_empty', name: 'Empty', linked_folders: [] };
    const listFolderBranches = vi.fn<(id: string) => Promise<string[]>>().mockResolvedValue(['main', 'develop', 'release/v2']);
    const onCreated = vi.fn<(session: Session) => void>();

    render(
      <NewSessionModal
        isOpen
        projects={[multiProject, emptyProject]}
        defaultProjectId={multiProject.id}
        agents={createStarterAgents(1_765_000_000_000)}
        listFolderBranches={listFolderBranches}
        onClose={vi.fn()}
        onCreated={onCreated}
      />,
    );

    const rwCheck = screen.getByTestId('new-session-folder-check-fld_rw');
    const missingCheck = screen.getByTestId('new-session-folder-check-fld_missing');
    expect(rwCheck instanceof HTMLInputElement && rwCheck.checked).toBe(true);
    expect(missingCheck instanceof HTMLInputElement && missingCheck.checked).toBe(false);

    fireEvent.change(screen.getByTestId('new-session-title'), { target: { value: 'Folder Scoped Run' } });
    fireEvent.click(screen.getByTestId('new-session-delivery-toggle'));
    fireEvent.click(screen.getByTestId('new-session-folder-branch-trigger-fld_rw'));
    fireEvent.click(await screen.findByTestId('new-session-folder-branch-option-fld_rw-release/v2'));

    // Checking a NotFound folder blocks submit with inline error
    fireEvent.click(missingCheck);
    expect(screen.getByTestId('new-session-folder-scope-error').textContent).toContain('not found on disk');
    expect(screen.getByTestId('new-session-submit').hasAttribute('disabled')).toBe(true);
    fireEvent.click(missingCheck);

    // Unchecking the only writable Git folder blocks a Code-producing template
    fireEvent.click(rwCheck);
    expect(screen.getByTestId('new-session-folder-scope-error').textContent).toContain('writable Git folder');
    expect(screen.getByTestId('new-session-submit').hasAttribute('disabled')).toBe(true);

    // Switching to non-code custom turns permits non-Git / empty folders
    fireEvent.change(screen.getByTestId('new-session-template-select'), { target: { value: 'custom' } });
    expect(screen.queryByTestId('new-session-folder-scope-error')).toBeNull();
    expect(screen.getByTestId('new-session-submit').hasAttribute('disabled')).toBe(false);

    // Re-check rw folder and submit to verify folder_bindings
    fireEvent.click(rwCheck);
    fireEvent.click(screen.getByTestId('new-session-submit'));
    await waitFor(() => expect(onCreated).toHaveBeenCalledTimes(1));
    expect(onCreated.mock.calls[0]?.[0]?.folder_bindings).toEqual([
      { folder_id: 'fld_rw', target_branch: 'release/v2', session_branch: null },
      { folder_id: 'fld_nongit', target_branch: null, session_branch: null },
    ]);
  });

  it('renders folder badges, group_id pills, Backlog folder selector in BoardView, partial-group warnings in PlanView, and Copy to project dialog', async () => {
    const folders: LinkedFolder[] = [
      { id: 'fld_api', path: '/repo/api', label: 'API Repo', is_primary_output: true, access: 'ReadWrite', is_writable_on_disk: true, description: 'API', is_git_repo: true, link_status: 'Ready' },
      { id: 'fld_web', path: '/repo/web', label: 'Web Repo', is_primary_output: false, access: 'ReadWrite', is_writable_on_disk: true, description: 'Web', is_git_repo: true, link_status: 'Ready' },
      { id: 'fld_ro', path: '/repo/ro', label: 'Ref Docs', is_primary_output: false, access: 'ReadOnly', is_writable_on_disk: true, description: 'RO', is_git_repo: false, link_status: 'NonGit' },
    ];
    const proj: Project = { ...makeStarterProject(), id: 'prj_multi_2', name: 'Multi Workspace', linked_folders: folders };
    useProjectStore.setState({ projects: [proj] });

    const session = makeSession({
      id: 'ses_multi_cards',
      project_id: proj.id,
      project_name: proj.name,
      folder_bindings: [
        { folder_id: 'fld_api', target_branch: 'main', session_branch: null },
        { folder_id: 'fld_web', target_branch: 'main', session_branch: null },
        { folder_id: 'fld_ro', target_branch: null, session_branch: null },
      ],
      cards: [
        makeCard({ id: 'crd_1', session_id: 'ses_multi_cards', code: 'C-1', column: 'Backlog', folder_id: 'fld_api', group_id: 'grp_checkout', group_name: 'Checkout' }),
        makeCard({ id: 'crd_2', session_id: 'ses_multi_cards', code: 'C-2', column: 'InProgress', folder_id: 'fld_web', group_id: 'grp_checkout', group_name: 'Checkout' }),
      ],
    });
    useSessionStore.getState().setSessions([session]);

    const copySpy = vi.fn<(sid: SessionId, req: CopySessionDocsRequest) => Promise<CopySessionDocsResponse>>()
      .mockResolvedValue({ folder_id: 'fld_web', written_paths: ['docs/factory/spec.md'] });
    const docsClient = docsClientOf([{ relative_path: 'spec.md', kind: 'spec', title: 'spec.md' }], copySpy);
    const plan = { session_id: 'ses_multi_cards', waves: [{ number: 1, card_codes: ['C-1', 'C-2'] }], edges: [], critical_path_codes: [], later_codes: [], waiting_on_blocked_codes: [] };
    useSessionStore.getState().setClient({ ...createSpec003ApiClient('http://127.0.0.1:4310'), getSessionPlan: async () => plan });

    render(<Harness initialSessionId="ses_multi_cards" initialTab="board" documentsClient={docsClient} />);
    expect((await screen.findByTestId('board-card-folder-C-1')).textContent).toContain('API Repo');
    expect(screen.getByTestId('board-card-group-id-C-1').textContent).toContain('grp_checkout');

    // A Backlog card's folder changes in its edit dialog; a card the run moved on is not edited.
    expect(screen.queryByTestId('board-edit-C-2')).toBeNull();
    fireEvent.click(screen.getByTestId('board-card-menu-C-1'));
    fireEvent.click(screen.getByTestId('board-edit-C-1'));
    const backlogSelect = screen.getByTestId('board-add-card-folder');
    expect(backlogSelect.textContent).toContain('Web Repo');
    expect(backlogSelect.textContent).not.toContain('Ref Docs');
    fireEvent.change(backlogSelect, { target: { value: 'fld_web' } });
    fireEvent.click(screen.getByTestId('card-edit-save'));
    await waitFor(() => {
      const updated = useSessionStore.getState().sessions.find((s) => s.id === 'ses_multi_cards');
      expect(updated?.cards.find((c) => c.code === 'C-1')?.folder_id).toBe('fld_web');
    });

    // Cards are chosen in Plan only while the select gate is open.
    useSessionStore.setState({ gates: [{ gate_id: 'gt_sel', session_id: 'ses_multi_cards', kind: 'select_items', version: 1, prompt: 'Choose the cards to build', opened_at_utc_ms: 1 }] });
    fireEvent.click(screen.getByTestId('session-tab-plan'));
    expect(await screen.findByTestId('plan-group-frame-grp_checkout')).toBeDefined();
    expect(screen.getByTestId('plan-card-folder-C-1').textContent).toContain('Web Repo');
    fireEvent.click(screen.getByTestId('plan-card-select-C-1'));
    expect(screen.getByTestId('plan-partial-group-warnings').textContent).toContain('C-2');
    fireEvent.click(screen.getByTestId('plan-card-select-C-2'));
    expect(screen.queryByTestId('plan-partial-group-warnings')).toBeNull();

    fireEvent.click(screen.getByTestId('session-delivery-trigger'));
    fireEvent.click(screen.getByTestId('session-copy-to-project'));
    const copyDialog = screen.getByTestId('copy-to-project-dialog');
    expect(copyDialog.textContent).not.toContain('Ref Docs');
    fireEvent.change(screen.getByTestId('copy-to-project-folder-select'), { target: { value: 'fld_web' } });
    await screen.findByTestId('copy-to-project-item-spec.md');
    fireEvent.click(screen.getByTestId('copy-to-project-confirm'));
    await waitFor(() => expect(copySpy).toHaveBeenCalledWith('ses_multi_cards', { folder_id: 'fld_web', relative_paths: ['spec.md'], target_subdir: 'docs/factory/' }));

    useProjectStore.getState().reset();
  });

  it('links non-Archived project specs in NewSessionModal, defaults skip_spec_turn to true, toggles false, and serializes via spec003ApiClient at 1440x900', async () => {
    window.innerWidth = 1440;
    window.innerHeight = 900;
    const project = makeStarterProject();
    const specs: readonly ProjectSpecSummary[] = [
      { id: 'spc_active', project_id: project.id, title: 'Auth Redesign', status: 'InProgress', current_version: 2, updated_at_utc_ms: 1_765_000_100_000 },
      { id: 'spc_archived', project_id: project.id, title: 'Old Spec', status: 'Archived', current_version: 1, updated_at_utc_ms: 1_765_000_000_000 },
    ];
    const getUrl = (input: RequestInfo | URL): string =>
      typeof input === 'string' ? input : input instanceof URL ? input.toString() : input.url;
    const fetchSpy = vi.fn<typeof fetch>().mockImplementation(async (url, init) => {
      if (getUrl(url).endsWith('/api/session-templates')) {
        return new Response(JSON.stringify([]), { status: 200, headers: { 'Content-Type': 'application/json' } });
      }
      const parsedBody: unknown = JSON.parse(typeof init?.body === 'string' ? init.body : '{}');
      const rec = typeof parsedBody === 'object' && parsedBody !== null ? parsedBody : {};
      const reqSpecId = 'spec_id' in rec && typeof rec.spec_id === 'string' ? rec.spec_id : null;
      const reqSpecVer = 'spec_version' in rec && typeof rec.spec_version === 'number' ? rec.spec_version : null;
      const reqSkip = 'skip_spec_turn' in rec && typeof rec.skip_spec_turn === 'boolean' ? rec.skip_spec_turn : null;
      const createdWire = makeSession({
        id: 'ses_spec_created',
        project_id: project.id,
        project_name: project.name,
        title: 'Spec Session',
        spec_id: reqSpecId,
        spec_version: reqSpecVer,
        skip_spec_turn: reqSkip,
      });
      return new Response(JSON.stringify(createdWire), { status: 201, headers: { 'Content-Type': 'application/json' } });
    });
    vi.stubGlobal('fetch', fetchSpy);

    const apiClient = createSpec003ApiClient('http://127.0.0.1:4310');
    const onCreated = vi.fn<(session: Session) => void>();

    try {
      const { rerender } = render(
        <NewSessionModal
          isOpen
          projects={[project]}
          defaultProjectId={project.id}
          specs={specs}
          agents={[]}
          spec003Client={apiClient}
          onClose={vi.fn()}
          onCreated={onCreated}
        />,
      );

      fireEvent.click(screen.getByTestId('new-session-brief-mode-spec'));
      const specSelect = screen.getByTestId('new-session-spec-select');
      expect(specSelect.textContent).toContain('Auth Redesign');
      expect(specSelect.textContent).not.toContain('Old Spec');

      fireEvent.change(specSelect, { target: { value: 'spc_active' } });
      const skipCheck = screen.getByTestId('new-session-skip-spec-turn');
      expect(skipCheck instanceof HTMLInputElement && skipCheck.checked).toBe(true);

      fireEvent.click(skipCheck);
      expect(skipCheck instanceof HTMLInputElement && skipCheck.checked).toBe(false);

      fireEvent.change(screen.getByTestId('new-session-title'), { target: { value: 'Spec Linked Run' } });
      fireEvent.click(screen.getByTestId('new-session-submit'));
      await waitFor(() => expect(onCreated).toHaveBeenCalledTimes(1));
      expect(onCreated.mock.calls[0]?.[0]?.spec_id).toBe('spc_active');
      expect(onCreated.mock.calls[0]?.[0]?.spec_version).toBe(2);
      expect(onCreated.mock.calls[0]?.[0]?.skip_spec_turn).toBe(false);

      const postCall = fetchSpy.mock.calls.find(([u]) => getUrl(u).endsWith('/api/sessions'));
      const postBodyRaw: unknown = JSON.parse(typeof postCall?.[1]?.body === 'string' ? postCall[1].body : '{}');
      expect(postBodyRaw).toMatchObject({ spec_id: 'spc_active', spec_version: 2, skip_spec_turn: false });

      // Pre-seeded from defaultSpecId defaults skip_spec_turn to true
      rerender(
        <NewSessionModal
          isOpen
          projects={[project]}
          defaultProjectId={project.id}
          specs={specs}
          defaultSpecId="spc_active"
          defaultSpecVersion={2}
          agents={[]}
          onClose={vi.fn()}
          onCreated={onCreated}
        />,
      );
      const seededSkip = screen.getByTestId('new-session-skip-spec-turn');
      expect(seededSkip instanceof HTMLInputElement && seededSkip.checked).toBe(true);
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it('displays linked spec link and stale version notice in SessionWorkspace and navigates to Specs tab at 1440x900', () => {
    window.innerWidth = 1440;
    window.innerHeight = 900;
    const project = makeStarterProject();
    const specs: readonly ProjectSpecSummary[] = [
      { id: 'spc_auth', project_id: project.id, title: 'Auth Flow Spec', status: 'InProgress', current_version: 3, updated_at_utc_ms: 1_765_000_200_000 },
    ];
    useProjectStore.setState({ projects: [project], activeProjectId: project.id, activeTab: 'sessions', specs });
    useNavigationStore.getState().openSession('ses_stale_spec', 'summary');

    const staleSession = makeSession({
      id: 'ses_stale_spec',
      project_id: project.id,
      project_name: project.name,
      spec_id: 'spc_auth',
      spec_version: 1,
    });
    const { rerender } = render(
      <SessionWorkspace
        session={staleSession}
        activeTab="summary"
        agents={[]}
        specs={specs}
        onChangeTab={vi.fn()}
        onBackToHome={vi.fn()}
      />,
    );

    const specLink = screen.getByTestId('session-linked-spec-link');
    expect(specLink.textContent).toContain('Auth Flow Spec');
    expect(specLink.textContent).toContain('v1');
    const notice = screen.getByTestId('session-spec-stale-notice');
    expect(notice.textContent).toContain('A newer version of this spec exists');
    expect(notice.textContent).toContain('v3');

    fireEvent.click(specLink);
    expect(useProjectStore.getState().activeTab).toBe('specs');
    expect(useNavigationStore.getState().activeSessionId).toBeNull();

    // Up-to-date version hides stale notice
    rerender(
      <SessionWorkspace
        session={{ ...staleSession, spec_version: 3 }}
        activeTab="summary"
        agents={[]}
        specs={specs}
        onChangeTab={vi.fn()}
        onBackToHome={vi.fn()}
      />,
    );
    expect(screen.queryByTestId('session-spec-stale-notice')).toBeNull();
    useProjectStore.getState().reset();
    useNavigationStore.getState().resetNavigation();
  });

  it('groups project sessions by linked spec in ProjectSessionsTab with Unlinked sessions section', () => {
    const project = makeStarterProject();
    const specs: readonly ProjectSpecSummary[] = [
      { id: 'spc_1', project_id: project.id, title: 'Payments Spec', status: 'InProgress', current_version: 2, updated_at_utc_ms: 1_765_000_100_000 },
    ];
    const sessions: readonly Session[] = [
      makeSession({ id: 'ses_s1', project_id: project.id, title: 'Checkout Run', spec_id: 'spc_1', spec_version: 2, updated_at_utc_ms: 1_765_000_300_000 }),
      makeSession({ id: 'ses_u1', project_id: project.id, title: 'Adhoc Fix', spec_id: null, updated_at_utc_ms: 1_765_000_200_000 }),
    ];

    render(
      <ProjectSessionsTab
        project={project}
        sessions={sessions}
        specs={specs}
        onOpenSession={vi.fn()}
      />,
    );

    expect(screen.getByTestId('project-sessions-list')).toBeTruthy();
    expect(screen.getByTestId('project-session-spec-badge-ses_s1').textContent).toContain('Payments Spec');

    fireEvent.click(screen.getByTestId('project-sessions-group-by-spec-toggle'));
    expect(screen.getByTestId('project-sessions-grouped')).toBeTruthy();
    expect(screen.getByTestId('project-sessions-group-spc_1').textContent).toContain('Payments Spec');
    expect(screen.getByTestId('project-sessions-group-spc_1').textContent).toContain('Checkout Run');
    expect(screen.getByTestId('project-sessions-group-unlinked').textContent).toContain('Unlinked sessions');
    expect(screen.getByTestId('project-sessions-group-unlinked').textContent).toContain('Adhoc Fix');
  });

  it('gates Revise spec dialog in TurnView strictly by turn contract (never Spec/PM names) and posts to /spec/revise', async () => {
    const pmNamedCodeTurn = makeTurn({
      id: 'trn_code_pm',
      title: 'Spec',
      output_spec: { requirement: 'Required', expected_kind: 'Code', description: 'Code only' },
      human_gate: false,
      agents: [makeExec({ agent_name: 'PM', agent_role: 'Product' })],
    });
    const textContractTurn = makeTurn({
      id: 'trn_custom_text',
      title: 'Custom Review',
      output_spec: { requirement: 'Optional', expected_kind: 'Text', description: 'Updated spec notes' },
      human_gate: false,
      agents: [makeExec({ agent_name: 'Reviewer', agent_role: 'Review' })],
    });
    const linkedSession = makeSession({
      id: 'ses_revise',
      project_id: 'prj_01JCALCULADORA',
      spec_id: 'spc_rev',
      spec_version: 1,
      turns: [pmNamedCodeTurn, textContractTurn],
    });

    const revisedSession: Session = { ...linkedSession, spec_version: 2 };
    const fetchSpy = vi.fn<typeof fetch>().mockImplementation(async () =>
      new Response(
        JSON.stringify({
          session: revisedSession,
          spec_version: 2,
          reset_turn_id: 'trn_custom_text',
          reopened_turn_ids: ['trn_custom_text'],
          preserved_card_ids: [],
          replaced_card_ids: [],
        }),
        { status: 200, headers: { 'Content-Type': 'application/json' } },
      ),
    );
    vi.stubGlobal('fetch', fetchSpy);

    const apiClient = createSpec003ApiClient('http://127.0.0.1:4310');
    useSessionStore.getState().setClient(apiClient);
    useSessionStore.getState().setSessions([linkedSession]);

    try {
      // 1. Unlinked session with Text turn -> hidden
      const { rerender } = render(
        <TurnView
          session={{ ...linkedSession, spec_id: null }}
          agents={[]}
          flows={[]}
          selectedTurnId="trn_custom_text"
          onSelectTurn={vi.fn()}
          onOpenView={vi.fn()}
          visibleViewIds={['summary', 'turn']}
          onAddTurn={vi.fn()}
        />,
      );
      expect(screen.queryByTestId('turn-revise-spec-button')).toBeNull();

      // 2. Spec-linked session on turn named "Spec" with "PM" agent but Required Code contract -> hidden (HC1)
      rerender(
        <TurnView
          session={linkedSession}
          agents={[]}
          flows={[]}
          selectedTurnId="trn_code_pm"
          onSelectTurn={vi.fn()}
          onOpenView={vi.fn()}
          visibleViewIds={['summary', 'turn']}
          onAddTurn={vi.fn()}
        />,
      );
      expect(screen.queryByTestId('turn-revise-spec-button')).toBeNull();

      // 3. Spec-linked session on turn with Text/Optional contract -> visible & posts /spec/revise
      rerender(
        <TurnView
          session={linkedSession}
          agents={[]}
          flows={[]}
          selectedTurnId="trn_custom_text"
          onSelectTurn={vi.fn()}
          onOpenView={vi.fn()}
          visibleViewIds={['summary', 'turn']}
          onAddTurn={vi.fn()}
        />,
      );
      fireEvent.click(screen.getByTestId('turn-revise-spec-button'));
      expect(screen.getByTestId('revise-spec-dialog')).toBeTruthy();

      fireEvent.change(screen.getByTestId('revise-spec-note-input'), { target: { value: 'Add rate-limit section' } });
      fireEvent.change(screen.getByTestId('revise-spec-markdown-input'), { target: { value: '# Updated Spec\nAdd limits.' } });
      fireEvent.click(screen.getByTestId('revise-spec-reset-cards'));
      fireEvent.click(screen.getByTestId('revise-spec-submit'));

      // The view also reads open gates from /api/attention; only the revise call matters here.
      const reviseCalls = (): typeof fetchSpy.mock.calls => fetchSpy.mock.calls.filter(([u]) => typeof u === 'string' && u.includes('/spec/revise'));
      await waitFor(() => expect(reviseCalls()).toHaveLength(1));
      const [url, init] = reviseCalls()[0] ?? [];
      const urlStr = url === undefined ? '' : typeof url === 'string' ? url : url instanceof URL ? url.toString() : url.url;
      expect(urlStr).toContain('/api/sessions/ses_revise/spec/revise');
      const sentRaw: unknown = JSON.parse(typeof init?.body === 'string' ? init.body : '{}');
      expect(sentRaw).toMatchObject({
        spec_id: 'spc_rev',
        spec_version: 1,
        target_turn_id: 'trn_custom_text',
        note: 'Add rate-limit section',
        markdown_body: '# Updated Spec\nAdd limits.',
        reset_cards: true,
      });
      expect(await screen.findByTestId('turn-revise-spec-notice')).toBeTruthy();
      expect(useSessionStore.getState().sessions.find((s) => s.id === 'ses_revise')?.spec_version).toBe(2);
    } finally {
      vi.unstubAllGlobals();
    }
  });
});

describe('Session-wide pause banner and header controls', () => {
  const pausedAt = Date.UTC(2026, 11, 17, 14, 5);
  const turns = [makeTurn({ id: 'trn_p1', session_id: 'ses_pause', title: '1 Spec' })];
  const localStamp = (ms: number): string => {
    const d = new Date(ms);
    return `at ${String(d.getHours()).padStart(2, '0')}:${String(d.getMinutes()).padStart(2, '0')}`;
  };

  /** Stubs only fetch: each control POST answers with the session the daemon would send. */
  type FetchStub = (input: RequestInfo | URL, init?: RequestInit) => Promise<Response>;
  function stubDaemon(answers: Readonly<Record<string, Response | Session>>): Mock<FetchStub> {
    const fetchSpy = vi.fn<FetchStub>((input) => {
      const url = typeof input === 'string' ? input : input instanceof URL ? input.toString() : input.url;
      const answer = answers[url.split('/').pop() ?? ''];
      if (answer instanceof Response) return Promise.resolve(answer);
      return Promise.resolve(new Response(JSON.stringify(answer ?? []), { status: answer === undefined ? 200 : 202, headers: { 'Content-Type': 'application/json' } }));
    });
    vi.stubGlobal('fetch', fetchSpy);
    useSessionStore.getState().setClient({ ...createSpec003ApiClient('http://127.0.0.1:4310'), connectSessionEvents: () => () => {} });
    return fetchSpy;
  }
  const sentControls = (fetchSpy: Mock<FetchStub>): string[] =>
    fetchSpy.mock.calls
      .map(([input, init]) => `${init?.method ?? 'GET'} ${typeof input === 'string' ? input : ''}`)
      // Reads (the Graph view reads the held pauses on mount) send no control.
      .filter((call) => call.includes('/sessions/') && !call.startsWith('GET '));

  afterEach(() => {
    cleanup();
    vi.unstubAllGlobals();
    useSessionStore.getState().reset();
  });

  it('shows Pausing with its run count in every view, and Stop now asks first with Keep going focused', async () => {
    const pausing = makeSession({ id: 'ses_pause', status: 'Pausing', finishing_runs_count: 2, turns });
    const fetchSpy = stubDaemon({ 'stop-now': { ...pausing, status: 'Paused', finishing_runs_count: null, pause_reason: { reason: 'user' }, paused_at_utc_ms: pausedAt } });
    useSessionStore.getState().setSessions([pausing]);
    render(<Harness initialSessionId="ses_pause" />);

    const tabs = screen.getByTestId('session-menu-tabs').querySelectorAll('button');
    // Every view but Board, which shows only when a turn declares a Cards output.
    expect(tabs.length).toBe(SESSION_VIEW_TABS.filter((tab) => tab !== 'board').length);
    for (const tab of tabs) {
      fireEvent.click(tab);
      expect(screen.getByTestId('session-pause-banner').textContent).toContain('Pausing: 2 runs finishing');
    }
    expect(screen.queryByTestId('session-pause-resume-toggle')).toBeNull();
    fireEvent.click(screen.getByTestId('session-pause-stop-now'));
    const keep = screen.getByTestId('session-control-confirm-keep');
    expect(document.activeElement).toBe(keep);
    expect(keep.textContent).toBe('Keep going');
    expect(screen.getByTestId('session-control-confirm').textContent).toContain('start again from the beginning when you resume');
    expect(sentControls(fetchSpy)).toEqual([]);
    fireEvent.click(screen.getByTestId('session-control-confirm-go'));
    expect((await screen.findByTestId('session-pause-resume')).textContent).toContain('Resume');
    expect(sentControls(fetchSpy)).toEqual(['POST http://127.0.0.1:4310/api/sessions/ses_pause/stop-now']);
    expect(screen.getByTestId('session-pause-banner').textContent).toContain(localStamp(pausedAt));
  });

  it.each([
    [{ reason: 'user' } as const, 'because you paused it.'],
    [{ reason: 'limit', kind: 'token_budget' } as const, 'because it used up its token budget.'],
    [{ reason: 'failure', message: 'disk full' } as const, 'because something failed: disk full.'],
    [{ reason: 'emergency_stop' } as const, 'because you stopped everything.'],
  ])('shows Paused since its local time because of %o, keeps the turn line, and Resume posts /resume', async (pause_reason, because) => {
    const paused = makeSession({ id: 'ses_pause', status: 'Paused', pause_reason, paused_at_utc_ms: pausedAt, turns });
    const fetchSpy = stubDaemon({ resume: { ...paused, status: 'Running', pause_reason: null, paused_at_utc_ms: null } });
    useSessionStore.getState().setSessions([paused]);
    render(<Harness initialSessionId="ses_pause" />);

    const banner = screen.getByTestId('session-pause-banner');
    expect(banner.textContent).toContain(`Paused since 17 Dec 2026 ${localStamp(pausedAt)}`);
    expect(banner.textContent).toContain(because);
    expect(banner.querySelector(`[title="${because}"]`)).not.toBeNull();
    expect(screen.queryByTestId('session-pause-resume-toggle')).toBeNull();
    expect(screen.getByTestId('turn-line-node-trn_p1')).toBeDefined();
    fireEvent.click(screen.getByTestId('session-pause-resume'));
    await waitFor(() => expect(screen.queryByTestId('session-pause-banner')).toBeNull());
    expect(sentControls(fetchSpy)).toEqual(['POST http://127.0.0.1:4310/api/sessions/ses_pause/resume']);
  });

  it('a Resume refused for the disclaimer opens its dialog and shows no control error', async () => {
    const paused = makeSession({ id: 'ses_pause', status: 'Paused', pause_reason: { reason: 'disclaimer_required' }, paused_at_utc_ms: pausedAt, turns });
    const refusal = new Response(JSON.stringify({ status: 409, detail: 'Read and accept the local execution disclaimer before agents run.', fields: [{ field: 'disclaimer', code: 'DISCLAIMER_REQUIRED', message: 'Read and accept.' }] }), { status: 409, headers: { 'Content-Type': 'application/json' } });
    stubDaemon({ resume: refusal });
    useDisclaimerStore.setState({ client: null, view: null, loadError: null, promptOpen: false });
    useSessionStore.getState().setSessions([paused]);
    render(<Harness initialSessionId="ses_pause" />);
    expect(screen.getByTestId('session-pause-banner').textContent).toContain('Accept the disclaimer to continue.');
    fireEvent.click(screen.getByTestId('session-pause-resume'));
    await waitFor(() => { expect(useDisclaimerStore.getState().promptOpen).toBe(true); });
    await waitFor(() => { expect(screen.getByTestId('session-pause-resume')).toHaveProperty('disabled', false); });
    expect(screen.queryByTestId('session-control-error')).toBeNull();
    useDisclaimerStore.getState().closePrompt();
  });

  it('reads a session the emergency stop paused from the daemon', async () => {
    const stopped = makeSession({ id: 'ses_stop', status: 'Paused', pause_reason: { reason: 'emergency_stop' }, paused_at_utc_ms: pausedAt, turns });
    stubDaemon({ ses_stop: stopped });
    const read = await useSessionStore.getState().client?.getSession('ses_stop');
    expect(read?.pause_reason).toEqual({ reason: 'emergency_stop' });
  });

  it('header Pause posts /pause from NeedsYou, and a 409 shows the daemon sentence until the next success', async () => {
    const waiting = makeSession({ id: 'ses_pause', status: 'NeedsYou', turns });
    const conflict = new Response(JSON.stringify({ status: 409, detail: 'Only a running session pauses; this one is Paused' }), { status: 409, headers: { 'Content-Type': 'application/json' } });
    const fetchSpy = stubDaemon({ pause: conflict, finish: { ...waiting, status: 'Completed' } });
    useSessionStore.getState().setSessions([waiting]);
    render(<Harness initialSessionId="ses_pause" />);

    // Pause is a quiet control: the header holds no filled button, the one filled action is where the next step is taken.
    expect(screen.getByTestId('session-pause-resume-toggle').getAttribute('data-variant')).toBe('ghost');
    expect(document.querySelector('[data-testid="session-workspace"] header [data-variant="primary"]')).toBeNull();
    expect(screen.queryByTestId('session-ended')).toBeNull();
    fireEvent.click(screen.getByTestId('session-pause-resume-toggle'));
    expect((await screen.findByTestId('session-control-error')).textContent).toBe('Only a running session pauses; this one is Paused');
    fireEvent.click(screen.getByTestId('session-controls-trigger'));
    expect(screen.getByTestId('session-controls-trigger').getAttribute('aria-label')).toBe('Session options');
    expect(screen.getByTestId('session-control-finish').textContent).toContain('Steps not done yet are skipped.');
    fireEvent.click(screen.getByTestId('session-control-finish'));
    expect(screen.getByTestId('session-control-confirm').textContent).toContain('Steps not done yet are skipped and the session ends.');
    expect(document.activeElement).toBe(screen.getByTestId('session-control-confirm-keep'));
    fireEvent.click(screen.getByTestId('session-control-confirm-go'));
    await waitFor(() => expect(screen.queryByTestId('session-control-error')).toBeNull());
    expect(sentControls(fetchSpy)).toEqual(['POST http://127.0.0.1:4310/api/sessions/ses_pause/pause', 'POST http://127.0.0.1:4310/api/sessions/ses_pause/finish']);
    expect(screen.queryByTestId('session-pause-resume-toggle')).toBeNull();
  });

  it('makes a trigger through the daemon, which copies the launch, and opens it', async () => {
    const done = makeSession({ id: 'ses_trig', project_id: 'prj_trig', status: 'Completed', turns });
    const made = {
      id: 'trg_made', project_id: done.project_id, name: done.title, enabled: false, kind: { kind: 'local_call' },
      launch: { project_id: done.project_id, project_name: null, title: done.title, brief: '', yolo_enabled: false, turns: [] },
      overlap: 'queue', daily_ceiling: 1, created_at_utc_ms: 1, updated_at_utc_ms: 1,
    };
    const fetchSpy = stubDaemon({ 'to-trigger': new Response(JSON.stringify(made), { status: 201, headers: { 'Content-Type': 'application/json' } }) });
    useSessionStore.getState().setSessions([done]);
    render(<Harness initialSessionId="ses_trig" />);

    fireEvent.click(screen.getByTestId('session-controls-trigger'));
    fireEvent.click(screen.getByTestId('session-make-trigger'));
    await waitFor(() => expect(useProjectStore.getState().focusedTriggerId).toBe('trg_made'));
    const sent = fetchSpy.mock.calls.find(([input]) => typeof input === 'string' && input.endsWith('/to-trigger'));
    expect(sent?.[0]).toBe('http://127.0.0.1:4310/api/sessions/ses_trig/to-trigger');
    const body: unknown = JSON.parse(typeof sent?.[1]?.body === 'string' ? sent[1].body : '{}');
    // Only the choices go; the daemon builds the launch from what the session stored.
    expect(body).toEqual({ name: done.title, kind: { kind: 'local_call' }, overlap: 'queue', daily_ceiling: 1 });
    expect(fetchSpy.mock.calls.some(([input]) => typeof input === 'string' && input.endsWith('/triggers'))).toBe(false);
    useProjectStore.getState().focusTrigger(null);
  });

  it('a failed session: its failure banner is the one announcement, with no Needs you and no chip in the header; without a banner the row is counted', () => {
    const failure = { kind: 'cli_exit', summary: 'Error: the build tool crashed', exit_code: 3, retryable: true, at_utc_ms: 1 } as const;
    useSessionStore.getState().setSessions([makeSession({ id: 'ses_fail', status: 'Failed', turns: [makeTurn({ id: 'trn_f', session_id: 'ses_fail', title: 'Build', status: 'Failed', failure })] })]);
    const row = { id: 'att_turn_failed_trn_f', kind: 'FailedTurn', session_id: 'ses_fail', session_title: 'F', project_name: 'P', sentence: "Step 'Build' failed", action_label: 'Try again', waiting_since_utc_ms: 1 } as const;
    useAttentionStore.setState({ items: [row], notices: [], activity: [], loaded: true });
    render(<Harness initialSessionId="ses_fail" />);
    expect(screen.getByTestId('session-failure-banner')).toBeTruthy();
    expect(screen.queryByTestId('session-needs-you')).toBeNull();
    expect(screen.queryByTestId('session-answer-chip')).toBeNull();
    expect(screen.getByTestId('session-ended').textContent).toBe('Failed');
    cleanup();
    // A failed step the daemon recorded no reason for draws no banner: the header still counts its row.
    useSessionStore.getState().setSessions([makeSession({ id: 'ses_fail', status: 'Failed', turns: [makeTurn({ id: 'trn_f', session_id: 'ses_fail', title: 'Build', status: 'Failed' })] })]);
    render(<Harness initialSessionId="ses_fail" />);
    expect(screen.queryByTestId('session-failure-banner')).toBeNull();
    expect(screen.getByTestId('session-needs-you').textContent).toBe('Needs you: 1');
    useAttentionStore.setState({ items: [], notices: [], activity: [], loaded: false });
  });

  it('shows no banner for a Paused session that nothing paused (between turns)', () => {
    useSessionStore.getState().setSessions([makeSession({ id: 'ses_pause', status: 'Paused', pause_reason: null, turns })]);
    render(<Harness initialSessionId="ses_pause" />);
    expect(screen.queryByTestId('session-pause-banner')).toBeNull();
  });

  it.each([
    ['Completed', 'Finished'], ['Failed', 'Failed'], ['Stopped', 'Stopped'], ['StoppedAtLimit', 'Stopped'], ['Cancelled', 'Stopped'],
  ] as const)('offers no Pause, Finish or Cancel on a %s session, and its header says %s with no time left', (status, word) => {
    const estimate = { duration_secs: { min: 600, max: 1_500 }, tokens: { min: 1, max: 2 }, usd: { min: 1, max: 2 }, cards: {}, unestimated_card_ids: [], computed_at_utc_ms: 0 };
    useSessionStore.getState().setSessions([makeSession({ id: 'ses_pause', status, turns, current_estimate: estimate })]);
    render(<Harness initialSessionId="ses_pause" />);
    expect(screen.getByTestId('session-ended').textContent).toBe(word);
    expect(screen.getByTestId('session-header-status-strip').textContent).not.toContain('left');
    expect(screen.queryByTestId('session-pause-resume-toggle')).toBeNull();
    // The menu stays for Rename, Archive and Delete; Finish and Cancel leave it.
    fireEvent.click(screen.getByTestId('session-controls-trigger'));
    expect(screen.queryByTestId('session-control-finish')).toBeNull();
    expect(screen.queryByTestId('session-control-cancel')).toBeNull();
    expect(screen.getByTestId('session-delete')).not.toBeNull();
  });
});

describe('Session delivery status bar', () => {
  type FetchStub = (input: RequestInfo | URL, init?: RequestInit) => Promise<Response>;
  const json = (body: unknown, status = 200): Response => new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } });
  const session = makeSession({
    id: 'ses_dlv', project_id: 'prj_01JCALCULADORA', project_name: 'calculadora', delivery_policy: 'Manual',
    cards: [makeCard({ id: 'crd_a', session_id: 'ses_dlv', code: 'K-1', column: 'Done' })],
  });
  const folder = (waiting: unknown, delivered: string[] = []): unknown[] => [{
    folder_id: 'fld_starter_primary', delivered, undelivered: delivered.length > 0 ? [] : ['crd_a'], waiting, unverified_by_integration: false,
  }];
  let onEvent: ((frame: { seq: number; stream: 'session'; type: string }) => void) | null = null;
  const urlOf = (input: RequestInfo | URL): string => (typeof input === 'string' ? input : input instanceof URL ? input.toString() : input.url);

  /** Stubs fetch with `METHOD /suffix` answers (the latest status first); returns the calls. */
  function stubDaemon(answers: Record<string, () => Response | Promise<Response>>): Mock<FetchStub> {
    const fetchSpy = vi.fn<FetchStub>((input, init) => {
      const url = urlOf(input);
      const key = Object.keys(answers).find((k) => k.startsWith(`${init?.method ?? 'GET'} `) && url.endsWith(k.split(' ')[1] ?? ''));
      return Promise.resolve(key === undefined ? json(session) : (answers[key] ?? (() => json(null)))());
    });
    vi.stubGlobal('fetch', fetchSpy);
    useSessionStore.getState().setClient({
      ...createSpec003ApiClient('http://127.0.0.1:4310'),
      connectSessionEvents: (_sid, handlers) => { onEvent = handlers.onEvent; return () => {}; },
    });
    return fetchSpy;
  }
  const calls = (spy: Mock<FetchStub>, what: string): number =>
    spy.mock.calls.filter(([input, init]) => `${init?.method ?? 'GET'} ${urlOf(input)}`.startsWith(what.split(' ')[0] ?? '') && urlOf(input).endsWith(what.split(' ')[1] ?? '')).length;

  beforeEach(() => {
    useSessionStore.getState().reset();
    useSessionStore.getState().setSessions([session]);
    useProjectStore.setState({ projects: [makeStarterProject()] });
  });
  afterEach(() => {
    cleanup();
    vi.unstubAllGlobals();
    useSessionStore.getState().reset();
    useProjectStore.getState().reset();
  });

  it('Deliver now posts /deliver and shows the outcome; the timing switch PATCHes delivery_policy live', async () => {
    let status = folder({ wait: 'you' });
    const spy = stubDaemon({
      'GET /delivery-status': () => json(status),
      'POST /deliver': () => { status = folder(null, ['crd_a']); return json({ results: [{ folder_id: 'fld_starter_primary', delivery_id: 'dlv_1', outcome: { outcome: 'delivered', previous_head: 'a', delivered_head: 'b' } }] }); },
      'PATCH /sessions/ses_dlv': () => json({ ...session, delivery_policy: 'AfterEachCard' }),
    });
    render(<Harness initialSessionId="ses_dlv" />);
    const line = await screen.findByTestId('delivery-folder-fld_starter_primary');
    expect(line.textContent).toContain('Main Repo');
    expect(line.textContent).toContain('0 delivered· 1 waiting: waits for you to deliver');

    fireEvent.click(screen.getByTestId('session-delivery-trigger'));
    fireEvent.click(screen.getByTestId('session-deliver-now'));
    expect((await screen.findByTestId('delivery-status-notice')).textContent).toBe('Delivered 1 folder.');
    expect((await screen.findByTestId('session-delivery-notice')).textContent).toBe('Delivered 1 folder.');
    await waitFor(() => { expect(screen.getByTestId('delivery-folder-fld_starter_primary').textContent).toContain('1 delivered'); });
    expect(calls(spy, 'POST /api/sessions/ses_dlv/deliver')).toBe(1);

    fireEvent.change(screen.getByTestId('session-delivery-timing'), { target: { value: 'AfterEachCard' } });
    await waitFor(() => { expect(calls(spy, 'PATCH /api/sessions/ses_dlv')).toBe(1); });
    const patch = spy.mock.calls.find(([, init]) => init?.method === 'PATCH');
    const body = patch?.[1]?.body;
    expect(JSON.parse(typeof body === 'string' ? body : '{}')).toMatchObject({ delivery_policy: 'AfterEachCard' });
    await waitFor(() => { expect(calls(spy, 'GET /delivery-status')).toBe(3); });
  });

  it('a delivery refused for a dirty checkout shows its reason; Try again delivers again and a refusal shows inline', async () => {
    const reason = "The target's checkout has uncommitted changes";
    const spy = stubDaemon({
      'GET /delivery-status': () => json(folder({ wait: 'refused', reason, files: ['src/app.ts'] })),
      'POST /deliver': () => json({ status: 422, detail: 'The session is busy delivering' }, 422),
    });
    render(<Harness initialSessionId="ses_dlv" />);
    const line = await screen.findByTestId('delivery-folder-fld_starter_primary');
    expect(line.textContent).toContain('1 waiting: files in the way: src/app.ts');
    expect(screen.queryByTestId('delivery-try-again-fld_starter_primary')).toBeNull();
    fireEvent.click(line);
    expect(screen.getByTestId('delivery-folder-details-fld_starter_primary').textContent).toContain('src/app.ts');
    expect(screen.getByTestId('delivery-refused-reason-fld_starter_primary').textContent).toBe(reason);
    expect(screen.queryByTestId('delivery-bring-target-fld_starter_primary')).toBeNull();
    fireEvent.click(screen.getByTestId('delivery-try-again-fld_starter_primary'));
    expect((await screen.findByTestId('delivery-status-error')).textContent).toContain('The session is busy delivering');
    expect(calls(spy, 'POST /api/sessions/ses_dlv/deliver')).toBe(1);
  });

  it('a conflict shows its files and Bring target into session; a delivery event refreshes the bar', async () => {
    let status = folder({ wait: 'conflict', files: ['src/calc.ts'] });
    const spy = stubDaemon({
      'GET /delivery-status': () => json(status),
      'POST /folders/fld_starter_primary/bring-target': () => json({ outcome: 'conflict', files: ['src/calc.ts'] }),
    });
    render(<Harness initialSessionId="ses_dlv" />);
    fireEvent.click(await screen.findByTestId('delivery-folder-fld_starter_primary'));
    expect(screen.getByTestId('delivery-folder-details-fld_starter_primary').textContent).toContain('src/calc.ts');
    fireEvent.click(screen.getByTestId('delivery-bring-target-fld_starter_primary'));
    expect((await screen.findByTestId('delivery-status-notice')).textContent).toContain('a card to fix them was added');
    expect(calls(spy, 'POST /api/sessions/ses_dlv/folders/fld_starter_primary/bring-target')).toBe(1);

    status = folder(null, ['crd_a']);
    onEvent?.({ seq: 9, stream: 'session', type: 'delivery_finished' });
    await waitFor(() => { expect(screen.getByTestId('delivery-folder-fld_starter_primary').textContent).toContain('1 delivered'); });
  });

  it('under Manual, a target brought in asks to try again instead of claiming a delivery', async () => {
    stubDaemon({
      'GET /delivery-status': () => json(folder({ wait: 'conflict', files: ['src/calc.ts'] })),
      'POST /folders/fld_starter_primary/bring-target': () => json({ outcome: 'merged', commit: 'c0ffee' }),
    });
    render(<Harness initialSessionId="ses_dlv" />);
    fireEvent.click(await screen.findByTestId('delivery-folder-fld_starter_primary'));
    fireEvent.click(screen.getByTestId('delivery-bring-target-fld_starter_primary'));
    expect((await screen.findByTestId('delivery-status-notice')).textContent).toBe('The target is in the session now. Try again to deliver.');
  });

  it('a step waiting for review is worded on the line; a recorded change set reads the status again', async () => {
    let status = folder({ wait: 'review', turn_id: 'trn_build' });
    stubDaemon({ 'GET /delivery-status': () => json(status) });
    render(<Harness initialSessionId="ses_dlv" />);
    const line = await screen.findByTestId('delivery-folder-fld_starter_primary');
    expect(line.textContent).toContain('1 waiting: waits for your review');
    status = folder(null, ['crd_a']);
    onEvent?.({ seq: 3, stream: 'session', type: 'change_set_recorded' });
    // Read again: nothing waits any more, so the row goes and the header's Delivery menu says what was delivered.
    await waitFor(() => { expect(screen.queryByTestId('delivery-status-bar')).toBeNull(); });
    expect(screen.getByTestId('session-delivery-trigger').textContent).toContain('Delivered');
  });

  it('draws no delivery row for a session with nothing waiting, and one while a delivery waits', async () => {
    let status = folder(null, ['crd_a']);
    stubDaemon({ 'GET /delivery-status': () => json(status) });
    render(<Harness initialSessionId="ses_dlv" />);
    await waitFor(() => { expect(useSessionStore.getState().deliveries['ses_dlv']?.folders).toHaveLength(1); });
    expect(screen.queryByTestId('delivery-status-bar')).toBeNull();
    status = folder({ wait: 'due' });
    onEvent?.({ seq: 4, stream: 'session', type: 'card_merged' });
    expect((await screen.findByTestId('delivery-folder-fld_starter_primary')).textContent).toContain('1 waiting: due now');
  });

  it('reads the status one at a time, so an older answer never replaces a newer one', async () => {
    let status = folder({ wait: 'you' });
    const pending: (() => void)[] = [];
    stubDaemon({
      'GET /delivery-status': () => {
        const body = status;
        return new Promise<Response>((resolve) => { pending.push(() => { resolve(json(body)); }); });
      },
    });
    render(<Harness initialSessionId="ses_dlv" />);
    await waitFor(() => { expect(pending).toHaveLength(1); });
    status = folder(null, ['crd_a']);
    onEvent?.({ seq: 1, stream: 'session', type: 'card_merged' });
    onEvent?.({ seq: 2, stream: 'session', type: 'delivery_finished' });
    // Every read waiting is answered newest first, until the status settles on the newest answer.
    await waitFor(() => {
      for (const answer of pending.splice(0).reverse()) answer();
      expect(useSessionStore.getState().deliveries['ses_dlv']?.folders?.[0]?.delivered).toEqual(['crd_a']);
    });
    expect(screen.queryByTestId('delivery-status-bar')).toBeNull();
  });

  it.each([
    ['uncommitted', 'uncommitted changes would be overwritten', ['docs/plan.md'], 'files in the way: docs/plan.md'],
    ['ignored', 'uncommitted changes would be overwritten; Git ignores docs/spec.md, so move them away', ['docs/spec.md', 'a.md', 'b.md', 'c.md'], 'files in the way: docs/spec.md, a.md, b.md and 1 more'],
  ])('a document wait for %s files names their paths on the line', async (_kind, reason, files, shown) => {
    stubDaemon({ 'GET /delivery-status': () => json(folder({ wait: 'refused', reason, files })) });
    render(<Harness initialSessionId="ses_dlv" />);
    const line = await screen.findByTestId('delivery-folder-fld_starter_primary');
    expect(line.textContent).toContain(shown);
    fireEvent.click(line);
    expect(screen.getByTestId('delivery-refused-reason-fld_starter_primary').textContent).toBe(reason);
  });
});

function docsClientOf(
  items: readonly SessionDocumentItem[],
  copy: (sid: SessionId, req: CopySessionDocsRequest) => Promise<CopySessionDocsResponse>,
): GitDeliveryApiClient {
  return {
    getIdentity: () => Promise.reject(new Error('not used')),
    readIdentity: () => Promise.reject(new Error('not used')),
    listSessionDocuments: () => Promise.resolve(items),
    copySessionDocuments: copy,
  };
}

describe('Documents: Copy to project and the repository sync setting', () => {
  afterEach(() => {
    cleanup();
    useSessionStore.getState().reset();
    useProjectStore.getState().reset();
  });

  it('copies the ticked documents to docs/factory/ and re-asks with the exact list the daemon names', async () => {
    useProjectStore.setState({ projects: [makeStarterProject()] });
    useSessionStore.getState().setSessions([makeSession({ id: 'ses_docs', project_id: 'prj_01JCALCULADORA', project_name: 'calculadora' })]);
    const answers: CopySessionDocsResponse[] = [
      { folder_id: 'fld_starter_primary', written_paths: [], existing_paths: ['docs/factory/spec.md'] },
      { folder_id: 'fld_starter_primary', written_paths: [], existing_paths: ['docs/factory/spec.md', 'docs/factory/cards/K-1.md'] },
      { folder_id: 'fld_starter_primary', written_paths: ['docs/factory/spec.md', 'docs/factory/cards/K-1.md'] },
    ];
    const copy = vi.fn<(sid: SessionId, req: CopySessionDocsRequest) => Promise<CopySessionDocsResponse>>()
      .mockImplementation(() => Promise.resolve(answers.shift() ?? { folder_id: 'fld_starter_primary', written_paths: [] }));
    const client = docsClientOf([
      { relative_path: 'spec.md', kind: 'spec', title: 'Spec' },
      { relative_path: 'cards/K-1.md', kind: 'card', title: 'K-1: Login' },
      { relative_path: 'reports/review.md', kind: 'report', title: 'Review report' },
    ], copy);
    render(<Harness initialSessionId="ses_docs" documentsClient={client} />);
    fireEvent.click(screen.getByTestId('session-delivery-trigger'));
    fireEvent.click(screen.getByTestId('session-copy-to-project'));
    const checklist = await screen.findByTestId('copy-to-project-checklist');
    expect(checklist.textContent).toContain('Documents');
    expect(checklist.textContent).toContain('Cards');
    expect(checklist.textContent).toContain('Reports');
    expect(screen.getByTestId<HTMLInputElement>('copy-to-project-subdir-input').value).toBe('docs/factory/');
    fireEvent.click(screen.getByTestId('copy-to-project-item-reports/review.md'));
    fireEvent.click(screen.getByTestId('copy-to-project-confirm'));
    const want = { folder_id: 'fld_starter_primary', relative_paths: ['spec.md', 'cards/K-1.md'], target_subdir: 'docs/factory/' };
    await waitFor(() => expect(copy).toHaveBeenNthCalledWith(1, 'ses_docs', want));
    expect((await screen.findByTestId('copy-to-project-overwrite')).textContent).toContain('docs/factory/spec.md');
    fireEvent.click(screen.getByTestId('copy-to-project-confirm'));
    await waitFor(() => expect(copy).toHaveBeenNthCalledWith(2, 'ses_docs', { ...want, confirm_overwrite: ['docs/factory/spec.md'] }));
    // A file appeared meanwhile: the new list is asked again, never sent unconfirmed.
    await waitFor(() => expect(screen.getByTestId('copy-to-project-overwrite').textContent).toContain('docs/factory/cards/K-1.md'));
    fireEvent.click(screen.getByTestId('copy-to-project-confirm'));
    await waitFor(() => expect(copy).toHaveBeenNthCalledWith(3, 'ses_docs', { ...want, confirm_overwrite: ['docs/factory/spec.md', 'docs/factory/cards/K-1.md'] }));
    await waitFor(() => expect(screen.queryByTestId('copy-to-project-dialog')).toBeNull());
    for (const call of copy.mock.calls) expect(call[1]).not.toHaveProperty('overwrite');
  });

  it('keeps documents out of the repository by default; turning sync on keeps the other settings, and an unsafe path is refused', async () => {
    const project: Project = { ...makeStarterProject(), settings: { delivery_policy: 'Manual', env_names: ['HOME'] } };
    const update = vi.fn<(req: UpdateProjectRequest) => Promise<null>>().mockResolvedValue(null);
    render(<FoldersTab project={project} onUpdateFolders={update} />);
    const toggle = screen.getByTestId<HTMLInputElement>('folders-documents-sync-toggle');
    expect(toggle.checked).toBe(false);
    expect(screen.queryByTestId('folders-documents-path-input')).toBeNull();
    fireEvent.click(toggle);
    await waitFor(() => expect(update).toHaveBeenCalledWith({ settings: { delivery_policy: 'Manual', env_names: ['HOME'], documents_of_record: true } }));
    const path = screen.getByTestId<HTMLInputElement>('folders-documents-path-input');
    expect(path.value).toBe('docs/');
    for (const [bad, why] of [['../outside', '..'], ['/etc/docs', 'Absolute'], ['.git/docs', '.git'], ['notes/.prometheon', '.prometheon']] as const) {
      fireEvent.change(path, { target: { value: bad } });
      fireEvent.blur(path);
      expect(screen.getByTestId('folders-documents-path-error').textContent).toContain(why);
    }
    expect(update).toHaveBeenCalledTimes(1);
    fireEvent.change(path, { target: { value: 'docs/specs' } });
    fireEvent.blur(path);
    await waitFor(() => expect(update).toHaveBeenLastCalledWith({ settings: { delivery_policy: 'Manual', env_names: ['HOME'], documents_of_record: true, documents_folder: 'docs/specs' } }));
  });

  it('an empty conflict list says the folder changed instead of a copy; an empty subfolder is refused; closing waits for the copy', async () => {
    useProjectStore.setState({ projects: [makeStarterProject()] });
    useSessionStore.getState().setSessions([makeSession({ id: 'ses_docs2', project_id: 'prj_01JCALCULADORA', project_name: 'calculadora' })]);
    let answer: (r: CopySessionDocsResponse) => void = () => {};
    const copy = vi.fn<(sid: SessionId, req: CopySessionDocsRequest) => Promise<CopySessionDocsResponse>>()
      .mockResolvedValueOnce({ folder_id: 'fld_starter_primary', written_paths: [], existing_paths: ['docs/factory/spec.md'] })
      .mockImplementationOnce(() => new Promise((resolve) => { answer = resolve; }));
    render(<Harness initialSessionId="ses_docs2" documentsClient={docsClientOf([{ relative_path: 'spec.md', kind: 'spec', title: 'Spec' }], copy)} />);
    fireEvent.click(screen.getByTestId('session-delivery-trigger'));
    fireEvent.click(screen.getByTestId('session-copy-to-project'));
    await screen.findByTestId('copy-to-project-item-spec.md');
    const subdir = screen.getByTestId('copy-to-project-subdir-input');
    fireEvent.change(subdir, { target: { value: ' ' } });
    expect(screen.getByTestId('copy-to-project-subdir-hint').textContent).toContain('.');
    expect(screen.getByTestId<HTMLButtonElement>('copy-to-project-confirm').disabled).toBe(true);
    fireEvent.change(subdir, { target: { value: 'docs/factory/' } });
    fireEvent.click(screen.getByTestId('copy-to-project-confirm'));
    await screen.findByTestId('copy-to-project-overwrite');
    fireEvent.click(screen.getByTestId('copy-to-project-confirm'));
    await waitFor(() => expect(copy).toHaveBeenCalledTimes(2));
    expect(screen.getByTestId<HTMLInputElement>('copy-to-project-item-spec.md').disabled).toBe(true);
    fireEvent.keyDown(document.activeElement ?? document.body, { key: 'Escape' });
    expect(screen.getByTestId('copy-to-project-dialog')).toBeDefined();
    answer({ folder_id: 'fld_starter_primary', written_paths: [], existing_paths: [] });
    expect((await screen.findByTestId('copy-to-project-error')).textContent).toBe('The folder changed; copy again.');
    expect(screen.queryByTestId('copy-to-project-overwrite')).toBeNull();
    expect(screen.queryByTestId('session-delivery-notice')).toBeNull();
  });

  it('a 409 without existing_paths is the daemon error, with its reason', async () => {
    const answers = [
      new Response(JSON.stringify({ status: 409, detail: 'The workspace store is locked by another daemon', fields: [] }), { status: 409 }),
      new Response(JSON.stringify({ folder_id: 'fld', written_paths: [], existing_paths: ['docs/a.md'] }), { status: 409 }),
    ];
    vi.stubGlobal('fetch', vi.fn<typeof fetch>(() => Promise.resolve(answers.shift() ?? new Response('{}'))));
    const client = createGitDeliveryApiClient('http://127.0.0.1:4310');
    const req = { folder_id: 'fld', target_subdir: 'docs/factory/' };
    await expect(client.copySessionDocuments?.('ses_x', req)).rejects.toThrow('The workspace store is locked by another daemon');
    await expect(client.copySessionDocuments?.('ses_x', req)).resolves.toMatchObject({ existing_paths: ['docs/a.md'] });
    vi.unstubAllGlobals();
  });
});

describe('Summary: first version and the cards an ended session left', () => {
  type FetchStub = (input: RequestInfo | URL, init?: RequestInit) => Promise<Response>;
  const json = (body: unknown, status = 200): Response => new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } });
  const start = Date.UTC(2026, 11, 18, 9, 0);
  const cardU = makeCard({ id: 'crd_u', session_id: 'ses_fv', code: 'U-1', column: 'InProgress', commits_count: 0 });
  const cardC = makeCard({ id: 'crd_c', session_id: 'ses_fv', code: 'U-2', column: 'Backlog', commits_count: 2, branch_name: 'prometheon/card-0f0f0f0f-U-2' });
  const cardB = makeCard({ id: 'crd_b', session_id: 'ses_fv', code: 'U-3', column: 'Backlog', commits_count: 0, branch_name: 'prometheon/card-0f0f0f0f-U-3' });
  const base = (over: Partial<Session> = {}): Session => makeSession({
    id: 'ses_fv', status: 'Completed', created_at_utc_ms: start, cards: [cardU, cardC, cardB], ...over,
  });
  const props = { agents: [], flows: [], selectedTurnId: null, visibleViewIds: ['summary', 'timeline'] as const, onSelectTurn: (): void => undefined, onAddTurn: (): void => undefined, onOpenView: (): void => undefined };
  function Live(): ReactElement | null {
    const session = useSessionStore((s) => s.sessions[0]);
    return session === undefined ? null : <SummaryView session={session} {...props} visibleViewIds={[...props.visibleViewIds]} />;
  }
  const urlOf = (input: RequestInfo | URL): string => (typeof input === 'string' ? input : input instanceof URL ? input.toString() : input.url);
  function stub(answer: (url: string, init?: RequestInit) => Response): Mock<FetchStub> {
    const spy = vi.fn<FetchStub>((input, init) => Promise.resolve(answer(urlOf(input), init)));
    vi.stubGlobal('fetch', spy);
    useSessionStore.getState().setClient({ ...createSpec003ApiClient('http://127.0.0.1:4310'), connectSessionEvents: () => () => {} });
    return spy;
  }
  afterEach(() => { cleanup(); vi.unstubAllGlobals(); useSessionStore.getState().reset(); });

  it('opens with the minutes from the stored first-version date, and the Timeline marks it with that date', () => {
    const session = base({ first_version_at_utc_ms: start + 42 * 60_000 });
    render(<SummaryView session={session} {...props} visibleViewIds={['summary']} />);
    expect(screen.getByTestId('summary-first-version').textContent).toBe('First version after 42 minutes');
    cleanup();
    render(<TimelineView session={session} {...props} visibleViewIds={['timeline']} />);
    expect(screen.getByTestId('timeline-first-version').textContent).toBe(`First version · ${formatDateTimeStamp(start + 42 * 60_000)}`);
    cleanup();
    render(<SummaryView session={base()} {...props} visibleViewIds={['summary']} />);
    expect(screen.queryByTestId('summary-first-version')).toBeNull();
  });

  it.each([
    ['Running', false], ['Paused', false], ['Failed', true], ['Completed', true], ['Stopped', true], ['Cancelled', true],
  ] as const)('shows Keep and Delete for unfinished cards only once the session ended (%s)', (status, shown) => {
    render(<SummaryView session={base({ status })} {...props} visibleViewIds={['summary']} />);
    expect(screen.queryByTestId('summary-keep-card-U-2') !== null).toBe(shown);
    expect(screen.queryByTestId('summary-card-menu-U-2') !== null).toBe(shown);
  });

  it('offers Keep only on a Backlog card and Delete only on one no card waits for; any other card says to return it first', () => {
    const waiting = { ...cardB, depends_on_codes: ['U-2'] };
    render(<SummaryView session={base({ cards: [cardU, cardC, waiting] })} {...props} visibleViewIds={['summary']} />);
    expect(['U-1', 'U-2', 'U-3'].map((code) => [
      screen.queryByTestId(`summary-keep-card-${code}`) !== null,
      screen.queryByTestId(`summary-card-menu-${code}`) !== null,
      screen.queryByTestId(`summary-return-first-${code}`)?.textContent ?? null,
    ])).toEqual([
      [false, false, 'To keep its branch or delete it, return it to the Backlog on the Board first.'],
      [true, false, null],
      [true, true, null],
    ]);
    cleanup();
    render(<SummaryView session={base({ cards: [{ ...cardU, keep_unfinished_branch: true }] })} {...props} visibleViewIds={['summary']} />);
    expect(screen.getByTestId('summary-return-first-U-1').textContent).toBe('To delete it, return it to the Backlog on the Board first.');
  });

  it('a follow-up card never started names no branch and offers no Keep: there is nothing to keep', () => {
    const followUp = makeCard({ id: 'crd_f', session_id: 'ses_fv', code: 'C-2', column: 'Backlog', commits_count: 0 });
    render(<SummaryView session={base({ cards: [cardB, followUp] })} {...props} visibleViewIds={['summary']} />);
    expect(screen.getByTestId('summary-unstarted-C-2').textContent).toBe('Not started: no branch yet');
    expect(screen.queryByTestId('summary-keep-card-C-2')).toBeNull();
    expect(screen.getByTestId('summary-card-menu-C-2')).toBeTruthy();
    expect(screen.getByTestId('summary-unfinished-U-3').textContent).toContain('prometheon/card-0f0f0f0f-U-3');
  });

  it('a card that ran in a folder without Git has no branch, yet is not called never started', () => {
    const ran = makeCard({ id: 'crd_n', session_id: 'ses_fv', code: 'N-1', column: 'Backlog', commits_count: 0, total_tokens: 1200 });
    render(<SummaryView session={base({ cards: [cardB, ran] })} {...props} visibleViewIds={['summary']} />);
    expect(screen.queryByTestId('summary-unstarted-N-1')).toBeNull();
    expect(screen.getByTestId('summary-unfinished-N-1').textContent).not.toContain('Not started');
    expect(screen.queryByTestId('summary-keep-card-N-1')).toBeNull();
  });

  it('Keep is saved on the daemon and the card then shows its branch kept', async () => {
    const spy = stub((_url, init) => json(init?.method === 'PATCH' ? base({ cards: [cardU, cardC, { ...cardB, keep_unfinished_branch: true }] }) : []));
    useSessionStore.getState().setSessions([base()]);
    render(<Live />);
    fireEvent.click(screen.getByTestId('summary-keep-card-U-3'));
    expect(await screen.findByTestId('summary-kept-U-3')).toBeTruthy();
    const patch = spy.mock.calls.find(([, init]) => init?.method === 'PATCH');
    expect(patch === undefined ? '' : urlOf(patch[0])).toContain('/api/sessions/ses_fv/cards/crd_b');
    expect(JSON.parse(typeof patch?.[1]?.body === 'string' ? patch[1].body : '{}')).toEqual({ keep_unfinished_branch: true });
  });

  it('asks before deleting a card with commits and confirms the loss only after the user agrees', async () => {
    const spy = stub((url) => json(url.includes('confirm_delete_commits=true') ? base({ cards: [cardU, cardB] }) : []));
    useSessionStore.getState().setSessions([base()]);
    render(<Live />);
    fireEvent.click(screen.getByTestId('summary-card-menu-U-2'));
    fireEvent.click(screen.getByTestId('summary-delete-card-U-2'));
    expect(screen.getByTestId('summary-delete-card-dialog').textContent).toContain('Its 2 commits will be lost');
    expect(spy.mock.calls.some(([, init]) => init?.method === 'DELETE')).toBe(false);
    fireEvent.click(screen.getByTestId('summary-delete-card-confirm'));
    await waitFor(() => { expect(screen.queryByTestId('summary-unfinished-U-2')).toBeNull(); });
    const deletes = spy.mock.calls.filter(([, init]) => init?.method === 'DELETE').map(([input]) => urlOf(input));
    expect(deletes).toEqual(['http://127.0.0.1:4310/api/sessions/ses_fv/cards/crd_c?confirm_delete_commits=true']);
  });

  it.each([
    ['card_running', 'The card is still running. Stop it first, then delete it.'],
    ['card_branch_moved', 'The card branch changed since it was read. Reload the session and try again.'],
  ])('a refusal (%s) becomes one plain sentence and the list stays', async (code, sentence) => {
    stub(() => json({ status: 409, detail: 'refused', fields: [{ field: 'card_id', code, message: 'refused' }] }, 409));
    useSessionStore.getState().setSessions([base()]);
    render(<Live />);
    fireEvent.click(screen.getByTestId('summary-card-menu-U-3'));
    fireEvent.click(screen.getByTestId('summary-delete-card-U-3'));
    expect((await screen.findByTestId('summary-unfinished-error')).textContent).toBe(sentence);
    expect(screen.getByTestId('summary-unfinished-U-3')).toBeTruthy();
  });

  it('uncommitted work found by the daemon asks the same question before deleting', async () => {
    stub(() => json({ status: 409, detail: 'refused', fields: [{ field: 'card_id', code: 'uncommitted_changes_would_be_lost', message: 'refused' }] }, 409));
    useSessionStore.getState().setSessions([base()]);
    render(<Live />);
    fireEvent.click(screen.getByTestId('summary-card-menu-U-3'));
    fireEvent.click(screen.getByTestId('summary-delete-card-U-3'));
    expect((await screen.findByTestId('summary-delete-card-dialog')).textContent).toContain('uncommitted changes will be lost');
  });
});

describe('Take back a delivery and send its cards back to the Backlog', () => {
  type FetchStub = (input: RequestInfo | URL, init?: RequestInit) => Promise<Response>;
  const json = (body: unknown, status = 200): Response => new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } });
  const urlOf = (input: RequestInfo | URL): string => (typeof input === 'string' ? input : input instanceof URL ? input.toString() : input.url);
  const taken = (id: string, code: string, title: string, mark: string | null): ReturnType<typeof makeCard> =>
    makeCard({ id, session_id: 'ses_tb', code, title, column: 'Done', ...(mark === null ? {} : { taken_back_delivery_id: mark }) });
  const session = makeSession({
    id: 'ses_tb', project_id: 'prj_01JCALCULADORA', project_name: 'calculadora',
    cards: [taken('crd_a', 'K-1', 'Add the plot', 'dlv_1'), taken('crd_b', 'K-2', 'Zoom the plot', 'dlv_1'), taken('crd_c', 'K-3', 'Keep the keypad', null)],
  });
  const record = { delivery_id: 'dlv_1', repo: '/r', target_branch: 'main', previous_head: 'a1', delivered_head: 'b2', delivered_at_utc_ms: 1_765_000_000_000, folder_id: 'fld_starter_primary', cards: ['crd_a'] };
  const preview = (blocked?: unknown): unknown => ({
    delivery_id: 'dlv_1', commits: ['1234567890abc', 'fedcba9876543'], files: [{ path: 'src/plot.ts', status: 'modified', insertions: 12, deletions: 3 }], cards: ['crd_a'], ...(blocked === undefined ? {} : { blocked }),
  });
  const refusal = (code: string, detail: string): Response => json({ status: 409, detail, fields: [{ field: 'delivery_id', code, message: detail }] }, 409);

  function stubDaemon(answers: Record<string, () => Response>): Mock<FetchStub> {
    const spy = vi.fn<FetchStub>((input, init) => {
      const url = urlOf(input);
      const key = Object.keys(answers).find((k) => k.startsWith(`${init?.method ?? 'GET'} `) && url.endsWith(k.split(' ')[1] ?? ''));
      return Promise.resolve(key === undefined ? json(url.endsWith('/delivery-status') ? [] : session) : (answers[key] ?? (() => json(null)))());
    });
    vi.stubGlobal('fetch', spy);
    useSessionStore.getState().setClient({ ...createSpec003ApiClient('http://127.0.0.1:4310'), connectSessionEvents: () => () => {} });
    useSessionStore.getState().setTakeBackClient(createTakeBackApiClient('http://127.0.0.1:4310'));
    return spy;
  }
  const posts = (spy: Mock<FetchStub>, suffix: string): number =>
    spy.mock.calls.filter(([input, init]) => init?.method === 'POST' && urlOf(input).endsWith(suffix)).length;
  const openPreview = async (): Promise<void> => {
    fireEvent.click(screen.getByTestId('session-delivery-trigger'));
    fireEvent.click(screen.getByTestId('session-take-back-delivery'));
    fireEvent.click(await screen.findByTestId('take-back-choose-dlv_1'));
  };

  beforeEach(() => {
    useSessionStore.getState().reset();
    useSessionStore.getState().setSessions([session]);
    useProjectStore.setState({ projects: [{ ...makeStarterProject(), settings: { documents_of_record: true } }] });
  });
  afterEach(() => { cleanup(); vi.unstubAllGlobals(); useSessionStore.getState().reset(); useProjectStore.getState().reset(); });

  it('asks the preview only once a delivery is picked, shows what goes away, and confirming takes it back and reads the session again', async () => {
    const spy = stubDaemon({ 'GET /deliveries': () => json([record]), 'POST /take-back/preview': () => json(preview()), 'POST /take-back': () => json({ ...record, taken_back: { revert_commit: 'c3', taken_back_at_utc_ms: 1 } }) });
    render(<Harness initialSessionId="ses_tb" />);
    fireEvent.click(screen.getByTestId('session-delivery-trigger'));
    fireEvent.click(screen.getByTestId('session-take-back-delivery'));
    await screen.findByTestId('take-back-choose-dlv_1');
    expect(posts(spy, '/take-back/preview')).toBe(0);
    fireEvent.click(screen.getByTestId('take-back-choose-dlv_1'));
    const shown = (await screen.findByTestId('take-back-preview')).textContent;
    for (const part of ['1234567', 'fedcba9', 'src/plot.ts', '+12', '−3', 'Add the plot']) expect(shown).toContain(part);
    expect(screen.getByTestId('take-back-documents-note')).toBeTruthy();
    fireEvent.click(screen.getByTestId('take-back-confirm'));
    await waitFor(() => { expect(screen.queryByTestId('take-back-dialog')).toBeNull(); });
    expect(posts(spy, '/api/sessions/ses_tb/deliveries/dlv_1/take-back')).toBe(1);
    expect(posts(spy, '/take-back/preview')).toBe(1);
    expect(spy.mock.calls.some(([input, init]) => (init?.method ?? 'GET') === 'GET' && urlOf(input).endsWith('/api/sessions/ses_tb'))).toBe(true);
  });

  it.each([
    [{ outcome: 'refused', reason: "The target's checkout has uncommitted changes", files: ['src/app.ts'] }, ["The target's checkout has uncommitted changes", 'src/app.ts']],
    [{ outcome: 'conflict', files: ['src/calc.ts'] }, ['Later commits change the same lines', 'src/calc.ts']],
    [{ outcome: 'already_taken_back', revert_commit: 'abcdef0123' }, ['already taken back by commit abcdef0']],
  ])('a blocked preview (%o) shows why and offers no confirm', async (blocked, parts) => {
    stubDaemon({ 'GET /deliveries': () => json([record]), 'POST /take-back/preview': () => json(preview(blocked)) });
    render(<Harness initialSessionId="ses_tb" />);
    await openPreview();
    const banner = (await screen.findByTestId('take-back-blocked')).textContent;
    for (const part of parts) expect(banner).toContain(part);
    expect(screen.queryByTestId('take-back-confirm')).toBeNull();
  });

  it.each([
    [refusal('session_busy', 'A step of the session is running'), 'A step of the session is running. Take it back once it has finished.'],
    [refusal('later_commits_conflict', 'Later commits change the same lines: src/a.ts'), 'Later commits change the same lines, so this delivery cannot be taken back cleanly.'],
    [json({ status: 409, detail: 'The daemon says no' }, 409), 'The daemon says no'],
  ])('a refused take-back becomes one sentence and the dialog stays open (%#)', async (answer, sentence) => {
    stubDaemon({ 'GET /deliveries': () => json([record]), 'POST /take-back/preview': () => json(preview()), 'POST /take-back': () => answer });
    render(<Harness initialSessionId="ses_tb" />);
    await openPreview();
    fireEvent.click(await screen.findByTestId('take-back-confirm'));
    expect((await screen.findByTestId('take-back-error')).textContent).toContain(sentence);
    expect(screen.getByTestId('take-back-dialog')).toBeTruthy();
  });

  it('the board marks taken-back Done cards, filters to them, and sends one or all back to the Backlog', async () => {
    const backlog = (ids: readonly string[]): Session => ({ ...session, cards: session.cards.map((c) => (ids.includes(c.id) ? { ...c, column: 'Backlog' as const, taken_back_delivery_id: null } : c)) });
    let answer: () => Response = () => json(backlog(['crd_a']));
    const spy = stubDaemon({ 'POST /cards/requeue-taken-back': () => answer() });
    function Live(): ReactElement | null {
      const live = useSessionStore((s) => s.sessions[0]);
      return live === undefined ? null : <BoardView session={live} agents={[]} flows={[]} selectedTurnId={null} visibleViewIds={['board']} onSelectTurn={() => undefined} onOpenView={() => undefined} onAddTurn={() => undefined} />;
    }
    render(<Live />);
    expect(screen.getAllByTestId('board-col-Done')).toHaveLength(1);
    expect(screen.getByTestId('session-view-board').querySelectorAll('[data-part="board-column"]')).toHaveLength(6);
    expect(screen.getByTestId('board-card-taken-back-K-1')).toBeTruthy();
    expect(screen.queryByTestId('board-card-taken-back-K-3')).toBeNull();
    // Taken back is a State value of the filter menu (W8-BOARD §5.2).
    fireEvent.click(screen.getByTestId('board-filter-button'));
    fireEvent.click(screen.getByTestId('board-filter-prop-state'));
    fireEvent.click(screen.getByTestId('board-filter-taken-back'));
    expect(screen.queryByTestId('board-card-K-3')).toBeNull();
    expect(screen.getByTestId('board-card-K-2')).toBeTruthy();
    fireEvent.click(screen.getByTestId('board-filter-clear'));
    expect(screen.getByTestId('board-card-K-3')).toBeTruthy();

    fireEvent.click(screen.getByTestId('board-backlog-K-1'));
    await waitFor(() => { expect(screen.queryByTestId('board-card-taken-back-K-1')).toBeNull(); });
    const bodies = spy.mock.calls.filter(([, init]) => init?.method === 'POST').map(([, init]) => JSON.parse(typeof init?.body === 'string' ? init.body : 'null'));
    expect(bodies).toEqual([{ card_ids: ['crd_a'] }]);
    // One card left taken back: the Done menu offers no "all".
    fireEvent.click(screen.getByTestId('board-col-menu-Done'));
    expect(screen.queryByTestId('board-backlog-all')).toBeNull();
    fireEvent.keyDown(document.activeElement ?? document.body, { key: 'Escape' });

    answer = () => refusal('card_has_commits', "Card K-2's branch holds 1 commit(s) not in the session");
    fireEvent.click(screen.getByTestId('board-backlog-K-2'));
    expect((await screen.findByTestId('board-backlog-error-crd_b')).textContent).toContain('The card branch has commits that are not in the session.');

    cleanup();
    useSessionStore.getState().setSessions([session]);
    answer = () => json(backlog(['crd_a', 'crd_b']));
    render(<Live />);
    fireEvent.click(screen.getByTestId('board-col-menu-Done'));
    fireEvent.click(screen.getByTestId('board-backlog-all'));
    await waitFor(() => { expect(screen.queryByTestId('board-card-taken-back-K-1')).toBeNull(); });
    expect(screen.queryByTestId('board-card-taken-back-K-2')).toBeNull();
    const last = spy.mock.calls.filter(([, init]) => init?.method === 'POST').at(-1);
    expect(JSON.parse(typeof last?.[1]?.body === 'string' ? last[1].body : 'null')).toEqual({});

    // EPC009-FIX: a tidied-away session branch is said in one sentence; a session that ended
    // any way but Completed offers no Back to Backlog at all.
    cleanup();
    useSessionStore.getState().setSessions([session]);
    answer = () => refusal('session_branch_gone', 'The session branch prometheon/session-1 was tidied away');
    render(<Live />);
    fireEvent.click(screen.getByTestId('board-backlog-K-1'));
    expect((await screen.findByTestId('board-backlog-error-crd_a')).textContent).toContain('The session branch was tidied away.');
    cleanup();
    useSessionStore.getState().setSessions([{ ...session, status: 'Stopped' }]);
    render(<Live />);
    expect(screen.getByTestId('board-card-taken-back-K-1')).toBeTruthy();
    expect(screen.queryByTestId('board-backlog-K-1')).toBeNull();
    fireEvent.click(screen.getByTestId('board-col-menu-Done'));
    expect(screen.queryByTestId('board-backlog-all')).toBeNull();
  });
});

describe('Card diff: the drawer, the full page and the remembered width', () => {
  type FetchStub = (input: RequestInfo | URL, init?: RequestInit) => Promise<Response>;
  const FORBIDDEN = /#[0-9a-f]{3,8}\b|\b(bg|text|border)-(zinc|slate|gray|neutral)-\d|\bbg-(black|white)\b|\bdark:|transition-all/i;
  const json = (body: unknown, status = 200): Response => new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } });
  const refusal = (status: number, code: string | null, detail: string): Response => json({ status, detail, fields: code === null ? [] : [{ field: 'commit', code, message: detail }] }, status);
  const diffOf = (head: string, extra: readonly unknown[] = []): unknown => ({
    base_sha: 'base1', head_sha: head, since_last_review: false, from_saved_artifact: false,
    summary: { files: [{ path: 'src/a.ts', status: 'modified', insertions: 1, deletions: 1 }], insertions: 1, deletions: 1 },
    files: [{
      path: 'src/a.ts', old_path: null, status: 'modified', insertions: 1, deletions: 1, is_binary: false, is_image: false, is_large_or_generated: false, patch_hash: 'hash1', viewed: false,
      hunks: [{ old_start: 3, old_lines: 1, new_start: 3, new_lines: 1, header: '@@ -3,1 +3,1 @@', lines: [{ kind: 'removed', text: 'old', old_line: 3, new_line: null }, { kind: 'added', text: 'new', old_line: null, new_line: 3 }] }],
    }, ...extra],
  });
  const folderOf = (id: string, label: string): LinkedFolder => ({ id, path: `/repo/${id}`, label, is_primary_output: false, access: 'ReadWrite', is_writable_on_disk: true, description: label, is_git_repo: true, link_status: 'Ready' });
  const sessionWith = (bindings: readonly string[]): Session => makeSession({
    id: 'ses_diff', project_id: 'prj_01JCALCULADORA', project_name: 'calculadora',
    folder_bindings: bindings.map((folder_id) => ({ folder_id, target_branch: 'main', session_branch: null })),
    cards: [
      makeCard({ id: 'crd_a', session_id: 'ses_diff', code: 'K-1', column: 'HumanReview', branch_name: 'prometheon/session-1/K-1', qa_not_passed_flag: true }),
      makeCard({ id: 'crd_b', session_id: 'ses_diff', code: 'K-2', column: 'InProgress', branch_name: null }),
      makeCard({ id: 'crd_c', session_id: 'ses_diff', code: 'K-3', column: 'Done', branch_name: 'prometheon/session-1/K-3' }),
    ],
  });
  const urlOf = (input: RequestInfo | URL): string => (typeof input === 'string' ? input : input instanceof URL ? input.toString() : input.url);

  /** Answers `METHOD tail` (the path after `/cards/crd_a/`) in turn; anything else is an empty list. */
  function stubDaemon(answers: Record<string, (() => Response | Promise<Response>)[]>): Mock<FetchStub> {
    const spy = vi.fn<FetchStub>((input, init) => {
      const url = new URL(urlOf(input));
      const key = `${init?.method ?? 'GET'} ${url.pathname.split('/cards/crd_a/')[1] ?? ''}`;
      const next = answers[key]?.shift();
      return Promise.resolve(next === undefined ? json([]) : next());
    });
    vi.stubGlobal('fetch', spy);
    useSessionStore.getState().setClient({ ...createSpec003ApiClient('http://127.0.0.1:4310'), connectSessionEvents: () => () => {} });
    return spy;
  }
  const sent = (spy: Mock<FetchStub>, what: string): string[] => spy.mock.calls.map(([input, init]) => `${init?.method ?? 'GET'} ${urlOf(input)}`).filter((c) => c.includes(what));
  async function openDiff(): Promise<void> {
    fireEvent.click(await screen.findByTestId('board-card-menu-K-1'));
    fireEvent.click(screen.getByTestId('board-view-changes-K-1'));
    await screen.findByLabelText('Viewed src/a.ts');
  }

  beforeEach(() => {
    localStorage.clear();
    useSessionStore.getState().reset();
    useProjectStore.setState({ projects: [{ ...makeStarterProject(), linked_folders: [folderOf('fld_api', 'API Repo'), folderOf('fld_web', 'Web Repo')] }] });
  });
  afterEach(() => {
    cleanup();
    vi.unstubAllGlobals();
    useSessionStore.getState().reset();
    useProjectStore.getState().reset();
  });

  it('remembers a keyed drawer width across a remount, clamps it to the window, ignores junk, and stores nothing without a key', () => {
    const shell = (storageKey?: string): ReactElement => <DrawerShell title="T" onClose={() => undefined} defaultWidth={720} minWidth={480} maxWidth={960} {...(storageKey === undefined ? {} : { storageKey })}>x</DrawerShell>;
    const width = (): string => screen.getByLabelText('T').style.width;
    const drag = (dx: number): void => {
      fireEvent.mouseDown(screen.getByTestId('drawer-resize-handle'), { clientX: 1000 });
      fireEvent.mouseMove(window, { clientX: 1000 - dx });
      fireEvent.mouseUp(window);
    };
    const first = render(shell('k'));
    drag(100);
    expect(width()).toBe('820px');
    first.unmount();
    render(shell('k'));
    expect(width()).toBe('820px');
    cleanup();
    localStorage.setItem('k', '99999');
    render(shell('k'));
    expect(width()).toBe('960px');
    cleanup();
    window.innerWidth = 1000;
    render(shell('k'));
    expect(width()).toBe('760px');
    window.innerWidth = 1440;
    cleanup();
    localStorage.setItem('k', 'wide');
    render(shell('k'));
    expect(width()).toBe('720px');
    cleanup();
    localStorage.clear();
    render(shell());
    drag(100);
    expect(width()).toBe('820px');
    expect(localStorage.length).toBe(0);
  });

  it('View changes opens the drawer with the diff; Expand shows the page and Collapse (or Escape) returns to the drawer', async () => {
    const spy = stubDaemon({ 'GET diff': [() => json(diffOf('head1'))] });
    useSessionStore.getState().setSessions([sessionWith(['fld_api'])]);
    render(<Harness initialSessionId="ses_diff" initialTab="board" />);
    fireEvent.click(await screen.findByTestId('board-card-menu-K-2'));
    expect(screen.queryByTestId('board-view-changes-K-2')).toBeNull();
    fireEvent.keyDown(document.activeElement ?? document.body, { key: 'Escape' });
    // A Done card's branch is merged: without a recorded merged diff there is nothing to show.
    fireEvent.click(screen.getByTestId('board-card-menu-K-3'));
    expect(screen.queryByTestId('board-view-changes-K-3')).toBeNull();
    fireEvent.keyDown(document.activeElement ?? document.body, { key: 'Escape' });
    await openDiff();
    expect(screen.getByTestId('card-diff-drawer')).toBeTruthy();
    expect(screen.getByTestId('card-diff-verdict').textContent).toBe('QA not passed');
    expect(screen.queryByTestId('card-diff-folder')).toBeNull();
    expect(sent(spy, '/diff')).toEqual(['GET http://127.0.0.1:4310/api/sessions/ses_diff/cards/crd_a/diff']);

    // What is typed in the review stays when it switches between the overlay and the page.
    fireEvent.change(screen.getByLabelText('Filter files'), { target: { value: 'a.ts' } });
    fireEvent.click(screen.getByTestId('card-diff-expand'));
    expect(await screen.findByTestId('card-diff-page')).toBeTruthy();
    expect(screen.queryByTestId('card-diff-drawer')).toBeNull();
    expect(screen.getByLabelText<HTMLInputElement>('Filter files').value).toBe('a.ts');
    expect(screen.queryByTestId('session-view-board')).toBeNull();
    expect(screen.getByTestId('session-menu-tabs').querySelectorAll('button')).toHaveLength(9);
    fireEvent.click(screen.getByTestId('card-diff-collapse'));
    expect(await screen.findByTestId('card-diff-drawer')).toBeTruthy();
    expect(screen.getByTestId('session-view-board')).toBeTruthy();
    expect(screen.getByLabelText<HTMLInputElement>('Filter files').value).toBe('a.ts');
    fireEvent.change(screen.getByLabelText('Filter files'), { target: { value: '' } });
    fireEvent.click(screen.getByTestId('card-diff-expand'));
    await screen.findByTestId('card-diff-page');
    // Escape leaves an open dialog and a text field alone.
    const dialog = document.createElement('div');
    dialog.setAttribute('role', 'dialog');
    document.body.append(dialog);
    fireEvent.keyDown(window, { key: 'Escape' });
    dialog.remove();
    fireEvent.keyDown(await screen.findByLabelText('Filter files'), { key: 'Escape' });
    expect(screen.getByTestId('card-diff-page')).toBeTruthy();
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(await screen.findByTestId('card-diff-drawer')).toBeTruthy();
    // The diff was read once: switching between the drawer and the page keeps it.
    expect(sent(spy, '/diff')).toHaveLength(1);
    const classes = Array.from(document.querySelectorAll('[class]')).flatMap((el) => (el.getAttribute('class') ?? '').split(/\s+/));
    expect(classes.filter((c) => FORBIDDEN.test(c))).toEqual([]);
  });

  it('a diff_changed loads the diff again once per successful read, two in a row show the sentence, and a refusal of the diff shows its sentence', async () => {
    const changed = (): Response => refusal(409, 'diff_changed', "The card's diff changed since it was loaded; load it again.");
    const held = new Promise<Response>(() => undefined);
    const spy = stubDaemon({
      'GET diff': [() => json(diffOf('head1')), () => json(diffOf('head2')), () => json(diffOf('head3')), () => held],
      'POST diff/lines': [changed, changed, changed],
      'PUT viewed-files': [changed],
    });
    useSessionStore.getState().setSessions([sessionWith(['fld_api'])]);
    render(<Harness initialSessionId="ses_diff" initialTab="board" />);
    await openDiff();
    const reads = (): string[] => sent(spy, '/diff').filter((c) => !c.includes('/diff/lines'));
    const more = (): HTMLElement => screen.getByRole('button', { name: /^Show more lines 1 to 2 of src\/a\.ts/ });
    for (const [n, head] of [[2, 'head1'], [3, 'head2']] as const) {
      fireEvent.click(more());
      // The new diff is on screen once the viewer's line for the old one is gone; the page adds no second line.
      await waitFor(() => { expect(reads()).toHaveLength(n); expect(screen.queryByText('Could not load these lines.')).toBeNull(); });
      expect(sent(spy, '/diff/lines')[n - 2]).toContain(`path=src%2Fa.ts&commit=${head}&start=1&count=2`);
      expect(screen.queryByTestId('card-diff-notice')).toBeNull();
    }
    fireEvent.click(more());
    await waitFor(() => { expect(reads()).toHaveLength(4); });
    fireEvent.click(screen.getByLabelText('Viewed src/a.ts'));
    expect((await screen.findByTestId('card-diff-notice')).textContent).toContain("The card's diff changed");
    expect(reads()).toHaveLength(4);

    cleanup();
    useSessionStore.getState().closeCardDiff();
    stubDaemon({ 'GET diff': [() => refusal(409, 'no_session_branch', 'No step has worked in this folder yet, so it has no session branch.')] });
    render(<Harness initialSessionId="ses_diff" initialTab="board" />);
    fireEvent.click(await screen.findByTestId('board-card-menu-K-1'));
    fireEvent.click(screen.getByTestId('board-view-changes-K-1'));
    expect((await screen.findByTestId('card-diff-notice')).textContent).toBe('No step has worked in this folder yet, so it has no session branch.');
  });

  it('a viewed mark sends the PUT and is put back when it fails; the folder switch shows only with two folders', async () => {
    const spy = stubDaemon({
      'GET diff': [() => json(diffOf('head1')), () => json(diffOf('head1'))],
      'PUT viewed-files': [() => new Response(null, { status: 204 }), () => refusal(404, null, "Card 'crd_a' not found")],
      'POST diff/lines': [() => refusal(409, 'diff_unavailable', 'Git refused to show it.')],
    });
    useSessionStore.getState().setSessions([sessionWith(['fld_api', 'fld_web'])]);
    render(<Harness initialSessionId="ses_diff" initialTab="board" />);
    await openDiff();
    // A refused window of lines is said once, by the viewer.
    fireEvent.click(screen.getByRole('button', { name: /^Show more lines 1 to 2/ }));
    expect(await screen.findByText('Could not load these lines.')).toBeTruthy();
    expect(screen.queryByTestId('card-diff-notice')).toBeNull();
    const box = (): HTMLInputElement => { const el = screen.getByLabelText('Viewed src/a.ts'); if (!(el instanceof HTMLInputElement)) throw new Error('not a checkbox'); return el; };
    fireEvent.click(box());
    await waitFor(() => { expect(sent(spy, 'PUT')).toHaveLength(1); });
    expect(box().checked).toBe(true);
    const body = spy.mock.calls.find(([, init]) => init?.method === 'PUT')?.[1]?.body;
    expect(JSON.parse(typeof body === 'string' ? body : 'null')).toEqual({ files: [{ path: 'src/a.ts', patch_hash: 'hash1', viewed: true }] });
    fireEvent.click(box());
    expect((await screen.findByTestId('card-diff-notice')).textContent).toBe("Card 'crd_a' not found");
    expect(box().checked).toBe(true);
    // A mark is updated in place: the diff is not read again for it.
    expect(sent(spy, '/diff').filter((c) => !c.includes('/diff/lines'))).toHaveLength(1);

    const folder = screen.getByTestId('card-diff-folder');
    expect(folder.textContent).toBe('API RepoWeb Repo');
    fireEvent.change(folder, { target: { value: 'fld_web' } });
    await screen.findByLabelText('Viewed src/a.ts');
    expect(sent(spy, 'GET').filter((c) => c.includes('/diff?'))).toEqual(['GET http://127.0.0.1:4310/api/sessions/ses_diff/cards/crd_a/diff?folder=fld_web']);
  });

  it('Load diff fetches a large or generated file with the head on screen and shows it in place; a refusal shows the daemon sentence once', async () => {
    const large = (path: string, hunks: unknown = null): unknown => ({
      path, old_path: null, status: 'added', insertions: 1500, deletions: 0, is_binary: false, is_image: false, is_large_or_generated: true, patch_hash: `h-${path}`, viewed: false, hunks,
    });
    const loaded = [{ old_start: 0, old_lines: 0, new_start: 1, new_lines: 1, header: '@@ -0,0 +1 @@', lines: [{ kind: 'added', text: 'generated line', old_line: null, new_line: 1 }] }];
    const tooLarge = "This file's changes are too large to show here.";
    const spy = stubDaemon({
      'GET diff': [() => json(diffOf('head1', [large('gen/b.ts'), large('gen/c.ts')]))],
      // One file with its hunks is read from Git, by a POST (CHANGES-06).
      'POST diff': [() => json(diffOf('head1', [large('gen/b.ts', loaded)])), () => refusal(409, 'diff_unavailable', tooLarge)],
    });
    useSessionStore.getState().setSessions([sessionWith(['fld_api'])]);
    render(<Harness initialSessionId="ses_diff" initialTab="board" />);
    await openDiff();
    const region = (path: string): ReturnType<typeof within> => within(screen.getByRole('region', { name: path }));
    fireEvent.click(region('gen/b.ts').getByRole('button', { name: 'Load diff' }));
    // The file's hunks replace the button in place (its lines draw once scrolled near).
    expect(await region('gen/b.ts').findByText('@@ -0,0 +1 @@')).toBeTruthy();
    expect(region('gen/b.ts').queryByRole('button', { name: 'Load diff' })).toBeNull();
    expect(sent(spy, 'path=')).toEqual(['POST http://127.0.0.1:4310/api/sessions/ses_diff/cards/crd_a/diff?path=gen%2Fb.ts&commit=head1']);
    expect(screen.queryByTestId('card-diff-notice')).toBeNull();
    fireEvent.click(region('gen/c.ts').getByRole('button', { name: 'Load diff' }));
    expect((await screen.findByTestId('card-diff-notice')).textContent).toBe(tooLarge);
    expect(screen.getAllByText(tooLarge)).toHaveLength(1);
    // A refusal other than diff_changed does not read the whole diff again.
    expect(sent(spy, '/diff').filter((c) => !c.includes('path='))).toHaveLength(1);
  });

  it('closes the open diff when the workspace shows another session', async () => {
    stubDaemon({ 'GET diff': [() => json(diffOf('head1'))] });
    useSessionStore.getState().setSessions([sessionWith(['fld_api']), makeSession({ id: 'ses_other', project_id: 'prj_01JCALCULADORA', project_name: 'calculadora' })]);
    const view = render(<Harness initialSessionId="ses_diff" initialTab="board" />);
    await openDiff();
    view.rerender(<Harness initialSessionId="ses_other" initialTab="board" />);
    expect(useSessionStore.getState().cardDiff).toBeNull();
    view.rerender(<Harness initialSessionId="ses_diff" initialTab="board" />);
    expect(screen.queryByTestId('card-diff-drawer')).toBeNull();
  });

  it('under StrictMode keeps the card panel "Look" opened just before the session, and closes it once the session is left', async () => {
    // StrictMode reads the diff twice.
    stubDaemon({ 'GET diff': [() => json(diffOf('head1')), () => json(diffOf('head1'))] });
    useSessionStore.getState().setSessions([sessionWith(['fld_api'])]);
    // Home's "Look" on a blocked card opens its panel, then the session (the dev server runs under StrictMode).
    useSessionStore.getState().openCardDiff('ses_diff', 'crd_a');
    const view = render(<StrictMode><Harness initialSessionId="ses_diff" initialTab="board" /></StrictMode>);
    expect(await screen.findByLabelText('Viewed src/a.ts')).toBeTruthy();
    await act(async () => { await Promise.resolve(); });
    expect(useSessionStore.getState().cardDiff).toEqual({ sessionId: 'ses_diff', cardId: 'crd_a', expanded: false });
    expect(screen.getByTestId('card-diff-drawer')).toBeTruthy();
    view.unmount();
    await waitFor(() => { expect(useSessionStore.getState().cardDiff).toBeNull(); });
  });
});

describe('BOARD-06: held Backlog card return, two-step commit delete, and 422 refusals', () => {
  type FetchStub = (input: RequestInfo | URL, init?: RequestInit) => Promise<Response>;
  const S = 'ses_b06';
  const json = (body: unknown, status = 200): Response => new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } });
  const urlOf = (input: RequestInfo | URL): string => (typeof input === 'string' ? input : input instanceof URL ? input.toString() : input.url);
  const sessionOf = (cards: readonly ReturnType<typeof makeCard>[]): Session =>
    makeSession({ id: S, project_id: 'prj_01JCALCULADORA', project_name: 'calculadora', status: 'Running', cards: [...cards] });
  const inputValue = (el: HTMLElement): string => {
    if (el instanceof HTMLInputElement || el instanceof HTMLTextAreaElement) return el.value;
    throw new Error('expected input or textarea');
  };
  function LiveBoard(): ReactElement | null {
    const live = useSessionStore((state) => state.sessions.find((s) => s.id === S));
    return live === undefined ? null : (
      <BoardView session={live} agents={[]} flows={[]} selectedTurnId={null} visibleViewIds={['board']} onSelectTurn={() => undefined} onOpenView={() => undefined} onAddTurn={() => undefined} />
    );
  }
  function stubDaemon(handler: FetchStub): Mock<FetchStub> {
    const spy = vi.fn<FetchStub>(handler);
    vi.stubGlobal('fetch', spy);
    useSessionStore.getState().setClient({ ...createSpec003ApiClient('http://127.0.0.1:4310'), connectSessionEvents: () => () => {} });
    return spy;
  }

  beforeEach(() => { useSessionStore.getState().reset(); useProjectStore.setState({ projects: [makeStarterProject()] }); });
  afterEach(() => { cleanup(); vi.unstubAllGlobals(); useSessionStore.getState().reset(); useProjectStore.getState().reset(); });

  it('keeps chosen_for_round in the parser, shows only Take out of this round while held, and restores Edit and Delete once returned', async () => {
    const heldCard = makeCard({ id: 'crd_a', session_id: S, code: 'K-1', column: 'Backlog', chosen_for_round: true });
    const freeCard = makeCard({ id: 'crd_b', session_id: S, code: 'K-2', column: 'Backlog' });
    const releasedCard = makeCard({ id: 'crd_a', session_id: S, code: 'K-1', column: 'Backlog' });
    let returnCalls = 0;
    const spy = stubDaemon((input, init) => {
      const url = urlOf(input);
      const method = init?.method ?? 'GET';
      if (method === 'GET' && url.endsWith(`/api/sessions/${S}`)) return Promise.resolve(json(sessionOf([heldCard, freeCard])));
      if (method === 'POST' && url.endsWith(`/api/sessions/${S}/cards/crd_a/return`)) {
        returnCalls += 1;
        return Promise.resolve(returnCalls === 1
          ? json({ status: 422, detail: 'Validation failed', fields: [{ field: 'comment', code: 'too_long', message: 'Text must be at most 4000 characters' }] }, 422)
          : json(sessionOf([releasedCard, freeCard])));
      }
      return Promise.resolve(json([]));
    });

    const client = useSessionStore.getState().client;
    if (client === null) throw new Error('expected client');
    const fetched = await client.getSession(S);
    expect(fetched.cards[0]?.chosen_for_round).toBe(true);
    expect(fetched.cards[1] !== undefined && 'chosen_for_round' in fetched.cards[1]).toBe(false);

    useSessionStore.getState().setSessions([fetched]);
    render(<LiveBoard />);

    fireEvent.click(screen.getByTestId('board-card-menu-K-1'));
    // Besides Open and the copy, the one thing a held card offers is taking it out of the round.
    expect(screen.getAllByRole('menuitem').map((el) => el.firstElementChild?.textContent)).toEqual(['Open card', 'Copy card key', 'Take out of this round']);
    expect(screen.queryByTestId('board-edit-K-1')).toBeNull();
    expect(screen.queryByTestId('board-delete-K-1')).toBeNull();

    fireEvent.click(screen.getByTestId('board-return-K-1'));
    fireEvent.change(await screen.findByTestId('board-return-comment'), { target: { value: 'Hold off for next round' } });
    fireEvent.click(screen.getByTestId('board-return-submit'));
    expect((await screen.findByTestId('board-return-error')).textContent).toBe('Text must be at most 4000 characters');
    expect(screen.getByTestId('board-return-dialog')).toBeTruthy();
    expect(inputValue(screen.getByTestId('board-return-comment'))).toBe('Hold off for next round');

    fireEvent.click(screen.getByTestId('board-return-submit'));
    await waitFor(() => { expect(screen.queryByTestId('board-return-dialog')).toBeNull(); });
    expect(document.activeElement).toBe(screen.getByTestId('board-card-menu-K-1'));
    expect(spy.mock.calls.some(([input, init]) => init?.method === 'POST' && urlOf(input).endsWith(`/api/sessions/${S}/cards/crd_a/return`))).toBe(true);

    fireEvent.click(screen.getByTestId('board-card-menu-K-1'));
    expect(screen.getByTestId('board-edit-K-1')).toBeTruthy();
    expect(screen.getByTestId('board-delete-K-1')).toBeTruthy();
    expect(screen.queryByTestId('board-return-K-1')).toBeNull();
  });

  it('deletes in two steps on card_has_commits, cancels without deleting, and sends confirm_delete_commits=true second', async () => {
    const cardA = makeCard({ id: 'crd_a', session_id: S, code: 'K-1', column: 'Backlog' });
    const deleted: string[] = [];
    stubDaemon((input, init) => {
      const url = urlOf(input);
      if (init?.method !== 'DELETE') return Promise.resolve(json([]));
      deleted.push(url);
      if (!url.includes('confirm_delete_commits=true')) {
        return Promise.resolve(json({ status: 409, detail: "Card K-1's branch holds 2 commit(s) not in the session", fields: [{ field: 'card_id', code: 'card_has_commits', message: "Card K-1's branch holds 2 commit(s) not in the session" }] }, 409));
      }
      return Promise.resolve(json(sessionOf([])));
    });

    useSessionStore.getState().setSessions([sessionOf([cardA])]);
    render(<LiveBoard />);

    fireEvent.click(screen.getByTestId('board-card-menu-K-1'));
    fireEvent.click(screen.getByTestId('board-delete-K-1'));
    fireEvent.click(screen.getByTestId('board-delete-confirm'));
    await waitFor(() => { expect(screen.getByTestId('board-delete-dialog').textContent).toContain('commits and uncommitted work will be lost'); });
    expect(screen.getByTestId('board-delete-dialog').contains(document.activeElement)).toBe(true);

    fireEvent.click(screen.getByTestId('board-delete-cancel'));
    expect(screen.queryByTestId('board-delete-dialog')).toBeNull();
    expect(document.activeElement).toBe(screen.getByTestId('board-card-menu-K-1'));
    expect(screen.getByTestId('board-card-K-1')).toBeTruthy();
    expect(deleted).toEqual([`http://127.0.0.1:4310/api/sessions/${S}/cards/crd_a`]);

    deleted.length = 0;
    fireEvent.click(screen.getByTestId('board-card-menu-K-1'));
    fireEvent.click(screen.getByTestId('board-delete-K-1'));
    fireEvent.click(screen.getByTestId('board-delete-confirm'));
    await waitFor(() => { expect(screen.getByTestId('board-delete-dialog').textContent).toContain('commits and uncommitted work will be lost'); });
    fireEvent.click(screen.getByTestId('board-delete-confirm'));
    await waitFor(() => { expect(screen.queryByTestId('board-delete-dialog')).toBeNull(); });
    expect(screen.queryByTestId('board-card-K-1')).toBeNull();
    expect(deleted).toEqual([
      `http://127.0.0.1:4310/api/sessions/${S}/cards/crd_a`,
      `http://127.0.0.1:4310/api/sessions/${S}/cards/crd_a?confirm_delete_commits=true`,
    ]);
  });

  it.each([
    ['field message', { status: 422, detail: 'Card update validation failed', fields: [{ field: 'title', code: 'forbidden_secret', message: 'Remove the secret value before saving.' }] }, 'Remove the secret value before saving.', 'forbidden_secret'],
    ['detail fallback', { status: 422, detail: 'Text must be at most 300 characters', fields: [] }, 'Text must be at most 300 characters', 'too_long'],
  ])('shows a 422 sentence (%s) in the edit dialog and keeps what the person typed', async (_label, payload, expected, forbiddenCode) => {
    const cardA = makeCard({ id: 'crd_a', session_id: S, code: 'K-1', column: 'Backlog' });
    stubDaemon((_input, init) => Promise.resolve(init?.method === 'PATCH' ? json(payload, 422) : json([])));

    useSessionStore.getState().setSessions([sessionOf([cardA])]);
    render(<LiveBoard />);

    fireEvent.click(screen.getByTestId('board-card-menu-K-1'));
    fireEvent.click(screen.getByTestId('board-edit-K-1'));
    fireEvent.change(screen.getByPlaceholderText('Card title...'), { target: { value: 'Draft with disallowed text' } });
    fireEvent.click(screen.getByTestId('card-edit-save'));

    const err = await screen.findByTestId('card-edit-error');
    expect(err.textContent).toBe(expected);
    expect(err.textContent).not.toContain(forbiddenCode);
    expect(screen.getByTestId('card-edit-dialog')).toBeTruthy();
    expect(inputValue(screen.getByPlaceholderText('Card title...'))).toBe('Draft with disallowed text');
  });
});

describe('LIVE-05: live activity on the active agent rows and the in-progress cards', () => {
  const S = 'ses_live05';
  class LiveSocket implements EventWebSocketLike {
    readyState = 0;
    readonly sent: string[] = [];
    readonly closeCalls: number[] = [];
    private readonly listeners = new Map<string, Array<(event: unknown) => void>>();
    send(data: string): void { this.sent.push(data); }
    close(code?: number): void { this.readyState = 3; this.closeCalls.push(code ?? 0); }
    addEventListener(type: string, listener: (event: unknown) => void): void {
      this.listeners.set(type, [...(this.listeners.get(type) ?? []), listener]);
    }
    /** The replay is empty: the daemon says at once that it is over. */
    open(): void {
      act(() => { this.readyState = 1; for (const l of this.listeners.get('open') ?? []) l({}); });
      this.emit({ seq: 0, ts_utc_ms: 1, invocation_id: '', session_id: S, payload: { type: 'replay_done' } });
    }
    emit(frame: unknown): void { act(() => { for (const l of this.listeners.get('message') ?? []) l({ data: JSON.stringify(frame) }); }); }
    drop(): void { this.readyState = 3; for (const l of this.listeners.get('close') ?? []) l({ code: 1006 }); }
  }
  let sockets: LiveSocket[] = [];
  let seq = 0;
  const socket = (): LiveSocket => { const s = sockets[0]; if (s === undefined) throw new Error('no socket'); return s; };
  const started = (id: string, agentId: string, scope: { readonly turn_id: string } | { readonly card_id: string }): unknown => {
    seq += 1;
    return { seq, ts_utc_ms: 1, session_id: S, invocation_id: id, ...scope, payload: { stream: 'session', event: { type: 'invocation_started', invocation_id: id, kind: 'work', run_id: 'run_l', node_id: 'n_l', agent_id: agentId, iteration: 1, harness_id: 'claude', ...scope } } };
  };
  const finished = (id: string): unknown => {
    seq += 1;
    return { seq, ts_utc_ms: 2, session_id: S, invocation_id: id, payload: { stream: 'session', event: { type: 'invocation_finished', invocation_id: id, run_id: 'run_l', node_id: 'n_l', succeeded: true, duration_ms: 9_000 } } };
  };
  const progress = (id: string, body: Readonly<Record<string, unknown>>): unknown => ({ seq: 0, ts_utc_ms: 1, session_id: S, invocation_id: id, payload: { type: 'progress', ...body } });
  const tick = (ms: number): void => { act(() => { vi.advanceTimersByTime(ms); }); };
  const lineOf = (id: string): HTMLElement => screen.getByTestId(`live-activity-${id}`);
  const LONG_ACTION = `Bash npm test -- --run ${'packages/canvas/src/session/'.repeat(6)}`;

  beforeEach(() => {
    sockets = [];
    seq = 0;
    vi.useFakeTimers({ toFake: ['setInterval', 'clearInterval', 'Date'] });
    vi.setSystemTime(1_765_000_000_000);
    useSessionStore.getState().reset();
    useSessionStore.getState().setEventStreamClient(createEventStreamClient({
      baseUrl: 'http://127.0.0.1:4321',
      webSocketFactory: (): EventWebSocketLike => { const s = new LiveSocket(); sockets.push(s); return s; },
    }));
  });
  afterEach(() => { cleanup(); useSessionStore.getState().reset(); vi.useRealTimers(); });

  it('a running turn row shows state, time and last action from each frame on one shared clock, a silent run no tokens, and gives the slot back at the end', () => {
    const turn = makeTurn({ id: 'trn_live', session_id: S, status: 'Running', agents: [
      makeExec({ agent_id: 'agt_builder', agent_name: 'Builder', status: 'Running' }),
      makeExec({ agent_id: 'agt_quiet', agent_name: 'Quiet', model_label: 'CustomProgram', status: 'Running' }),
    ] });
    const session = makeSession({ id: S, status: 'Running', turns: [turn] });
    render(<TurnView session={session} agents={[]} flows={[]} selectedTurnId="trn_live" onSelectTurn={vi.fn()} onOpenView={vi.fn()} visibleViewIds={['turn']} onAddTurn={vi.fn()} />);
    socket().open();
    const builderRow = screen.getByText('Builder').closest('li');
    const quietRow = screen.getByText('Quiet').closest('li');
    if (builderRow === null || quietRow === null) throw new Error('expected agent rows');
    socket().emit(started('inv_b', 'agt_builder', { turn_id: 'trn_live' }));
    socket().emit(started('inv_q', 'agt_quiet', { turn_id: 'trn_live' }));
    expect(socket().sent).toEqual(expect.arrayContaining(['{"follow":"inv_b"}', '{"follow":"inv_q"}']));
    // No frame yet: no time and no count, each a dash, never "0 tok".
    const dashes = (): HTMLElement[] => within(builderRow).getAllByText('—');
    expect(dashes()).toHaveLength(2);
    expect(builderRow.textContent).not.toMatch(/tok/);

    socket().emit(progress('inv_b', { state: { kind: 'tool_call', tool_name: 'Bash' }, telemetry: 'reported', reported_tokens: { input_tokens: 1_200, output_tokens: 300 }, last_action: LONG_ACTION, elapsed_ms: 2_000 }));
    socket().emit(progress('inv_q', { state: { kind: 'thinking' }, telemetry: 'unreported', elapsed_ms: 5_000 }));
    expect(lineOf('inv_b').textContent).toBe(`Using Bash · 0:02 · 1.5k tok · ${LONG_ACTION}`);
    expect(lineOf('inv_b').title).toBe(LONG_ACTION);
    // The row's line takes the free width of the row, not at most 20 rem.
    expect([lineOf('inv_b').className.includes('max-w-80'), lineOf('inv_b').parentElement?.className.includes('shrink-0')]).toEqual([false, false]);
    expect(lineOf('inv_q').textContent).toBe('Thinking · 0:05');
    expect(quietRow.textContent).not.toMatch(/tok/);
    for (const line of [lineOf('inv_b'), lineOf('inv_q')]) {
      expect(line.className.split(' ')).toEqual(expect.arrayContaining(['truncate', 'tabular-nums', 'text-muted-foreground']));
      expect(line.outerHTML).not.toMatch(/(bg|text|border|ring)-(zinc|slate|gray|neutral|black|white)|#[0-9a-fA-F]{3,8}|transition-all|dark:/);
    }

    expect(vi.getTimerCount()).toBe(1);
    tick(3_000);
    expect(lineOf('inv_b').textContent).toContain('Using Bash · 0:05');
    expect(lineOf('inv_q').textContent).toBe('Thinking · 0:08');
    socket().emit(progress('inv_b', { state: { kind: 'writing' }, telemetry: 'reported', reported_tokens: { input_tokens: 2_000, output_tokens: 500 }, last_action: 'Edit src/app.ts', elapsed_ms: 5_400 }));
    expect(lineOf('inv_b').textContent).toBe('Writing · 0:05 · 2.5k tok · Edit src/app.ts');

    const slot = lineOf('inv_b').parentElement;
    socket().emit(finished('inv_b'));
    socket().emit(finished('inv_q'));
    expect(screen.queryByTestId('live-activity-inv_b')).toBeNull();
    expect(screen.queryByTestId('live-activity-inv_q')).toBeNull();
    expect(screen.getByText('Builder').closest('li')).toBe(builderRow);
    expect(dashes()[1]?.parentElement).toBe(slot);
    expect(builderRow.textContent).not.toMatch(/tok/);
    expect(socket().sent).toEqual(expect.arrayContaining(['{"unfollow":"inv_b"}', '{"unfollow":"inv_q"}']));
    expect(vi.getTimerCount()).toBe(0);
  });

  it('a turn row that is not running shows no live line, also while a new run of its agent runs in the turn', () => {
    const turn = makeTurn({ id: 'trn_live', session_id: S, status: 'Running', agents: [makeExec({ agent_id: 'agt_builder', agent_name: 'Builder', status: 'Done' })] });
    render(<TurnView session={makeSession({ id: S, status: 'Running', turns: [turn] })} agents={[]} flows={[]} selectedTurnId="trn_live" onSelectTurn={vi.fn()} onOpenView={vi.fn()} visibleViewIds={['turn']} onAddTurn={vi.fn()} />);
    socket().open();
    socket().emit(started('inv_again', 'agt_builder', { turn_id: 'trn_live' }));
    socket().emit(progress('inv_again', { state: { kind: 'thinking' }, telemetry: 'unreported', elapsed_ms: 1_000 }));
    expect(useRunTelemetryStore.getState().liveRunningBySession[S]?.map((r) => r.invocationId)).toEqual(['inv_again']);
    expect(screen.queryByTestId('live-activity-inv_again')).toBeNull();
  });

  it.each([
    // The signal line is a whole row: it ends with the last action, cut with an ellipsis, all of it in the tooltip.
    ['a silent run', { state: { kind: 'thinking' }, telemetry: 'not_reported_until_end', last_action: 'Read src/calc.ts', elapsed_ms: 1_000 }, 'Thinking · 0:01 · Read src/calc.ts', 'Read src/calc.ts'],
    ['a reported run', { state: { kind: 'waiting_answer' }, telemetry: 'reported', reported_tokens: { input_tokens: 900, output_tokens: 300 }, elapsed_ms: 4_000 }, 'Waiting for an answer · 0:04 · 1.2k tok', ''],
    ['an unknown state', { state: { kind: 'compacting' }, telemetry: 'unreported', last_action: 'Bash ls', elapsed_ms: 7_000 }, '0:07 · Bash ls', 'Bash ls'],
  ])('the in-progress card shows %s in place of its agent and releases the follow when it leaves the screen', (_label, frame, expected, tooltip) => {
    const working = makeCard({ id: 'crd_K-1', session_id: S, code: 'K-1', column: 'InProgress', assigned_agent_name: 'Builder', column_entered_at_utc_ms: 1_765_000_000_000 - 120_000 });
    const waiting = makeCard({ id: 'crd_K-2', session_id: S, code: 'K-2', column: 'Backlog', assigned_agent_name: 'Builder' });
    const session = makeSession({ id: S, status: 'Running', cards: [working, waiting], active_nodes: [{ node_id: 'n_l', card_ids: ['crd_K-1'], active_count: 1 }] });
    const { unmount } = render(<BoardView session={session} agents={[]} flows={[]} selectedTurnId={null} visibleViewIds={['board']} onSelectTurn={() => undefined} onOpenView={() => undefined} onAddTurn={() => undefined} />);
    socket().open();
    socket().emit(started('inv_k', 'agt_builder', { card_id: 'crd_K-1' }));
    socket().emit(progress('inv_k', frame));
    // The live line is the card's signal line, a row of its own; the agent keeps its face in the top row.
    const signal = screen.getByTestId('board-card-signal-K-1');
    expect(signal.dataset['kind']).toBe('live');
    expect(within(signal).getByTestId('live-activity-inv_k').textContent).toBe(expected);
    expect(within(signal).getByTestId('live-activity-inv_k').title).toBe(tooltip);
    expect(signal.textContent).not.toContain('Builder');
    expect(screen.getByTestId('board-card-agent-K-1').title).toBe('Builder');
    expect(signal.textContent?.includes('tok')).toBe(expected.includes('tok'));
    expect(within(screen.getByTestId('board-card-K-2')).queryByTestId(/^live-activity-/)).toBeNull();

    unmount();
    expect(socket().sent.filter((s) => s.includes('inv_k'))).toEqual(['{"follow":"inv_k"}', '{"unfollow":"inv_k"}']);
    expect(useRunTelemetryStore.getState().liveByInvocationId['inv_k']).toBeUndefined();
    expect(socket().closeCalls).toEqual([1000]);
  });

  it('a streamed word, a frame and a clock tick render the inspector drawer only, never the workspace or the open view', async () => {
    const viewRendered = vi.fn();
    function CountingView(): ReactElement {
      viewRendered();
      const ctx = useContext(SessionInvocationContext);
      return <button type="button" data-testid="counting-inspect" onClick={() => { ctx?.onInspectInvocation('inv_b'); }}>Inspect</button>;
    }
    const registry = createPluginRegistry(STARTER_NODE_PLUGINS, STARTER_INSPECTOR_PLUGINS, {
      sessionViews: [{ id: 'turn', label: 'Turn', isAvailable: () => true, loadComponent: () => Promise.resolve({ default: CountingView }) }],
    });
    const turn = makeTurn({ id: 'trn_live', session_id: S, status: 'Running', agents: [makeExec({ agent_id: 'agt_builder', agent_name: 'Builder', status: 'Running' })] });
    render(<SessionWorkspace session={makeSession({ id: S, status: 'Running', turns: [turn] })} activeTab="turn" agents={[]} flows={[]} invocations={[]} registry={registry} onChangeTab={vi.fn()} onBackToHome={vi.fn()} />);
    socket().open();
    socket().emit(started('inv_b', 'agt_builder', { turn_id: 'trn_live' }));
    fireEvent.click(await screen.findByTestId('counting-inspect'));
    socket().emit(progress('inv_b', { state: { kind: 'writing' }, telemetry: 'unreported', elapsed_ms: 1_000 }));
    // The drawer's code loads on first use.
    await screen.findByTestId('live-activity-section', undefined, { timeout: 5_000 });
    const before = viewRendered.mock.calls.length;
    socket().emit({ seq: 0, ts_utc_ms: 1, session_id: S, invocation_id: 'inv_b', payload: { type: 'text_delta', text: 'Hello ' } });
    socket().emit({ seq: 0, ts_utc_ms: 1, session_id: S, invocation_id: 'inv_b', payload: { type: 'text_delta', text: 'world' } });
    socket().emit(progress('inv_b', { state: { kind: 'thinking' }, telemetry: 'unreported', elapsed_ms: 1_600 }));
    tick(2_000);
    expect(screen.getByTestId('live-activity-text').textContent).toBe('Hello world');
    expect(screen.getByTestId('live-activity-state').textContent).toBe('Thinking');
    expect(viewRendered).toHaveBeenCalledTimes(before);
  });

  it('writes a running time as a clock and a last action in words, never raw JSON', () => {
    expect([0, 40_900, 63_000, 600_000, 3_723_000].map(formatLiveElapsed)).toEqual(['0:00', '0:40', '1:03', '10:00', '1:02:03']);
    const long = 'docs/'.repeat(20);
    const rows: ReadonlyArray<readonly [string, string]> = [
      ['Read {"file_path":"docs/brief.md"}', 'Read docs/brief.md'],
      ['Task {"options":{"path":"src/a.ts"},"n":1}', 'Task src/a.ts'],
      ['Wait {"seconds":5,"quiet":true}', 'Wait'],
      ['Batch ["a","b"]', 'Batch'],
      [`Read {"file_path":"${long}"}`, `Read ${long.slice(0, 59)}…`],
      ['Read {"file_path":"docs/a-very-long-pa', 'Read docs/a-very-long-pa'],
      ['Bash npm test -- --run', 'Bash npm test -- --run'],
      ['Grep {"path":"src","pattern":"todo"}', 'Grep "todo" in src'],
      ['Grep {"pattern":"sortNotes"}', 'Grep "sortNotes"'],
      ['Thinking', 'Thinking'],
    ];
    expect(rows.map(([raw]) => formatLastAction(raw))).toEqual(rows.map(([, words]) => words));
  });

  it('says once in the header, in the free room at the end, when a reconnect fails, claims no run beside it, and is gone at the next frame', async () => {
    const turn = makeTurn({ id: 'trn_live', session_id: S, status: 'Running', agents: [makeExec({ agent_id: 'agt_builder', agent_name: 'Builder', status: 'Running' })] });
    render(<SessionWorkspace session={makeSession({ id: S, status: 'Running', turns: [turn] })} activeTab="turn" agents={[]} flows={[]} invocations={[]} onChangeTab={vi.fn()} onBackToHome={vi.fn()} />);
    socket().open();
    expect(screen.getByTestId('session-status-dot').title).toBe('Running');
    // A drop alone says nothing yet: a quick reconnect must not flash the line.
    act(() => { socket().drop(); });
    expect(screen.queryByTestId('session-not-connected')).toBeNull();
    await vi.waitFor(() => { expect(sockets).toHaveLength(2); });
    act(() => { sockets[1]?.drop(); });
    const note = screen.getByTestId('session-not-connected');
    expect([note.getAttribute('role'), note.textContent, note.className.includes('text-muted-foreground')]).toEqual(['status', 'Not connected to the app. Trying again…', true]);
    // Last in the header's left part, with no width of its own: nothing before it moves when it comes or goes.
    expect([note.parentElement?.lastElementChild === note, ...['min-w-0', 'flex-1', 'truncate'].map((c) => note.className.split(' ').includes(c))]).toEqual([true, true, true, true]);
    expect(screen.getByTestId('session-status-dot').title).toBe('Last known: Running');
    expect(screen.getByTestId('session-status-dot').className).toContain('bg-status-idle');
    // While the whole app is offline, its strip says it once: the header line steps back.
    act(() => { useConnectionStore.setState({ reach: 'offline' }); });
    expect(screen.queryByTestId('session-not-connected')).toBeNull();
    act(() => { useConnectionStore.setState({ reach: 'online' }); });
    await vi.waitFor(() => { expect(sockets).toHaveLength(3); });
    sockets[2]?.open();
    expect(screen.queryByTestId('session-not-connected')).toBeNull();
    expect(screen.getByTestId('session-status-dot').title).toBe('Running');
  });

  it('dates the start and the end of a turn in local time, as the pause banner does', () => {
    vi.stubEnv('TZ', 'America/New_York');
    try {
      const startedAt = Date.UTC(2026, 11, 22, 2, 25), endedAt = Date.UTC(2026, 11, 22, 2, 40);
      const turn = makeTurn({ id: 'trn_done', session_id: S, status: 'Done', started_at_utc_ms: startedAt, ended_at_utc_ms: endedAt, agents: [] });
      render(<TurnView session={makeSession({ id: S, status: 'Completed', turns: [turn] })} agents={[]} flows={[]} selectedTurnId="trn_done" onSelectTurn={vi.fn()} onOpenView={vi.fn()} visibleViewIds={['turn']} onAddTurn={vi.fn()} />);
      expect(screen.getByText(formatDateTimeStamp(startedAt))).toBeTruthy();
      expect(screen.getByText(formatDateTimeStamp(endedAt))).toBeTruthy();
      // 02:25 UTC on Dec 22 is 21:25 on Dec 21 in New York.
      expect(formatDateTimeStamp(startedAt)).toMatch(/^(21 Dec 2026|Dec 21, 2026|2026-12-21) at (21:25|09:25 PM)$/);
    } finally {
      vi.unstubAllEnvs();
    }
  });

  it('LIVE-06: a view opened in the middle of a run shows its live state at once on the one clock, and every follow and listener ends with the session', () => {
    const turn = makeTurn({ id: 'trn_live', session_id: S, status: 'Running', agents: [makeExec({ agent_id: 'agt_builder', agent_name: 'Builder', status: 'Running' })] });
    const session = makeSession({ id: S, status: 'Running', turns: [turn] });
    const Screens = (p: { readonly session: Session; readonly graph: boolean }): ReactElement => (
      <>
        <TurnView session={p.session} agents={[]} flows={[]} selectedTurnId="trn_live" onSelectTurn={vi.fn()} onOpenView={vi.fn()} visibleViewIds={['turn']} onAddTurn={vi.fn()} />
        {p.graph ? <SessionGraphView session={p.session} selectedTurnId={null} onSelectTurn={vi.fn()} onOpenTurnTab={vi.fn()} onOpenAddTurn={vi.fn()} /> : null}
      </>
    );
    const { rerender, unmount } = render(<Screens session={session} graph={false} />);
    socket().open();
    socket().emit(started('inv_b', 'agt_builder', { turn_id: 'trn_live' }));
    socket().emit(progress('inv_b', { state: { kind: 'writing' }, telemetry: 'unreported', last_action: 'Edit src/app.ts', elapsed_ms: 3_000 }));
    expect(lineOf('inv_b').textContent).toBe('Writing · 0:03 · Edit src/app.ts');

    // The graph opens mid-run on the same socket: no new start and no new frame, yet its badge is there at once.
    rerender(<Screens session={session} graph />);
    expect(screen.getByTestId('graph-live-state-inv_b').textContent).toBe('Writing');
    expect(screen.getByTestId('graph-live-elapsed-inv_b').textContent).toBe('0:03');
    expect(sockets).toHaveLength(1);
    expect(vi.getTimerCount()).toBe(1);
    tick(2_000);
    expect([lineOf('inv_b').textContent, screen.getByTestId('graph-live-elapsed-inv_b').textContent]).toEqual(['Writing · 0:05 · Edit src/app.ts', '0:05']);

    // Another session: the first one's follow and listeners end and its socket closes; the new one starts with nothing running.
    rerender(<Screens session={makeSession({ id: 'ses_live06_b', status: 'Running', turns: [] })} graph />);
    expect(socket().sent.filter((s) => s.includes('inv_b'))).toEqual(['{"follow":"inv_b"}', '{"unfollow":"inv_b"}']);
    expect(socket().closeCalls).toEqual([1000]);
    expect(screen.queryByTestId('live-activity-inv_b')).toBeNull();
    unmount();
    expect(sockets.map((s) => s.closeCalls)).toEqual([[1000], [1000]]);
    expect(useRunTelemetryStore.getState()).toMatchObject({ liveByInvocationId: {}, liveRunningBySession: {}, liveTextByInvocationId: {}, liveOverflow: 0 });
    expect(vi.getTimerCount()).toBe(0);
  });
});

describe('SessionWorkspace Suspense transition and tab preload (PERF-006)', () => {
  it('preloads lazy view chunks on tab hover/focus once and keeps the active view mounted without fallback flash while switching', async () => {
    function SummaryStub(): ReactElement {
      return <div data-testid="perf006-summary-view">Summary Loaded</div>;
    }
    function BoardStub(): ReactElement {
      return <div data-testid="perf006-board-view">Board Loaded</div>;
    }
    let resolveBoard: ((mod: { readonly default: ComponentType<SessionViewProps> }) => void) | null = null;
    const boardPromise = new Promise<{ readonly default: ComponentType<SessionViewProps> }>((resolve) => {
      resolveBoard = resolve;
    });
    const loadSummary = vi.fn(() => Promise.resolve({ default: SummaryStub }));
    const loadBoard = vi.fn(() => boardPromise);
    const registry = createPluginRegistry(STARTER_NODE_PLUGINS, STARTER_INSPECTOR_PLUGINS, {
      sessionViews: [
        { id: 'summary', label: 'Summary', isAvailable: () => true, loadComponent: loadSummary },
        { id: 'board', label: 'Board', isAvailable: () => true, loadComponent: loadBoard },
      ],
    });
    const session = makeSession({ id: 'ses_perf006', status: 'Running', turns: [] });

    function TabTransitionHarness(): ReactElement {
      const [tab, setTab] = useState<SessionViewTab>('summary');
      return (
        <SessionWorkspace
          session={session}
          activeTab={tab}
          agents={[]}
          flows={[]}
          invocations={[]}
          registry={registry}
          onChangeTab={setTab}
          onBackToHome={vi.fn()}
        />
      );
    }

    render(<TabTransitionHarness />);
    expect(await screen.findByTestId('perf006-summary-view')).toBeTruthy();
    expect(loadBoard).not.toHaveBeenCalled();

    const boardTab = screen.getByTestId('session-tab-board');
    fireEvent.pointerEnter(boardTab);
    fireEvent.focus(boardTab);
    expect(loadBoard).toHaveBeenCalledTimes(1);

    fireEvent.click(boardTab);
    // Tab bar reflects selection immediately while useDeferredValue keeps the previous view
    // interactive without committing Suspense fallback (no 300 ms React 19 throttle).
    expect(boardTab.getAttribute('aria-current')).toBe('page');
    expect(screen.getByTestId('perf006-summary-view')).toBeTruthy();
    expect(screen.queryByTestId('session-view-loading')).toBeNull();

    await act(async () => {
      resolveBoard?.({ default: BoardStub });
      await boardPromise;
    });
    expect(await screen.findByTestId('perf006-board-view')).toBeTruthy();
    expect(boardTab.getAttribute('aria-current')).toBe('page');
    expect(loadBoard).toHaveBeenCalledTimes(1);
  });

  it('defers synchronous external-store activeTab updates so Suspense fallback does not flash while switching views', async () => {
    function SummaryStub(): ReactElement {
      return <div data-testid="perf006-sync-summary">Summary</div>;
    }
    function GraphStub(): ReactElement {
      return <div data-testid="perf006-sync-graph">Graph</div>;
    }
    let resolveGraph: ((mod: { readonly default: ComponentType<SessionViewProps> }) => void) | null = null;
    const graphPromise = new Promise<{ readonly default: ComponentType<SessionViewProps> }>((resolve) => {
      resolveGraph = resolve;
    });
    const registry = createPluginRegistry(STARTER_NODE_PLUGINS, STARTER_INSPECTOR_PLUGINS, {
      sessionViews: [
        { id: 'summary', label: 'Summary', isAvailable: () => true, loadComponent: () => Promise.resolve({ default: SummaryStub }) },
        { id: 'graph', label: 'Graph', isAvailable: () => true, loadComponent: () => graphPromise },
      ],
    });
    const session = makeSession({ id: 'ses_perf006_sync', status: 'Running', turns: [] });

    const { rerender } = render(
      <SessionWorkspace
        session={session}
        activeTab="summary"
        agents={[]}
        flows={[]}
        invocations={[]}
        registry={registry}
        onChangeTab={vi.fn()}
        onBackToHome={vi.fn()}
      />,
    );
    expect(await screen.findByTestId('perf006-sync-summary')).toBeTruthy();

    rerender(
      <SessionWorkspace
        session={session}
        activeTab="graph"
        agents={[]}
        flows={[]}
        invocations={[]}
        registry={registry}
        onChangeTab={vi.fn()}
        onBackToHome={vi.fn()}
      />,
    );
    expect(screen.getByTestId('session-tab-graph').getAttribute('aria-current')).toBe('page');
    expect(screen.getByTestId('perf006-sync-summary')).toBeTruthy();
    expect(screen.queryByTestId('session-view-loading')).toBeNull();

    await act(async () => {
      resolveGraph?.({ default: GraphStub });
      await graphPromise;
    });
    expect(await screen.findByTestId('perf006-sync-graph')).toBeTruthy();
  });

  it('contains absolute descendants and wraps the session status strip cleanly at narrow viewports', async () => {
    const session = makeSession({
      id: 'ses_vp_board_contain',
      project_name: 'Very Long Project Name For Narrow Strip',
      title: 'Site launch',
      status: 'Running',
      cards: [
        makeCard({
          id: 'crd_blocked_age',
          code: 'K-4',
          title: 'Pricing table',
          column: 'Blocked',
          column_entered_at_utc_ms: Date.now() - 120_000,
        }),
      ],
    });
    const registry = createPluginRegistry(STARTER_NODE_PLUGINS, STARTER_INSPECTOR_PLUGINS, {
      sessionViews: [boardSessionViewPlugin],
    });

    render(
      <SessionWorkspace
        session={session}
        activeTab="board"
        agents={[]}
        flows={[]}
        invocations={[]}
        registry={registry}
        onChangeTab={vi.fn()}
        onBackToHome={vi.fn()}
      />,
    );

    const workspace = screen.getByTestId('session-workspace');
    expect(workspace.className).toContain('relative');
    expect(workspace.className).toContain('overflow-x-hidden');

    const statusStrip = screen.getByTestId('session-header-status-strip');
    const stripTokens = statusStrip.className.split(/\s+/);
    expect(stripTokens).toContain('flex-wrap');
    expect(stripTokens).not.toContain('truncate');

    await screen.findByTestId('session-view-board');
    const lanesGrid = screen.getByTestId('board-lanes');
    expect(lanesGrid.className).toContain('overflow-x-auto');
    expect(lanesGrid.className).toContain('relative');

    const blockedCard = screen.getByTestId('board-card-K-4');
    expect(blockedCard.className).toContain('relative');
  });
});
