import { beforeEach, describe, expect, it } from 'vitest';
import type {
  AgentConfigFile,
  BuilderChat,
  BuilderDraft,
  BuilderMessage,
  BuilderSavePreview,
  BuilderSaveResponse,
} from '@prometheon/contracts';
import {
  createBuilderApiClient,
  subscribeChatStream,
  type BuilderApiClient,
  type BuilderStreamFrame,
  type BuilderWebSocketLike,
} from './builderApiClient';
import { reduceBuilderStreamFrame, useBuilderStore } from './builderStore';

function makeAgentConfig(name = 'Builder Agent'): AgentConfigFile {
  return {
    schema_version: 1,
    agent_id: 'agt_builder_test',
    name,
    role: 'Architect',
    category: 'Product',
    backing_kind: 'ConfigFile',
    harness_class: 'ClaudeCodeHarness',
    provider: 'ClaudeCode',
    model: 'claude-sonnet-4-6',
    effort: 'high',
    system_prompt: 'Design clean workflows.',
    main_prompt: '{{brief}}',
    output_contract: { kind: 'cards' },
    tools: { read: true, edit: false, shell: false, web: false, library_item_ids: [] },
    fallback_models: [],
    fallback_when_judging: false,
    capabilities: ['kanban-planning'],
    budgets: { timeout_secs: 300, max_turns: 8, max_consults: 2 },
    icon_glyph: 'BA',
    icon_color: 'blue',
  };
}

function makeChat(overrides: Partial<BuilderChat> = {}): BuilderChat {
  return {
    id: 'bchat_1',
    title: 'Initial chat',
    summary: null,
    archived: false,
    orchestrator_agent_id: 'agt_orch',
    cli_conversation_id: null,
    target_flow_id: null,
    target_agent_id: null,
    draft_id: 'bdraft_1',
    created_at_utc_ms: 1000,
    updated_at_utc_ms: 1000,
    ...overrides,
  };
}

function makeDraft(name = 'Builder Agent', editedByHand = false): BuilderDraft {
  return {
    id: 'bdraft_1',
    chat_id: 'bchat_1',
    current: {
      agents: [{ agent_id: 'agt_builder_test', config: makeAgentConfig(name), base_revision: null, is_new: true }],
      flows: [],
      rationales: [{ target_kind: 'agent', target_id: 'agt_builder_test', rationale: 'Handles planning' }],
    },
    steps: [
      {
        step_id: 'bstep_1',
        message_id: 'bmsg_2',
        label: 'Initial draft',
        snapshot: {
          agents: [{ agent_id: 'agt_builder_test', config: makeAgentConfig('Step 1 Agent'), base_revision: null, is_new: true }],
          flows: [],
        },
        created_at_utc_ms: 1100,
      },
    ],
    edited_by_hand_pending_note: editedByHand,
    updated_at_utc_ms: 1200,
  };
}

function makeMessage(id: string, role: BuilderMessage['role'], content: string): BuilderMessage {
  return {
    id,
    chat_id: 'bchat_1',
    role,
    content,
    tool_summaries: [],
    changed_items: [],
    step_id_before: null,
    token_usage: { input_tokens: 10, output_tokens: 20 },
    created_at_utc_ms: 1150,
  };
}

