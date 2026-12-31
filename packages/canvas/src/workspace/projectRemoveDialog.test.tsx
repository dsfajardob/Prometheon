import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { DeleteImpactPreview, Project, WatchActiveResponse } from '@prometheon/contracts';
import { useNavigationStore, useProjectStore, useSessionStore } from '@prometheon/domain';
import { makeSession } from '@prometheon/domain/testing';
import type { RetentionApiClient } from '@prometheon/domain';
import { Toaster, clearToasts } from '@prometheon/ui';
import { ProjectsSection } from '../home/ProjectsSection';
import { ProjectRemoveDialog, activeRunOf } from './ProjectRemoveDialog';

const PROJECT: Project = {
  id: 'prj_a', name: 'Alpha', description: '', root_path: '/Users/dev/alpha', asset_output_subdir: 'outputs',
  linked_folders: [], core_instruction: '', created_at_utc_ms: 1, updated_at_utc_ms: 2,
};
const PREVIEW: DeleteImpactPreview = {
  removed: { sessions: 1, runs: 1, cards: 0, flows: 0, agents: 0, assets: 0 },
  kept_folders: ['/Users/dev/alpha'],
  kept_delivered_commits: 0,
  undelivered_branches: [],
  restorable_until_utc_ms: 1_760_604_800_000,
};

function fakeRetention(): RetentionApiClient {
  return {
    previewDelete: vi.fn(() => Promise.resolve(PREVIEW)),
    setArchived: vi.fn(() => Promise.resolve()),
    listRecentlyDeleted: vi.fn(() => Promise.resolve([])),
    restore: vi.fn(() => Promise.resolve()),
    purge: vi.fn(() => Promise.resolve()),
    cleanUpBlobs: vi.fn(() => Promise.resolve({ blobs_removed: 0, bytes_removed: 0 })),
  };
}

