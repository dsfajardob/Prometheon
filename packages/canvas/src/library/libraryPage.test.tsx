import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type {
  InstallLibrarySourceRequest,
  LibraryScanPreview,
  LibraryScannedItem,
  LibrarySourceId,
  LibrarySourceRecord,
  LibraryUpdateDiff,
  LocalMcpServerConfig,
  PrometheonPluginManifest,
} from '@prometheon/contracts';
import { LibraryHttpError, useLibraryStore, useNavigationStore } from '@prometheon/domain';
import type { LibraryApiClient } from '@prometheon/domain';
import { setLocale } from '@prometheon/ui';
import { LibraryPage } from './LibraryPage';

function makeMockClient(overrides: Partial<LibraryApiClient> = {}): LibraryApiClient {
  return {
    listSources: vi.fn(async (): Promise<readonly LibrarySourceRecord[]> => []),
    listLocalMcpServers: vi.fn(async (): Promise<readonly LocalMcpServerConfig[]> => []),
    saveLocalMcpServers: vi.fn(async (servers): Promise<readonly LocalMcpServerConfig[]> => servers),
    previewSource: vi.fn(async (req): Promise<LibraryScanPreview> => ({
      source_location: req.location,
      kind: 'GitHub',
      items: [],
      warnings: [],
      truncated: false,
    })),
    installSource: vi.fn(async (sourceId, req): Promise<LibrarySourceRecord> => ({
      id: sourceId,
      kind: 'GitHub',
      location: req.location,
      pinned_commit: req.pinned_commit ?? null,
      enabled_item_ids: req.selected_item_ids,
      added_at_utc_ms: 1_797_300_000_000,
    })),
    updateSource: vi.fn(async (sourceId): Promise<LibraryUpdateDiff> => ({
      source_id: sourceId,
      old_commit: 'abc1111',
      new_commit: 'def2222',
      added: [],
      removed_ids: [],
      unchanged_count: 1,
    })),
    deleteSource: vi.fn(async (): Promise<void> => {}),
    listItems: vi.fn(async (): Promise<readonly LibraryScannedItem[]> => []),
    getItem: vi.fn(async (itemId): Promise<LibraryScannedItem> => ({
      id: itemId,
      source_id: 'src_1',
      kind: 'Skill',
      name: 'Fallback Skill',
      description: '',
      rel_path: 'skills/fallback.md',
      env_names: [],
      warnings: [],
      enabled: true,
      usage_count: 0,
      cli_support: [],
    })),
    ...overrides,
  };
}

const SAMPLE_PLUGIN_MANIFEST: PrometheonPluginManifest = {
  schema_version: 1,
  plugin_id: 'code-context-indexer',
  name: 'Code Context Indexer',
  version: '1.2.0',
  description: 'Indexes repository symbols locally.',
  capabilities: ['mcp_tools', 'skill'],
  env_names: ['INDEXER_CACHE_DIR'],
  settings_schema: [
    {
      key: 'index_branch',
      label: 'Target branch',
      field_type: 'string',
      default_value: 'main',
      description: 'Branch name to index',
    },
    {
      key: 'max_depth',
      label: 'Max depth',
      field_type: 'integer',
      default_value: 3,
      min: 1,
      max: 10,
    },
    {
      key: 'include_tests',
      label: 'Include test files',
      field_type: 'boolean',
      default_value: false,
    },
  ],
};

