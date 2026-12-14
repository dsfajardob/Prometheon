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
  createStarterSessions,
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

describe('SessionWorkspace & 9 Views', () => {
  beforeEach(() => {
    useSessionStore.getState().reset();
    const starters = createStarterSessions(1_765_000_000_000);
    useSessionStore.getState().setSessions(starters);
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