describe('builderStore & builderApiClient', () => {
  beforeEach(() => {
    useBuilderStore.getState().resetBuilderStore();
  });

  it('reduces stream frames (text_delta, tool_summary, token_usage, draft_updated, message_complete) and handles WS subscription', () => {
    const draft = makeDraft('Streamed Agent');
    const completeMsg = makeMessage('bmsg_stream', 'assistant', 'Done building.');

    useBuilderStore.getState().applyStreamFrame({ type: 'text_delta', delta: 'Hello ' });
    useBuilderStore.getState().applyStreamFrame({ type: 'text_delta', delta: 'world' });
    useBuilderStore.getState().applyStreamFrame({
      type: 'tool_summary',
      summary: { tool_name: 'draft_agent', summary: 'Created agt_builder_test', succeeded: true },
    });
    useBuilderStore.getState().applyStreamFrame({
      type: 'token_usage',
      token_usage: { input_tokens: 42, output_tokens: 18 },
    });
    useBuilderStore.getState().applyStreamFrame({ type: 'draft_updated', draft });

    let state = useBuilderStore.getState();
    expect(state.isStreaming).toBe(true);
    expect(state.streamingText).toBe('Hello world');
    expect(state.streamingToolSummaries).toHaveLength(1);
    expect(state.streamingTokens).toEqual({ input_tokens: 42, output_tokens: 18 });
    expect(state.activeDraft?.current.agents?.[0]?.config.name).toBe('Streamed Agent');

    useBuilderStore.getState().applyStreamFrame({
      type: 'message_complete',
      message: completeMsg,
      draft: null,
    });
    state = useBuilderStore.getState();
    expect(state.isStreaming).toBe(false);
    expect(state.streamingText).toBe('');
    expect(state.streamingToolSummaries).toEqual([]);
    expect(state.streamingTokens).toBeNull();
    expect(state.messages).toEqual([completeMsg]);
    expect(state.activeDraft).toBeNull();

    const errState = reduceBuilderStreamFrame(state, { type: 'error', message: 'Stream dropped' });
    expect(errState.isStreaming).toBe(false);
    expect(errState.error).toBe('Stream dropped');

    const listeners = new Map<string, Array<(ev: unknown) => void>>();
    let closedCalled = false;
    let capturedUrl = '';
    const fakeSocket: BuilderWebSocketLike = {
      readyState: 1,
      close: () => {
        closedCalled = true;
      },
      addEventListener: (type, listener) => {
        const list = listeners.get(type) ?? [];
        list.push(listener);
        listeners.set(type, list);
      },
    };
    const received: BuilderStreamFrame[] = [];
    const unsubscribe = subscribeChatStream('bchat_1', (f) => received.push(f), {
      baseUrl: 'http://127.0.0.1:4100',
      projectId: 'proj_1',
      webSocketFactory: (url) => {
        capturedUrl = url;
        return fakeSocket;
      },
    });
    expect(capturedUrl).toBe('ws://127.0.0.1:4100/api/builder/chats/bchat_1/ws?project_id=proj_1');
    for (const fn of listeners.get('message') ?? []) {
      fn({ data: JSON.stringify({ type: 'text_delta', delta: 'chunk' }) });
    }
    expect(received).toEqual([{ type: 'text_delta', delta: 'chunk' }]);
    unsubscribe();
    expect(closedCalled).toBe(true);
  });

  it('handles chat lifecycle (startChat, renameChat, archiveChat, deleteChat) and HTTP URLs', async () => {
    const calls: Array<{ url: string; method: string }> = [];
    const chat = makeChat();
    const renamed = makeChat({ title: 'Renamed chat', updated_at_utc_ms: 2000 });
    const archived = makeChat({ title: 'Renamed chat', archived: true, updated_at_utc_ms: 3000 });
    const draft = makeDraft();

    const fetchImpl: typeof fetch = async (input, init) => {
      const url = typeof input === 'string' ? input : input instanceof URL ? input.toString() : input.url;
      const method = init?.method ?? 'GET';
      calls.push({ url, method });

      if (method === 'POST' && url.endsWith('/api/builder/chats?project_id=proj_1')) {
        return new Response(JSON.stringify({ chat, draft }), { status: 201 });
      }
      if (method === 'GET' && url.includes('/api/builder/chats?')) {
        return new Response(JSON.stringify([chat]), { status: 200 });
      }
      if (method === 'PATCH' && url.includes('/api/builder/chats/bchat_1')) {
        const isArchive = typeof init?.body === 'string' && init.body.includes('"archived"');
        return new Response(JSON.stringify(isArchive ? archived : renamed), { status: 200 });
      }
      if (method === 'DELETE' && url.includes('/api/builder/chats/bchat_1')) {
        return new Response(null, { status: 204 });
      }
      return new Response(JSON.stringify({ detail: 'Unexpected route' }), { status: 404 });
    };

    const client: BuilderApiClient = createBuilderApiClient({ baseUrl: 'http://127.0.0.1:4100', fetchImpl });

    const created = await useBuilderStore.getState().startChat(client, { title: 'Initial chat', project_id: 'proj_1' });
    expect(created?.id).toBe('bchat_1');
    expect(useBuilderStore.getState().activeChatId).toBe('bchat_1');
    expect(useBuilderStore.getState().activeDraft?.id).toBe('bdraft_1');

    const updatedTitle = await useBuilderStore.getState().renameChat(client, 'bchat_1', 'Renamed chat', 'proj_1');
    expect(updatedTitle?.title).toBe('Renamed chat');
    expect(useBuilderStore.getState().chats[0]?.title).toBe('Renamed chat');

    await useBuilderStore.getState().archiveChat(client, 'bchat_1', true, 'proj_1');
    expect(useBuilderStore.getState().chats).toEqual([]);
    expect(useBuilderStore.getState().activeChatId).toBeNull();

    await useBuilderStore.getState().loadChats(client, 'proj_1', false);
    expect(useBuilderStore.getState().chats).toHaveLength(1);

    const deleted = await useBuilderStore.getState().deleteChat(client, 'bchat_1', 'proj_1');
    expect(deleted).toBe(true);
    expect(useBuilderStore.getState().chats).toEqual([]);
    expect(calls.map((c) => `${c.method} ${c.url}`)).toEqual([
      'POST http://127.0.0.1:4100/api/builder/chats?project_id=proj_1',
      'PATCH http://127.0.0.1:4100/api/builder/chats/bchat_1?project_id=proj_1',
      'PATCH http://127.0.0.1:4100/api/builder/chats/bchat_1?project_id=proj_1',
      'GET http://127.0.0.1:4100/api/builder/chats?project_id=proj_1&include_archived=false',
      'DELETE http://127.0.0.1:4100/api/builder/chats/bchat_1?project_id=proj_1',
    ]);
  });

  it('supports revertToStep, syncHandEditedDraft, loadSavePreview, commitDraftSave, and dropActiveDraft', async () => {
    const revertedDraft = makeDraft('Step 1 Agent');
    const handEditedDraft = makeDraft('Hand Edited Agent', true);
    const preview: BuilderSavePreview = {
      draft_id: 'bdraft_1',
      valid: true,
      errors: [],
      warnings: ['New agent requests edit permission'],
      human_summary: ['Create agent Hand Edited Agent'],
      json_diff: '+ "name": "Hand Edited Agent"',
      proposed_permissions: [
        {
          id: 'perm_1',
          target_kind: 'agent',
          target_id: 'agt_builder_test',
          target_name: 'Hand Edited Agent',
          permission: 'edit',
          description: 'Allow editing files',
        },
      ],
      conflicts: [],
    };
    const saveResponse: BuilderSaveResponse = {
      saved_agent_ids: ['agt_builder_test'],
      saved_flow_ids: [],
    };

    const fetchImpl: typeof fetch = async (input, init) => {
      const url = typeof input === 'string' ? input : input instanceof URL ? input.toString() : input.url;
      const method = init?.method ?? 'GET';

      if (method === 'POST' && url.includes('/api/builder/drafts/bdraft_1/revert/bstep_1')) {
        return new Response(JSON.stringify(revertedDraft), { status: 200 });
      }
      if (method === 'PUT' && url.includes('/api/builder/drafts/bdraft_1')) {
        return new Response(JSON.stringify(handEditedDraft), { status: 200 });
      }
      if (method === 'GET' && url.includes('/api/builder/drafts/bdraft_1/save-preview')) {
        return new Response(JSON.stringify(preview), { status: 200 });
      }
      if (method === 'POST' && url.includes('/api/builder/drafts/bdraft_1/save')) {
        return new Response(JSON.stringify(saveResponse), { status: 200 });
      }
      if (method === 'DELETE' && url.includes('/api/builder/drafts/bdraft_1')) {
        return new Response(null, { status: 204 });
      }
      return new Response(JSON.stringify({ detail: 'Not found' }), { status: 404 });
    };

    const client = createBuilderApiClient({ baseUrl: 'http://127.0.0.1:4100', fetchImpl });

    const reverted = await useBuilderStore.getState().revertToStep(client, 'bdraft_1', 'bstep_1', 'proj_1');
    expect(reverted?.current.agents?.[0]?.config.name).toBe('Step 1 Agent');
    expect(useBuilderStore.getState().activeDraft?.current.agents?.[0]?.config.name).toBe('Step 1 Agent');

    const synced = await useBuilderStore.getState().syncHandEditedDraft(client, 'bdraft_1', handEditedDraft.current, 'proj_1');
    expect(synced?.edited_by_hand_pending_note).toBe(true);
    expect(useBuilderStore.getState().activeDraft?.edited_by_hand_pending_note).toBe(true);

    const loadedPreview = await useBuilderStore.getState().loadSavePreview(client, 'bdraft_1', 'proj_1');
    expect(loadedPreview?.valid).toBe(true);
    expect(useBuilderStore.getState().savePreview?.proposed_permissions).toHaveLength(1);

    const saved = await useBuilderStore.getState().commitDraftSave(
      client,
      'bdraft_1',
      { approved_permission_ids: ['perm_1'], conflict_resolutions: {} },
      'proj_1',
    );
    expect(saved?.saved_agent_ids).toEqual(['agt_builder_test']);
    expect(useBuilderStore.getState().savePreview).toBeNull();

    const dropped = await useBuilderStore.getState().dropActiveDraft(client, 'bdraft_1', 'proj_1');
    expect(dropped).toBe(true);
    expect(useBuilderStore.getState().activeDraft).toBeNull();
  });
});
