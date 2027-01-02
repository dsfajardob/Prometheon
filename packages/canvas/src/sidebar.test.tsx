import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import type { FlowSummary, Project, TriggerConfig } from '@prometheon/contracts';
import { SIDEBAR_PREFS_STORAGE_KEY, useConnectionStore, useNavigationStore, useProjectStore, useSessionStore } from '@prometheon/domain';
import { makeCard, makeSession } from '@prometheon/domain/testing';
import { AppSidebar } from './AppSidebar';

const project = (id: string, name: string, extra: Partial<Project> = {}): Project => ({
  id, name, description: '', root_path: `/src/${id}`, asset_output_subdir: 'outputs',
  linked_folders: [], core_instruction: '', created_at_utc_ms: 1, updated_at_utc_ms: 1, ...extra,
});
const flow = (id: string, name: string, extra: Partial<FlowSummary> = {}): FlowSummary => ({
  id, name, description: '', node_count: 3, edge_count: 2, updated_at_ms: 1, ...extra,
});
const trigger: TriggerConfig = {
  id: 'trg_nightly', project_id: 'prj_a', name: 'Nightly check', enabled: true, daily_ceiling: 2, overlap: 'queue',
  kind: { kind: 'schedule', schedule: { every: 'interval', minutes: 30 } },
  launch: { title: 'Nightly', brief: '', yolo_enabled: false, turns: [] },
  created_at_utc_ms: 1, updated_at_utc_ms: 1,
};

function renderSidebar(flows: readonly FlowSummary[] = [], listProjectTriggers = vi.fn(async () => [trigger])) {
  const onSelectFlow = vi.fn();
  const view = render(<AppSidebar savedFlows={flows} activeFlowId="flow_x" onSelectFlow={onSelectFlow} onSelectWorkspaceProject={vi.fn()} triggersClient={{ listProjectTriggers }} />);
  return { ...view, onSelectFlow, listProjectTriggers };
}

const ids = (prefix: string): readonly string[] =>
  screen.queryAllByTestId(new RegExp(`^${prefix}`)).map((el) => el.getAttribute('data-testid')?.slice(prefix.length) ?? '');

beforeEach(() => {
  window.localStorage.clear();
  useNavigationStore.getState().resetNavigation();
  useProjectStore.getState().reset();
  useSessionStore.getState().reset();
  useProjectStore.setState({ projects: [project('prj_a', 'Alpha'), project('prj_b', 'Beta')] });
});

afterEach(() => {
  cleanup();
});

