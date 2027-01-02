import { create } from 'zustand';
import type { StoreApi, UseBoundStore } from 'zustand';
import type {
  AgentId,
  BuilderChat,
  BuilderChatId,
  BuilderDraft,
  BuilderDraftId,
  BuilderDraftSnapshot,
  BuilderMessage,
  BuilderSavePreview,
  BuilderSaveRequest,
  BuilderSaveResponse,
  BuilderStepId,
  BuilderToolCallSummary,
  ProjectId,
  TokenUsage,
} from '@prometheon/contracts';
import type {
  BuilderApiClient,
  BuilderStreamFrame,
  CreateBuilderChatRequest,
} from './builderApiClient';
import { Spec002ApiError } from './wireHelpers';
import { useDisclaimerStore } from './disclaimerApiClient';

export interface BuilderStoreData {
  readonly chats: readonly BuilderChat[];
  readonly activeChatId: BuilderChatId | null;
  readonly messages: readonly BuilderMessage[];
  readonly activeDraft: BuilderDraft | null;
  readonly savePreview: BuilderSavePreview | null;
  readonly streamingText: string;
  readonly streamingToolSummaries: readonly BuilderToolCallSummary[];
  readonly streamingTokens: TokenUsage | null;
  readonly isStreaming: boolean;
  readonly loading: boolean;
  readonly error: string | null;
  /** Why the daemon refused to run Builder chat on the default CLI (a 422 on `default_cli`). */
  readonly defaultCliRefusal: string | null;
  readonly includeArchived: boolean;
}

export interface SendChatMessageOptions {
  readonly projectId?: ProjectId | undefined;
  readonly orchestratorAgentId?: AgentId | undefined;
}

export interface BuilderStoreState extends BuilderStoreData {
  readonly loadChats: (client: BuilderApiClient, projectId?: ProjectId, includeArchived?: boolean) => Promise<void>;
  readonly startChat: (client: BuilderApiClient, req: CreateBuilderChatRequest) => Promise<BuilderChat | null>;
  readonly selectChat: (client: BuilderApiClient, chatId: BuilderChatId, projectId?: ProjectId) => Promise<void>;
  readonly renameChat: (client: BuilderApiClient, chatId: BuilderChatId, title: string, projectId?: ProjectId) => Promise<BuilderChat | null>;
  readonly archiveChat: (client: BuilderApiClient, chatId: BuilderChatId, archived: boolean, projectId?: ProjectId) => Promise<BuilderChat | null>;
  readonly deleteChat: (client: BuilderApiClient, chatId: BuilderChatId, projectId?: ProjectId) => Promise<boolean>;
  /** Picks the agent a chat runs on; null runs it on the default CLI. */
  readonly setChatOrchestrator: (client: BuilderApiClient, chatId: BuilderChatId, agentId: AgentId | null, projectId?: ProjectId) => Promise<BuilderChat | null>;
  readonly sendChatMessage: (client: BuilderApiClient, chatId: BuilderChatId, content: string, options?: SendChatMessageOptions) => Promise<BuilderMessage | null>;
  readonly applyStreamFrame: (frame: BuilderStreamFrame) => void;
  readonly revertToStep: (client: BuilderApiClient, draftId: BuilderDraftId, stepId: BuilderStepId, projectId?: ProjectId) => Promise<BuilderDraft | null>;
  readonly syncHandEditedDraft: (client: BuilderApiClient, draftId: BuilderDraftId, snapshot: BuilderDraftSnapshot, projectId?: ProjectId) => Promise<BuilderDraft | null>;
  readonly loadSavePreview: (client: BuilderApiClient, draftId: BuilderDraftId, projectId?: ProjectId) => Promise<BuilderSavePreview | null>;
  readonly commitDraftSave: (client: BuilderApiClient, draftId: BuilderDraftId, req: BuilderSaveRequest, projectId?: ProjectId) => Promise<BuilderSaveResponse | null>;
  readonly dropActiveDraft: (client: BuilderApiClient, draftId: BuilderDraftId, projectId?: ProjectId) => Promise<boolean>;
  readonly resetBuilderStore: () => void;
}

