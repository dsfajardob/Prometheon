import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { useState } from 'react';
import type { ReactElement } from 'react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type {
  CopyExampleRequest, CopyExampleResponse, ExampleSummary, FlowGraph, FlowId, LinkedFolder, Project,
} from '@prometheon/contracts';
import {
  Spec002ApiError, createSpec002ApiClient, createStarterAgents, useAgentRosterStore, useAppSettingsStore, useProjectStore,
} from '@prometheon/domain';
import type { ExamplesApiClient } from '@prometheon/domain';
import { makeHarnessOverviewsFromDefinitions } from '@prometheon/domain/testing';
import type { FlowSummary } from '@prometheon/contracts';
import { FlowsOverviewPage } from '../flows/FlowsOverviewPage';
import { ProjectsSection } from '../home/ProjectsSection';
import { NewSessionModal } from '../session/NewSessionModal';
import { TryExampleHost } from './TryExampleHost';
import { openTryExample } from './tryExampleRequest';

const PARENT = '/Users/dev/examples';

function example(overrides: Partial<ExampleSummary> = {}): ExampleSummary {
  return {
    id: 'calc', name: 'Calculator, test first', pitch: 'Tests first, then code.', shows: [], flow_id: 'tpl_calc',
    needs_clis: ['ClaudeCode'], needs_programs: [], needs_internet: false, needs_apps: [], missing_apps: [],
    usual_minutes: 3, cap_minutes: 10, brief: 'Add division.', file_count: 4, commit_count: 1, sort_index: 10, ...overrides,
  };
}

const EXAMPLES: readonly ExampleSummary[] = [
  example(),
  example({ id: 'web', name: 'Picture page', needs_clis: ['Antigravity', 'ClaudeCode'], needs_internet: true, usual_minutes: 7, sort_index: 20 }),
  example({ id: 'scene', name: 'A scene', needs_apps: ['Blender'], missing_apps: [{ name: 'Blender', env: 'BLENDER' }], sort_index: 30 }),
];

function folder(path: string): LinkedFolder {
  return {
    id: 'fld_ex', path, label: 'calc', is_primary_output: true, access: 'ReadWrite', is_writable_on_disk: true,
    git_branch: 'main', is_git_repo: true, link_status: 'Ready', description: '',
  };
}

const PROJECT: Project = {
  id: 'prj_ex', name: 'Calculator, test first', description: '', root_path: `${PARENT}/calc`, asset_output_subdir: 'out',
  linked_folders: [folder(`${PARENT}/calc`)], core_instruction: '', available: true, created_at_utc_ms: 0, updated_at_utc_ms: 0,
};

function answer(req: CopyExampleRequest, id: string): CopyExampleResponse {
  const root = `${req.parent_path}/${req.folder_name ?? id}`;
  const written = req.confirm === true;
  return {
    root_path: root, files: ['.gitignore', 'README.md', 'calc.py', 'test_calc.py'], commit_count: 1, written,
    project: written ? PROJECT : null, flow_id: 'tpl_calc', brief: 'Add division.',
  };
}

function fakeClient(examples: readonly ExampleSummary[], copy?: (id: string, req: CopyExampleRequest) => Promise<CopyExampleResponse>): ExamplesApiClient & {
  readonly copy: ReturnType<typeof vi.fn<(id: string, req: CopyExampleRequest) => Promise<CopyExampleResponse>>>;
} {
  return {
    list: vi.fn(() => Promise.resolve({ examples: [...examples] })),
    copy: vi.fn(copy ?? ((id: string, req: CopyExampleRequest) => Promise.resolve(answer(req, id)))),
  };
}

function flowGraph(id: FlowId): FlowGraph {
  return {
    id, name: 'Calculator flow', description: '', edges: [],
    nodes: [{ id: 'n_dev', label: 'Dev', position: { x: 0, y: 0 }, kind: { Agent: { agent_id: 'agt', output_globs: [] } }, inputs: [], outputs: [], ui_meta: { turn_id: 's0' } }],
    ui_meta: { is_template: true, turns: [{ id: 's0', order_index: 1, title: 'Work', description: '', output_kind: 'Text' }] },
  };
}

/** The shell's part: the host, and the New session form it opens, fed by the stores as FlowWorkbench feeds it. */
function Shell(props: { readonly client: ExamplesApiClient }): ReactElement {
  const [formOpen, setFormOpen] = useState(false);
  const projects = useProjectStore((s) => s.projects);
  const activeProjectId = useProjectStore((s) => s.activeProjectId);
  return (
    <>
      <TryExampleHost
        apiBaseUrl="http://daemon.test"
        examplesClient={props.client}
        spec002Client={createSpec002ApiClient('http://daemon.test')}
        onOpenNewSession={(): void => { setFormOpen(true); }}
      />
      {formOpen ? (
        <NewSessionModal
          isOpen
          projects={projects}
          defaultProjectId={activeProjectId}
          agents={createStarterAgents(1)}
          flows={[flowGraph('tpl_other'), flowGraph('tpl_calc')]}
          onClose={vi.fn()}
          onCreated={vi.fn()}
        />
      ) : null}
    </>
  );
}

