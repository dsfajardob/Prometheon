import {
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
  EntityVersionDetail,
  EntityVersionSummary,
  FlowGraph,
  HarnessOverview,
  PromptTarget,
  VersionDiffResponse,
} from '@prometheon/contracts';
import {
  createFlowApiClient,
  createSpec002ApiClient,
  createStarterAgents,
  createVersionsApiClient,
  findBuiltInFlowGraphTemplate,
  useFlowGraphStore,
  usePluginsStore,
} from '@prometheon/domain';
import type { FlowApiClient, Spec002ApiClient, VersionsApiClient } from '@prometheon/domain';
import { makeHarnessOverviewsFromDefinitions } from '@prometheon/domain/testing';
import { createDefaultPluginRegistry } from '../registry';
import { DedicatedFlowGraphView } from '../flows/DedicatedFlowGraphView';
import { AgentsTab } from '../workspace/AgentsTab';
import { VersionHistoryDrawer } from './VersionHistoryDrawer';

function makeAgentFixture(): AgentProfile {
  const starter = createStarterAgents()[0];
  if (starter === undefined) {
    throw new Error('Expected at least one starter agent');
  }
  return {
    ...starter,
    id: 'agt_version_test_1',
    name: 'Reviewer Alpha',
  };
}

function makeFlowFixture(): FlowGraph {
  const tpl = findBuiltInFlowGraphTemplate('tpl_parallel_fanout');
  return {
    ...tpl,
    id: 'flw_version_test_1',
    name: 'Release Pipeline',
    ui_meta: {
      turns: tpl.ui_meta?.turns ?? [],
      is_template: false,
      template_badge: null,
    },
  };
}

