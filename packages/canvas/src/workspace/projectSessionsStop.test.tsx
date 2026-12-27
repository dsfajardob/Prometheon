import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { Project, Session } from '@prometheon/contracts';
import { createSpec002ApiClient, createSpec003ApiClient, describeSessionStand, useNavigationStore, useSessionStore } from '@prometheon/domain';
import { makeSession, makeTurn } from '@prometheon/domain/testing';
import { WorkspacePages } from '../pages/WorkspacePages';
import { createDefaultPluginRegistry } from '../registry';
import { formatDateTimeStamp } from '../session/sessionFormatters';
import { setLocale } from '@prometheon/ui';
import { InstructionTab } from './InstructionTab';
import { ProjectDashboardTab } from './ProjectDashboardTab';
import { ProjectSessionsTab } from './ProjectSessionsTab';
import { SpecsTab } from './SpecsTab';

const NOW = Date.UTC(2026, 11, 24, 12, 0, 0);
const PROJECT: Project = {
  id: 'prj_1', name: 'Alpha', description: '', root_path: '/tmp/alpha', asset_output_subdir: 'outputs',
  linked_folders: [], core_instruction: '', created_at_utc_ms: 1, updated_at_utc_ms: 1, available: true,
};

function session(over: Partial<Session>): Session {
  return makeSession({
    id: 'ses_s', project_id: 'prj_1', current_round: 3, updated_at_utc_ms: NOW,
    turns: [makeTurn({ id: 'trn_exec', session_id: 'ses_s', title: 'Execute', status: 'Pending' })],
    ...over,
  });
}

/** Renders the project's Sessions tab and the Dashboard's session table with the one session. */
function renderBoth(s: Session): void {
  useSessionStore.getState().setSessions([s]);
  render(<ProjectSessionsTab project={PROJECT} sessions={[s]} agents={[]} />);
  render(
    <WorkspacePages
      activePage="dashboard" activeProject={undefined} savedFlows={[]} spec002Client={createSpec002ApiClient('http://127.0.0.1:1')}
      registry={createDefaultPluginRegistry()} onOpenFlows={vi.fn()} onOpenWatch={vi.fn()} onSelectFlow={vi.fn()}
      onSelectWorkspaceProject={vi.fn()} onRunSingleAgentFlow={vi.fn()}
    />,
  );
}

const stand = (): string | null => screen.getByTestId('project-session-stand-ses_s').textContent;
const dashboardLine = (): string | null => screen.queryByTestId('dashboard-session-rounds-ses_s')?.textContent ?? null;

describe("the project's session lists say where and why a session stopped (1440x900)", () => {
  beforeEach(() => {
    window.innerWidth = 1440;
    window.innerHeight = 900;
    useSessionStore.getState().reset();
  });
  afterEach(() => {
    cleanup();
    useSessionStore.getState().reset();
  });

  it.each([
    ['Stopped', session({ status: 'Stopped', stop: { cause: { cause: 'user', when: 'after_round' }, round: 2, reason: 'Stopped by you.', at_utc_ms: NOW } }), 'Stopped by you. · Round 2'],
    ['StoppedAtLimit', session({ status: 'StoppedAtLimit', stop: { cause: { cause: 'limit', kind: 'rounds' }, round: 20, turn_id: 'trn_exec', reason: 'Limit of 20 rounds reached.', at_utc_ms: NOW } }), 'Stopped: Limit of 20 rounds reached. · Round 20 · Execute'],
  ])('both lists show the reason and the round of a %s session', (_status, s, text) => {
    renderBoth(s);
    expect(stand()).toBe(text);
    expect(screen.queryByTestId('project-session-round-ses_s')).toBeNull();
    expect(dashboardLine()).toBe(text);
  });

  it('a session between rounds shows "Between rounds" and when the next one starts', () => {
    const nextAt = NOW + 42_000;
    renderBoth(session({ status: 'BetweenRounds', repeat_state: { next_round_at_utc_ms: nextAt } }));
    const text = `Round 4 starts ${formatDateTimeStamp(nextAt)}`;
    expect(screen.getByTestId('project-session-status-ses_s').textContent).toBe('Between rounds');
    expect(stand()).toBe(text);
    expect(screen.getByTestId('page-dashboard').textContent).toContain('Between rounds');
    expect(dashboardLine()).toBe(text);
  });

  it.each([
    ['running', session({ status: 'Running' })],
    ['stopped before rounds kept a reason', session({ status: 'Stopped' })],
    ['between rounds with no time yet', session({ status: 'BetweenRounds' })],
  ])('a session without a stop shows what it shows today: %s', (_name, s) => {
    renderBoth(s);
    expect(stand()).toBe(describeSessionStand(s));
    expect(screen.getByTestId('project-session-round-ses_s').textContent).toBe('Round 3');
    expect(dashboardLine()).toBeNull();
  });
});