/** The daemon the stores talk to after the copy: the one project, and nothing else worth saying. */
function stubDaemon(): void {
  vi.stubGlobal('fetch', vi.fn((url: string) => {
    const body = new URL(url).pathname === '/api/projects' ? JSON.stringify([PROJECT]) : '[]';
    return Promise.resolve(new Response(body, { status: 200, headers: { 'Content-Type': 'application/json' } }));
  }));
}

const line = (id: string): string => screen.getByTestId(`try-example-${id}-line`).textContent ?? '';
const row = (id: string): HTMLButtonElement => {
  const el = screen.getByTestId(`try-example-${id}`);
  if (!(el instanceof HTMLButtonElement)) throw new Error('not a button');
  return el;
};
const value = (testId: string): string => {
  const el = screen.getByTestId(testId);
  return el instanceof HTMLInputElement || el instanceof HTMLTextAreaElement || el instanceof HTMLSelectElement ? el.value : '';
};

async function openAndPick(client: ExamplesApiClient, id = 'calc'): Promise<void> {
  render(<Shell client={client} />);
  act(() => { openTryExample(); });
  fireEvent.click(await screen.findByTestId(`try-example-${id}`));
}

beforeEach(() => {
  window.localStorage.clear();
  useProjectStore.getState().reset();
  useAgentRosterStore.setState({ harnesses: makeHarnessOverviewsFromDefinitions() });
  useAppSettingsStore.setState({ settings: { workspace_root: PARENT } });
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  useAgentRosterStore.setState({ harnesses: [] });
  useAppSettingsStore.setState({ settings: {} });
});

