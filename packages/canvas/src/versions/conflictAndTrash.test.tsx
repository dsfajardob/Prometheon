import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type {
  AgentProfile,
  ConcurrencyConflictPayload,
  FlowGraph,
  FlowSummary,
  HarnessOverview,
  RecentlyDeletedItem,
} from '@prometheon/contracts';
import {
  createFlowApiClient,
  createSpec002ApiClient,
  createSpec003ApiClient,
  createStarterAgents,
  createVersionsApiClient,
  findBuiltInFlowGraphTemplate,
  parseFlowGraph,
  useAgentRosterStore,
  useAppSettingsStore,
  useFlowGraphStore,
  useNavigationStore,
  useRunTelemetryStore,
} from '@prometheon/domain';
import type { HarnessConfigApiClient, Spec003ApiClient } from '@prometheon/domain';
import { makeHarnessOverviewsFromDefinitions } from '@prometheon/domain/testing';
import { FlowWorkbench } from '../FlowWorkbench';
import { FlowsOverviewPage } from '../flows/FlowsOverviewPage';
import { createDefaultPluginRegistry } from '../registry';
import { AgentsTab } from '../workspace/AgentsTab';

function makeAgentFixture(overrides?: Partial<AgentProfile>): AgentProfile {
  const starter = createStarterAgents()[0];
  if (starter === undefined) {
    throw new Error('Expected at least one starter agent');
  }
  return {
    ...starter,
    id: 'agt_conflict_1',
    name: 'Reviewer Alpha',
    project_id: null,
    ...overrides,
  };
}

function makeFlowFixture(overrides?: Partial<FlowGraph>): FlowGraph {
  const tpl = findBuiltInFlowGraphTemplate('tpl_parallel_fanout');
  return {
    ...tpl,
    id: 'flw_conflict_1',
    name: 'Release Pipeline',
    ui_meta: {
      turns: tpl.ui_meta?.turns ?? [],
      is_template: false,
      template_badge: null,
    },
    ...overrides,
  };
}

function makeStubSpec003Client(): Spec003ApiClient {
  return {
    ...createSpec003ApiClient('http://127.0.0.1:4310'),
    listSessions: vi.fn(async () => []),
    browseDirectory: vi.fn(async () => ({
      current_path: '/workspace',
      parent_path: null,
      is_writable_on_disk: true,
      entries: [],
      shortcuts: [],
    })),
    checkDirectory: vi.fn(async (path: string) => ({
      path,
      canonical_path: path,
      exists: true,
      is_directory: true,
      is_writable_on_disk: true,
      is_git_repo: true,
      git_branch: 'main',
    })),
    createDirectory: vi.fn(async () => ({
      current_path: '/workspace',
      parent_path: null,
      is_writable_on_disk: true,
      entries: [],
      shortcuts: [],
    })),
  };
}

function makeStubHarnessClient(
  overviews: readonly HarnessOverview[],
  overrides?: Partial<HarnessConfigApiClient>,
): HarnessConfigApiClient {
  return {
    listHarnesses: vi.fn(async () => [...overviews]),
    refreshHarnesses: vi.fn(async () => [...overviews]),
    seedDefaultAgents: vi.fn(async () => []),
    getAgentConfigFile: vi.fn(async () => {
      throw new Error('unused');
    }),
    runHarnessCommand: vi.fn(async () => {
      throw new Error('unused');
    }),
    previewHarnessInvocation: vi.fn(async () => {
      throw new Error('unused');
    }),
    listFlowGraphTemplates: vi.fn(async () => []),
    ...overrides,
  };
}

function requestUrl(input: RequestInfo | URL): string {
  if (typeof input === 'string') {
    return input;
  }
  return input instanceof URL ? input.href : input.url;
}

function parseBodyRecord(body: RequestInit['body']): Record<string, unknown> {
  if (typeof body !== 'string') {
    throw new Error('Expected JSON string body');
  }
  const parsed: unknown = JSON.parse(body);
  if (typeof parsed !== 'object' || parsed === null || Array.isArray(parsed)) {
    throw new Error('Expected JSON object body');
  }
  return Object.fromEntries(Object.entries(parsed));
}

