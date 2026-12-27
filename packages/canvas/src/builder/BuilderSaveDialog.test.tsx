import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type {
  AgentConfigFile,
  BuilderChat,
  BuilderDraft,
  BuilderMessage,
  BuilderSavePreview,
  BuilderSaveRequest,
  FlowConfigFile,
} from '@prometheon/contracts';
import {
  createStarterAgents,
  findBuiltInFlowGraphTemplate,
  turnRoundFlowEngine,
  useAgentRosterStore,
  useBuilderStore,
  useFlowGraphStore,
  useNavigationStore,
} from '@prometheon/domain';
import type { BuilderApiClient } from '@prometheon/domain';
import { AgentProfileForm } from '@prometheon/nodes';
import { Toaster, clearToasts, setLocale } from '@prometheon/ui';
import { DedicatedFlowGraphView } from '../flows/DedicatedFlowGraphView';
import { HomeOverviewPage } from '../home/HomeOverviewPage';
import { createDefaultPluginRegistry } from '../registry';
import { BuilderDraftPreview } from './BuilderDraftPreview';
import { BuilderModalSheet } from './BuilderModalSheet';
import { BuilderPage } from './BuilderPage';
import { BuilderSaveDialog } from './BuilderSaveDialog';

function makeAgentConfig(id: string, name: string): AgentConfigFile {
  return {
    schema_version: 1,
    agent_id: id,
    name,
    role: 'Reviewer',
    category: 'Qa',
    backing_kind: 'ConfigFile',
    harness_class: 'ClaudeCodeHarness',
    provider: 'ClaudeCode',
    model: 'claude-sonnet-4-6',
    effort: 'medium',
    system_prompt: 'Review diffs.',
    main_prompt: '{{brief}}',
    output_contract: { kind: 'verdict' },
    tools: { read: true, edit: false, shell: true, web: false, library_item_ids: [] },
    fallback_models: [],
    fallback_when_judging: false,
    capabilities: ['review'],
    budgets: { timeout_secs: 300, max_turns: 6, max_consults: 1 },
    icon_glyph: 'RV',
    icon_color: 'blue',
  };
}

function makeFlowConfig(id: string, name: string): FlowConfigFile {
  const tpl = findBuiltInFlowGraphTemplate('tpl_parallel_fanout');
  const extracted = turnRoundFlowEngine.extractConfigFile(tpl, { isTemplate: false });
  return { ...extracted, flow_id: id, name, is_template: false };
}

function makeDraftFixture(): BuilderDraft {
  return {
    id: 'bdraft_save_1',
    chat_id: 'bchat_1',
    current: {
      agents: [
        { agent_id: 'agt_new_1', config: makeAgentConfig('agt_new_1', 'Architect'), base_revision: null, is_new: true },
        { agent_id: 'agt_edit_1', config: makeAgentConfig('agt_edit_1', 'Verifier'), base_revision: 2, is_new: false },
      ],
      flows: [
        { flow_id: 'flw_new_1', config: makeFlowConfig('flw_new_1', 'QA Pipeline'), base_revision: null, is_new: true },
      ],
      rationales: [],
    },
    steps: [],
    edited_by_hand_pending_note: false,
    updated_at_utc_ms: 1_700_000_050_000,
  };
}

function makeChat(overrides: Partial<BuilderChat> = {}): BuilderChat {
  return {
    id: 'bchat_1',
    title: 'Team Builder Chat',
    summary: null,
    archived: false,
    orchestrator_agent_id: null,
    cli_conversation_id: null,
    target_flow_id: null,
    target_agent_id: null,
    draft_id: 'bdraft_save_1',
    created_at_utc_ms: 1_700_000_000_000,
    updated_at_utc_ms: 1_700_000_050_000,
    ...overrides,
  };
}

function makeMessage(content: string, role: BuilderMessage['role'] = 'assistant'): BuilderMessage {
  return {
    id: `bmsg_${Math.random().toString(36).slice(2, 8)}`,
    chat_id: 'bchat_1',
    role,
    content,
    tool_summaries: [],
    changed_items: [],
    step_id_before: null,
    token_usage: null,
    created_at_utc_ms: 1_700_000_040_000,
  };
}

