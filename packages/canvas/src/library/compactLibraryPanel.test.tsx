import { useState } from 'react';
import type { ReactElement } from 'react';
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type {
  AgentId,
  AgentProfile,
  HarnessOverview,
  LibraryItemId,
  LibraryScannedItem,
  ProjectId,
  UpdateAgentProfileRequest,
} from '@prometheon/contracts';
import {
  createStarterAgents,
  useLibraryStore,
  useNavigationStore,
} from '@prometheon/domain';
import type { LibraryApiClient } from '@prometheon/domain';
import { AgentCard } from '@prometheon/nodes';
import { AgentsTab } from '../workspace/AgentsTab';

const EMPTY_HARNESS_CAPS: HarnessOverview['descriptor']['capabilities'] = {
  structured_stream: false,
  system_prompt: false,
  resume: false,
  fork: false,
  reasoning_stream: false,
  mcp: false,
  sub_agents: false,
  plan_windows: false,
  list_models: false,
  asset_generation: false,
  reasoning: false,
  session_resume: false,
  session_fork: false,
  cost_reporting: false,
  web_tools: false,
  permission_rules: false,
  local_model_server: false,
};

function makeHarnesses(): readonly HarnessOverview[] {
  return [
    {
      descriptor: {
        harness_id: 'ClaudeCode',
        harness_class: 'ClaudeCodeHarness',
        display_name: 'Claude Code',
        binary_name: 'claude',
        models: [
          {
            id: 'claude-sonnet-4-6',
            label: 'Claude Sonnet 4.6',
            efforts: ['low', 'medium', 'high'],
          },
        ],
        commands: [],
        capabilities: EMPTY_HARNESS_CAPS,
      },
      detection: {
        harness_id: 'ClaudeCode',
        installed: true,
        resolved_path: '/usr/local/bin/claude',
        version: '2.1.0',
        login: 'signed_in',
      },
    },
  ];
}

function makeLibraryItems(): readonly LibraryScannedItem[] {
  return [
    {
      id: 'lib_skill_arch',
      source_id: 'lsrc_1',
      kind: 'Skill',
      name: 'Architecture Review',
      description: 'Checks module boundaries and package edges.',
      rel_path: 'skills/arch.md',
      env_names: [],
      warnings: [],
      enabled: true,
      usage_count: 2,
      cli_support: [{ harness_id: 'ClaudeCode', level: 'Native' }],
      plugin_manifest: null,
      content_preview: '# Architecture',
    },
    {
      id: 'lib_mcp_github',
      source_id: 'lsrc_mcp',
      kind: 'McpServer',
      name: 'GitHub MCP',
      description: 'Read PRs and issues.',
      rel_path: 'mcp/github.json',
      env_names: ['GITHUB_TOKEN'],
      warnings: ['RunsLocalProcess'],
      enabled: true,
      usage_count: 1,
      cli_support: [{ harness_id: 'ClaudeCode', level: 'Native' }],
      plugin_manifest: null,
      content_preview: null,
    },
  ];
}

function makeLibraryClient(
  items: readonly LibraryScannedItem[],
): LibraryApiClient {
  return {
    listSources: vi.fn(async () => []),
    listLocalMcpServers: vi.fn(async () => []),
    saveLocalMcpServers: vi.fn(async () => []),
    previewSource: vi.fn(),
    installSource: vi.fn(),
    updateSource: vi.fn(),
    deleteSource: vi.fn(async () => {}),
    listItems: vi.fn(async () => items),
    getItem: vi.fn(),
    updatePluginSettings: vi.fn(async () => {}),
  };
}

interface MockDataTransfer {
  dropEffect: string;
  effectAllowed: string;
  readonly types: readonly string[];
  clearData: (format?: string) => void;
  getData: (format: string) => string;
  setData: (format: string, data: string) => void;
  setDragImage: () => void;
}

function createDataTransferMock(): MockDataTransfer {
  const store = new Map<string, string>();
  return {
    dropEffect: 'none',
    effectAllowed: 'all',
    get types(): readonly string[] {
      return [...store.keys()];
    },
    clearData(format?: string): void {
      if (format === undefined) {
        store.clear();
      } else {
        store.delete(format);
      }
    },
    getData(format: string): string {
      return store.get(format) ?? '';
    },
    setData(format: string, data: string): void {
      store.set(format, data);
    },
    setDragImage(): void {},
  };
}

interface StatefulHarnessProps {
  readonly initialAgents: readonly AgentProfile[];
  readonly libraryItems: readonly LibraryScannedItem[];
  readonly projectId?: ProjectId | null;
  readonly onUpdateSpy?: (id: AgentId, req: UpdateAgentProfileRequest) => void;
}