function getRequestHeader(
  init: RequestInit | undefined,
  headerName: string,
): string | null {
  const headers = init?.headers;
  if (headers === undefined) {
    return null;
  }
  if (headers instanceof Headers) {
    return headers.get(headerName);
  }
  if (Array.isArray(headers)) {
    const found = headers.find(
      ([k]) => k.toLowerCase() === headerName.toLowerCase(),
    );
    return found?.[1] ?? null;
  }
  for (const [k, v] of Object.entries(headers)) {
    if (k.toLowerCase() === headerName.toLowerCase() && typeof v === 'string') {
      return v;
    }
  }
  return null;
}

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  useAgentRosterStore.getState().reset();
  useRunTelemetryStore.getState().reset();
  useNavigationStore.getState().setActivePage('home');
});

describe('VERSIONS-05 & VERSIONS-07: Concurrency conflict, Undo, and Recently deleted (1440x900)', () => {
  it('runs against the 1440x900 desktop viewport baseline', () => {
    expect(window.innerWidth).toBe(1440);
    expect(window.innerHeight).toBe(900);
  });

  it('detects stale agent save via ETag/If-Match 409, resolves with Keep mine, and supports Undo after save', async () => {
    const initialAgent = makeAgentFixture({ name: 'Reviewer Alpha' });
    const otherWindowAgent = makeAgentFixture({
      name: 'Reviewer Alpha (Window B)',
      role: 'Updated by second tab',
      updated_at_utc_ms: initialAgent.updated_at_utc_ms + 50,
    });
    const conflictPayload: ConcurrencyConflictPayload = {
      current_revision: 3,
      summary: 'Window B renamed the agent and updated role.',
      changes: [
        {
          field: 'name',
          before: 'Reviewer Alpha',
          after: 'Reviewer Alpha (Window B)',
        },
        {
          field: 'role',
          before: initialAgent.role,
          after: 'Updated by second tab',
        },
      ],
    };

    let currentRev = 2;
    let storedAgent: AgentProfile = initialAgent;
    const ifMatchHeaders: Array<string | null> = [];
    const restoreCalls: string[] = [];

    const fetchMock = vi.fn(
      async (input: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
        const url = requestUrl(input);
        const method = init?.method ?? 'GET';

        if (method === 'GET' && url.endsWith(`/api/agents/${initialAgent.id}`)) {
          return new Response(JSON.stringify(storedAgent), {
            status: 200,
            headers: { ETag: `"${String(currentRev)}"` },
          });
        }

        if (method === 'PUT' && url.endsWith(`/api/agents/${initialAgent.id}`)) {
          const ifMatch = getRequestHeader(init, 'If-Match');
          ifMatchHeaders.push(ifMatch);
          if (ifMatch !== `"${String(currentRev)}"`) {
            return new Response(JSON.stringify(conflictPayload), { status: 409 });
          }
          const body = parseBodyRecord(init?.body);
          currentRev += 1;
          storedAgent = {
            ...storedAgent,
            name: typeof body['name'] === 'string' ? body['name'] : storedAgent.name,
            role: typeof body['role'] === 'string' ? body['role'] : storedAgent.role,
            updated_at_utc_ms: storedAgent.updated_at_utc_ms + 100,
          };
          return new Response(JSON.stringify(storedAgent), {
            status: 200,
            headers: { ETag: `"${String(currentRev)}"` },
          });
        }

        if (
          method === 'POST' &&
          url.endsWith(`/api/agents/${initialAgent.id}/versions/3/restore`)
        ) {
          restoreCalls.push(url);
          currentRev = 5;
          storedAgent = otherWindowAgent;
          return new Response(
            JSON.stringify({
              version: {
                revision: 5,
                saved_at_utc_ms: 1_760_000_500_000,
                summary: 'Restored from v3.',
                restored_from: 3,
              },
              definition: otherWindowAgent,
            }),
            { status: 200, headers: { ETag: '"5"' } },
          );
        }

        throw new Error(`Unexpected fetch: ${method} ${url}`);
      },
    );
    vi.stubGlobal('fetch', fetchMock);

    const spec002Client = createSpec002ApiClient('http://127.0.0.1:4310');
    const versionsClient = createVersionsApiClient('http://127.0.0.1:4310');
    const harnesses = makeHarnessOverviewsFromDefinitions();

    useAgentRosterStore.setState({ agents: [initialAgent] });

    const { container } = render(
      <AgentsTab
        projectId={null}
        agents={[initialAgent]}
        harnesses={harnesses}
        spec002Client={spec002Client}
        versionsClient={versionsClient}
        onCreateAgent={vi.fn()}
        onUpdateAgent={(id, req, options) =>
          useAgentRosterStore.getState().updateAgent(spec002Client, id, req, options)
        }
        onDuplicateAgent={vi.fn()}
        onDeleteAgent={vi.fn()}
      />,
    );

    fireEvent.click(screen.getByTestId(`agent-edit-${initialAgent.id}`));

    // Wait for ETag "2" to be captured on GET /api/agents/{id}.
    await waitFor(() => {
      expect(useAgentRosterStore.getState().agentRevisions[initialAgent.id]).toBe(2);
    });

    // Simulate second window saving revision 3 behind our back.
    currentRev = 3;
    storedAgent = otherWindowAgent;

    const nameInput = container.querySelector('#agent-name');
    if (nameInput === null) {
      throw new Error('Expected #agent-name input');
    }
    fireEvent.change(nameInput, { target: { value: 'Reviewer Alpha (My Edit)' } });
    fireEvent.click(screen.getByTestId('agent-form-submit'));

    const dialog = await screen.findByTestId('concurrency-conflict-dialog');
    expect(dialog.textContent).toContain('Window B renamed the agent and updated role.');
    expect(screen.getByTestId('conflict-change-name').textContent).toContain(
      'Reviewer Alpha (Window B)',
    );
    expect(ifMatchHeaders).toEqual(['"2"']);

    // Resolve via "Keep mine" -> re-saves with If-Match: "3".
    fireEvent.click(screen.getByTestId('conflict-keep-mine-button'));

    await waitFor(() => {
      expect(screen.queryByTestId('concurrency-conflict-dialog')).toBeNull();
    });
    expect(ifMatchHeaders).toEqual(['"2"', '"3"']);
    expect(storedAgent.name).toBe('Reviewer Alpha (My Edit)');

    // Undo banner appears after saving on top of revision 3.
    const undoBanner = await screen.findByTestId('versions-undo-banner');
    expect(undoBanner.textContent).toContain('Saved Reviewer Alpha (My Edit).');

    fireEvent.click(screen.getByTestId('undo-action-button'));
    await waitFor(() => {
      expect(restoreCalls).toHaveLength(1);
    });
    expect(useAgentRosterStore.getState().agentRevisions[initialAgent.id]).toBe(5);
  });

  it('detects stale flow save 409, resolves via Take theirs, and supports Undo after subsequent save', async () => {
    const initialFlow = makeFlowFixture({ name: 'Release Pipeline' });
    const remoteFlow = makeFlowFixture({ name: 'Release Pipeline (Remote)' });
    const flowSummary: FlowSummary = {
      id: initialFlow.id,
      name: initialFlow.name,
      description: initialFlow.description,
      node_count: initialFlow.nodes.length,
      edge_count: initialFlow.edges.length,
      updated_at_ms: 1_760_000_000_000,
    };
    const conflictPayload: ConcurrencyConflictPayload = {
      current_revision: 3,
      summary: 'Another window renamed this flow.',
      changes: [
        {
          field: 'name',
          before: 'Release Pipeline',
          after: 'Release Pipeline (Remote)',
        },
      ],
    };

    let currentRev = 2;
    let storedFlow: FlowGraph = initialFlow;
    const ifMatchHeaders: Array<string | null> = [];
    const restoreCalls: string[] = [];

    const fetchMock = vi.fn(
      async (input: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
        const url = requestUrl(input);
        const method = init?.method ?? 'GET';

        if (method === 'GET' && url.replace('?include_archived=true', '').endsWith('/api/flows')) {
          return new Response(
            JSON.stringify([{ ...flowSummary, name: storedFlow.name }]),
            { status: 200 },
          );
        }
        if (method === 'GET' && url.endsWith(`/api/flows/${initialFlow.id}`)) {
          return new Response(JSON.stringify(storedFlow), {
            status: 200,
            headers: { ETag: `"${String(currentRev)}"` },
          });
        }
        if (method === 'PUT' && url.endsWith(`/api/flows/${initialFlow.id}`)) {
          const ifMatch = getRequestHeader(init, 'If-Match');
          ifMatchHeaders.push(ifMatch);
          if (ifMatch !== `"${String(currentRev)}"`) {
            return new Response(JSON.stringify(conflictPayload), { status: 409 });
          }
          const rawBody: unknown = typeof init?.body === 'string' ? JSON.parse(init.body) : null;
          currentRev += 1;
          storedFlow = parseFlowGraph(rawBody, 'FlowGraph');
          return new Response(JSON.stringify(storedFlow), {
            status: 200,
            headers: { ETag: `"${String(currentRev)}"` },
          });
        }
        if (
          method === 'POST' &&
          url.endsWith(`/api/flows/${initialFlow.id}/versions/3/restore`)
        ) {
          restoreCalls.push(url);
          currentRev = 5;
          storedFlow = remoteFlow;
          return new Response(
            JSON.stringify({
              version: {
                revision: 5,
                saved_at_utc_ms: 1_760_000_600_000,
                summary: 'Restored from v3.',
                restored_from: 3,
              },
              definition: remoteFlow,
            }),
            { status: 200, headers: { ETag: '"5"' } },
          );
        }
        if (method === 'GET' && url.replace('?include_archived=true', '').endsWith('/api/projects')) {
          return new Response(JSON.stringify([]), { status: 200 });
        }
        if (method === 'GET' && url.replace('?include_archived=true', '').endsWith('/api/agents')) {
          return new Response(JSON.stringify([makeAgentFixture()]), { status: 200 });
        }
        if (method === 'GET' && url.endsWith('/api/sessions')) {
          return new Response(JSON.stringify([]), { status: 200 });
        }
        throw new Error(`Unexpected fetch: ${method} ${url}`);
      },
    );
    vi.stubGlobal('fetch', fetchMock);

    const apiClient = createFlowApiClient('http://127.0.0.1:4310');
    const spec002Client = createSpec002ApiClient('http://127.0.0.1:4310');
    const spec003Client = makeStubSpec003Client();
    const harnessClient = makeStubHarnessClient(
      makeHarnessOverviewsFromDefinitions(),
    );
    const versionsClient = createVersionsApiClient('http://127.0.0.1:4310');

    render(
      <FlowWorkbench
        apiBaseUrl="http://127.0.0.1:4310"
        apiClient={apiClient}
        spec002Client={spec002Client}
        spec003Client={spec003Client}
        harnessClient={harnessClient}
        versionsClient={versionsClient}
        registry={createDefaultPluginRegistry()}
      />,
    );
    fireEvent.click(screen.getByTestId('nav-item-flows'));

    // Open saved flow from directory -> captures ETag "2".
    const openBtn = await screen.findByTestId(
      `open-created-flow-${initialFlow.id}`,
    );
    fireEvent.click(openBtn);

    await waitFor(() => {
      expect(useFlowGraphStore.getState().loadedRevision).toBe(2);
    });

    // Simulate remote save advancing server to revision 3.
    currentRev = 3;
    storedFlow = remoteFlow;

    act(() => {
      useFlowGraphStore
        .getState()
        .setMetadata('Release Pipeline (Local)', initialFlow.description);
    });
    fireEvent.click(await screen.findByTestId('toolbar-save'));

    const dialog = await screen.findByTestId('concurrency-conflict-dialog');
    expect(dialog.textContent).toContain('Another window renamed this flow.');
    expect(ifMatchHeaders).toEqual(['"2"']);

    // Resolve via "Take theirs" -> reloads remote flow (rev 3).
    fireEvent.click(screen.getByTestId('conflict-take-theirs-button'));
    await waitFor(() => {
      expect(screen.queryByTestId('concurrency-conflict-dialog')).toBeNull();
    });
    expect(useFlowGraphStore.getState().name).toBe('Release Pipeline (Remote)');
    expect(useFlowGraphStore.getState().loadedRevision).toBe(3);

    // Save a follow-up change against rev 3 -> succeeds with If-Match: "3" and offers Undo.
    act(() => {
      useFlowGraphStore
        .getState()
        .setMetadata('Release Pipeline (v4)', initialFlow.description);
    });
    fireEvent.click(screen.getByTestId('toolbar-save'));

    const undoBanner = await screen.findByTestId('versions-undo-banner');
    expect(undoBanner.textContent).toContain('Saved Release Pipeline (v4).');
    expect(ifMatchHeaders).toEqual(['"2"', '"3"']);

    fireEvent.click(screen.getByTestId('undo-action-button'));
    await waitFor(() => {
      expect(restoreCalls).toHaveLength(1);
    });
    expect(useFlowGraphStore.getState().name).toBe('Release Pipeline (Remote)');
    expect(useFlowGraphStore.getState().loadedRevision).toBe(5);
  });

  it('opens RecentlyDeletedDrawer from AgentsTab ActionMenu, handles 409 name conflict, restores, purges with confirmation, and supports delete Undo', async () => {
    const activeAgent = makeAgentFixture({
      id: 'agt_active_1',
      name: 'Reviewer Alpha',
      project_id: null,
    });
    const conflictingTrashAgent = makeAgentFixture({
      id: 'agt_trash_conflict',
      name: 'Reviewer Alpha',
      project_id: null,
    });
    const restorableFlow = makeFlowFixture({
      id: 'flw_trash_1',
      name: 'Old Release Flow',
    });

    let deletedItems: RecentlyDeletedItem[] = [
      {
        kind: 'agent',
        id: conflictingTrashAgent.id,
        name: conflictingTrashAgent.name,
        deleted_at_utc_ms: 1_760_000_100_000,
      },
      {
        kind: 'flow',
        id: restorableFlow.id,
        name: restorableFlow.name,
        deleted_at_utc_ms: 1_760_000_300_000,
      },
      {
        kind: 'agent',
        id: 'agt_purge_me',
        name: 'Scratch Agent',
        deleted_at_utc_ms: 1_760_000_200_000,
      },
    ];

    const purgedCalls: string[] = [];
    const fetchMock = vi.fn(
      async (input: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
        const url = requestUrl(input);
        const method = init?.method ?? 'GET';

        if (method === 'GET' && url.endsWith('/api/deleted-items')) {
          return new Response(JSON.stringify(deletedItems), { status: 200 });
        }
        if (
          method === 'POST' &&
          url.endsWith(`/api/deleted-items/agent/${conflictingTrashAgent.id}/restore`)
        ) {
          return new Response(
            JSON.stringify({
              status: 409,
              detail: "An agent named 'Reviewer Alpha' already exists.",
              fields: [
                {
                  field: 'name',
                  code: 'duplicate_name',
                  message: "An agent named 'Reviewer Alpha' already exists.",
                },
              ],
            }),
            { status: 409 },
          );
        }
        if (
          method === 'POST' &&
          url.endsWith(`/api/deleted-items/flow/${restorableFlow.id}/restore`)
        ) {
          deletedItems = deletedItems.filter((i) => i.id !== restorableFlow.id);
          return new Response(JSON.stringify(restorableFlow), { status: 200 });
        }
        if (
          method === 'DELETE' &&
          url.endsWith('/api/deleted-items/agent/agt_purge_me')
        ) {
          purgedCalls.push(url);
          deletedItems = deletedItems.filter((i) => i.id !== 'agt_purge_me');
          return new Response(null, { status: 204 });
        }
        if (
          method === 'DELETE' &&
          url.endsWith(`/api/agents/${activeAgent.id}`)
        ) {
          return new Response(null, { status: 204 });
        }
        if (
          method === 'POST' &&
          url.endsWith(`/api/deleted-items/agent/${activeAgent.id}/restore`)
        ) {
          return new Response(JSON.stringify(activeAgent), { status: 200 });
        }
        throw new Error(`Unexpected fetch: ${method} ${url}`);
      },
    );
    vi.stubGlobal('fetch', fetchMock);

    const spec002Client = createSpec002ApiClient('http://127.0.0.1:4310');
    const versionsClient = createVersionsApiClient('http://127.0.0.1:4310');
    useAgentRosterStore.setState({ agents: [activeAgent] });

    function AgentsHarness(): ReturnType<typeof AgentsTab> {
      const agents = useAgentRosterStore((s) => s.agents);
      return (
        <AgentsTab
          projectId={null}
          agents={agents}
          harnesses={makeHarnessOverviewsFromDefinitions()}
          spec002Client={spec002Client}
          versionsClient={versionsClient}
          onCreateAgent={vi.fn()}
          onUpdateAgent={vi.fn()}
          onDuplicateAgent={vi.fn()}
          onDeleteAgent={(id) =>
            useAgentRosterStore.getState().deleteAgent(spec002Client, id)
          }
        />
      );
    }

    render(<AgentsHarness />);

    // Open Recently deleted from ActionMenu.
    fireEvent.click(screen.getByTestId('agents-more-actions'));
    fireEvent.click(screen.getByTestId('agents-recently-deleted-button'));

    const list = await screen.findByTestId('recently-deleted-list');
    const rows = within(list).getAllByRole('listitem');
    expect(rows.map((r) => r.getAttribute('data-testid'))).toEqual([
      `deleted-item-flow-${restorableFlow.id}`,
      'deleted-item-agent-agt_purge_me',
      `deleted-item-agent-${conflictingTrashAgent.id}`,
    ]);

    // 409 name conflict surfaces cleanly inside the drawer.
    fireEvent.click(
      screen.getByTestId(`restore-deleted-agent-${conflictingTrashAgent.id}`),
    );
    const conflictErr = await screen.findByTestId('recently-deleted-error');
    expect(conflictErr.textContent).toContain(
      "An agent named 'Reviewer Alpha' already exists.",
    );

    // Restore non-conflicting item removes it from the drawer.
    fireEvent.click(
      screen.getByTestId(`restore-deleted-flow-${restorableFlow.id}`),
    );
    await waitFor(() => {
      expect(
        screen.queryByTestId(`deleted-item-flow-${restorableFlow.id}`),
      ).toBeNull();
    });

    // Delete for good asks for confirmation before purging.
    fireEvent.click(screen.getByTestId('purge-deleted-agent-agt_purge_me'));
    await screen.findByTestId('purge-confirm-dialog');
    expect(purgedCalls).toHaveLength(0);

    fireEvent.click(screen.getByTestId('purge-confirm-button'));
    await waitFor(() => {
      expect(purgedCalls).toHaveLength(1);
    });
    expect(screen.queryByTestId('deleted-item-agent-agt_purge_me')).toBeNull();

    // Close drawer, delete global agent, and click Undo to restore.
    fireEvent.click(screen.getByLabelText('Close drawer'));
    fireEvent.click(screen.getByTestId(`agent-actions-menu-${activeAgent.id}`));
    fireEvent.click(screen.getByTestId(`agent-delete-${activeAgent.id}`));
    fireEvent.click(screen.getByTestId('delete-impact-confirm'));

    await waitFor(() => {
      expect(screen.queryByTestId(`agent-card-${activeAgent.id}`)).toBeNull();
    });
    const undoBanner = await screen.findByTestId('versions-undo-banner');
    expect(undoBanner.textContent).toContain('Deleted Reviewer Alpha.');

    fireEvent.click(screen.getByTestId('undo-action-button'));
    await screen.findByTestId(`agent-card-${activeAgent.id}`);
  });

  it('opens RecentlyDeletedDrawer from FlowsOverviewPage and supports Undo after deleting a flow in FlowWorkbench', async () => {
    const flow = makeFlowFixture({ id: 'flw_delete_undo', name: 'Deploy Flow' });
    const summary: FlowSummary = {
      id: flow.id,
      name: flow.name,
      description: flow.description,
      node_count: flow.nodes.length,
      edge_count: flow.edges.length,
      updated_at_ms: 1_760_000_000_000,
    };

    const versionsClient = createVersionsApiClient('http://127.0.0.1:4310');
    const deletedFlowCalls: string[] = [];

    const fetchMock = vi.fn(
      async (input: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
        const url = requestUrl(input);
        const method = init?.method ?? 'GET';
        if (method === 'GET' && url.endsWith('/api/deleted-items')) {
          return new Response(
            JSON.stringify([
              {
                kind: 'flow',
                id: 'flw_in_trash',
                name: 'Archived Flow',
                deleted_at_utc_ms: 1_760_000_000_000,
              },
            ]),
            { status: 200 },
          );
        }
        if (method === 'GET' && url.replace('?include_archived=true', '').endsWith('/api/flows')) {
          return new Response(
            JSON.stringify(deletedFlowCalls.length > 0 ? [] : [summary]),
            { status: 200 },
          );
        }
        if (method === 'POST' && url.endsWith(`/api/deleted-items/flow/${flow.id}/restore`)) {
          return new Response(JSON.stringify(flow), { status: 200 });
        }
        if (method === 'GET' && url.replace('?include_archived=true', '').endsWith('/api/projects')) {
          return new Response(JSON.stringify([]), { status: 200 });
        }
        if (method === 'GET' && url.replace('?include_archived=true', '').endsWith('/api/agents')) {
          return new Response(JSON.stringify([]), { status: 200 });
        }
        if (method === 'GET' && url.endsWith('/api/sessions')) {
          return new Response(JSON.stringify([]), { status: 200 });
        }
        throw new Error(`Unexpected fetch: ${method} ${url}`);
      },
    );
    vi.stubGlobal('fetch', fetchMock);

    // 1) Standalone FlowsOverviewPage opens RecentlyDeletedDrawer from header button.
    const { unmount } = render(
      <FlowsOverviewPage
        savedFlows={[summary]}
        createdFlows={[flow]}
        deletedFlowIds={new Set()}
        activeFlowGraph={flow}
        templates={[]}
        apiBaseUrl="http://127.0.0.1:4310"
        versionsClient={versionsClient}
        onOpenActiveGraph={vi.fn()}
        onCreateNewFlow={vi.fn()}
        onOpenCreatedFlow={vi.fn()}
        onOpenSavedFlow={vi.fn()}
        onDuplicateFlow={vi.fn()}
        onDeleteFlow={vi.fn()}
        onUseTemplate={vi.fn()}
        onDuplicateTemplate={vi.fn()}
        onDeleteTemplate={vi.fn()}
      />,
    );

    fireEvent.click(screen.getByTestId('flows-recently-deleted-button'));
    await screen.findByTestId('deleted-item-flow-flw_in_trash');
    unmount();

    // 2) Deleting a flow in FlowWorkbench shows Undo banner and restores on click.
    const apiClient = createFlowApiClient('http://127.0.0.1:4310');
    const harnessClient = makeStubHarnessClient(
      makeHarnessOverviewsFromDefinitions(),
      {
        deleteFlow: vi.fn(async (id: string) => {
          deletedFlowCalls.push(id);
        }),
      },
    );

    render(
      <FlowWorkbench
        apiBaseUrl="http://127.0.0.1:4310"
        apiClient={apiClient}
        spec002Client={createSpec002ApiClient('http://127.0.0.1:4310')}
        spec003Client={makeStubSpec003Client()}
        harnessClient={harnessClient}
        versionsClient={versionsClient}
        registry={createDefaultPluginRegistry()}
      />,
    );
    fireEvent.click(screen.getByTestId('nav-item-flows'));

    await screen.findByTestId(`created-flow-card-${flow.id}`);
    fireEvent.click(screen.getByTestId(`created-flow-menu-${flow.id}`));
    fireEvent.click(screen.getByTestId(`delete-created-flow-${flow.id}`));
    fireEvent.click(await screen.findByTestId('delete-impact-confirm'));

    await waitFor(() => {
      expect(screen.queryByTestId(`created-flow-card-${flow.id}`)).toBeNull();
    });
    expect(deletedFlowCalls).toEqual([flow.id]);

    const undoBanner = await screen.findByTestId('versions-undo-banner');
    expect(undoBanner.textContent).toContain('Deleted Deploy Flow.');

    fireEvent.click(screen.getByTestId('undo-action-button'));
    await screen.findByTestId(`created-flow-card-${flow.id}`);
  });

  it.each([
    ['the daemon deletes it at once and Undo brings it back', false],
    ['the daemon refuses: its error shows, the flow stays and no Undo is offered', true],
  ] as const)('deleting a saved, clean flow with "Ask before deleting a flow" off: %s', async (_name, refuse) => {
    useAppSettingsStore.setState({ settings: { confirmations: { skip: ['delete_flow'] } } });
    const flow = makeFlowFixture({ id: 'flw_skip_delete', name: 'Nightly Flow' });
    const summary: FlowSummary = {
      id: flow.id, name: flow.name, description: flow.description,
      node_count: flow.nodes.length, edge_count: flow.edges.length, updated_at_ms: 1_760_000_000_000,
    };
    let deleted = false;
    vi.stubGlobal('fetch', vi.fn(async (input: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
      const url = requestUrl(input);
      const method = init?.method ?? 'GET';
      if (method === 'GET' && url.replace('?include_archived=true', '').endsWith('/api/flows')) return new Response(JSON.stringify(deleted ? [] : [summary]), { status: 200 });
      if (method === 'POST' && url.endsWith(`/api/deleted-items/flow/${flow.id}/restore`)) { deleted = false; return new Response(JSON.stringify(flow), { status: 200 }); }
      if (method === 'GET' && (url.replace('?include_archived=true', '').endsWith('/api/projects') || url.replace('?include_archived=true', '').endsWith('/api/agents') || url.endsWith('/api/sessions'))) return new Response('[]', { status: 200 });
      throw new Error(`Unexpected fetch: ${method} ${url}`);
    }));
    const deleteFlow = vi.fn(async (): Promise<void> => {
      if (refuse) throw new Error('Nightly Flow is used by a running session.');
      deleted = true;
    });
    try {
      render(
        <FlowWorkbench
          apiBaseUrl="http://127.0.0.1:4310"
          apiClient={createFlowApiClient('http://127.0.0.1:4310')}
          spec002Client={createSpec002ApiClient('http://127.0.0.1:4310')}
          spec003Client={makeStubSpec003Client()}
          harnessClient={makeStubHarnessClient(makeHarnessOverviewsFromDefinitions(), { deleteFlow })}
          versionsClient={createVersionsApiClient('http://127.0.0.1:4310')}
          registry={createDefaultPluginRegistry()}
        />,
      );
      fireEvent.click(screen.getByTestId('nav-item-flows'));
      await screen.findByTestId(`created-flow-card-${flow.id}`);
      fireEvent.click(screen.getByTestId(`created-flow-menu-${flow.id}`));
      fireEvent.click(screen.getByTestId(`delete-created-flow-${flow.id}`));
      expect(screen.queryByTestId('flow-confirm-modal')).toBeNull();
      await waitFor(() => { expect(deleteFlow).toHaveBeenCalledWith(flow.id); });

      if (refuse) {
        expect((await screen.findByTestId('flows-overview-error-banner')).textContent).toContain('used by a running session');
        expect(screen.getByTestId(`created-flow-card-${flow.id}`)).toBeTruthy();
        expect(screen.queryByTestId('versions-undo-banner')).toBeNull();
        return;
      }
      await waitFor(() => { expect(screen.queryByTestId(`created-flow-card-${flow.id}`)).toBeNull(); });
      expect((await screen.findByTestId('versions-undo-banner')).textContent).toContain('Deleted Nightly Flow.');
      fireEvent.click(screen.getByTestId('undo-action-button'));
      await screen.findByTestId(`created-flow-card-${flow.id}`);
    } finally {
      useAppSettingsStore.setState({ settings: {} });
    }
  });
});