/** Maximum in-flight streaming preview characters retained before tail-trimming (persisted messages are never truncated). */
export const MAX_BUILDER_STREAM_CHARS: number = 256 * 1024;
/** Maximum in-flight streaming tool call summaries retained per active assistant turn. */
export const MAX_BUILDER_TOOL_SUMMARIES: number = 200;

const STREAM_RESET: Pick<BuilderStoreData, 'streamingText' | 'streamingToolSummaries' | 'streamingTokens' | 'isStreaming'> = {
  streamingText: '',
  streamingToolSummaries: [],
  streamingTokens: null,
  isStreaming: false,
};

function appendBoundedStreamText(prev: string, delta: string): string {
  const combined = prev + delta;
  if (combined.length <= MAX_BUILDER_STREAM_CHARS) return combined;
  return `…${combined.slice(combined.length - MAX_BUILDER_STREAM_CHARS + 1)}`;
}

function appendBoundedToolSummary(
  prev: readonly BuilderToolCallSummary[],
  summary: BuilderToolCallSummary,
): readonly BuilderToolCallSummary[] {
  const next = prev.length < MAX_BUILDER_TOOL_SUMMARIES
    ? prev.slice()
    : prev.slice(prev.length - MAX_BUILDER_TOOL_SUMMARIES + 1);
  next.push(summary);
  return next;
}

function createInitialBuilderData(): BuilderStoreData {
  return {
    chats: [],
    activeChatId: null,
    messages: [],
    activeDraft: null,
    savePreview: null,
    ...STREAM_RESET,
    loading: false,
    error: null,
    defaultCliRefusal: null,
    includeArchived: false,
  };
}

function formatError(err: unknown): string {
  return err instanceof Error ? err.message : 'An unexpected error occurred.';
}

/** A refusal of the default CLI is shown on its own line, not as a Builder error. */
function failurePatch(err: unknown): Partial<BuilderStoreData> {
  return err instanceof Spec002ApiError && err.status === 422 && err.fields.some((f) => f.field === 'default_cli')
    ? { defaultCliRefusal: err.detail }
    : { error: formatError(err) };
}

function upsertMessage(messages: readonly BuilderMessage[], msg: BuilderMessage): readonly BuilderMessage[] {
  const idx = messages.findIndex((m) => m.id === msg.id);
  return idx === -1 ? [...messages, msg] : messages.map((m, i) => (i === idx ? msg : m));
}

function upsertChat(chats: readonly BuilderChat[], chat: BuilderChat): readonly BuilderChat[] {
  return [chat, ...chats.filter((c) => c.id !== chat.id)];
}

export function reduceBuilderStreamFrame(state: BuilderStoreData, frame: BuilderStreamFrame): BuilderStoreData {
  switch (frame.type) {
    case 'text_delta':
      return { ...state, isStreaming: true, streamingText: appendBoundedStreamText(state.streamingText, frame.delta) };
    case 'tool_summary':
      return { ...state, isStreaming: true, streamingToolSummaries: appendBoundedToolSummary(state.streamingToolSummaries, frame.summary) };
    case 'token_usage':
      return { ...state, isStreaming: true, streamingTokens: frame.token_usage };
    case 'draft_updated':
      return { ...state, activeDraft: frame.draft, savePreview: null };
    case 'message_complete':
      return {
        ...state,
        messages: upsertMessage(state.messages, frame.message),
        ...(frame.draft !== undefined ? { activeDraft: frame.draft, savePreview: null } : {}),
        ...STREAM_RESET,
      };
    case 'error':
      return { ...state, isStreaming: false, error: frame.message };
    default:
      return frame satisfies never;
  }
}