describe('AppSidebar project tree (1440x900)', () => {
  it('shows a pausing session as the rest of the app does: still, not running (fix check 15)', () => {
    useSessionStore.setState({ sessions: [makeSession({ id: 'ses_pause', project_id: 'prj_a', status: 'Pausing', title: 'Winding down' })] });
    renderSidebar();
    fireEvent.click(screen.getByTestId('sidebar-project-expand-prj_a'));
    expect(screen.getByTestId('sidebar-session-status-ses_pause').getAttribute('data-shape')).toBe('idle');
  });

  it('lists each project once and expands a row to its sessions, with shapes and card progress, and its triggers read once', async () => {
    const cards = [makeCard({ code: 'C-1', column: 'Done' }), makeCard({ code: 'C-2' }), makeCard({ code: 'C-3', column: 'Done' })];
    useSessionStore.setState({
      sessions: [
        makeSession({ id: 'ses_done', project_id: 'prj_a', status: 'Completed', title: 'Old work', updated_at_utc_ms: 5 }),
        makeSession({ id: 'ses_run', project_id: 'prj_a', status: 'Running', title: 'Build login', cards, updated_at_utc_ms: 1 }),
        makeSession({ id: 'ses_fail', project_id: 'prj_a', status: 'Failed', title: 'Broke', updated_at_utc_ms: 4 }),
        makeSession({ id: 'ses_more', project_id: 'prj_a', status: 'Stopped', title: 'Older', updated_at_utc_ms: 3 }),
        makeSession({ id: 'ses_beta', project_id: 'prj_b', status: 'Running', title: 'Elsewhere' }),
      ],
    });
    const { listProjectTriggers, rerender } = renderSidebar();
    expect(ids('workspace-switcher-item-')).toEqual(['prj_a', 'prj_b']);
    expect(screen.queryByTestId('projects-browser')).toBeNull();
    expect(listProjectTriggers).not.toHaveBeenCalled();

    fireEvent.click(screen.getByTestId('sidebar-project-expand-prj_a'));
    const detail = screen.getByTestId('sidebar-project-detail-prj_a');
    expect(ids('sidebar-session-ses_')).toEqual(['run', 'done', 'fail']);
    expect(screen.getByTestId('sidebar-session-status-ses_run').getAttribute('data-shape')).toBe('running');
    expect(screen.getByTestId('sidebar-session-status-ses_fail').getAttribute('data-shape')).toBe('failed');
    expect(screen.getByTestId('sidebar-session-cards-ses_run').textContent).toBe('2/3');
    expect(within(detail).getByTestId('sidebar-project-show-all-prj_a').textContent).toBe('Show all 4');
    expect(await within(detail).findByTestId('sidebar-trigger-trg_nightly')).toBeTruthy();
    expect(listProjectTriggers).toHaveBeenCalledWith('prj_a');

    fireEvent.click(screen.getByTestId('sidebar-session-ses_run'));
    expect(useNavigationStore.getState().activeSessionId).toBe('ses_run');

    fireEvent.click(screen.getByTestId('sidebar-project-expand-prj_a'));
    fireEvent.click(screen.getByTestId('sidebar-project-expand-prj_a'));
    rerender(<AppSidebar savedFlows={[]} activeFlowId="flow_x" onSelectFlow={vi.fn()} onSelectWorkspaceProject={vi.fn()} triggersClient={{ listProjectTriggers }} />);
    expect(listProjectTriggers).toHaveBeenCalledTimes(1);
  });

  it('filters projects and flows as you type and puts pinned ones first, kept per browser', () => {
    const { onSelectFlow } = renderSidebar([flow('flow_1', 'Release'), flow('flow_2', 'Beta check'), flow('flow_3', 'Docs'), flow('flow_4', 'Nightly')]);
    expect(ids('sidebar-flow-')).toEqual(['flow_1', 'flow_2', 'flow_3', 'flow_4']);

    fireEvent.click(screen.getByTestId('sidebar-pin-flow-flow_3'));
    fireEvent.click(screen.getByTestId('sidebar-pin-project-prj_b'));
    expect(ids('sidebar-flow-')).toEqual(['flow_3', 'flow_1', 'flow_2', 'flow_4']);
    expect(ids('workspace-switcher-item-')).toEqual(['prj_b', 'prj_a']);
    expect(screen.getByTestId('sidebar-pin-flow-flow_3').getAttribute('aria-pressed')).toBe('true');
    expect(window.localStorage.getItem(SIDEBAR_PREFS_STORAGE_KEY)).toContain('"pinnedFlowIds":["flow_3"]');

    fireEvent.change(screen.getByTestId('sidebar-search-input'), { target: { value: 'bet' } });
    expect(ids('workspace-switcher-item-')).toEqual(['prj_b']);
    expect(ids('sidebar-flow-')).toEqual(['flow_2']);

    fireEvent.click(screen.getByTestId('sidebar-flow-flow_2'));
    expect(onSelectFlow).toHaveBeenCalledWith('flow_2');
  });

  it('offers Show archived only when something listed is archived, and then shows it', () => {
    const first = renderSidebar([flow('flow_1', 'Release')]);
    expect(screen.queryByTestId('sidebar-show-archived')).toBeNull();
    first.unmount();

    useProjectStore.setState({ projects: [project('prj_a', 'Alpha'), project('prj_old', 'Old', { archived_at_utc_ms: 9 })] });
    renderSidebar([flow('flow_1', 'Release'), flow('flow_gone', 'Gone', { archived_at_utc_ms: 9 })]);
    expect(ids('workspace-switcher-item-')).toEqual(['prj_a']);
    expect(ids('sidebar-flow-')).toEqual(['flow_1']);

    fireEvent.click(screen.getByTestId('sidebar-show-archived'));
    expect(ids('workspace-switcher-item-')).toEqual(['prj_a', 'prj_old']);
    expect(ids('sidebar-flow-')).toEqual(['flow_1', 'flow_gone']);
    expect(useNavigationStore.getState().showArchived).toBe(true);
    expect(screen.getByTestId('sidebar-show-archived').textContent).toBe('Hide archived');
  });

  it('resizes by dragging or with the arrow keys, held within 200-360 px and kept per browser', async () => {
    renderSidebar();
    const handle = screen.getByRole('separator', { name: 'Sidebar width' });
    expect(handle.getAttribute('aria-valuenow')).toBe('240');

    fireEvent.keyDown(handle, { key: 'ArrowRight' });
    expect(handle.getAttribute('aria-valuenow')).toBe('256');
    fireEvent.keyDown(handle, { key: 'ArrowLeft' });
    fireEvent.keyDown(handle, { key: 'ArrowLeft' });
    expect(screen.getByTestId('app-sidebar').style.width).toBe('224px');

    fireEvent.pointerDown(handle, { clientX: 224, pointerId: 1 });
    fireEvent.pointerMove(handle, { clientX: 300, pointerId: 1 });
    fireEvent.pointerUp(handle, { clientX: 300, pointerId: 1 });
    fireEvent.pointerMove(handle, { clientX: 900, pointerId: 1 });
    await waitFor(() => { expect(handle.getAttribute('aria-valuenow')).toBe('300'); });

    fireEvent.pointerDown(handle, { clientX: 300, pointerId: 2 });
    fireEvent.pointerMove(handle, { clientX: 900, pointerId: 2 });
    expect(handle.getAttribute('aria-valuenow')).toBe('360');
    // Saved once, when the drag ends.
    expect(window.localStorage.getItem(SIDEBAR_PREFS_STORAGE_KEY)).toContain('"sidebarWidthPx":300');
    fireEvent.pointerUp(handle, { clientX: 900, pointerId: 2 });
    expect(window.localStorage.getItem(SIDEBAR_PREFS_STORAGE_KEY)).toContain('"sidebarWidthPx":360');
  });

  it('ends with Plans, Help, Theme, Settings and the local server state, and no Academy', () => {
    useConnectionStore.setState({ reach: 'offline' });
    renderSidebar();
    const footer = screen.getByTestId('sidebar-theme-footer');
    expect(within(footer).getByTestId('sidebar-server-status').getAttribute('aria-label')).toBe('Local server: not reachable');
    expect(within(footer).getByTestId('theme-toggle')).toBeTruthy();
    expect(footer.textContent).not.toMatch(/academy/i);
    expect(screen.queryByText(/academy/i)).toBeNull();
    for (const [testId, page] of [['nav-item-plans', 'plans'], ['nav-item-settings', 'settings']] as const) {
      fireEvent.click(within(footer).getByTestId(testId));
      expect(useNavigationStore.getState().activePage).toBe(page);
    }
    // Server status button opens Diagnostics directly.
    fireEvent.click(within(footer).getByTestId('sidebar-server-status'));
    expect(useNavigationStore.getState().activePage).toBe('diagnostics');
    // Help is a menu (portaled to document.body): the Glossary, the execution disclaimer and the keyboard shortcuts (HELP-02).
    fireEvent.click(within(footer).getByRole('button', { name: 'Help' }));
    expect(within(screen.getByTestId('nav-help-menu-content')).getAllByRole('menuitem').map((item) => item.textContent)).toEqual(['Glossary', 'Execution disclaimer', 'Keyboard shortcuts']);
    useConnectionStore.setState({ reach: 'online' });
  });
});
