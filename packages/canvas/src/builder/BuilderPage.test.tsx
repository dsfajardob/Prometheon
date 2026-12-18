import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type {
  AgentConfigFile,
  BuilderChat,
  BuilderDraft,
  BuilderMessage,
  BuilderSavePreview,
  DefaultCliResolution,
  EffectivePreferences,
  FlowConfigFile,
  HarnessOverview,
  ProjectId,
} from '@prometheon/contracts';
import {
  createBuilderApiClient,
  createStarterAgents,
  findBuiltInFlowGraphTemplate,
  turnRoundFlowEngine,
  useAgentRosterStore,
  useAppSettingsStore,
  useBuilderStore,
  useFlowGraphStore,
  useNavigationStore,
} from '@prometheon/domain';
import type { BuilderApiClient } from '@prometheon/domain';
import { createDefaultPluginRegistry } from '../registry';
import { BuilderPage } from './BuilderPage';
import type { BuilderSettingsClient } from './BuilderPage';

function makeAgentConfigFixture(name = 'Planner Specialist'): AgentConfigFile {
  return {
    schema_version: 1,
    agent_id: 'agt_builder_planner',
    name,
    role: 'Planner',
    category: 'Product',
    backing_kind: 'ConfigFile',
    harness_class: 'ClaudeCodeHarness',
    provider: 'ClaudeCode',
    model: 'claude-sonnet-4-6',
    effort: 'high',
    system_prompt: 'Design clean multi-agent workflows.',
    main_prompt: '{{brief}}',
    output_contract: { kind: 'cards' },
    tools: {
      read: true,
      edit: false,
      shell: false,
      web: true,
      library_item_ids: [],
    },
    fallback_models: [],
    fallback_when_judging: false,
    capabilities: ['planning'],
    budgets: { timeout_secs: 300, max_turns: 8, max_consults: 2 },
    icon_glyph: 'PS',
    icon_color: 'blue',
  };
}

function makeFlowConfigFixture(): FlowConfigFile {
  const tpl = findBuiltInFlowGraphTemplate('tpl_parallel_fanout');
  const extracted = turnRoundFlowEngine.extractConfigFile(tpl, {
    isTemplate: false,
  });
  return {
    ...extracted,
    flow_id: 'flw_builder_draft_1',
    name: 'Drafted Release Flow',
    is_template: false,
  };
}

function makeDraftFixture(): BuilderDraft {
  return {
    id: 'bdraft_1',
    chat_id: 'bchat_1',
    current: {
      agents: [
        {
          agent_id: 'agt_builder_planner',
          config: makeAgentConfigFixture(),
          base_revision: null,
          is_new: true,
        },
      ],
      flows: [
        {
          flow_id: 'flw_builder_draft_1',
          config: makeFlowConfigFixture(),
          base_revision: null,
          is_new: true,
        },
      ],
      rationales: [
        {
          target_kind: 'agent',
          target_id: 'agt_builder_planner',
          rationale: 'Coordinates planning cards before code edits.',
        },
        {
          target_kind: 'flow',
          target_id: 'flw_builder_draft_1',
          rationale: 'Parallel fan-out speeds up implementation and review.',
        },
      ],
    },
    steps: [
      {
        step_id: 'bstep_before_msg',
        message_id: 'bmsg_assistant_1',
        label: 'Before tuning',
        snapshot: {
          agents: [
            {
              agent_id: 'agt_builder_planner',
              config: makeAgentConfigFixture('Initial Planner'),
              base_revision: null,
              is_new: true,
            },
          ],
          flows: [],
          rationales: [],
        },
        created_at_utc_ms: 1_700_000_000_000,
      },
    ],
    edited_by_hand_pending_note: false,
    updated_at_utc_ms: 1_700_000_050_000,
  };
}