describe("the project's Sessions tab: Show archived (1440x900)", () => {
  beforeEach(() => {
    window.innerWidth = 1440;
    window.innerHeight = 900;
    localStorage.clear();
    useNavigationStore.setState({ archivedShownIn: [] });
  });
  afterEach(() => { cleanup(); });

  it('hides archived sessions until Show archived, a stored preference, reads them from the daemon', async () => {
    const live = session({ id: 'ses_live', title: 'Live' });
    const old = session({ id: 'ses_old', title: 'Old', archived_at_utc_ms: NOW - 1 });
    const listSessions = vi.fn(() => Promise.resolve([live, old]));
    const spec003Client = { ...createSpec003ApiClient('http://127.0.0.1:1'), listSessions };
    render(<ProjectSessionsTab project={PROJECT} sessions={[live, old]} agents={[]} spec003Client={spec003Client} />);
    expect(screen.getByTestId('project-session-row-ses_live')).toBeTruthy();
    expect(screen.queryByTestId('project-session-row-ses_old')).toBeNull();
    fireEvent.click(screen.getByTestId('project-sessions-show-archived'));
    expect(await screen.findByTestId('project-session-archived-ses_old')).toBeTruthy();
    expect(listSessions).toHaveBeenCalledWith('prj_1', { includeArchived: true });
    expect(localStorage.getItem('prometheon.sidebar.v1')).toContain('"archivedShownIn":["sessions"]');
  });
});

describe('the project tabs in Spanish (LANGUAGE-SWEEP17)', () => {
  afterEach(() => { cleanup(); setLocale(null); });

  it('names sessions, specs, the instruction and the dashboard in Spanish', () => {
    setLocale('es');
    const save = vi.fn().mockResolvedValue(null);
    render(<ProjectSessionsTab project={PROJECT} sessions={[session({ status: 'BetweenRounds' })]} agents={[]} />);
    render(<SpecsTab project={PROJECT} specs={[]} activeSpecDetail={null} includeArchived={false} onToggleIncludeArchived={vi.fn()} onSelectSpec={vi.fn()} onCreateSpec={save} onUpdateSpec={save} onCopyToProject={save} />);
    render(<InstructionTab project={PROJECT} onSaveInstruction={save} />);
    render(<ProjectDashboardTab project={PROJECT} client={null} />);
    const cases: readonly (readonly [string, string])[] = [
      ['project-session-status-ses_s', 'Entre rondas'],
      ['project-sessions-tab', 'Agrupar por especificación'],
      ['specs-list-empty', 'Aún no hay especificaciones.'],
      ['specs-tab', 'Mostrar archivadas'],
      ['composition-layer-3', '0 carpetas vinculadas'],
      ['instruction-tab', 'Cómo se arma el prompt de cada ejecución'],
    ];
    for (const [testId, text] of cases) expect(screen.getByTestId(testId).textContent).toContain(text);
    expect(document.body.textContent).toContain('El panel necesita el servicio en segundo plano de la app.');
  });
});