export function createBuilderStore(): UseBoundStore<StoreApi<BuilderStoreState>> {
  return create<BuilderStoreState>((set, get) => {
    let loadChatsSeq = 0;
    let chatSelectionSeq = 0;
    let sendSeq = 0;

    const runTask = async <T>(
      work: () => Promise<T>,
      fallback: T,
      patchStart: Partial<BuilderStoreData> = { loading: true, error: null },
      isCurrent: () => boolean = (): boolean => true,
    ): Promise<T> => {
      set(patchStart);
      try {
        return await work();
      } catch (err: unknown) {
        if (!isCurrent()) return fallback;
        // A Builder turn refused for the disclaimer opens it; the person sends again after.
        if (useDisclaimerStore.getState().promptIfRequired(err)) set({ loading: false, isStreaming: false });
        else set({ loading: false, isStreaming: false, ...failurePatch(err) });
        return fallback;
      }
    };

    return {
      ...createInitialBuilderData(),

      loadChats: (client, projectId, includeArchived) => {
        const resolvedArchived = includeArchived ?? get().includeArchived;
        const ticket = (loadChatsSeq += 1);
        const isCurrent = (): boolean => ticket === loadChatsSeq;
        return runTask(async () => {
          const chats = await client.listChats({ ...(projectId !== undefined ? { projectId } : {}), includeArchived: resolvedArchived });
          if (!isCurrent()) return;
          set({ chats, loading: false });
        }, undefined, { loading: true, error: null, includeArchived: resolvedArchived }, isCurrent);
      },

      startChat: (client, req) => {
        const ticket = (chatSelectionSeq += 1);
        const isCurrent = (): boolean => ticket === chatSelectionSeq;
        return runTask(async () => {
          const res = await client.createChat(req);
          if (!isCurrent()) return null;
          set({ chats: upsertChat(get().chats, res.chat), activeChatId: res.chat.id, messages: [], activeDraft: res.draft, savePreview: null, ...STREAM_RESET, loading: false });
          return res.chat;
        }, null, { loading: true, error: null }, isCurrent);
      },

      selectChat: (client, chatId, projectId) => {
        const ticket = (chatSelectionSeq += 1);
        const isCurrent = (): boolean => ticket === chatSelectionSeq && get().activeChatId === chatId;
        return runTask(async () => {
          const detail = await client.getChat(chatId, projectId);
          if (!isCurrent()) return;
          const exists = get().chats.some((c) => c.id === detail.chat.id);
          set({
            chats: exists ? get().chats.map((c) => (c.id === detail.chat.id ? detail.chat : c)) : [detail.chat, ...get().chats],
            messages: detail.messages,
            activeDraft: detail.draft,
            loading: false,
          });
        }, undefined, { loading: true, error: null, activeChatId: chatId, savePreview: null, ...STREAM_RESET }, isCurrent);
      },

      renameChat: (client, chatId, title, projectId) => runTask(async () => {
        const updated = await client.updateChat(chatId, { title, ...(projectId !== undefined ? { project_id: projectId } : {}) });
        set({ chats: get().chats.map((c) => (c.id === chatId ? updated : c)) });
        return updated;
      }, null, { error: null }),

      archiveChat: (client, chatId, archived, projectId) => runTask(async () => {
        const updated = await client.updateChat(chatId, { archived, ...(projectId !== undefined ? { project_id: projectId } : {}) });
        const hideArchived = archived && !get().includeArchived;
        const clearingActive = hideArchived && get().activeChatId === chatId;
        if (clearingActive) chatSelectionSeq += 1;
        set({
          chats: hideArchived ? get().chats.filter((c) => c.id !== chatId) : get().chats.map((c) => (c.id === chatId ? updated : c)),
          ...(clearingActive ? { activeChatId: null, messages: [], activeDraft: null, savePreview: null } : {}),
        });
        return updated;
      }, null, { error: null }),

      deleteChat: (client, chatId, projectId) => runTask(async () => {
        await client.deleteChat(chatId, projectId);
        const clearingActive = get().activeChatId === chatId;
        if (clearingActive) chatSelectionSeq += 1;
        set({
          chats: get().chats.filter((c) => c.id !== chatId),
          ...(clearingActive ? { activeChatId: null, messages: [], activeDraft: null, savePreview: null, ...STREAM_RESET } : {}),
        });
        return true;
      }, false, { error: null }),

      setChatOrchestrator: (client, chatId, agentId, projectId) => {
        set({ chats: get().chats.map((c) => (c.id === chatId ? { ...c, orchestrator_agent_id: agentId } : c)) });
        return runTask(async () => {
          const updated = await client.updateChat(chatId, { orchestrator_agent_id: agentId, ...(projectId !== undefined ? { project_id: projectId } : {}) });
          set({ chats: get().chats.map((c) => (c.id === chatId ? updated : c)) });
          return updated;
        }, null, { error: null, defaultCliRefusal: null });
      },

      sendChatMessage: (client, chatId, content, options) => {
        const selectionAtStart = chatSelectionSeq;
        const ticket = (sendSeq += 1);
        const sameChatContext = (): boolean =>
          selectionAtStart === chatSelectionSeq && (get().activeChatId === null || get().activeChatId === chatId);
        const isCurrentSend = (): boolean => sameChatContext() && ticket === sendSeq;
        return runTask(async () => {
          const res = await client.sendMessage(chatId, {
            content,
            ...(options?.projectId !== undefined ? { project_id: options.projectId } : {}),
            ...(options?.orchestratorAgentId !== undefined ? { orchestrator_agent_id: options.orchestratorAgentId } : {}),
          });
          if (!sameChatContext()) return null;
          const merged = upsertMessage(upsertMessage(get().messages, res.user_message), res.assistant_message);
          set({
            messages: merged,
            activeDraft: res.draft,
            savePreview: null,
            ...(ticket === sendSeq ? STREAM_RESET : {}),
          });
          return res.assistant_message;
        }, null, { isStreaming: true, error: null, defaultCliRefusal: null, streamingText: '', streamingToolSummaries: [], streamingTokens: null }, isCurrentSend);
      },

      applyStreamFrame: (frame): void => { set((state) => reduceBuilderStreamFrame(state, frame)); },

      revertToStep: (client, draftId, stepId, projectId) => runTask(async () => {
        const draft = await client.revertDraftToStep(draftId, stepId, projectId);
        set({ activeDraft: draft, savePreview: null, loading: false });
        return draft;
      }, null),

      syncHandEditedDraft: (client, draftId, snapshot, projectId) => runTask(async () => {
        const draft = await client.updateDraftByHand(draftId, snapshot, projectId);
        set({ activeDraft: draft, savePreview: null, loading: false });
        return draft;
      }, null),

      loadSavePreview: (client, draftId, projectId) => runTask(async () => {
        const preview = await client.getSavePreview(draftId, projectId);
        set({ savePreview: preview, loading: false });
        return preview;
      }, null),

      commitDraftSave: (client, draftId, req, projectId) => runTask(async () => {
        const res = await client.saveDraft(draftId, req, projectId);
        set({ savePreview: null, loading: false });
        return res;
      }, null),

      dropActiveDraft: (client, draftId, projectId) => runTask(async () => {
        await client.dropDraft(draftId, projectId);
        set({
          activeDraft: null,
          savePreview: null,
          chats: get().chats.map((c) => (c.draft_id === draftId ? { ...c, draft_id: null } : c)),
          loading: false,
        });
        return true;
      }, false),

      resetBuilderStore: (): void => {
        loadChatsSeq += 1;
        chatSelectionSeq += 1;
        sendSeq += 1;
        set(createInitialBuilderData());
      },
    };
  });
}

export const useBuilderStore: UseBoundStore<StoreApi<BuilderStoreState>> = createBuilderStore();