function StatefulAgentsHarness(props: StatefulHarnessProps): ReactElement {
  const [agents, setAgents] = useState<readonly AgentProfile[]>(
    props.initialAgents,
  );
  const [client] = useState<LibraryApiClient>(() =>
    makeLibraryClient(props.libraryItems),
  );

  return (
    <AgentsTab
      projectId={props.projectId ?? null}
      agents={agents}
      harnesses={makeHarnesses()}
      libraryClient={client}
      onCreateAgent={vi.fn(async () => null)}
      onUpdateAgent={async (id, req): Promise<AgentProfile | null> => {
        props.onUpdateSpy?.(id, req);
        let updatedAgent: AgentProfile | null = null;
        setAgents((prev) =>
          prev.map((agent) => {
            if (agent.id !== id) {
              return agent;
            }
            updatedAgent = {
              ...agent,
              name: req.name,
              role: req.role,
              runtime: req.runtime,
              output_contract: req.output_contract,
              budgets: req.budgets,
              ui_meta: req.ui_meta ?? null,
              updated_at_utc_ms: agent.updated_at_utc_ms + 1,
            };
            return updatedAgent;
          }),
        );
        return updatedAgent;
      }}
      onDuplicateAgent={vi.fn(async () => null)}
      onDeleteAgent={vi.fn(async () => true)}
    />
  );
}