describe('Try an example (1440x900)', () => {
  it('lists what the daemon carries; a missing CLI or app dims the row with its reason and it cannot be chosen', async () => {
    useAgentRosterStore.setState({
      harnesses: makeHarnessOverviewsFromDefinitions().map((h) =>
        h.descriptor.harness_id === 'Antigravity' ? { ...h, detection: { ...h.detection, installed: false } } : h),
    });
    const found = example({ id: 'scene-found', name: 'Another scene', needs_apps: ['Blender'], sort_index: 40 });
    render(<Shell client={fakeClient([...EXAMPLES, found])} />);
    act(() => { openTryExample(); });
    await screen.findByTestId('try-example-list');

    const blocked = (id: string): boolean => row(id).getAttribute('aria-disabled') === 'true';
    expect(line('calc')).toBe('Claude Code · about 3 min');
    expect(blocked('calc')).toBe(false);
    expect(line('web')).toBe('Needs Antigravity, which is not installed.');
    expect(blocked('web')).toBe(true);
    expect(line('scene')).toBe('Needs Blender, which was not found. If it is installed somewhere unusual, start Prometheon with BLENDER set to its path.');
    expect(blocked('scene')).toBe(true);
    expect(line('scene-found')).toBe('Claude Code · about 3 min · needs Blender');
    expect(blocked('scene-found')).toBe(false);
    // A blocked row stays reachable (no disabled attribute), is read with its reason, and a
    // click on it does nothing; its reason line is not dimmed.
    expect(row('scene').disabled).toBe(false);
    expect(row('scene').textContent).toContain('Needs Blender, which was not found.');
    expect(screen.getByTestId('try-example-scene-line').className).not.toContain('opacity');
    fireEvent.click(row('scene'));
    expect(screen.getByTestId('try-example-list')).toBeTruthy();
    expect(screen.queryByTestId('try-example-folder-name')).toBeNull();

    useAgentRosterStore.setState({ harnesses: makeHarnessOverviewsFromDefinitions() });
    await waitFor(() => { expect(line('web')).toBe('Antigravity and Claude Code · about 7 min · needs the internet'); });
  });

  it('after a pick says what the copy writes, and nothing is written until Create and open', async () => {
    const client = fakeClient(EXAMPLES);
    await openAndPick(client);
    expect(screen.getByTestId('try-example-parent').textContent).toBe(PARENT);
    expect(value('try-example-folder-name')).toBe('calc');
    expect(document.activeElement).toBe(screen.getByTestId('try-example-folder-name'));
    const preview = await screen.findByTestId('try-example-preview');
    expect(preview.textContent).toBe(`This creates ${PARENT}/calc with 4 files and makes it a Git repository (1 commit). Nothing else is written.`);
    expect(client.copy.mock.calls.every(([, req]) => req.confirm === false)).toBe(true);

    fireEvent.change(screen.getByTestId('try-example-folder-name'), { target: { value: 'my-calc' } });
    await waitFor(() => { expect(screen.getByTestId('try-example-preview').textContent).toContain(`${PARENT}/my-calc`); });
    const modal = screen.getByTestId('try-example-dialog');
    expect([...modal.querySelectorAll('[data-variant="primary"]')]).toEqual([screen.getByTestId('try-example-create')]);
  });

  it('Create and open copies once, then the New session form has the example project, flow and brief', async () => {
    stubDaemon();
    const client = fakeClient(EXAMPLES);
    await openAndPick(client);
    await screen.findByTestId('try-example-preview');
    fireEvent.click(screen.getByTestId('try-example-create'));

    await screen.findByTestId('new-session-modal');
    const confirmed = client.copy.mock.calls.filter(([, req]) => req.confirm === true);
    expect(confirmed).toEqual([['calc', { parent_path: PARENT, folder_name: 'calc', confirm: true }]]);
    expect(screen.queryByTestId('try-example-dialog')).toBeNull();
    expect(useProjectStore.getState().activeProjectId).toBe('prj_ex');
    await waitFor(() => { expect(value('new-session-project')).toBe('prj_ex'); });
    expect(value('new-session-flow-select')).toBe('tpl_calc');
    expect(value('new-session-brief')).toBe('Add division.');
  });

  it('a refused copy shows its plain sentence and keeps the dialog', async () => {
    const sentence = "'/Users/dev/examples/calc' already exists and is not empty. Pick another folder or another name; nothing was written.";
    const client = fakeClient(EXAMPLES, (id, req) =>
      req.confirm === true
        ? Promise.reject(new Spec002ApiError(409, 'conflict', [{ field: 'folder_name', code: 'folder_not_empty', message: sentence }]))
        : Promise.resolve(answer(req, id)));
    await openAndPick(client);
    await screen.findByTestId('try-example-preview');
    fireEvent.click(screen.getByTestId('try-example-create'));
    expect((await screen.findByTestId('try-example-problem')).textContent).toBe(sentence);
    expect(screen.queryByTestId('try-example-preview')).toBeNull();
    expect(screen.getByTestId('try-example-create').hasAttribute('disabled')).toBe(true);
    expect(client.copy.mock.calls.filter(([, req]) => req.confirm === true)).toHaveLength(1);
    expect(useProjectStore.getState().activeProjectId).toBeNull();
  });

  it("Home's empty line and the Flows Templates heading each open the dialog", async () => {
    const client = fakeClient(EXAMPLES);
    const noop = vi.fn();
    const tpl = flowGraph('tpl_calc');
    const flows: readonly FlowSummary[] = [];
    render(
      <>
        <Shell client={client} />
        <ProjectsSection projects={[]} sessions={[]} activeProjectId={null} loading={false} identityByProject={{}} onAddProject={noop} onOpenProject={noop} onDeleteProject={noop} />
        <FlowsOverviewPage
          savedFlows={flows} createdFlows={[]} deletedFlowIds={new Set<FlowId>()} activeFlowGraph={tpl} templates={[]}
          onOpenActiveGraph={noop} onCreateNewFlow={noop} onOpenCreatedFlow={noop} onOpenSavedFlow={noop} onDuplicateFlow={noop} onDeleteFlow={noop}
          onUseTemplate={noop} onDuplicateTemplate={noop} onDeleteTemplate={noop}
        />
      </>,
    );
    expect(screen.getByTestId('projects-empty-state').textContent).toBe('No projects yet. Pick a local folder to start one, or try an example.');
    expect(screen.getByTestId('projects-try-example').className.split(' ')).toContain('underline');
    fireEvent.click(screen.getByTestId('projects-try-example'));
    await screen.findByTestId('try-example-list');
    fireEvent.click(screen.getByTestId('try-example-cancel'));
    expect(screen.queryByTestId('try-example-dialog')).toBeNull();

    fireEvent.click(screen.getByTestId('flows-try-example'));
    expect(await screen.findByTestId('try-example-list')).toBeTruthy();
  });

  it('without a host neither place offers it', () => {
    const noop = vi.fn();
    render(<ProjectsSection projects={[]} sessions={[]} activeProjectId={null} loading={false} identityByProject={{}} onAddProject={noop} onOpenProject={noop} onDeleteProject={noop} />);
    expect(screen.getByTestId('projects-empty-state').textContent).toBe('No projects yet. Pick a local folder to start one.');
    expect(screen.queryByTestId('projects-try-example')).toBeNull();
  });
});