function makeChatFixture(overrides: Partial<BuilderChat> = {}): BuilderChat {
  return {
    id: 'bchat_1',
    title: 'Release Pipeline Team',
    summary: 'Drafting a 2-step build and review flow.',
    archived: false,
    orchestrator_agent_id: null,
    cli_conversation_id: null,
    target_flow_id: null,
    target_agent_id: null,
    draft_id: 'bdraft_1',
    created_at_utc_ms: 1_700_000_000_000,
    updated_at_utc_ms: 1_700_000_050_000,
    ...overrides,
  };
}

function makeMessageFixture(overrides: Partial<BuilderMessage> = {}): BuilderMessage {
  return {
    id: 'bmsg_1',
    chat_id: 'bchat_1',
    role: 'assistant',
    content: 'Added Planner Specialist and wired the parallel flow.',
    tool_summaries: [
      {
        tool_name: 'draft_flow',
        summary: 'Wired 2 parallel steps',
        succeeded: true,
      },
    ],
    changed_items: ['agt_builder_planner', 'flw_builder_draft_1'],
    step_id_before: 'bstep_before_msg',
    token_usage: { input_tokens: 120, output_tokens: 85 },
    created_at_utc_ms: 1_700_000_040_000,
    ...overrides,
  };
}

function createMockBuilderClient(options?: {
  readonly chats?: readonly BuilderChat[];
  readonly messages?: readonly BuilderMessage[];
  readonly draft?: BuilderDraft | null;
  readonly savePreview?: BuilderSavePreview | null;
}): {
  readonly client: BuilderApiClient;
  readonly updateChatSpy: ReturnType<typeof vi.fn<BuilderApiClient['updateChat']>>;
  readonly deleteChatSpy: ReturnType<typeof vi.fn<BuilderApiClient['deleteChat']>>;
  readonly sendMessageSpy: ReturnType<typeof vi.fn<BuilderApiClient['sendMessage']>>;
  readonly updateDraftByHandSpy: ReturnType<typeof vi.fn<BuilderApiClient['updateDraftByHand']>>;
  readonly revertDraftToStepSpy: ReturnType<typeof vi.fn<BuilderApiClient['revertDraftToStep']>>;
} {
  let chats: BuilderChat[] = [...(options?.chats ?? [makeChatFixture()])];
  const messages: BuilderMessage[] = [...(options?.messages ?? [makeMessageFixture()])];
  let draft: BuilderDraft | null = options?.draft !== undefined ? options.draft : makeDraftFixture();

  const updateChatSpy = vi.fn<BuilderApiClient['updateChat']>(async (chatId, patch) => {
    chats = chats.map((c) =>
      c.id === chatId
        ? {
            ...c,
            ...(patch.title !== undefined ? { title: patch.title } : {}),
            ...(patch.archived !== undefined ? { archived: patch.archived } : {}),
            ...(patch.orchestrator_agent_id !== undefined
              ? { orchestrator_agent_id: patch.orchestrator_agent_id }
              : {}),
          }
        : c,
    );
    return chats.find((c) => c.id === chatId) ?? makeChatFixture({ id: chatId });
  });
  const deleteChatSpy = vi.fn<BuilderApiClient['deleteChat']>(async (chatId) => {
    chats = chats.filter((c) => c.id !== chatId);
  });
  const sendMessageSpy = vi.fn<BuilderApiClient['sendMessage']>(async (chatId, req) => {
    const userMessage = makeMessageFixture({
      id: 'bmsg_user_sent',
      chat_id: chatId,
      role: 'user',
      content: req.content,
      tool_summaries: [],
      changed_items: [],
      step_id_before: null,
      token_usage: null,
    });
    const assistantMessage = makeMessageFixture({
      id: 'bmsg_assistant_sent',
      chat_id: chatId,
      role: 'assistant',
      content: `Updated draft for: ${req.content}`,
      token_usage: { input_tokens: 45, output_tokens: 30 },
    });
    messages.push(userMessage, assistantMessage);
    return { user_message: userMessage, assistant_message: assistantMessage, draft };
  });
  const updateDraftByHandSpy = vi.fn<BuilderApiClient['updateDraftByHand']>(async (_draftId, snapshot) => {
    draft = {
      ...(draft ?? makeDraftFixture()),
      current: snapshot,
      edited_by_hand_pending_note: true,
      updated_at_utc_ms: 1_700_000_090_000,
    };
    return draft;
  });
  const revertDraftToStepSpy = vi.fn<BuilderApiClient['revertDraftToStep']>(async (_draftId, stepId) => {
    const step = draft?.steps?.find((s) => s.step_id === stepId);
    draft = {
      ...(draft ?? makeDraftFixture()),
      current: step?.snapshot ?? { agents: [], flows: [], rationales: [] },
      updated_at_utc_ms: 1_700_000_080_000,
    };
    return draft;
  });

  const client: BuilderApiClient = {
    listChats: vi.fn(async (opts) =>
      opts?.includeArchived ? [...chats] : chats.filter((c) => !c.archived),
    ),
    createChat: vi.fn(async (req) => {
      const created = makeChatFixture({
        id: `bchat_${String(chats.length + 1)}`,
        title: req.title,
      });
      chats = [created, ...chats];
      return { chat: created, draft };
    }),
    getChat: vi.fn(async (chatId) => ({
      chat: chats.find((c) => c.id === chatId) ?? makeChatFixture({ id: chatId }),
      messages: [...messages],
      draft,
    })),
    updateChat: updateChatSpy,
    deleteChat: deleteChatSpy,
    sendMessage: sendMessageSpy,
    getDraft: vi.fn(async () => {
      if (draft === null) throw new Error('No draft');
      return draft;
    }),
    updateDraftByHand: updateDraftByHandSpy,
    revertDraftToStep: revertDraftToStepSpy,
    getSavePreview: vi.fn(async () =>
      options?.savePreview ?? {
        draft_id: 'bdraft_1',
        valid: true,
        errors: [],
        warnings: [],
        human_summary: ['Create agent Planner Specialist', 'Create flow Drafted Release Flow'],
        json_diff: '{\n  "agents": ["agt_builder_planner"]\n}',
        proposed_permissions: [],
        conflicts: [],
      },
    ),
    saveDraft: vi.fn(async () => ({
      saved_agent_ids: ['agt_builder_planner'],
      saved_flow_ids: ['flw_builder_draft_1'],
    })),
    dropDraft: vi.fn(async () => undefined),
    subscribeChatStream: vi.fn(() => (): void => undefined),
  };

  return {
    client,
    updateChatSpy,
    deleteChatSpy,
    sendMessageSpy,
    updateDraftByHandSpy,
    revertDraftToStepSpy,
  };
}

