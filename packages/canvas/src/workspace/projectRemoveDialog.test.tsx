import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { DeleteImpactPreview, Project } from '@prometheon/contracts';
import { useProjectStore } from '@prometheon/domain';
import type { RetentionApiClient } from '@prometheon/domain';
import { Toaster, clearToasts } from '@prometheon/ui';
import { ProjectsSection } from '../home/ProjectsSection';
import { ProjectRemoveDialog } from './ProjectRemoveDialog';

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