describe('LibraryPage', () => {
  beforeEach(() => {
    window.innerWidth = 1440;
    window.innerHeight = 900;
    useLibraryStore.getState().resetLibraryStore();
  });

  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
  });

  it('shows empty state by default and opens the Install modal', async () => {
    const client = makeMockClient();
    const { container } = render(<LibraryPage libraryClient={client} />);

    await waitFor(() => {
      expect(screen.getByTestId('library-empty-state')).toBeTruthy();
    });
    expect(screen.queryByTestId('library-install-modal')).toBeNull();
    expect(container.querySelector('input[type="password"]')).toBeNull();

    fireEvent.click(screen.getByTestId('library-install-open'));
    expect(screen.getByTestId('library-install-modal')).toBeTruthy();
  });

  it('previews script/hook warnings and installs only ticked items', async () => {
    const preview: LibraryScanPreview = {
      source_location: 'https://github.com/acme/skills',
      kind: 'GitHub',
      normalized_url: 'https://github.com/acme/skills',
      pinned_commit: '1234567890abcdef',
      warnings: ['ContainsScripts', 'UnsupportedHooks'],
      truncated: false,
      items: [
        {
          id: 'item_keep',
          source_id: 'acme-skills',
          kind: 'Skill',
          name: 'Refactor Skill',
          description: 'Clean refactors',
          rel_path: 'skills/refactor.md',
          env_names: [],
          warnings: ['ContainsScripts'],
          enabled: true,
          usage_count: 0,
          cli_support: [{ harness_id: 'ClaudeCode', level: 'Native' }],
        },
        {
          id: 'item_skip',
          source_id: 'acme-skills',
          kind: 'Command',
          name: 'Hooked Command',
          description: 'Has hooks',
          rel_path: 'commands/hook.md',
          env_names: [],
          warnings: ['UnsupportedHooks'],
          enabled: true,
          usage_count: 0,
          cli_support: [{ harness_id: 'ClaudeCode', level: 'PromptFallback' }],
        },
      ],
    };

    const installSource = vi.fn<LibraryApiClient['installSource']>(
      async (sourceId: LibrarySourceId, req: InstallLibrarySourceRequest): Promise<LibrarySourceRecord> => ({
        id: sourceId,
        kind: 'GitHub',
        location: req.location,
        pinned_commit: req.pinned_commit ?? null,
        enabled_item_ids: req.selected_item_ids,
        added_at_utc_ms: 1_797_300_000_000,
      }),
    );
    const client = makeMockClient({
      previewSource: vi.fn(async () => preview),
      installSource,
    });

    render(<LibraryPage libraryClient={client} />);
    await waitFor(() => expect(screen.getByTestId('library-empty-state')).toBeTruthy());

    fireEvent.click(screen.getByTestId('library-install-open'));
    fireEvent.change(screen.getByTestId('library-install-location'), {
      target: { value: 'https://github.com/acme/skills' },
    });
    fireEvent.click(screen.getByTestId('library-scan-preview'));

    const warningsEl = await screen.findByTestId('library-preview-warnings');
    expect(warningsEl.textContent).toContain('Contains scripts');
    expect(warningsEl.textContent).toContain('Unsupported hooks');

    const skipCheckbox = screen.getByTestId<HTMLInputElement>('library-preview-item-item_skip');
    expect(skipCheckbox.checked).toBe(true);
    fireEvent.click(skipCheckbox);
    expect(skipCheckbox.checked).toBe(false);

    fireEvent.click(screen.getByTestId('library-install-confirm'));
    await waitFor(() => {
      expect(installSource).toHaveBeenCalledTimes(1);
    });
    const firstCall = installSource.mock.calls[0];
    expect(firstCall?.[1].selected_item_ids).toEqual(['item_keep']);
    expect(firstCall?.[1].pinned_commit).toBe('1234567890abcdef');
  });

  it('checks for updates with apply=false and applies on confirmation with apply=true', async () => {
    const source: LibrarySourceRecord = {
      id: 'src_1',
      kind: 'GitHub',
      location: 'https://github.com/acme/skills',
      pinned_commit: 'aaaa11112222',
      enabled_item_ids: ['item_1'],
      added_at_utc_ms: 1_797_300_000_000,
    };
    const item: LibraryScannedItem = {
      id: 'item_1',
      source_id: 'src_1',
      kind: 'Skill',
      name: 'Testing Skill',
      description: 'Writes unit tests',
      rel_path: 'skills/testing.md',
      env_names: [],
      warnings: [],
      enabled: true,
      usage_count: 2,
      cli_support: [],
    };
    const updateCalls: boolean[] = [];
    const client = makeMockClient({
      listSources: vi.fn(async () => [source]),
      listItems: vi.fn(async () => [item]),
      updateSource: vi.fn(async (sourceId, req) => {
        updateCalls.push(req.apply);
        return {
          source_id: sourceId,
          old_commit: 'aaaa11112222',
          new_commit: 'bbbb33334444',
          added: [
            {
              ...item,
              id: 'item_2',
              name: 'New Skill',
              rel_path: 'skills/new.md',
            },
          ],
          removed_ids: ['item_old'],
          unchanged_count: 1,
        };
      }),
    });

    render(<LibraryPage libraryClient={client} />);
    await waitFor(() => expect(screen.getByTestId('library-source-src_1')).toBeTruthy());

    fireEvent.click(screen.getByTestId('library-check-updates-src_1'));
    const dialog = await screen.findByTestId('library-update-diff-dialog');
    expect(dialog.textContent).toContain('Added: 1');
    expect(dialog.textContent).toContain('Removed: 1');
    expect(dialog.textContent).toContain('Unchanged: 1');
    expect(updateCalls).toEqual([false]);

    fireEvent.click(within(dialog).getByTestId('library-apply-update'));
    await waitFor(() => {
      expect(updateCalls).toEqual([false, true]);
    });
    await waitFor(() => {
      expect(screen.queryByTestId('library-update-diff-dialog')).toBeNull();
    });
  });

  it('displays referencing agent names on 409 Remove refusal', async () => {
    const source: LibrarySourceRecord = {
      id: 'src_ref',
      kind: 'LocalFolder',
      location: '/tmp/local-skills',
      enabled_item_ids: ['item_ref'],
      added_at_utc_ms: 1_797_300_000_000,
    };
    const item: LibraryScannedItem = {
      id: 'item_ref',
      source_id: 'src_ref',
      kind: 'Rule',
      name: 'Strict Lint Rule',
      description: 'No shortcuts',
      rel_path: 'rules/lint.md',
      env_names: [],
      warnings: [],
      enabled: true,
      usage_count: 1,
      cli_support: [],
    };
    const client = makeMockClient({
      listSources: vi.fn(async () => [source]),
      listItems: vi.fn(async () => [item]),
      deleteSource: vi.fn(async () => {
        throw new LibraryHttpError(
          409,
          'SOURCE_IN_USE',
          'Cannot remove source while agents reference its items',
          ['Architect Agent', 'Code Reviewer'],
        );
      }),
    });

    render(<LibraryPage libraryClient={client} />);
    await waitFor(() => expect(screen.getByTestId('library-remove-source-src_ref')).toBeTruthy());

    fireEvent.click(screen.getByTestId('library-remove-source-src_ref'));
    const conflictBox = await screen.findByTestId('library-delete-conflict');
    expect(conflictBox.textContent).toContain('Architect Agent');
    expect(conflictBox.textContent).toContain('Code Reviewer');
  });

  it('points a plugin item to Settings → Plugins instead of editing its settings in the drawer', async () => {
    const pluginItem: LibraryScannedItem = {
      id: 'plg_indexer',
      source_id: 'builtin',
      kind: 'Plugin',
      name: 'Code Context Indexer',
      description: 'Local symbol indexer plugin',
      rel_path: 'plugins/code-context-indexer/plugin.json',
      env_names: ['INDEXER_CACHE_DIR'],
      warnings: ['RunsLocalProcess'],
      enabled: false,
      usage_count: 3,
      cli_support: [
        { harness_id: 'ClaudeCode', level: 'Native' },
        { harness_id: 'Codex', level: 'PromptFallback' },
      ],
      plugin_manifest: SAMPLE_PLUGIN_MANIFEST,
      content_preview: '{ "plugin_id": "code-context-indexer" }',
    };
    const client = makeMockClient({
      listItems: vi.fn(async () => [pluginItem]),
      getItem: vi.fn(async () => pluginItem),
    });

    render(<LibraryPage libraryClient={client} activeProjectId="prj_123" />);
    fireEvent.click(await screen.findByTestId('library-item-plg_indexer'));

    const drawer = await screen.findByTestId('library-item-detail-drawer');
    expect(drawer.textContent).toContain('INDEXER_CACHE_DIR');
    expect(drawer.textContent).toContain('ClaudeCode: Native');
    expect(within(drawer).queryByTestId('plugin-settings-form')).toBeNull();
    expect(within(drawer).queryByTestId('plugin-enabled-toggle')).toBeNull();
    expect(drawer.querySelectorAll('input, select, [role="switch"], [role="combobox"]')).toHaveLength(0);
    expect(within(drawer).getByTestId('plugin-settings-link').textContent).toContain("Plugin settings are in Settings → Plugins and in each project's settings.");
    fireEvent.click(within(drawer).getByTestId('plugin-settings-open'));
    expect(useNavigationStore.getState().activePage).toBe('settings');
    expect(useNavigationStore.getState().settingsSectionId).toBe('plugins');
  });

  it('says the item drawer in Spanish and keeps the wire values and names as sent', async () => {
    const item: LibraryScannedItem = {
      id: 'mcp_gh', source_id: 'src_gh', kind: 'McpServer', name: 'github-mcp', description: '', rel_path: 'mcp.json',
      env_names: [], warnings: ['RunsLocalProcess'], enabled: false, usage_count: 2,
      cli_support: [{ harness_id: 'Codex', level: 'PromptFallback' }],
    };
    const client = makeMockClient({ listItems: vi.fn(async () => [item]), getItem: vi.fn(async () => item) });
    setLocale('es');
    try {
      render(<LibraryPage libraryClient={client} />);
      fireEvent.click(await screen.findByTestId('library-item-mcp_gh'));
      const drawer = (await screen.findByTestId('library-item-detail-drawer')).textContent;
      for (const text of ['Servidor MCP', '2 usos', 'Ejecuta un proceso local', 'Codex: Por el prompt', 'github-mcp']) expect(drawer).toContain(text);
      for (const text of ['McpServer', 'uses', 'Runs local process', 'PromptFallback']) expect(drawer).not.toContain(text);
    } finally {
      setLocale(null);
    }
  });

  it('adds a Local MCP server with bare env variable names only', async () => {
    const client = makeMockClient();
    render(<LibraryPage libraryClient={client} />);
    await waitFor(() => expect(screen.getByTestId('library-local-mcp-section')).toBeTruthy());

    fireEvent.change(screen.getByTestId('local-mcp-name'), { target: { value: 'github-mcp' } });
    fireEvent.change(screen.getByTestId('local-mcp-command'), { target: { value: 'npx' } });
    fireEvent.change(screen.getByTestId('local-mcp-args'), { target: { value: '-y @modelcontextprotocol/server-github' } });
    fireEvent.change(screen.getByTestId('local-mcp-env-names'), { target: { value: 'GITHUB_TOKEN, bad-name, WORKSPACE_ID' } });
    fireEvent.click(screen.getByTestId('local-mcp-add'));

    await waitFor(() => {
      expect(screen.getByTestId('library-local-mcp-section').textContent).toContain('github-mcp');
    });
    expect(screen.getByTestId('library-local-mcp-section').textContent).toContain('GITHUB_TOKEN');
    expect(screen.getByTestId('library-local-mcp-section').textContent).toContain('WORKSPACE_ID');
    expect(screen.getByTestId('library-local-mcp-section').textContent).not.toContain('bad-name');
  });
});