function makeMockBuilderClient(options?: {
  readonly chats?: readonly BuilderChat[];
  readonly draft?: BuilderDraft | null;
  readonly savePreview?: BuilderSavePreview;
}): {
  readonly client: BuilderApiClient;
  readonly createChatSpy: ReturnType<typeof vi.fn<BuilderApiClient['createChat']>>;
  readonly getChatSpy: ReturnType<typeof vi.fn<BuilderApiClient['getChat']>>;
  readonly sendMessageSpy: ReturnType<typeof vi.fn<BuilderApiClient['sendMessage']>>;
  readonly saveDraftSpy: ReturnType<typeof vi.fn<BuilderApiClient['saveDraft']>>;
} {
  let chats = [...(options?.chats ?? [makeChat()])];
  const draft = options?.draft !== undefined ? options.draft : makeDraftFixture();
  const savePreview: BuilderSavePreview = options?.savePreview ?? {
    draft_id: 'bdraft_save_1',
    valid: true,
    errors: [],
    warnings: [],
    human_summary: ['Create agent Architect', 'Update agent Verifier'],
    json_diff: '{"ok":true}',
    proposed_permissions: [
      {
        id: 'perm_shell_1',
        target_kind: 'agent',
        target_id: 'agt_new_1',
        target_name: 'Architect',
        permission: 'shell',
        description: 'Allow shell command execution',
      },
      {
        id: 'perm_edit_2',
        target_kind: 'agent',
        target_id: 'agt_edit_1',
        target_name: 'Verifier',
        permission: 'edit',
        description: 'Allow workspace file edits',
      },
    ],
    conflicts: [],
  };

  const createChatSpy = vi.fn<BuilderApiClient['createChat']>(async (req) => {
    const created = makeChat({
      id: `bchat_${String(chats.length + 1)}`,
      title: req.title,
      target_flow_id: req.target_flow_id ?? null,
      target_agent_id: req.target_agent_id ?? null,
    });
    chats = [created, ...chats];
    return { chat: created, draft };
  });
  const getChatSpy = vi.fn<BuilderApiClient['getChat']>(async (chatId) => ({
    chat: chats.find((c) => c.id === chatId) ?? makeChat({ id: chatId }),
    messages: [makeMessage('Existing scoped context')],
    draft,
  }));
  const sendMessageSpy = vi.fn<BuilderApiClient['sendMessage']>(async (chatId, req) => ({
    user_message: makeMessage(req.content, 'user'),
    assistant_message: makeMessage(`Ack: ${req.content}`, 'assistant'),
    draft,
  }));
  const saveDraftSpy = vi.fn<BuilderApiClient['saveDraft']>(async () => ({
    saved_agent_ids: ['agt_new_1', 'agt_edit_1'],
    saved_flow_ids: ['flw_new_1'],
  }));

  const client: BuilderApiClient = {
    listChats: vi.fn(async (opts) => (opts?.includeArchived ? chats : chats.filter((c) => !c.archived))),
    createChat: createChatSpy,
    getChat: getChatSpy,
    updateChat: vi.fn(async (id) => makeChat({ id })),
    deleteChat: vi.fn(async () => undefined),
    sendMessage: sendMessageSpy,
    getDraft: vi.fn(async () => {
      if (draft === null) throw new Error('No draft');
      return draft;
    }),
    updateDraftByHand: vi.fn(async () => draft ?? makeDraftFixture()),
    revertDraftToStep: vi.fn(async () => draft ?? makeDraftFixture()),
    getSavePreview: vi.fn(async () => savePreview),
    saveDraft: saveDraftSpy,
    dropDraft: vi.fn(async () => undefined),
    subscribeChatStream: vi.fn(() => (): void => undefined),
  };

  return { client, createChatSpy, getChatSpy, sendMessageSpy, saveDraftSpy };
}