function makeStatefulVersionsClient(
  initialVersions: readonly EntityVersionSummary[],
  diffsByPair: Readonly<Record<string, VersionDiffResponse>>,
): VersionsApiClient {
  let versions: EntityVersionSummary[] = [...initialVersions];
  return {
    listVersions: vi.fn(async () => [...versions]),
    getVersion: vi.fn(async (_kind, _id, revision) => {
      const found = versions.find((v) => v.revision === revision) ?? versions[0];
      if (found === undefined) {
        throw new Error(`Version ${String(revision)} not found`);
      }
      return {
        version: found,
        definition: { revision: found.revision },
      };
    }),
    diffVersions: vi.fn(async (_kind, _id, from, to) => {
      const key = `${String(from)}->${String(to)}`;
      return (
        diffsByPair[key] ?? {
          from,
          to,
          entries: [],
        }
      );
    }),
    restoreVersion: vi.fn(async (_kind, _id, revision) => {
      const latestRev = versions[0]?.revision ?? 0;
      const newRev = latestRev + 1;
      const created: EntityVersionSummary = {
        revision: newRev,
        saved_at_utc_ms: 1_760_000_900_000,
        summary: `Restored from v${String(revision)}.`,
        restored_from: revision,
      };
      // Prepend restored version while keeping all newer & older revisions intact.
      versions = [created, ...versions];
      return {
        version: created,
        definition: { restored_from: revision },
      };
    }),
    listDeletedItems: vi.fn(async () => []),
    restoreDeletedItem: vi.fn(async () => makeAgentFixture()),
    purgeDeletedItem: vi.fn(async () => undefined),
  };
}

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe('VersionHistoryDrawer & VERSIONS-04 wiring (1440x900)', () => {
  it('runs against the 1440x900 desktop viewport baseline', () => {
    expect(window.innerWidth).toBe(1440);
    expect(window.innerHeight).toBe(900);
  });

  it('lists versions newest first with summaries, restored_from notes, side-by-side diffs, and restores as a new version without dropping newer versions', async () => {
    const initialVersions: EntityVersionSummary[] = [
      {
        revision: 3,
        saved_at_utc_ms: 1_760_000_300_000,
        summary: 'Updated main prompt and restored settings.',
        restored_from: 1,
      },
      {
        revision: 2,
        saved_at_utc_ms: 1_760_000_200_000,
        summary: 'Changed model from sonnet to opus.',
      },
      {
        revision: 1,
        saved_at_utc_ms: 1_760_000_100_000,
        summary: 'First kept version.',
      },
    ];
    const diffs: Record<string, VersionDiffResponse> = {
      '2->3': {
        from: 2,
        to: 3,
        entries: [
          {
            field: 'runtime.main_prompt',
            before: 'Check tests only',
            after: 'Check tests and security invariants',
          },
        ],
      },
      '1->2': {
        from: 1,
        to: 2,
        entries: [
          {
            field: 'runtime.model',
            before: 'claude-sonnet-4-6',
            after: 'claude-opus-4-6',
          },
          {
            field: 'budgets.max_turns',
            before: null,
            after: '40',
          },
        ],
      },
    };
    const client = makeStatefulVersionsClient(initialVersions, diffs);
    const onRestored = vi.fn<(detail: EntityVersionDetail) => void>();

    render(
      <VersionHistoryDrawer
        kind="agent"
        entityId="agt_version_test_1"
        entityName="Reviewer Alpha"
        apiBaseUrl="http://127.0.0.1:4310"
        versionsClient={client}
        onClose={vi.fn()}
        onRestored={onRestored}
      />,
    );

    const list = await screen.findByTestId('version-history-list');
    const items = within(list).getAllByRole('button');
    expect(items).toHaveLength(3);
    expect(items[0]?.getAttribute('data-testid')).toBe('version-item-3');
    expect(items[1]?.getAttribute('data-testid')).toBe('version-item-2');
    expect(items[2]?.getAttribute('data-testid')).toBe('version-item-1');

    expect(screen.getByTestId('version-restored-from-3').textContent).toContain(
      'Restored from v1',
    );
    expect(list.textContent).toContain('Changed model from sonnet to opus.');
    expect(list.textContent).toContain('First kept version.');

    // Initial diff compares v2 -> v3
    const initialEntry = await screen.findByTestId(
      'version-diff-entry-runtime.main_prompt',
    );
    expect(initialEntry.textContent).toContain('Check tests only');
    expect(initialEntry.textContent).toContain(
      'Check tests and security invariants',
    );

    // Select any two versions: from v1 to v2
    fireEvent.change(screen.getByTestId('version-diff-from-select'), {
      target: { value: '1' },
    });
    fireEvent.change(screen.getByTestId('version-diff-to-select'), {
      target: { value: '2' },
    });

    const modelEntry = await screen.findByTestId(
      'version-diff-entry-runtime.model',
    );
    expect(modelEntry.textContent).toContain('Before');
    expect(modelEntry.textContent).toContain('claude-sonnet-4-6');
    expect(modelEntry.textContent).toContain('After');
    expect(modelEntry.textContent).toContain('claude-opus-4-6');

    const turnsEntry = await screen.findByTestId(
      'version-diff-entry-budgets.max_turns',
    );
    expect(turnsEntry.textContent).toContain('—');
    expect(turnsEntry.textContent).toContain('40');

    // Select historical revision v1 and restore as a new version
    fireEvent.click(screen.getByTestId('version-item-1'));
    const restoreBtn = screen.getByTestId('version-restore-button');
    expect(restoreBtn.hasAttribute('disabled')).toBe(false);
    fireEvent.click(restoreBtn);

    await waitFor(() => {
      expect(onRestored).toHaveBeenCalledTimes(1);
    });
    expect(onRestored.mock.calls[0]?.[0].version.revision).toBe(4);
    expect(onRestored.mock.calls[0]?.[0].version.restored_from).toBe(1);

    // Newer versions (v3, v2) remain in the list alongside the new v4
    const updatedItems = within(
      screen.getByTestId('version-history-list'),
    ).getAllByRole('button');
    expect(updatedItems.map((el) => el.getAttribute('data-testid'))).toEqual([
      'version-item-4',
      'version-item-3',
      'version-item-2',
      'version-item-1',
    ]);
  });

  it('opens VersionHistoryDrawer from InsideAgentEditor via AgentsTab and reloads restored agent', async () => {
    const agent = makeAgentFixture();
    const restoredAgent: AgentProfile = {
      ...agent,
      name: 'Reviewer Alpha Restored',
      updated_at_utc_ms: agent.updated_at_utc_ms + 5000,
    };
    const harnesses: readonly HarnessOverview[] =
      makeHarnessOverviewsFromDefinitions();
    const versionsClient = makeStatefulVersionsClient(
      [
        {
          revision: 2,
          saved_at_utc_ms: 1_760_000_200_000,
          summary: 'Renamed agent.',
        },
        {
          revision: 1,
          saved_at_utc_ms: 1_760_000_100_000,
          summary: 'First kept version.',
        },
      ],
      {},
    );
    const getAgentMock = vi.fn(async () => restoredAgent);
    const spec002Client: Spec002ApiClient = {
      ...createSpec002ApiClient('http://127.0.0.1:4310'),
      getAgent: getAgentMock,
    };
    const onAgentRestored = vi.fn();

    render(
      <AgentsTab
        projectId={null}
        agents={[agent]}
        harnesses={harnesses}
        onCreateAgent={vi.fn()}
        onUpdateAgent={vi.fn()}
        onDuplicateAgent={vi.fn()}
        onDeleteAgent={vi.fn()}
        versionsClient={versionsClient}
        spec002Client={spec002Client}
        onAgentRestored={onAgentRestored}
      />,
    );

    // Open InsideAgentEditor for the agent
    fireEvent.click(screen.getByTestId(`agent-actions-menu-${agent.id}`));
    fireEvent.click(screen.getByTestId(`agent-edit-${agent.id}`));
    expect(screen.getByTestId('inside-agent-editor')).toBeDefined();

    // Open Version history via page header ActionMenu
    fireEvent.click(screen.getByTestId('agent-editor-more-actions'));
    fireEvent.click(screen.getByTestId('agent-editor-versions-btn'));

    const drawer = await screen.findByTestId('version-history-drawer');
    expect(drawer.textContent).toContain('Reviewer Alpha');
    await screen.findByTestId('version-item-1');

    fireEvent.click(screen.getByTestId('version-item-1'));
    fireEvent.click(screen.getByTestId('version-restore-button'));

    await waitFor(() => {
      expect(onAgentRestored).toHaveBeenCalledTimes(1);
    });
    expect(getAgentMock).toHaveBeenCalledWith(agent.id);
  });

  it('opens VersionHistoryDrawer from DedicatedFlowGraphView toolbar ActionMenu and reloads flow graph on restore', async () => {
    const initialFlow = makeFlowFixture();
    const restoredFlow: FlowGraph = {
      ...initialFlow,
      name: 'Release Pipeline (Restored)',
    };
    useFlowGraphStore.getState().loadFlow(initialFlow);

    const versionsClient = makeStatefulVersionsClient(
      [
        {
          revision: 2,
          saved_at_utc_ms: 1_760_000_200_000,
          summary: 'Added review step.',
        },
        {
          revision: 1,
          saved_at_utc_ms: 1_760_000_100_000,
          summary: 'First kept version.',
        },
      ],
      {},
    );
    const getFlowMock = vi.fn(async () => restoredFlow);
    const flowClient: FlowApiClient = {
      ...createFlowApiClient('http://127.0.0.1:4310'),
      getFlow: getFlowMock,
    };
    const onRefreshSavedFlows = vi.fn();
    const onFlowRestored = vi.fn();

    render(
      <DedicatedFlowGraphView
        registry={createDefaultPluginRegistry()}
        apiBaseUrl="http://127.0.0.1:4310"
        rosterAgents={[makeAgentFixture()]}
        savedFlows={[]}
        edgeMode="Forward"
        edgeInteraction="OutputHandoff"
        activeTurnFilter={null}
        hideTalkLines={false}
        isSaving={false}
        isStartingRun={false}
        isCancellingRun={false}
        selectedNode={null}
        bannerTitle=""
        bannerMessages={[]}
        canDismissBanner={false}
        onBackToFlows={vi.fn()}
        onChangeEdgeMode={vi.fn()}
        onChangeEdgeInteraction={vi.fn()}
        onChangeTurnFilter={vi.fn()}
        onToggleHideTalkLines={vi.fn()}
        onRefreshSavedFlows={onRefreshSavedFlows}
        onSave={vi.fn()}
        onRun={vi.fn(async () => undefined)}
        onCancel={vi.fn()}
        onBrowseDirectory={vi.fn(async () => ({
          current_path: '/workspace',
          parent_path: null,
          is_writable_on_disk: true,
          entries: [],
          shortcuts: [],
        }))}
        onCloseInspector={vi.fn()}
        onUpdateNode={vi.fn()}
        onDeleteNode={vi.fn()}
        onDismissBanner={vi.fn()}
        versionsClient={versionsClient}
        flowClient={flowClient}
        onFlowRestored={onFlowRestored}
      />,
    );

    fireEvent.click(screen.getByTestId('toolbar-more-actions'));
    fireEvent.click(screen.getByTestId('toolbar-version-history'));

    const drawer = await screen.findByTestId('version-history-drawer');
    expect(drawer.textContent).toContain('Release Pipeline');
    await screen.findByTestId('version-item-1');

    fireEvent.click(screen.getByTestId('version-item-1'));
    fireEvent.click(screen.getByTestId('version-restore-button'));

    await waitFor(() => {
      expect(onFlowRestored).toHaveBeenCalledTimes(1);
    });
    expect(getFlowMock).toHaveBeenCalledWith(initialFlow.id);
    expect(onRefreshSavedFlows).toHaveBeenCalledTimes(1);
    expect(useFlowGraphStore.getState().name).toBe('Release Pipeline (Restored)');
  });

  it('calls expected daemon endpoints from createVersionsApiClient', async () => {
    const fetchMock = vi.fn<typeof fetch>();
    vi.stubGlobal('fetch', fetchMock);

    fetchMock
      .mockResolvedValueOnce(
        new Response(
          JSON.stringify([
            {
              revision: 2,
              saved_at_utc_ms: 2000,
              summary: 'Changed name.',
            },
          ]),
          { status: 200 },
        ),
      )
      .mockResolvedValueOnce(
        new Response(
          JSON.stringify({
            from: 1,
            to: 2,
            entries: [{ field: 'name', before: 'Old', after: 'New' }],
          }),
          { status: 200 },
        ),
      )
      .mockResolvedValueOnce(
        new Response(
          JSON.stringify({
            version: {
              revision: 3,
              saved_at_utc_ms: 3000,
              summary: 'Restored from v1.',
              restored_from: 1,
            },
            definition: { name: 'Old' },
          }),
          { status: 200 },
        ),
      )
      .mockResolvedValueOnce(
        new Response(
          JSON.stringify([
            {
              kind: 'agent',
              id: 'agt_deleted',
              name: 'Deleted Agent',
              deleted_at_utc_ms: 4000,
            },
          ]),
          { status: 200 },
        ),
      )
      .mockResolvedValueOnce(new Response(null, { status: 204 }));

    const client = createVersionsApiClient('http://127.0.0.1:4310/');
    const versions = await client.listVersions('flow', 'flw_1');
    expect(versions).toHaveLength(1);
    expect(fetchMock.mock.calls[0]?.[0]).toBe(
      'http://127.0.0.1:4310/api/flows/flw_1/versions',
    );

    const diff = await client.diffVersions('flow', 'flw_1', 1, 2);
    expect(diff.entries[0]?.field).toBe('name');
    expect(fetchMock.mock.calls[1]?.[0]).toBe(
      'http://127.0.0.1:4310/api/flows/flw_1/versions/diff?from=1&to=2',
    );

    const restored = await client.restoreVersion('agent', 'agt_1', 1);
    expect(restored.version.restored_from).toBe(1);
    expect(fetchMock.mock.calls[2]?.[0]).toBe(
      'http://127.0.0.1:4310/api/agents/agt_1/versions/1/restore',
    );

    const deleted = await client.listDeletedItems();
    expect(deleted[0]?.id).toBe('agt_deleted');
    expect(fetchMock.mock.calls[3]?.[0]).toBe(
      'http://127.0.0.1:4310/api/deleted-items',
    );

    await client.purgeDeletedItem('agent', 'agt_deleted');
    expect(fetchMock.mock.calls[4]?.[0]).toBe(
      'http://127.0.0.1:4310/api/deleted-items/agent/agt_deleted',
    );

    fetchMock.mockResolvedValueOnce(
      new Response(
        JSON.stringify([
          {
            revision: 2,
            saved_at_utc_ms: 5000,
            summary: 'Edited main prompt.',
            origin: { kind: 'manual_edit' },
            prompt_change: {
              field: 'runtime.main_prompt',
              before: 'Old prompt',
              after: 'New prompt',
            },
          },
        ]),
        { status: 200 },
      ),
    );
    const promptHistory = await client.listPromptHistory?.({
      kind: 'agent_main_prompt',
      agent_id: 'agt_1',
    });
    expect(promptHistory).toHaveLength(1);
    expect(promptHistory?.[0]?.origin).toEqual({ kind: 'manual_edit' });
    expect(promptHistory?.[0]?.prompt_change?.after).toBe('New prompt');
    expect(fetchMock.mock.calls[5]?.[0]).toBe(
      'http://127.0.0.1:4310/api/agents/agt_1/versions?prompt_target=agent_main_prompt',
    );
  });

  it('mounts PromptHistoryPanel in VersionHistoryDrawer for agents with zero plugins installed and restores prompt versions', async () => {
    usePluginsStore.setState({
      installed: [],
      available: [],
      loaded: true,
      error: null,
    });

    const initialVersions: EntityVersionSummary[] = [
      {
        revision: 2,
        saved_at_utc_ms: 1_760_000_200_000,
        summary: 'Accepted proposal for task prompt.',
        origin: { kind: 'accepted_proposal', proposal_id: 'prp_1' },
      },
      {
        revision: 1,
        saved_at_utc_ms: 1_760_000_100_000,
        summary: 'First kept version.',
        origin: { kind: 'original' },
      },
    ];
    const baseClient = makeStatefulVersionsClient(initialVersions, {});
    const listPromptHistory = vi.fn(
      async (target: PromptTarget): Promise<EntityVersionSummary[]> => {
        if (target.kind === 'agent_main_prompt') {
          return [
            {
              revision: 2,
              saved_at_utc_ms: 1_760_000_200_000,
              summary: 'Accepted proposal for task prompt.',
              origin: { kind: 'accepted_proposal', proposal_id: 'prp_1' },
              prompt_change: {
                field: 'runtime.main_prompt',
                before: 'Draft one',
                after: 'Draft two',
              },
            },
          ];
        }
        return [];
      },
    );
    const client: VersionsApiClient = {
      ...baseClient,
      listPromptHistory,
    };
    const onRestored = vi.fn<(detail: EntityVersionDetail) => void>();

    render(
      <VersionHistoryDrawer
        kind="agent"
        entityId="agt_version_test_1"
        entityName="Reviewer Alpha"
        apiBaseUrl="http://127.0.0.1:4310"
        versionsClient={client}
        onClose={vi.fn()}
        onRestored={onRestored}
      />,
    );

    const promptSection = await screen.findByTestId(
      'version-history-prompt-section',
    );
    expect(within(promptSection).getByTestId('prompt-history')).toBeDefined();

    await waitFor(() => {
      expect(listPromptHistory).toHaveBeenCalledWith({
        kind: 'agent_system_prompt',
        agent_id: 'agt_version_test_1',
      });
      expect(listPromptHistory).toHaveBeenCalledWith({
        kind: 'agent_main_prompt',
        agent_id: 'agt_version_test_1',
      });
    });

    const promptVersion = await within(promptSection).findByTestId(
      'prompt-version',
    );
    expect(
      within(promptVersion).getByTestId('prompt-version-origin').textContent,
    ).toContain('From an accepted proposal');
    expect(
      within(promptVersion).getByTestId('prompt-version-diff').textContent,
    ).toContain('- Draft one');
    expect(
      within(promptVersion).getByTestId('prompt-version-diff').textContent,
    ).toContain('+ Draft two');

    fireEvent.click(
      within(promptVersion).getByTestId('prompt-version-menu-2'),
    );
    fireEvent.click(screen.getByTestId('prompt-version-restore-2'));
    fireEvent.click(await screen.findByTestId('prompt-restore-confirm'));

    await waitFor(() => {
      expect(onRestored).toHaveBeenCalledTimes(1);
    });
    expect(onRestored.mock.calls[0]?.[0].version.revision).toBe(3);
    expect(onRestored.mock.calls[0]?.[0].version.restored_from).toBe(2);
  });
});
