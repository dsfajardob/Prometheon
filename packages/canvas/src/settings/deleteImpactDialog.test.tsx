import type { ReactElement } from 'react';
import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { DeleteImpactPreview, FlowGraph, FlowId, FlowSummary, Project } from '@prometheon/contracts';
import {
  createRetentionApiClient, createSpec002ApiClient, createStarterAgents, findBuiltInFlowGraphTemplate, useAgentRosterStore, useFlowGraphStore,
  useNavigationStore, useProjectStore,
} from '@prometheon/domain';
import type { DeletePreview, RetentionApiClient } from '@prometheon/domain';
import { AgentCard } from '@prometheon/nodes';
import { FlowsOverviewPage } from '../flows/FlowsOverviewPage';
import { ProjectWorkspaceView } from '../workspace/ProjectWorkspaceView';
import { DeleteImpactDialog } from './DeleteImpactDialog';

const FORBIDDEN_CLASSES = /#[0-9a-f]{3,8}\b|\b(bg|text|border)-(zinc|slate|gray|neutral)-\d|\bbg-(black|white)\b|\bdark:|transition-all/i;

const PREVIEW: DeleteImpactPreview = {
  removed: { sessions: 2, runs: 5, cards: 0, flows: 0, agents: 1, assets: 0 },
  kept_folders: ['/Users/dev/app'],
  kept_delivered_commits: 3,
  undelivered_branches: [
    { folder: '/Users/dev/app', branch: 'prometheon/session-aa', undelivered_commits: 2 },
    { folder: '/Users/dev/app', branch: 'prometheon/card-aa-1', undelivered_commits: 1 },
  ],
  restorable_until_utc_ms: 1_760_604_800_000,
};

function fakeRetention(preview: DeletePreview = PREVIEW): RetentionApiClient & { setArchived: ReturnType<typeof vi.fn> } {
  return {
    previewDelete: vi.fn(() => Promise.resolve(preview)),
    setArchived: vi.fn(() => Promise.resolve()),
    listRecentlyDeleted: vi.fn(() => Promise.resolve([])),
    restore: vi.fn(() => Promise.resolve()),
    purge: vi.fn(() => Promise.resolve()),
    cleanUpBlobs: vi.fn(() => Promise.resolve({ blobs_removed: 0, bytes_removed: 0 })),
  };
}

const classesInDocument = (): string[] =>
  Array.from(document.querySelectorAll('[class]')).flatMap((el) => (el.getAttribute('class') ?? '').split(/\s+/));