describe('removing a project asks first, keeps a refusal in view and can be undone (1440x900)', () => {
  beforeEach(() => {
    Object.defineProperty(window, 'innerWidth', { configurable: true, value: 1440 });
    Object.defineProperty(window, 'innerHeight', { configurable: true, value: 900 });
    useProjectStore.setState({ errorMessage: null });
  });
  afterEach(() => { cleanup(); clearToasts(); vi.restoreAllMocks(); });

  it('Home: Remove opens a centered confirmation; a refusal shows inside it, not in a banner far above', async () => {
    const onDeleteProject = vi.fn(() => {
      useProjectStore.setState({ errorMessage: 'Alpha has a run going. Stop it first.' });
      return Promise.resolve(false);
    });
    render(
      <ProjectsSection
        projects={[PROJECT]} sessions={[]} activeProjectId={null} loading={false} identityByProject={{}}
        onAddProject={vi.fn()} onOpenProject={vi.fn()} onDeleteProject={onDeleteProject} retentionClient={fakeRetention()}
      />,
    );
    fireEvent.click(screen.getByTestId('project-menu-prj_a'));
    fireEvent.click(screen.getByTestId('remove-project-prj_a'));

    const dialog = screen.getByTestId('delete-impact-dialog');
    expect(dialog.getAttribute('role')).toBe('alertdialog');
    expect(within(dialog).getByRole('heading').textContent).toBe('Remove Alpha from Prometheon?');
    expect(dialog.textContent).toContain('/Users/dev/alpha/.prometheon');
    await screen.findByTestId('delete-impact-removed');
    expect(onDeleteProject).not.toHaveBeenCalled();

    fireEvent.click(screen.getByTestId('delete-impact-confirm'));
    const failure = await screen.findByTestId('delete-impact-failure');
    expect(failure.textContent).toBe('Alpha has a run going. Stop it first.');
    expect(failure.getAttribute('role')).toBe('alert');
    expect(onDeleteProject).toHaveBeenCalledWith('prj_a', []);
    // The dialog stays open with the reason; the store's copy is taken so no banner repeats it.
    expect(screen.getByTestId('delete-impact-dialog')).toBeTruthy();
    expect(useProjectStore.getState().errorMessage).toBeNull();
  });

  it('a run still going is said in plain words, names its session with "Open the session", and keeps the raw words under Details', async () => {
    const RUN = '5f3c7917-9b75-4780-8ed9-9553c6f4205e';
    const raw = `Project 'Alpha' has an active run ('${RUN}') and cannot be deleted until the run finishes or is cancelled`;
    expect(activeRunOf(raw)).toBe(RUN);
    expect(activeRunOf('Alpha has a run going. Stop it first.')).toBeNull();
    useSessionStore.setState({ sessions: [makeSession({ id: 'ses_site', title: 'Site launch', project_id: 'prj_a', linked_run_id: RUN })] });
    useNavigationStore.getState().resetNavigation();
    const onClose = vi.fn();
    const onRemove = vi.fn(() => {
      useProjectStore.setState({ errorMessage: raw });
      return Promise.resolve(false);
    });
    render(<ProjectRemoveDialog project={PROJECT} retention={fakeRetention()} onClose={onClose} onRemove={onRemove} />);
    await screen.findByTestId('delete-impact-removed');
    fireEvent.click(screen.getByTestId('delete-impact-confirm'));

    const refusal = await screen.findByTestId('delete-impact-refusal');
    expect(refusal.getAttribute('role')).toBe('alert');
    expect(screen.getByTestId('delete-impact-failure').textContent).toBe("'Site launch' is still running in this project, so it cannot be removed yet.");
    expect(screen.getByTestId('delete-impact-refusal-next').textContent).toBe('What to do: Stop the session or let it finish, then remove the project.');
    // The run's id is never the main text; the daemon's words wait behind Details.
    expect(refusal.textContent).not.toContain(RUN);
    fireEvent.click(screen.getByTestId('delete-impact-refusal-details-toggle'));
    expect(screen.getByTestId('delete-impact-refusal-details').textContent).toBe(raw);

    fireEvent.click(screen.getByTestId('delete-impact-refusal-action'));
    expect(onClose).toHaveBeenCalled();
    expect(useNavigationStore.getState().activeSessionId).toBe('ses_site');
    useSessionStore.setState({ sessions: [] });
  });

  it('a run the app cannot name is still said in plain words, with no button that leads nowhere', async () => {
    const raw = "Project 'Alpha' has an active run ('run-elsewhere') and cannot be deleted until the run finishes or is cancelled";
    useSessionStore.setState({ sessions: [] });
    render(
      <ProjectRemoveDialog project={PROJECT} retention={fakeRetention()} onClose={vi.fn()} readAtWork={() => Promise.resolve({ invocations: [] })}
        onRemove={() => { useProjectStore.setState({ errorMessage: raw }); return Promise.resolve(false); }}
      />,
    );
    await screen.findByTestId('delete-impact-removed');
    fireEvent.click(screen.getByTestId('delete-impact-confirm'));
    expect((await screen.findByTestId('delete-impact-failure')).textContent).toBe('A run is still going in this project, so it cannot be removed yet.');
    expect(screen.getByTestId('delete-impact-refusal-next').textContent).toBe('What to do: Stop the run or let it finish, then remove the project.');
    expect(screen.queryByTestId('delete-impact-refusal-action')).toBeNull();
    expect(screen.getByTestId('delete-impact-refusal').textContent).not.toContain('run-elsewhere');
  });

  it('a session not linked to the run is named from the agents at work in this project; several are listed, none get a button', async () => {
    const raw = "Project 'Alpha' has an active run ('run-live') and cannot be deleted until the run finishes or is cancelled";
    const atWork = (sessionId: string, title: string, projectName: string): WatchActiveResponse['invocations'][number] => ({
      session_id: sessionId, session_title: title, project_name: projectName, agent_name: 'Coder', elapsed_ms: 1_000,
      running: { invocation_id: `inv_${sessionId}`, node_id: 'agent-code', agent_id: 'agt_coder', turn_id: 'trn_1', started_at_utc_ms: 1, kind: 'work' },
    });
    useSessionStore.setState({ sessions: [makeSession({ id: 'ses_sound', title: 'Sound effects', project_id: 'prj_a' }), makeSession({ id: 'ses_other', title: 'Elsewhere', project_id: 'prj_b' })] });
    useNavigationStore.getState().resetNavigation();
    const onRemove = (): Promise<boolean> => { useProjectStore.setState({ errorMessage: raw }); return Promise.resolve(false); };
    const one = vi.fn(() => Promise.resolve({ invocations: [atWork('ses_sound', 'Sound effects', 'Alpha'), atWork('ses_sound', 'Sound effects', 'Alpha'), atWork('ses_other', 'Elsewhere', 'Alpha')] }));
    render(<ProjectRemoveDialog project={PROJECT} retention={fakeRetention()} onClose={vi.fn()} onRemove={onRemove} readAtWork={one} />);
    await screen.findByTestId('delete-impact-removed');
    fireEvent.click(screen.getByTestId('delete-impact-confirm'));
    expect((await screen.findByTestId('delete-impact-failure')).textContent).toBe("'Sound effects' is still running in this project, so it cannot be removed yet.");
    fireEvent.click(screen.getByTestId('delete-impact-refusal-action'));
    expect(useNavigationStore.getState().activeSessionId).toBe('ses_sound');
    cleanup();

    const several = vi.fn(() => Promise.resolve({ invocations: [atWork('ses_sound', 'Sound effects', 'Alpha'), atWork('ses_art', 'Title art', 'Alpha')] }));
    render(<ProjectRemoveDialog project={PROJECT} retention={fakeRetention()} onClose={vi.fn()} onRemove={onRemove} readAtWork={several} />);
    await screen.findByTestId('delete-impact-removed');
    fireEvent.click(screen.getByTestId('delete-impact-confirm'));
    expect((await screen.findByTestId('delete-impact-failure')).textContent).toBe("2 sessions are still running in this project, so it cannot be removed yet: 'Sound effects', 'Title art'.");
    expect(screen.getByTestId('delete-impact-refusal-next').textContent).toBe('What to do: Stop them or let them finish, then remove the project.');
    expect(screen.queryByTestId('delete-impact-refusal-action')).toBeNull();
    useSessionStore.setState({ sessions: [] });
  });

  it('once removed the dialog closes and the toast offers Undo, which puts the project back', async () => {
    const retention = fakeRetention();
    const onRestored = vi.fn(() => Promise.resolve());
    const onClose = vi.fn();
    render(
      <>
        <ProjectRemoveDialog project={PROJECT} retention={retention} onClose={onClose} onRemove={() => Promise.resolve(true)} onRestored={onRestored} />
        <Toaster />
      </>,
    );
    await screen.findByTestId('delete-impact-removed');
    expect(screen.getByTestId('delete-impact-confirm').textContent).toBe('Remove');
    fireEvent.click(screen.getByTestId('delete-impact-confirm'));
    await waitFor(() => { expect(onClose).toHaveBeenCalled(); });

    const toaster = screen.getByTestId('prometheon-toaster');
    expect(toaster.textContent).toContain('Alpha was removed from Prometheon');
    fireEvent.click(within(toaster).getByRole('button', { name: 'Undo' }));
    await waitFor(() => { expect(onRestored).toHaveBeenCalled(); });
    expect(retention.restore).toHaveBeenCalledWith('project', 'prj_a');
    await waitFor(() => { expect(screen.getByTestId('prometheon-toaster').textContent).toContain('Alpha is back'); });
  });
});