describe('BuilderSaveDialog, BuilderModalSheet, and Home Builder starter', () => {
  beforeEach(() => {
    window.innerWidth = 1440;
    window.innerHeight = 900;
    clearToasts();
    useBuilderStore.getState().resetBuilderStore();
    useNavigationStore.getState().resetNavigation();
    useAgentRosterStore.setState({ agents: createStarterAgents() });
  });

  afterEach(() => {
    cleanup();
    clearToasts();
    vi.restoreAllMocks();
  });

  it('1) renders unticked-by-default permissions, summarizes creations/edits/collisions, and omits unchecked permissions from approved_permission_ids', () => {
    const draft = makeDraftFixture();
    const existingAgents = createStarterAgents();
    const onConfirmSave = vi.fn<(req: BuilderSaveRequest) => void>();
    const savePreview: BuilderSavePreview = {
      draft_id: draft.id,
      valid: true,
      errors: [],
      warnings: [],
      human_summary: ['Create agent Architect', 'Update agent Verifier'],
      json_diff: '{"agents":2}',
      proposed_permissions: [
        {
          id: 'perm_shell_1',
          target_kind: 'agent',
          target_id: 'agt_new_1',
          target_name: 'Architect',
          permission: 'shell',
          description: 'Run local build scripts',
        },
        {
          id: 'perm_edit_2',
          target_kind: 'agent',
          target_id: 'agt_edit_1',
          target_name: 'Verifier',
          permission: 'edit',
          description: 'Edit workspace files',
        },
      ],
      conflicts: [],
    };

    render(
      <BuilderSaveDialog
        open={true}
        draft={draft}
        savePreview={savePreview}
        existingAgents={existingAgents}
        existingFlows={[]}
        onConfirmSave={onConfirmSave}
        onClose={vi.fn()}
      />,
    );

    const summary = screen.getByTestId('builder-save-summary');
    expect(summary.textContent).toContain('Creations: 2');
    expect(summary.textContent).toContain('Edits: 1');
    expect(summary.textContent).toContain('Name collisions: 1');
    expect(screen.getByTestId('builder-save-collisions').textContent).toContain('Architect');

    const cbShell = screen.getByTestId('builder-permission-checkbox-perm_shell_1');
    const cbEdit = screen.getByTestId('builder-permission-checkbox-perm_edit_2');
    if (!(cbShell instanceof HTMLInputElement) || !(cbEdit instanceof HTMLInputElement)) {
      throw new Error('Expected checkbox inputs');
    }
    expect(cbShell.checked).toBe(false);
    expect(cbEdit.checked).toBe(false);

    // Opt-in only to perm_edit_2; perm_shell_1 stays unticked and omitted
    fireEvent.click(cbEdit);
    expect(cbShell.checked).toBe(false);
    expect(cbEdit.checked).toBe(true);

    fireEvent.click(screen.getByTestId('builder-save-confirm-btn'));
    expect(onConfirmSave).toHaveBeenCalledTimes(1);
    expect(onConfirmSave).toHaveBeenCalledWith({
      approved_permission_ids: ['perm_edit_2'],
    });
  });

  it('says the save dialog and the draft preview in Spanish, keeping the names as written', () => {
    setLocale('es');
    try {
      const draft = makeDraftFixture();
      render(<BuilderSaveDialog open={true} draft={draft} savePreview={null} existingAgents={[]} existingFlows={[]} onConfirmSave={vi.fn()} onClose={vi.fn()} />);
      const dialog = screen.getByTestId('builder-save-dialog').textContent;
      for (const text of ['Revisar y guardar el borrador del Builder', 'Creaciones: ', 'Confirmar y guardar', 'Cancelar']) expect(dialog).toContain(text);
      for (const text of ['Review & Save', 'Creations:', 'Confirm Save']) expect(dialog).not.toContain(text);
      cleanup();
      render(<BuilderDraftPreview draft={draft} registry={createDefaultPluginRegistry()} />);
      expect(screen.getByTestId('builder-preview-tab-agents').textContent).toBe('Agentes');
      expect(screen.getByTestId('builder-preview-tab-changes').textContent).toBe('Cambios');
    } finally {
      setLocale(null);
    }
  });

  it('2) blocks saving invalid drafts and gates confirm until every conflict has an explicit choice selected', () => {
    const draft = makeDraftFixture();
    const onConfirmSave = vi.fn<(req: BuilderSaveRequest) => void>();

    const { rerender } = render(
      <BuilderSaveDialog
        open={true}
        draft={draft}
        savePreview={{
          draft_id: draft.id,
          valid: false,
          errors: ['Flow step 1 has an unbound agent reference.'],
          warnings: [],
          human_summary: [],
          json_diff: '{}',
          proposed_permissions: [],
          conflicts: [],
        }}
        onConfirmSave={onConfirmSave}
        onClose={vi.fn()}
      />,
    );

    expect(screen.getByTestId('builder-save-validation-errors').textContent).toContain(
      'Flow step 1 has an unbound agent reference.',
    );
    const confirmInvalid = screen.getByTestId('builder-save-confirm-btn');
    expect(confirmInvalid.hasAttribute('disabled')).toBe(true);
    fireEvent.click(confirmInvalid);
    expect(onConfirmSave).not.toHaveBeenCalled();

    // Valid draft with 1 concurrent-edit conflict -> gated until choice picked
    rerender(
      <BuilderSaveDialog
        open={true}
        draft={draft}
        savePreview={{
          draft_id: draft.id,
          valid: true,
          errors: [],
          warnings: [],
          human_summary: ['Update agent Verifier'],
          json_diff: '{}',
          proposed_permissions: [],
          conflicts: [
            {
              target_kind: 'agent',
              target_id: 'agt_edit_1',
              target_name: 'Verifier',
              reason: 'Updated in another tab since draft started.',
              expected_revision: 2,
              current_revision: 3,
            },
          ],
        }}
        onConfirmSave={onConfirmSave}
        onClose={vi.fn()}
      />,
    );

    const confirmConflicted = screen.getByTestId('builder-save-confirm-btn');
    expect(confirmConflicted.hasAttribute('disabled')).toBe(true);

    fireEvent.click(screen.getByTestId('builder-conflict-choice-agt_edit_1-save_as_copy'));
    expect(screen.getByTestId('builder-save-confirm-btn').hasAttribute('disabled')).toBe(false);

    fireEvent.click(screen.getByTestId('builder-save-confirm-btn'));
    expect(onConfirmSave).toHaveBeenCalledWith({
      approved_permission_ids: [],
      conflict_resolutions: {
        'agent:agt_edit_1': 'save_as_copy',
      },
    });
  });

  it('3) opens BuilderSaveDialog on case-insensitive "Save it" without auto-saving, and triggers Undo banner + toast after confirm', async () => {
    const draft = makeDraftFixture();
    const { client, saveDraftSpy } = makeMockBuilderClient({ draft });
    const registry = createDefaultPluginRegistry();

    useBuilderStore.setState({
      chats: [makeChat()],
      activeChatId: 'bchat_1',
      messages: [makeMessage('Draft ready.')],
      activeDraft: draft,
    });

    render(
      <>
        <BuilderPage registry={registry} builderClient={client} />
        <Toaster />
      </>,
    );

    fireEvent.change(screen.getByTestId('builder-composer-input'), {
      target: { value: 'save it' },
    });
    fireEvent.click(screen.getByTestId('builder-send-btn'));

    await waitFor(() => {
      expect(screen.getByTestId('builder-save-dialog')).toBeTruthy();
    });
    expect(saveDraftSpy).not.toHaveBeenCalled();

    fireEvent.click(screen.getByTestId('builder-save-confirm-btn'));

    await waitFor(() => {
      expect(saveDraftSpy).toHaveBeenCalledTimes(1);
      expect(screen.queryByTestId('builder-save-dialog')).toBeNull();
      expect(screen.getByTestId('builder-save-undo-banner')).toBeTruthy();
      expect(screen.getByTestId('prometheon-toaster').textContent).toContain('Undo');
    });
  });

  it('4) BuilderModalSheet resumes newest scoped open chat or starts a scoped chat, and mounts in DedicatedFlowGraphView & AgentProfileForm', async () => {
    const registry = createDefaultPluginRegistry();
    const olderFlowChat = makeChat({ id: 'bchat_old', target_flow_id: 'flw_target_1', updated_at_utc_ms: 1_700_000_010_000 });
    const newerFlowChat = makeChat({ id: 'bchat_new', target_flow_id: 'flw_target_1', updated_at_utc_ms: 1_700_000_090_000 });
    const archivedFlowChat = makeChat({ id: 'bchat_arch', target_flow_id: 'flw_target_1', archived: true, updated_at_utc_ms: 1_700_000_999_000 });
    const { client, getChatSpy, createChatSpy } = makeMockBuilderClient({
      chats: [olderFlowChat, newerFlowChat, archivedFlowChat],
    });

    const flowTpl = findBuiltInFlowGraphTemplate('tpl_small_fix');
    useFlowGraphStore.getState().loadFlow({ ...flowTpl, id: 'flw_target_1', name: 'Target Flow' }, 1);

    const { unmount } = render(
      <DedicatedFlowGraphView
        registry={registry}
        apiBaseUrl="http://127.0.0.1:4310"
        builderClient={client}
        rosterAgents={createStarterAgents()}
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
        onRefreshSavedFlows={vi.fn()}
        onSave={vi.fn()}
        onRun={vi.fn().mockResolvedValue(undefined)}
        onCancel={vi.fn()}
        onBrowseDirectory={vi.fn().mockResolvedValue({ current_path: '/', parent_path: null, is_writable_on_disk: true, shortcuts: [], entries: [] })}
        onCloseInspector={vi.fn()}
        onUpdateNode={vi.fn()}
        onDeleteNode={vi.fn()}
        onDismissBanner={vi.fn()}
      />,
    );

    fireEvent.click(screen.getByTestId('flow-ask-builder-btn'));

    await waitFor(() => {
      const sheet = screen.getByTestId('builder-modal-sheet');
      expect(sheet.getAttribute('aria-modal')).toBe('true');
      expect(getChatSpy).toHaveBeenCalledWith('bchat_new', undefined);
    });
    expect(createChatSpy).not.toHaveBeenCalled();

    unmount();

    // Agent scope with no existing chat starts a new chat scoped to target_agent_id, wired via AgentProfileForm.onOpenBuilder
    const onOpenBuilderSpy = vi.fn<() => void>();
    render(
      <>
        <AgentProfileForm
          layout="page"
          harnesses={[]}
          existingAgents={[]}
          onSubmit={vi.fn()}
          onCancel={vi.fn()}
          onOpenBuilder={onOpenBuilderSpy}
        />
        <BuilderModalSheet
          open={true}
          onClose={vi.fn()}
          registry={registry}
          builderClient={client}
          targetAgentId="agt_brand_new"
          entityTitle="Brand New Agent"
        />
      </>,
    );

    fireEvent.click(screen.getByTestId('agent-editor-ask-builder-btn'));
    expect(onOpenBuilderSpy).toHaveBeenCalledTimes(1);

    await waitFor(() => {
      expect(createChatSpy).toHaveBeenCalledWith(
        expect.objectContaining({
          target_agent_id: 'agt_brand_new',
        }),
      );
    });
  });

  it('5) HomeOverviewPage "Describe the team you want" starter launches a Builder chat with that message and navigates to builder route', async () => {
    const { client, createChatSpy, sendMessageSpy } = makeMockBuilderClient();

    render(
      <HomeOverviewPage
        sessions={[]}
        agents={[]}
        projects={[]}
        builderClient={client}
        onOpenSession={vi.fn()}
        onOpenProject={vi.fn()}
        onCreateProject={vi.fn().mockResolvedValue(null)}
        onDeleteProject={vi.fn().mockResolvedValue(true)}
      />,
    );

    const input = screen.getByLabelText('Describe the team you want');
    fireEvent.change(input, { target: { value: 'Build a planner and security reviewer team' } });
    fireEvent.click(screen.getByTestId('home-builder-prompt-submit'));

    await waitFor(() => {
      expect(createChatSpy).toHaveBeenCalledWith(
        expect.objectContaining({
          initial_message: 'Build a planner and security reviewer team',
        }),
      );
      expect(sendMessageSpy).toHaveBeenCalledWith(
        expect.any(String),
        expect.objectContaining({ content: 'Build a planner and security reviewer team' }),
      );
      expect(useNavigationStore.getState().activePage).toBe('builder');
    });
  });
});