describe('Rename, archive and the delete impact (1440x900)', () => {
  beforeEach(() => {
    Object.defineProperty(window, 'innerWidth', { writable: true, value: 1440 });
    Object.defineProperty(window, 'innerHeight', { writable: true, value: 900 });
    localStorage.clear();
    useNavigationStore.setState({ archivedShownIn: [] });
    useFlowGraphStore.setState({ isDirty: false });
  });
  afterEach(() => { cleanup(); vi.unstubAllGlobals(); vi.restoreAllMocks(); });

  it('reads the preview by POST and lists what goes apart from what stays, each undelivered branch unticked', async () => {
    const fetchMock = vi.fn((_url: string, _init?: RequestInit) => Promise.resolve(new Response(JSON.stringify(PREVIEW), { status: 200 })));
    vi.stubGlobal('fetch', fetchMock);
    const onConfirm = vi.fn(() => Promise.resolve());
    render(<DeleteImpactDialog target={{ kind: 'session', id: 'ses 1', name: 'Fix login' }} client={createRetentionApiClient('http://daemon.test/')} onCancel={vi.fn()} onConfirm={onConfirm} />);

    const removed = await screen.findByTestId('delete-impact-removed');
    expect(fetchMock.mock.calls[0]?.[0]).toBe('http://daemon.test/api/retention/delete-preview/session/ses%201');
    expect(fetchMock.mock.calls[0]?.[1]?.method).toBe('POST');
    expect(removed.textContent).toContain('2 sessions');
    expect(removed.textContent).toContain('5 runs');
    expect(removed.textContent).not.toContain('/Users/dev/app');
    const kept = screen.getByTestId('delete-impact-kept');
    expect(kept.textContent).toContain('/Users/dev/app');
    expect(kept.textContent).toContain('3 delivered commits stay in your branches');
    expect(screen.getByTestId('delete-impact-dialog').textContent).toContain('7 days in Recently Deleted');

    const boxes = within(screen.getByTestId('delete-impact-branches')).getAllByRole('checkbox');
    expect(boxes.map((b) => (b instanceof HTMLInputElement ? b.checked : null))).toEqual([false, false]);
    fireEvent.click(screen.getByTestId('delete-impact-branch-prometheon/card-aa-1'));
    fireEvent.click(screen.getByTestId('delete-impact-confirm'));
    await waitFor(() => { expect(onConfirm).toHaveBeenCalledWith([PREVIEW.undelivered_branches[1]]); });
    expect(classesInDocument().filter((c) => FORBIDDEN_CLASSES.test(c))).toEqual([]);
  });

  it('names the folder of a branch two Git folders share, and ticking one row chooses that folder only', async () => {
    const shared: DeleteImpactPreview = {
      ...PREVIEW,
      undelivered_branches: [
        { folder: '/Users/dev/app', branch: 'prometheon/session-aa', undelivered_commits: 2 },
        { folder: '/Users/dev/lib', branch: 'prometheon/session-aa', undelivered_commits: 1 },
      ],
    };
    const onConfirm = vi.fn(() => Promise.resolve());
    render(<DeleteImpactDialog target={{ kind: 'session', id: 'ses_1', name: 'Fix login' }} client={fakeRetention(shared)} onCancel={vi.fn()} onConfirm={onConfirm} />);
    const rows = await screen.findByTestId('delete-impact-branches');
    expect(rows.textContent).toContain('Delete prometheon/session-aa in app');
    expect(rows.textContent).toContain('Delete prometheon/session-aa in lib');
    fireEvent.click(screen.getByTestId('delete-impact-branch-prometheon/session-aa@/Users/dev/lib'));
    fireEvent.click(screen.getByTestId('delete-impact-confirm'));
    await waitFor(() => { expect(onConfirm).toHaveBeenCalledWith([shared.undelivered_branches[1]]); });
  });

  it('says a project agent is deleted for good, with no Recently Deleted', async () => {
    render(<DeleteImpactDialog target={{ kind: 'agent', id: 'agt_1', name: 'Reviewer', permanent: true }} client={fakeRetention()} onCancel={vi.fn()} onConfirm={vi.fn(() => Promise.resolve())} />);
    await screen.findByTestId('delete-impact-removed');
    const text = screen.getByTestId('delete-impact-dialog').textContent ?? '';
    expect(text).toContain('deleted for good');
    expect(text).not.toContain('7 days');
  });

  it('the project menu renames in place (empty and taken names refused), archives, and deletes only after the preview', async () => {
    const project: Project = {
      id: 'prj_a', name: 'Alpha', description: '', root_path: '/Users/dev/app', asset_output_subdir: 'outputs',
      linked_folders: [], core_instruction: '', created_at_utc_ms: 1, updated_at_utc_ms: 2,
    };
    const retention = fakeRetention();
    const onRemoveProject = vi.fn(() => Promise.resolve());
    const onUpdateProject = vi.fn(() => Promise.reject(new Error('A project named Beta already exists')));
    const noop = vi.fn();
    render(
      <ProjectWorkspaceView
        project={project} activeTab="flows" onBackToProjects={noop} onRemoveProject={onRemoveProject} onUpdateProject={onUpdateProject} retentionClient={retention}
        projectFlows={[]} agents={[]} harnesses={[]} specs={[]} activeSpecDetail={null} includeArchivedSpecs={false} sessions={[]}
        onAssignFlowSlot={noop} onRunSingleAgentFlow={noop} onRefreshHarnesses={noop} onCreateAgent={noop} onUpdateAgent={noop} onDuplicateAgent={noop}
        onDeleteAgent={noop} onToggleIncludeArchivedSpecs={noop} onSelectSpec={noop} onCreateSpec={noop} onUpdateSpec={noop} onCopySpecToProject={noop}
        onSaveInstruction={noop} onUpdateFolders={noop}
      />,
    );
    fireEvent.click(screen.getByTestId('workspace-project-menu'));
    fireEvent.click(screen.getByTestId('workspace-rename-project'));
    const input = screen.getByTestId('workspace-project-rename-input');
    fireEvent.change(input, { target: { value: '  ' } });
    fireEvent.keyDown(input, { key: 'Enter' });
    expect(screen.getByTestId('workspace-project-rename-input-error').textContent).toBe('A name is required.');
    expect(onUpdateProject).not.toHaveBeenCalled();
    fireEvent.change(input, { target: { value: 'Beta' } });
    fireEvent.keyDown(input, { key: 'Enter' });
    await waitFor(() => { expect(screen.getByTestId('workspace-project-rename-input-error').textContent).toContain('already exists'); });
    expect(onUpdateProject).toHaveBeenCalledWith({ name: 'Beta' });
    fireEvent.keyDown(input, { key: 'Escape' });

    fireEvent.click(screen.getByTestId('workspace-project-menu'));
    fireEvent.click(screen.getByTestId('workspace-archive-project'));
    await screen.findByTestId('workspace-project-archived');
    expect(retention.setArchived).toHaveBeenCalledWith('project', 'prj_a', true);
    fireEvent.click(screen.getByTestId('workspace-project-menu'));
    expect(screen.getByTestId('workspace-archive-project').textContent).toBe('Unarchive');

    fireEvent.click(screen.getByTestId('workspace-remove-project'));
    await screen.findByTestId('delete-impact-removed');
    expect(onRemoveProject).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId('delete-impact-branch-prometheon/session-aa'));
    fireEvent.click(screen.getByTestId('delete-impact-confirm'));
    await waitFor(() => { expect(onRemoveProject).toHaveBeenCalledWith([{ folder: '/Users/dev/app', branch: 'prometheon/session-aa' }]); });
  });

  it('for a project says the truth: Prometheon forgets it, its sessions and files stay in its folder (B3)', async () => {
    render(<DeleteImpactDialog target={{ kind: 'project', id: 'prj_a', name: 'Alpha', folder: '/Users/dev/app' }} client={fakeRetention()} onCancel={vi.fn()} onConfirm={vi.fn(() => Promise.resolve())} />);
    const removed = await screen.findByTestId('delete-impact-removed');
    const text = screen.getByTestId('delete-impact-dialog').textContent ?? '';
    expect(text).toContain('Prometheon forgets this project');
    expect(text).toContain('/Users/dev/app/.prometheon');
    expect(text).not.toMatch(/gone for good|cannot be restored/);
    expect(removed.textContent).toBe('Goes from the appAlpha, from the list of projects');
  });

  it('a flow the daemon never had is deleted for good; the open flow with unsaved edits says they are lost (B4)', async () => {
    const tpl = findBuiltInFlowGraphTemplate('tpl_parallel_fanout');
    const flow: FlowGraph = { ...tpl, id: 'flow-new', name: 'New flow', ui_meta: { turns: tpl.ui_meta?.turns ?? [], is_template: false, template_badge: null } };
    const saved: FlowSummary = { id: 'flow-new', name: 'New flow', description: '', node_count: 3, edge_count: 2, updated_at_ms: 1 };
    const noop = vi.fn();
    const page = (savedFlows: readonly FlowSummary[]): ReactElement => (
      <FlowsOverviewPage
        savedFlows={savedFlows} createdFlows={[flow]} deletedFlowIds={new Set<FlowId>()} activeFlowGraph={flow} templates={[]}
        onOpenActiveGraph={noop} onCreateNewFlow={noop} onOpenCreatedFlow={noop} onOpenSavedFlow={noop} onDuplicateFlow={noop} onDeleteFlow={noop}
        onUseTemplate={noop} onDuplicateTemplate={noop} onDeleteTemplate={noop} retentionClient={fakeRetention()}
      />
    );
    const openDelete = (): string => {
      fireEvent.click(screen.getByTestId('created-flow-menu-flow-new'));
      fireEvent.click(screen.getByTestId('delete-created-flow-flow-new'));
      return screen.getByTestId('delete-impact-dialog').textContent ?? '';
    };
    render(page([]));
    const unsaved = openDelete();
    expect(unsaved).toContain('deleted for good');
    expect(unsaved).not.toContain('Recently Deleted, where you can restore it');
    cleanup();

    useFlowGraphStore.setState({ isDirty: true });
    render(page([saved]));
    openDelete();
    expect((await screen.findByTestId('delete-impact-unsaved')).textContent).toContain('unsaved edits are lost');
  });

  it('a session that has not ended says the delete stops it (F4)', async () => {
    render(<DeleteImpactDialog target={{ kind: 'session', id: 'ses_1', name: 'Fix login', stops: true }} client={fakeRetention()} onCancel={vi.fn()} onConfirm={vi.fn(() => Promise.resolve())} />);
    expect((await screen.findByTestId('delete-impact-stops')).textContent).toContain('stops it');
  });

  it('a flow other flows run: the delete is refused until they change, and not offered (F6)', async () => {
    const preview: DeletePreview = { ...PREVIEW, used_by_flows: ['Release train'] };
    render(<DeleteImpactDialog target={{ kind: 'flow', id: 'flow-a', name: 'Review loop' }} client={fakeRetention(preview)} onCancel={vi.fn()} onConfirm={vi.fn(() => Promise.resolve())} />);
    expect((await screen.findByTestId('delete-impact-used-by')).textContent).toBe('Release train runs this flow. The delete is refused until that flow no longer runs it.');
    expect(screen.queryByTestId('delete-impact-confirm')).toBeNull();
  });

  it('a refused project removal keeps the dialog open with its message; archive belongs to one project (F5, Fix 4)', async () => {
    const project = (id: string, name: string): Project => ({
      id, name, description: '', root_path: `/Users/dev/${id}`, asset_output_subdir: 'outputs',
      linked_folders: [], core_instruction: '', created_at_utc_ms: 1, updated_at_utc_ms: 2,
    });
    const noop = vi.fn();
    const onRemoveProject = vi.fn(() => { useProjectStore.setState({ errorMessage: 'The project folder is busy.' }); return Promise.resolve(false); });
    const view = (p: Project): ReactElement => (
      <ProjectWorkspaceView
        project={p} activeTab="flows" onBackToProjects={noop} onRemoveProject={onRemoveProject} retentionClient={fakeRetention()}
        projectFlows={[]} agents={[]} harnesses={[]} specs={[]} activeSpecDetail={null} includeArchivedSpecs={false} sessions={[]}
        onAssignFlowSlot={noop} onRunSingleAgentFlow={noop} onRefreshHarnesses={noop} onCreateAgent={noop} onUpdateAgent={noop} onDuplicateAgent={noop}
        onDeleteAgent={noop} onToggleIncludeArchivedSpecs={noop} onSelectSpec={noop} onCreateSpec={noop} onUpdateSpec={noop} onCopySpecToProject={noop}
        onSaveInstruction={noop} onUpdateFolders={noop}
      />
    );
    const { rerender } = render(view(project('prj_a', 'Alpha')));
    fireEvent.click(screen.getByTestId('workspace-project-menu'));
    fireEvent.click(screen.getByTestId('workspace-remove-project'));
    await screen.findByTestId('delete-impact-removed');
    fireEvent.click(screen.getByTestId('delete-impact-confirm'));
    expect((await screen.findByText('The project folder is busy.')).getAttribute('role')).toBe('alert');
    expect(screen.getByTestId('delete-impact-dialog')).toBeTruthy();
    fireEvent.click(screen.getByTestId('delete-impact-cancel'));

    fireEvent.click(screen.getByTestId('workspace-project-menu'));
    fireEvent.click(screen.getByTestId('workspace-archive-project'));
    await screen.findByTestId('workspace-project-archived');
    rerender(view(project('prj_b', 'Beta')));
    expect(screen.queryByTestId('workspace-project-archived')).toBeNull();
  });

  it('the shared stores read whole lists, archived items too (Fix 1)', async () => {
    const urls: string[] = [];
    vi.stubGlobal('fetch', vi.fn((url: string) => { urls.push(url); return Promise.resolve(new Response('[]', { status: 200 })); }));
    const client = createSpec002ApiClient('http://daemon.test');
    await useAgentRosterStore.getState().loadAgents(client, 'prj_a');
    await useProjectStore.getState().loadProjects(client);
    expect(urls).toEqual(['http://daemon.test/api/agents?project_id=prj_a&include_archived=true', 'http://daemon.test/api/projects?include_archived=true']);
  });

  it('hides archived flows until Show archived (a stored preference) shows them, and agent cards offer Rename and Archive', async () => {
    const tpl = findBuiltInFlowGraphTemplate('tpl_parallel_fanout');
    const flow: FlowGraph = { ...tpl, id: 'flow-a', name: 'Flow A', ui_meta: { turns: tpl.ui_meta?.turns ?? [], is_template: false, template_badge: null } };
    const summary = (id: string, name: string, archived?: number): FlowSummary => ({ id, name, description: '', node_count: 3, edge_count: 2, updated_at_ms: 1, ...(archived !== undefined ? { archived_at_utc_ms: archived } : {}) });
    const old = summary('flow-old', 'Old flow', 5);
    const noop = vi.fn();
    render(
      <FlowsOverviewPage
        savedFlows={[summary('flow-a', 'Flow A'), old]} createdFlows={[flow]} deletedFlowIds={new Set<FlowId>()} activeFlowGraph={flow} templates={[]}
        onOpenActiveGraph={noop} onCreateNewFlow={noop} onOpenCreatedFlow={noop} onOpenSavedFlow={noop} onDuplicateFlow={noop} onDeleteFlow={noop}
        onUseTemplate={noop} onDuplicateTemplate={noop} onDeleteTemplate={noop} retentionClient={fakeRetention()}
      />,
    );
    expect(screen.queryByTestId('created-flow-card-flow-old')).toBeNull();
    fireEvent.click(screen.getByTestId('flows-show-archived'));
    expect(await screen.findByTestId('created-flow-archived-flow-old')).toBeTruthy();
    expect(localStorage.getItem('prometheon.sidebar.v1')).toContain('"archivedShownIn":["flows"]');
    fireEvent.click(screen.getByTestId('created-flow-menu-flow-a'));
    expect(screen.getByTestId('rename-created-flow-flow-a')).toBeTruthy();
    cleanup();

    const agent = createStarterAgents(1)[0];
    if (agent === undefined) throw new Error('no starter agent');
    const onArchive = vi.fn();
    render(<AgentCard agent={agent} harnesses={[]} onRename={noop} onArchive={onArchive} onDelete={noop} />);
    fireEvent.click(screen.getByTestId(`agent-actions-menu-${agent.id}`));
    expect(screen.getByTestId(`agent-rename-${agent.id}`).textContent).toBe('Rename');
    fireEvent.click(screen.getByTestId(`agent-archive-${agent.id}`));
    expect(onArchive).toHaveBeenCalledWith(agent, true);
  });
});