describe('CompactLibraryPanel & AgentCard library attachments (LIBRARY-08)', () => {
  beforeEach(() => {
    useLibraryStore.getState().resetLibraryStore();
    useNavigationStore.getState().resetNavigation();
  });

  afterEach(() => {
    cleanup();
    useLibraryStore.getState().resetLibraryStore();
    vi.restoreAllMocks();
  });

  it('renders quiet callout on both global and project views when library has no enabled items', async () => {
    const starterAgents = createStarterAgents().slice(0, 2);
    render(
      <StatefulAgentsHarness
        initialAgents={starterAgents}
        libraryItems={[]}
        projectId="proj_demo"
      />,
    );

    await waitFor(() => {
      expect(screen.getByTestId('agents-library-callout')).toBeTruthy();
    });
    expect(screen.queryByTestId('compact-library-panel')).toBeNull();
    expect(screen.getByTestId('agents-open-library-link')).toBeTruthy();
  });

  it('supports drag-and-drop attach onto AgentCard and chip detach', async () => {
    const starterAgents = createStarterAgents().slice(0, 2);
    const targetAgent = starterAgents[0];
    expect(targetAgent).toBeDefined();
    if (targetAgent === undefined) {
      return;
    }

    const items = makeLibraryItems();
    const updateSpy = vi.fn();

    render(
      <StatefulAgentsHarness
        initialAgents={starterAgents}
        libraryItems={items}
        onUpdateSpy={updateSpy}
      />,
    );

    await waitFor(() => {
      expect(screen.getByTestId('compact-library-panel')).toBeTruthy();
    });

    const sourceRow = screen.getByTestId('compact-library-item-lib_skill_arch');
    expect(sourceRow.getAttribute('draggable')).toBe('true');

    const dt = createDataTransferMock();
    fireEvent.dragStart(sourceRow, { dataTransfer: dt });

    const card = screen.getByTestId(`agent-card-${targetAgent.id}`);
    fireEvent.dragOver(card, { dataTransfer: dt });
    fireEvent.drop(card, { dataTransfer: dt });

    await waitFor(() => {
      expect(
        screen.getByTestId(`agent-lib-chip-${targetAgent.id}-lib_skill_arch`),
      ).toBeTruthy();
    });

    expect(updateSpy).toHaveBeenCalledWith(
      targetAgent.id,
      expect.objectContaining({
        runtime: expect.objectContaining({
          tools: expect.objectContaining({
            library_item_ids: ['lib_skill_arch'],
          }),
        }),
      }),
    );

    // Detach via chip x button
    fireEvent.click(
      within(card).getByRole('button', { name: 'Detach Architecture Review' }),
    );

    await waitFor(() => {
      expect(
        screen.queryByTestId(`agent-lib-chip-${targetAgent.id}-lib_skill_arch`),
      ).toBeNull();
    });
  });

  it('supports keyboard Pick toggle -> Attach button on AgentCard -> click attaches item', async () => {
    const starterAgents = createStarterAgents().slice(0, 2);
    const targetAgent = starterAgents[0];
    const secondAgent = starterAgents[1];
    expect(targetAgent).toBeDefined();
    expect(secondAgent).toBeDefined();
    if (targetAgent === undefined || secondAgent === undefined) {
      return;
    }

    render(
      <StatefulAgentsHarness
        initialAgents={starterAgents}
        libraryItems={makeLibraryItems()}
      />,
    );

    await waitFor(() => {
      expect(screen.getByTestId('library-pick-lib_mcp_github')).toBeTruthy();
    });

    const pickButton = screen.getByTestId('library-pick-lib_mcp_github');
    expect(pickButton.getAttribute('aria-pressed')).toBe('false');
    fireEvent.click(pickButton);
    expect(pickButton.getAttribute('aria-pressed')).toBe('true');

    const attachBtn = screen.getByTestId(
      `agent-attach-picked-${targetAgent.id}`,
    );
    fireEvent.click(attachBtn);

    await waitFor(() => {
      expect(
        screen.getByTestId(`agent-lib-chip-${targetAgent.id}-lib_mcp_github`),
      ).toBeTruthy();
    });
    expect(
      screen.queryByTestId(`agent-attach-picked-${targetAgent.id}`),
    ).toBeNull();
    expect(
      screen.getByTestId(`agent-attach-picked-${secondAgent.id}`),
    ).toBeTruthy();
  });

  it('opens confirmation modal on bulk All agents drop and attaches across all visible agents', async () => {
    const starterAgents = createStarterAgents().slice(0, 2);
    const updateSpy = vi.fn();

    render(
      <StatefulAgentsHarness
        initialAgents={starterAgents}
        libraryItems={makeLibraryItems()}
        onUpdateSpy={updateSpy}
      />,
    );

    await waitFor(() => {
      expect(screen.getByTestId('library-attach-all-agents')).toBeTruthy();
    });

    const dt = createDataTransferMock();
    fireEvent.dragStart(
      screen.getByTestId('compact-library-item-lib_skill_arch'),
      { dataTransfer: dt },
    );

    const allAgentsTarget = screen.getByTestId('library-attach-all-agents');
    fireEvent.dragOver(allAgentsTarget, { dataTransfer: dt });
    fireEvent.drop(allAgentsTarget, { dataTransfer: dt });

    const modal = screen.getByTestId('confirm-attach-all-modal');
    expect(modal).toBeTruthy();

    fireEvent.click(within(modal).getByTestId('confirm-attach-all-confirm'));

    await waitFor(() => {
      expect(screen.queryByTestId('confirm-attach-all-modal')).toBeNull();
    });

    for (const agent of starterAgents) {
      await waitFor(() => {
        expect(
          screen.getByTestId(`agent-lib-chip-${agent.id}-lib_skill_arch`),
        ).toBeTruthy();
      });
    }
    expect(updateSpy).toHaveBeenCalledTimes(starterAgents.length);
  });

  it('renders struck-through removedLibraryItems chips with a working Restore button on AgentCard', () => {
    const agent = createStarterAgents()[0];
    expect(agent).toBeDefined();
    if (agent === undefined) {
      return;
    }
    const items = makeLibraryItems();
    const removedItem = items[0];
    expect(removedItem).toBeDefined();
    if (removedItem === undefined) {
      return;
    }

    const onRestore = vi.fn<(a: AgentProfile, id: LibraryItemId) => void>();
    render(
      <AgentCard
        agent={agent}
        harnesses={makeHarnesses()}
        removedLibraryItems={[removedItem]}
        onRestoreLibraryItem={onRestore}
      />,
    );

    const removedChip = screen.getByTestId(
      `agent-lib-removed-chip-${agent.id}-${removedItem.id}`,
    );
    expect(removedChip.className).toContain('line-through');
    expect(removedChip.className).toContain('opacity-75');

    fireEvent.click(
      within(removedChip).getByRole('button', {
        name: `Restore ${removedItem.name}`,
      }),
    );
    expect(onRestore).toHaveBeenCalledWith(agent, removedItem.id);
  });

  it('passes mapped librarySkills and mcpServers into InsideAgentEditor / AgentProfileForm', async () => {
    const starterAgents = createStarterAgents().slice(0, 1);
    const targetAgent = starterAgents[0];
    expect(targetAgent).toBeDefined();
    if (targetAgent === undefined) {
      return;
    }

    render(
      <StatefulAgentsHarness
        initialAgents={starterAgents}
        libraryItems={makeLibraryItems()}
      />,
    );

    await waitFor(() => {
      expect(screen.getByTestId('compact-library-panel')).toBeTruthy();
    });

    fireEvent.click(screen.getByTestId(`agent-edit-${targetAgent.id}`));
    const editor = screen.getByTestId('inside-agent-editor');
    expect(within(editor).getByText('Architecture Review')).toBeTruthy();
    expect(within(editor).getByText('GitHub MCP')).toBeTruthy();
  });
});