describe('BuilderPage & BuilderDraftPreview', () => {
  beforeEach(() => {
    window.innerWidth = 1440;
    window.innerHeight = 900;
    useBuilderStore.getState().resetBuilderStore();
    useAgentRosterStore.setState({ agents: createStarterAgents() });
  });

  afterEach(() => {
    cleanup();
    vi.clearAllMocks();
  });

  it('1) renders chat list, supports rename/archive/delete, sends messages, and reverts via Back to before this message', async () => {
    const {
      client,
      updateChatSpy,
      deleteChatSpy,
      sendMessageSpy,
      revertDraftToStepSpy,
    } = createMockBuilderClient({
      chats: [
        makeChatFixture({ id: 'bchat_1', title: 'Alpha Team' }),
        makeChatFixture({ id: 'bchat_2', title: 'Beta Team' }),
      ],
    });
    const registry = createDefaultPluginRegistry();

    render(<BuilderPage registry={registry} builderClient={client} />);

    await waitFor(() => {
      expect(screen.getByTestId('builder-chat-item-bchat_1')).toBeTruthy();
      expect(screen.getByTestId('builder-chat-item-bchat_2')).toBeTruthy();
    });

    // Rename bchat_1
    fireEvent.click(screen.getByTestId('builder-chat-menu-bchat_1'));
    fireEvent.click(screen.getByTestId('builder-chat-rename-bchat_1'));
    fireEvent.change(screen.getByTestId('builder-chat-rename-input-bchat_1'), {
      target: { value: 'Renamed Alpha Team' },
    });
    fireEvent.click(screen.getByTestId('builder-chat-rename-save-bchat_1'));

    await waitFor(() => {
      expect(updateChatSpy).toHaveBeenCalledWith('bchat_1', {
        title: 'Renamed Alpha Team',
      });
    });

    // Archive bchat_2
    fireEvent.click(screen.getByTestId('builder-chat-menu-bchat_2'));
    fireEvent.click(screen.getByTestId('builder-chat-archive-bchat_2'));
    await waitFor(() => {
      expect(updateChatSpy).toHaveBeenCalledWith('bchat_2', {
        archived: true,
      });
      expect(screen.queryByTestId('builder-chat-item-bchat_2')).toBeNull();
    });

    // Select bchat_1, send a message, and click "Back to before this message"
    fireEvent.click(within(screen.getByTestId('builder-chat-item-bchat_1')).getByText('Renamed Alpha Team'));
    await waitFor(() => {
      expect(screen.getByTestId('builder-message-bmsg_1')).toBeTruthy();
    });

    fireEvent.change(screen.getByTestId('builder-composer-input'), {
      target: { value: 'Add a reviewer step' },
    });
    fireEvent.click(screen.getByTestId('builder-send-btn'));

    await waitFor(() => {
      expect(sendMessageSpy).toHaveBeenCalledWith(
        'bchat_1',
        expect.objectContaining({ content: 'Add a reviewer step' }),
      );
      expect(screen.getByText('Updated draft for: Add a reviewer step')).toBeTruthy();
    });

    fireEvent.click(screen.getByTestId('builder-revert-btn-bmsg_1'));
    await waitFor(() => {
      expect(revertDraftToStepSpy).toHaveBeenCalledWith(
        'bdraft_1',
        'bstep_before_msg',
        undefined,
      );
    });

    // Delete bchat_1
    fireEvent.click(screen.getByTestId('builder-chat-menu-bchat_1'));
    fireEvent.click(screen.getByTestId('builder-chat-delete-bchat_1'));
    await waitFor(() => {
      expect(deleteChatSpy).toHaveBeenCalledWith('bchat_1', undefined);
    });
  });

  it('2) switches between Team, Agents, and Changes preview tabs and shows rationales & tabular-nums token usage', async () => {
    const draft = makeDraftFixture();
    const { client } = createMockBuilderClient({ draft });
    const registry = createDefaultPluginRegistry();

    useBuilderStore.setState({
      activeChatId: 'bchat_1',
      messages: [makeMessageFixture()],
      activeDraft: draft,
      savePreview: {
        draft_id: 'bdraft_1',
        valid: true,
        errors: [],
        warnings: [],
        human_summary: ['Create agent Planner Specialist', 'Create flow Drafted Release Flow'],
        json_diff: '{\n  "diff": "ok"\n}',
        proposed_permissions: [],
        conflicts: [],
      },
    });

    render(<BuilderPage registry={registry} builderClient={client} />);

    await waitFor(() => {
      expect(screen.getByTestId('builder-preview-tabs')).toBeTruthy();
      expect(screen.getByTestId('builder-team-flow-preview')).toBeTruthy();
    });

    // Rationales & tabular-nums token usage on Team tab + message
    expect(screen.getByTestId('builder-rationale-agt_builder_planner').textContent).toContain(
      'Coordinates planning cards before code edits.',
    );
    const tokenChip = screen.getByTestId('builder-msg-tokens-bmsg_1');
    expect(tokenChip.className).toContain('tabular-nums');
    expect(tokenChip.textContent).toContain('205 tok');

    // Switch to Agents tab
    fireEvent.click(screen.getByTestId('builder-preview-tab-agents'));
    await waitFor(() => {
      const agentCard = screen.getByTestId('builder-draft-agent-agt_builder_planner');
      expect(agentCard.textContent).toContain('Planner Specialist');
      expect(agentCard.textContent).toContain('New');
      expect(agentCard.textContent).toContain('ClaudeCode · claude-sonnet-4-6');
      expect(agentCard.textContent).toContain('read, web');
    });

    // Switch to Changes tab
    fireEvent.click(screen.getByTestId('builder-preview-tab-changes'));
    await waitFor(() => {
      expect(screen.getByTestId('builder-changes-summary').textContent).toContain(
        'Create agent Planner Specialist',
      );
      expect(screen.getByTestId('builder-changes-json-diff').textContent).toContain(
        '"diff": "ok"',
      );
    });
  });

  it('3) opens draft-mode editor view via Open in editor, hides saved-only actions, and syncs manual edits', async () => {
    const draft = makeDraftFixture();
    const { client, updateDraftByHandSpy } = createMockBuilderClient({ draft });
    const registry = createDefaultPluginRegistry();

    useBuilderStore.setState({
      activeChatId: 'bchat_1',
      messages: [makeMessageFixture()],
      activeDraft: draft,
    });

    render(<BuilderPage registry={registry} builderClient={client} />);

    await waitFor(() => {
      expect(screen.getByTestId('builder-open-in-editor-btn')).toBeTruthy();
    });

    fireEvent.click(screen.getByTestId('builder-open-in-editor-btn'));

    await waitFor(() => {
      expect(screen.getByTestId('dedicated-flow-graph-view')).toBeTruthy();
      expect(screen.getByTestId('builder-draft-editor-pill').textContent).toBe(
        'Editing unsaved Builder draft',
      );
      expect(screen.getByTestId('builder-back-to-builder-btn')).toBeTruthy();
    });

    // Saved-only actions must be hidden in draft mode
    expect(screen.queryByTestId('back-to-flows-directory')).toBeNull();
    expect(screen.queryByTestId('toolbar-version-history')).toBeNull();
    expect(screen.queryByTestId('toggle-flow-config-modal')).toBeNull();
    expect(screen.queryByTestId('flow-config-json-modal')).toBeNull();

    // Edit flow metadata and click Save -> syncHandEditedDraft called
    act((): void => {
      useFlowGraphStore
        .getState()
        .setMetadata('Hand Edited Draft Flow', 'Updated in draft editor');
    });
    fireEvent.click(screen.getByTestId('toolbar-save'));

    await waitFor(() => {
      expect(updateDraftByHandSpy).toHaveBeenCalledWith(
        'bdraft_1',
        expect.objectContaining({
          flows: expect.arrayContaining([
            expect.objectContaining({
              flow_id: 'flw_builder_draft_1',
              config: expect.objectContaining({
                name: 'Hand Edited Draft Flow',
              }),
            }),
          ]),
        }),
        undefined,
      );
    });

    // Back to Builder returns cleanly to Builder view
    fireEvent.click(screen.getByTestId('builder-back-to-builder-btn'));
    await waitFor(() => {
      expect(screen.getByTestId('builder-page')).toBeTruthy();
    });
  });

  describe('4) Default CLI', () => {
    const ALPHA: HarnessOverview = {
      descriptor: {
        harness_id: 'Alpha', harness_class: 'AlphaHarness', display_name: 'Alpha CLI', binary_name: 'alpha', commands: [],
        capabilities: {
          structured_stream: true, system_prompt: true, resume: false, fork: false, reasoning_stream: false, mcp: true, sub_agents: false,
          plan_windows: false, list_models: false, asset_generation: false, reasoning: false, session_resume: false, session_fork: false,
          cost_reporting: false, web_tools: false, permission_rules: false, local_model_server: false,
        },
        models: [{ id: 'alpha-m1', label: 'Alpha M1', efforts: [] }],
      },
      detection: { harness_id: 'Alpha', installed: true, login: 'unknown' },
    };
    const setDefaultCli = (cli: Partial<DefaultCliResolution>): void => {
      useAgentRosterStore.setState({ harnesses: [ALPHA] });
      useAppSettingsStore.setState({
        projectEffective: {},
        effective: { settings: {}, sources: {}, default_cli: { status: 'ready', source: 'user', can_run_builder: true, effective: { harness_id: 'Alpha', model: 'alpha-m1' }, ...cli } },
      });
    };
    const FORBIDDEN = /#[0-9a-f]{3,8}\b|\b(bg|text|border)-(zinc|slate|gray|neutral)-\d|\bbg-(black|white)\b|\bdark:|transition-all/i;

    it('lists Default CLI first, starts a new chat on it and clears a picked agent', async () => {
      setDefaultCli({});
      const agentId = createStarterAgents()[0]?.id ?? '';
      const { client, updateChatSpy } = createMockBuilderClient({ chats: [makeChatFixture({ orchestrator_agent_id: agentId })] });
      const createChatSpy = vi.spyOn(client, 'createChat');
      render(<BuilderPage registry={createDefaultPluginRegistry()} builderClient={client} />);
      const select = screen.getByTestId('builder-orchestrator-select');
      if (!(select instanceof HTMLSelectElement)) throw new Error('select expected');
      expect(select.options[0]?.textContent).toBe('Default CLI (Alpha CLI · Alpha M1)');
      expect(select.value).toBe('');

      fireEvent.click(screen.getByTestId('builder-new-chat-btn'));
      await waitFor(() => { expect(createChatSpy).toHaveBeenCalledWith({ title: 'New builder chat' }); });

      await waitFor(() => { expect(screen.getByTestId('builder-chat-item-bchat_1')).toBeTruthy(); });
      fireEvent.click(within(screen.getByTestId('builder-chat-item-bchat_1')).getByText('Release Pipeline Team'));
      await waitFor(() => { expect(select.value).toBe(agentId); });
      fireEvent.change(select, { target: { value: '' } });
      expect(select.value).toBe('');
      await waitFor(() => { expect(updateChatSpy).toHaveBeenCalledWith('bchat_1', { orchestrator_agent_id: null }); });
      const classes = Array.from(document.querySelectorAll('[class]')).flatMap((el) => (el.getAttribute('class') ?? '').split(/\s+/));
      expect(classes.filter((c) => FORBIDDEN.test(c))).toEqual([]);
    });

    it('disables the composer with its reason and a Change in Settings action when the default CLI cannot run Builder', () => {
      setDefaultCli({ status: 'not_installed', can_run_builder: false, chosen: { harness_id: 'Beta' } });
      const { client } = createMockBuilderClient({ chats: [] });
      render(<BuilderPage registry={createDefaultPluginRegistry()} builderClient={client} skipInitialLoad />);
      expect(screen.getByTestId('builder-default-cli-blocked').textContent).toContain('Builder chat cannot run: the default CLI Beta is not installed.');
      expect(screen.getByTestId('builder-composer-input')).toHaveProperty('disabled', true);
      fireEvent.click(screen.getByTestId('builder-default-cli-settings'));
      expect(useNavigationStore.getState().settingsSectionId).toBe('defaults');
    });

    describe('in a project', () => {
      const GAMMA: HarnessOverview = {
        ...ALPHA,
        descriptor: { ...ALPHA.descriptor, harness_id: 'Gamma', harness_class: 'GammaHarness', display_name: 'Gamma CLI', binary_name: 'gamma', models: [{ id: 'gamma-m1', label: 'Gamma M1', efforts: [] }] },
        detection: { harness_id: 'Gamma', installed: true, login: 'unknown' },
      };
      const projectPrefs: EffectivePreferences = {
        settings: {}, sources: {},
        default_cli: { status: 'ready', source: 'project', can_run_builder: true, effective: { harness_id: 'Gamma', model: 'gamma-m1' } },
      };
      const settingsClientWith = (projectAnswer: Promise<EffectivePreferences>): BuilderSettingsClient => ({
        getSettings: vi.fn(async () => ({})),
        patchSettings: vi.fn(async () => ({})),
        getEffectivePreferences: vi.fn(async (id: ProjectId | null) => {
          if (id === null) throw new Error('user layer is not read here');
          return projectAnswer;
        }),
      });
      const renderInProject = (settingsClient: BuilderSettingsClient): void => {
        // The user's default cannot run Builder; the project's can.
        setDefaultCli({ status: 'not_installed', can_run_builder: false, chosen: { harness_id: 'Beta' } });
        useAgentRosterStore.setState({ harnesses: [ALPHA, GAMMA] });
        const { client } = createMockBuilderClient({ chats: [] });
        render(<BuilderPage registry={createDefaultPluginRegistry()} builderClient={client} settingsClient={settingsClient} projectId="prj_1" skipInitialLoad />);
      };

      it("loads the project's settings and uses its default CLI over the user's", async () => {
        const settingsClient = settingsClientWith(Promise.resolve(projectPrefs));
        renderInProject(settingsClient);
        const select = screen.getByTestId('builder-orchestrator-select');
        if (!(select instanceof HTMLSelectElement)) throw new Error('select expected');
        await waitFor(() => { expect(select.options[0]?.textContent).toBe('Default CLI (Gamma CLI · Gamma M1)'); });
        expect(settingsClient.getEffectivePreferences).toHaveBeenCalledWith('prj_1');
        expect(screen.queryByTestId('builder-default-cli-blocked')).toBeNull();
        expect(screen.getByTestId('builder-composer-input')).toHaveProperty('disabled', false);
      });

      it('does not block on the user layer before the project is loaded', () => {
        renderInProject(settingsClientWith(new Promise<EffectivePreferences>(() => undefined)));
        expect(screen.queryByTestId('builder-default-cli-blocked')).toBeNull();
        expect(screen.getByTestId('builder-composer-input')).toHaveProperty('disabled', false);
      });
    });

    it('shows the daemon refusal on default_cli on the same line and parses cli_conversation_harness_id', async () => {
      setDefaultCli({});
      const detail = 'The default CLI Alpha CLI is not installed. Choose another default CLI in Settings, or pick an agent for this chat.';
      const chat = { ...makeChatFixture(), cli_conversation_harness_id: 'Alpha' };
      const fetchImpl = vi.fn<typeof fetch>(async (_url, init) => (init?.method === 'POST'
        ? new Response(JSON.stringify({ status: 422, detail, fields: [{ field: 'default_cli', code: 'not_installed', message: detail }] }), { status: 422 })
        : new Response(JSON.stringify([chat]), { status: 200 })));
      const real = createBuilderApiClient({ baseUrl: 'http://127.0.0.1:1', fetchImpl });
      expect((await real.listChats())[0]?.cli_conversation_harness_id).toBe('Alpha');
      const { client } = createMockBuilderClient();
      render(<BuilderPage registry={createDefaultPluginRegistry()} builderClient={{ ...client, sendMessage: (id, req) => real.sendMessage(id, req) }} />);
      await waitFor(() => { expect(screen.getByTestId('builder-chat-item-bchat_1')).toBeTruthy(); });
      fireEvent.click(within(screen.getByTestId('builder-chat-item-bchat_1')).getByText('Release Pipeline Team'));
      await waitFor(() => { expect(screen.getByTestId('builder-message-bmsg_1')).toBeTruthy(); });
      fireEvent.change(screen.getByTestId('builder-composer-input'), { target: { value: 'Hello' } });
      fireEvent.click(screen.getByTestId('builder-send-btn'));
      await waitFor(() => { expect(screen.getByTestId('builder-default-cli-blocked').textContent).toContain(detail); });
      expect(screen.queryByTestId('builder-error-banner')).toBeNull();
      expect(screen.getByTestId('builder-default-cli-settings')).toBeTruthy();
    });
  });
});
