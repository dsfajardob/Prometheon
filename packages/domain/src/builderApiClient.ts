import type {
  AgentId, BuilderChat, BuilderChatId, BuilderDraft, BuilderDraftAgent, BuilderDraftFlow,
  BuilderDraftId, BuilderDraftSnapshot, BuilderDraftStep, BuilderElementRationale, BuilderMessage,
  BuilderMessageRole, BuilderPermissionKind, BuilderProposedPermission, BuilderSaveConflict,
  BuilderSavePreview, BuilderSaveRequest, BuilderSaveResponse, BuilderStepId,
  BuilderToolCallSummary, FieldValidationError, FlowId, ProjectId, TokenUsage,
} from '@prometheon/contracts';
import { parseAgentConfigFile, parseFlowConfigFile } from './harnessApiClient';
import {
  Spec002ApiError, expectArray, expectBoolean, expectNullableNumber, expectNullableString,
  expectNumber, expectRecord, expectString, expectStringArray, fetchJson, fetchVoid,
  isRecord, normalizeBaseUrl, parseFieldValidationError,
} from './wireHelpers';
import { toWebSocketBaseUrl } from './wireParsers';
import type { BuilderWebSocketLike, WebSocketConnectionState } from './wireParsers';

export { toWebSocketBaseUrl } from './wireParsers';
export type { BuilderWebSocketLike } from './wireParsers';

export interface CreateBuilderApiClientOptions { readonly baseUrl: string; readonly fetchImpl?: typeof fetch | undefined }
export interface ListBuilderChatsOptions { readonly projectId?: ProjectId | undefined; readonly includeArchived?: boolean | undefined }
export interface CreateBuilderChatRequest {
  readonly title: string;
  readonly project_id?: ProjectId | undefined;
  readonly orchestrator_agent_id?: AgentId | undefined;
  readonly target_flow_id?: FlowId | undefined;
  readonly target_agent_id?: AgentId | undefined;
  readonly initial_message?: string | undefined;
}
export interface CreateBuilderChatResponse { readonly chat: BuilderChat; readonly draft: BuilderDraft | null }
export interface GetBuilderChatResponse { readonly chat: BuilderChat; readonly messages: readonly BuilderMessage[]; readonly draft: BuilderDraft | null }
export interface UpdateBuilderChatRequest {
  readonly title?: string | undefined;
  readonly archived?: boolean | undefined;
  readonly orchestrator_agent_id?: AgentId | null | undefined;
  readonly project_id?: ProjectId | undefined;
}
export interface SendBuilderMessageRequest {
  readonly content: string;
  readonly project_id?: ProjectId | undefined;
  readonly orchestrator_agent_id?: AgentId | undefined;
}
export interface SendBuilderMessageResponse { readonly user_message: BuilderMessage; readonly assistant_message: BuilderMessage; readonly draft: BuilderDraft | null }
export type BuilderStreamFrame =
  | { readonly type: 'text_delta'; readonly delta: string }
  | { readonly type: 'tool_summary'; readonly summary: BuilderToolCallSummary }
  | { readonly type: 'token_usage'; readonly token_usage: TokenUsage }
  | { readonly type: 'draft_updated'; readonly draft: BuilderDraft }
  | { readonly type: 'message_complete'; readonly message: BuilderMessage; readonly draft?: BuilderDraft | null | undefined }
  | { readonly type: 'error'; readonly message: string };
export interface SubscribeBuilderStreamOptions {
  readonly baseUrl?: string | undefined;
  readonly projectId?: ProjectId | undefined;
  readonly webSocketFactory?: ((url: string) => BuilderWebSocketLike) | undefined;
  readonly onStateChange?: ((state: WebSocketConnectionState) => void) | undefined;
  readonly onError?: ((error: Error) => void) | undefined;
}
export interface BuilderApiClient {
  listChats(options?: ListBuilderChatsOptions): Promise<readonly BuilderChat[]>;
  createChat(req: CreateBuilderChatRequest): Promise<CreateBuilderChatResponse>;
  getChat(chatId: BuilderChatId, projectId?: ProjectId): Promise<GetBuilderChatResponse>;
  updateChat(chatId: BuilderChatId, patch: UpdateBuilderChatRequest): Promise<BuilderChat>;
  deleteChat(chatId: BuilderChatId, projectId?: ProjectId): Promise<void>;
  sendMessage(chatId: BuilderChatId, req: SendBuilderMessageRequest): Promise<SendBuilderMessageResponse>;
  getDraft(draftId: BuilderDraftId, projectId?: ProjectId): Promise<BuilderDraft>;
  updateDraftByHand(draftId: BuilderDraftId, snapshot: BuilderDraftSnapshot, projectId?: ProjectId): Promise<BuilderDraft>;
  revertDraftToStep(draftId: BuilderDraftId, stepId: BuilderStepId, projectId?: ProjectId): Promise<BuilderDraft>;
  getSavePreview(draftId: BuilderDraftId, projectId?: ProjectId): Promise<BuilderSavePreview>;
  saveDraft(draftId: BuilderDraftId, req: BuilderSaveRequest, projectId?: ProjectId): Promise<BuilderSaveResponse>;
  dropDraft(draftId: BuilderDraftId, projectId?: ProjectId): Promise<void>;
  subscribeChatStream(chatId: BuilderChatId, onFrame: (frame: BuilderStreamFrame) => void, options?: Omit<SubscribeBuilderStreamOptions, 'baseUrl'>): () => void;
}

const MESSAGE_ROLES: readonly BuilderMessageRole[] = ['user', 'assistant', 'system'];
const PERMISSION_KINDS: readonly BuilderPermissionKind[] = ['shell', 'edit', 'web', 'plugin_write_switch', 'code_node', 'custom_program'];

function parseEnum<T extends string>(value: unknown, allowed: readonly T[], field: string): T {
  for (const candidate of allowed) { if (value === candidate) return candidate; }
  throw new Error(`Invalid value for ${field}`);
}
const optStr = (r: Record<string, unknown>, key: string, f: string): { [k: string]: string | null } =>
  r[key] !== undefined ? { [key]: expectNullableString(r[key], `${f}.${key}`) } : {};
const optNum = (r: Record<string, unknown>, key: string, f: string): { [k: string]: number | null } =>
  r[key] !== undefined ? { [key]: expectNullableNumber(r[key], `${f}.${key}`) } : {};
const mapOptArr = <T>(r: Record<string, unknown>, key: string, f: string, fn: (v: unknown, path: string) => T): T[] | undefined => {
  const raw = r[key];
  return raw === undefined || raw === null ? undefined : expectArray(raw, `${f}.${key}`).map((item, i) => fn(item, `${f}.${key}[${String(i)}]`));
};
const parseTokenUsage = (value: unknown, f: string): TokenUsage => {
  const r = expectRecord(value, f);
  return { input_tokens: expectNumber(r['input_tokens'], `${f}.input_tokens`), output_tokens: expectNumber(r['output_tokens'], `${f}.output_tokens`) };
};

function parseBuilderChat(value: unknown, f: string): BuilderChat {
  const r = expectRecord(value, f);
  return {
    id: expectString(r['id'], `${f}.id`), title: expectString(r['title'], `${f}.title`), ...optStr(r, 'summary', f),
    archived: expectBoolean(r['archived'], `${f}.archived`), ...optStr(r, 'orchestrator_agent_id', f),
    ...optStr(r, 'cli_conversation_id', f), ...optStr(r, 'cli_conversation_harness_id', f), ...optStr(r, 'target_flow_id', f), ...optStr(r, 'target_agent_id', f),
    ...optStr(r, 'draft_id', f), created_at_utc_ms: expectNumber(r['created_at_utc_ms'], `${f}.created_at_utc_ms`),
    updated_at_utc_ms: expectNumber(r['updated_at_utc_ms'], `${f}.updated_at_utc_ms`),
  };
}

function parseDraftAgent(value: unknown, f: string): BuilderDraftAgent {
  const r = expectRecord(value, f);
  return { agent_id: expectString(r['agent_id'], `${f}.agent_id`), config: parseAgentConfigFile(r['config'], `${f}.config`), ...optNum(r, 'base_revision', f), is_new: expectBoolean(r['is_new'], `${f}.is_new`) };
}

function parseDraftFlow(value: unknown, f: string): BuilderDraftFlow {
  const r = expectRecord(value, f);
  return { flow_id: expectString(r['flow_id'], `${f}.flow_id`), config: parseFlowConfigFile(r['config'], `${f}.config`), ...optNum(r, 'base_revision', f), is_new: expectBoolean(r['is_new'], `${f}.is_new`) };
}

function parseRationale(value: unknown, f: string): BuilderElementRationale {
  const r = expectRecord(value, f);
  return { target_kind: expectString(r['target_kind'], `${f}.target_kind`), target_id: expectString(r['target_id'], `${f}.target_id`), rationale: expectString(r['rationale'], `${f}.rationale`) };
}

export function parseBuilderDraftSnapshot(value: unknown, f = 'BuilderDraftSnapshot'): BuilderDraftSnapshot {
  const r = expectRecord(value, f);
  const agents = mapOptArr(r, 'agents', f, parseDraftAgent);
  const flows = mapOptArr(r, 'flows', f, parseDraftFlow);
  const rationales = mapOptArr(r, 'rationales', f, parseRationale);
  return { ...(agents !== undefined ? { agents } : {}), ...(flows !== undefined ? { flows } : {}), ...(rationales !== undefined ? { rationales } : {}) };
}

function parseDraftStep(value: unknown, f: string): BuilderDraftStep {
  const r = expectRecord(value, f);
  return { step_id: expectString(r['step_id'], `${f}.step_id`), ...optStr(r, 'message_id', f), label: expectString(r['label'], `${f}.label`), snapshot: parseBuilderDraftSnapshot(r['snapshot'], `${f}.snapshot`), created_at_utc_ms: expectNumber(r['created_at_utc_ms'], `${f}.created_at_utc_ms`) };
}

export function parseBuilderDraft(value: unknown, f = 'BuilderDraft'): BuilderDraft {
  const r = expectRecord(value, f);
  const steps = mapOptArr(r, 'steps', f, parseDraftStep);
  return { id: expectString(r['id'], `${f}.id`), chat_id: expectString(r['chat_id'], `${f}.chat_id`), current: parseBuilderDraftSnapshot(r['current'], `${f}.current`), ...(steps !== undefined ? { steps } : {}), edited_by_hand_pending_note: expectBoolean(r['edited_by_hand_pending_note'], `${f}.edited_by_hand_pending_note`), updated_at_utc_ms: expectNumber(r['updated_at_utc_ms'], `${f}.updated_at_utc_ms`) };
}

function parseToolCallSummary(value: unknown, f: string): BuilderToolCallSummary {
  const r = expectRecord(value, f);
  return { tool_name: expectString(r['tool_name'], `${f}.tool_name`), summary: expectString(r['summary'], `${f}.summary`), succeeded: expectBoolean(r['succeeded'], `${f}.succeeded`) };
}

export function parseBuilderMessage(value: unknown, f = 'BuilderMessage'): BuilderMessage {
  const r = expectRecord(value, f);
  const toolSummaries = mapOptArr(r, 'tool_summaries', f, parseToolCallSummary);
  const rawChanged = r['changed_items'], rawTokens = r['token_usage'];
  return {
    id: expectString(r['id'], `${f}.id`), chat_id: expectString(r['chat_id'], `${f}.chat_id`),
    role: parseEnum(r['role'], MESSAGE_ROLES, `${f}.role`), content: expectString(r['content'], `${f}.content`),
    ...(toolSummaries !== undefined ? { tool_summaries: toolSummaries } : {}),
    ...(rawChanged !== undefined && rawChanged !== null ? { changed_items: expectStringArray(rawChanged, `${f}.changed_items`) } : {}),
    ...optStr(r, 'step_id_before', f),
    ...(rawTokens !== undefined ? { token_usage: rawTokens === null ? null : parseTokenUsage(rawTokens, `${f}.token_usage`) } : {}),
    created_at_utc_ms: expectNumber(r['created_at_utc_ms'], `${f}.created_at_utc_ms`),
  };
}

function parseProposedPermission(value: unknown, f: string): BuilderProposedPermission {
  const r = expectRecord(value, f);
  return { id: expectString(r['id'], `${f}.id`), target_kind: expectString(r['target_kind'], `${f}.target_kind`), target_id: expectString(r['target_id'], `${f}.target_id`), target_name: expectString(r['target_name'], `${f}.target_name`), permission: parseEnum(r['permission'], PERMISSION_KINDS, `${f}.permission`), description: expectString(r['description'], `${f}.description`) };
}

function parseSaveConflict(value: unknown, f: string): BuilderSaveConflict {
  const r = expectRecord(value, f);
  return { target_kind: expectString(r['target_kind'], `${f}.target_kind`), target_id: expectString(r['target_id'], `${f}.target_id`), target_name: expectString(r['target_name'], `${f}.target_name`), reason: expectString(r['reason'], `${f}.reason`), ...optNum(r, 'expected_revision', f), ...optNum(r, 'current_revision', f) };
}

function parseSavePreview(value: unknown): BuilderSavePreview {
  const f = 'BuilderSavePreview', r = expectRecord(value, f);
  return {
    draft_id: expectString(r['draft_id'], `${f}.draft_id`), valid: expectBoolean(r['valid'], `${f}.valid`),
    errors: expectStringArray(r['errors'], `${f}.errors`), warnings: expectStringArray(r['warnings'], `${f}.warnings`),
    human_summary: expectStringArray(r['human_summary'], `${f}.human_summary`), json_diff: expectString(r['json_diff'], `${f}.json_diff`),
    proposed_permissions: expectArray(r['proposed_permissions'], `${f}.proposed_permissions`).map((p, i) => parseProposedPermission(p, `${f}.proposed_permissions[${String(i)}]`)),
    conflicts: expectArray(r['conflicts'], `${f}.conflicts`).map((c, i) => parseSaveConflict(c, `${f}.conflicts[${String(i)}]`)),
  };
}

function parseSaveResponse(value: unknown): BuilderSaveResponse {
  const r = expectRecord(value, 'BuilderSaveResponse');
  return { saved_agent_ids: expectStringArray(r['saved_agent_ids'], 'BuilderSaveResponse.saved_agent_ids'), saved_flow_ids: expectStringArray(r['saved_flow_ids'], 'BuilderSaveResponse.saved_flow_ids') };
}

export function parseBuilderStreamFrame(value: unknown): BuilderStreamFrame {
  const r = expectRecord(value, 'BuilderStreamFrame');
  const kind = expectString(r['type'], 'BuilderStreamFrame.type');
  switch (kind) {
    case 'text_delta': return { type: 'text_delta', delta: expectString(r['delta'], 'BuilderStreamFrame.delta') };
    case 'tool_summary': return { type: 'tool_summary', summary: parseToolCallSummary(r['summary'], 'BuilderStreamFrame.summary') };
    case 'token_usage': return { type: 'token_usage', token_usage: parseTokenUsage(r['token_usage'], 'BuilderStreamFrame.token_usage') };
    case 'draft_updated': return { type: 'draft_updated', draft: parseBuilderDraft(r['draft'], 'BuilderStreamFrame.draft') };
    case 'message_complete': {
      const rawDraft = r['draft'];
      return { type: 'message_complete', message: parseBuilderMessage(r['message'], 'BuilderStreamFrame.message'), ...(rawDraft !== undefined ? { draft: rawDraft === null ? null : parseBuilderDraft(rawDraft, 'BuilderStreamFrame.draft') } : {}) };
    }
    case 'error': return { type: 'error', message: expectString(r['message'], 'BuilderStreamFrame.message') };
    default: throw new Error(`Invalid BuilderStreamFrame.type: ${kind}`);
  }
}

function withQuery(path: string, params: Record<string, string | boolean | undefined>): string {
  const qs = new URLSearchParams();
  for (const [k, v] of Object.entries(params)) { if (v !== undefined) qs.set(k, String(v)); }
  const s = qs.toString();
  return s.length > 0 ? `${path}?${s}` : path;
}

async function readErrorResponse(res: Response): Promise<never> {
  const text = await res.text().catch(() => '');
  let detail = res.statusText || `HTTP ${String(res.status)}`;
  let fields: FieldValidationError[] = [];
  try {
    const parsed: unknown = JSON.parse(text);
    if (isRecord(parsed) && parsed['fields'] !== undefined) fields = expectArray(parsed['fields'], 'fields').map((item, i) => parseFieldValidationError(item, `fields[${String(i)}]`));
    if (isRecord(parsed) && typeof parsed['detail'] === 'string') detail = parsed['detail'];
    else if (isRecord(parsed) && typeof parsed['message'] === 'string') detail = parsed['message'];
    else if (text.trim().length > 0) detail = text;
  } catch { if (text.trim().length > 0) detail = text; }
  throw new Spec002ApiError(res.status, detail, fields);
}

async function requestJson<T>(fetchImpl: typeof fetch | undefined, url: string, init: RequestInit, parser: (raw: unknown) => T): Promise<T> {
  if (fetchImpl === undefined) return fetchJson(url, init, parser);
  const res = await fetchImpl(url, init);
  if (!res.ok) return readErrorResponse(res);
  return parser(JSON.parse(await res.text()));
}

async function requestVoid(fetchImpl: typeof fetch | undefined, url: string, init: RequestInit): Promise<void> {
  if (fetchImpl === undefined) return fetchVoid(url, init);
  const res = await fetchImpl(url, init);
  if (!res.ok) return readErrorResponse(res);
}

const JSON_HEADERS: Record<string, string> = { 'Content-Type': 'application/json' };

function bindBuilderSocketListeners(
  socket: BuilderWebSocketLike,
  entries: ReadonlyArray<readonly [string, (event: unknown) => void]>,
): () => void {
  const controller = new AbortController();
  const { signal } = controller;
  const isEventTarget = typeof EventTarget !== 'undefined' && socket instanceof EventTarget;
  for (const [type, handler] of entries) {
    if (isEventTarget) {
      socket.addEventListener(type, handler, { signal });
    } else {
      const add: unknown = Reflect.get(socket, 'addEventListener');
      if (typeof add === 'function') Reflect.apply(add, socket, [type, handler, { signal }]);
    }
  }
  let detached = false;
  return (): void => {
    if (detached) return;
    detached = true;
    controller.abort();
    if (isEventTarget) {
      for (const [type, handler] of entries) socket.removeEventListener(type, handler);
      return;
    }
    const remove: unknown = Reflect.get(socket, 'removeEventListener');
    if (typeof remove === 'function') {
      for (const [type, handler] of entries) Reflect.apply(remove, socket, [type, handler]);
    }
  };
}

export function subscribeChatStream(chatId: BuilderChatId, onFrame: (frame: BuilderStreamFrame) => void, options?: SubscribeBuilderStreamOptions): () => void {
  const wsBase = toWebSocketBaseUrl(normalizeBaseUrl(options?.baseUrl ?? ''));
  const url = withQuery(`${wsBase}/api/builder/chats/${encodeURIComponent(chatId)}/ws`, { project_id: options?.projectId });
  const factory = options?.webSocketFactory ?? ((wsUrl: string): BuilderWebSocketLike => new WebSocket(wsUrl));
  let closed = false;
  let detachListeners: (() => void) | null = null;
  options?.onStateChange?.('connecting');
  const socket = factory(url);
  const onOpen = (): void => { if (!closed) options?.onStateChange?.('connected'); };
  const onMessage = (event: unknown): void => {
    if (closed || !isRecord(event) || typeof event['data'] !== 'string') return;
    try { onFrame(parseBuilderStreamFrame(JSON.parse(event['data']))); } catch (err: unknown) {
      options?.onStateChange?.('error');
      options?.onError?.(err instanceof Error ? err : new Error('Invalid builder stream frame'));
    }
  };
  const onError = (): void => { if (!closed) { options?.onStateChange?.('error'); options?.onError?.(new Error('Builder stream connection error')); } };
  const onClose = (): void => {
    detachListeners?.();
    detachListeners = null;
    if (!closed) options?.onStateChange?.('disconnected');
  };
  detachListeners = bindBuilderSocketListeners(socket, [
    ['open', onOpen],
    ['message', onMessage],
    ['error', onError],
    ['close', onClose],
  ]);
  return (): void => {
    if (closed) return;
    closed = true;
    detachListeners?.();
    detachListeners = null;
    if (socket.readyState === 0 || socket.readyState === 1) socket.close();
    options?.onStateChange?.('disconnected');
  };
}

export function createBuilderApiClient(options: CreateBuilderApiClientOptions | string): BuilderApiClient {
  const base = normalizeBaseUrl(typeof options === 'string' ? options : options.baseUrl);
  const fetchImpl = typeof options === 'string' ? undefined : options.fetchImpl;
  const parseNullableDraft = (raw: unknown, f: string): BuilderDraft | null => raw === undefined || raw === null ? null : parseBuilderDraft(raw, f);
  const jsonReq = (method: string, body?: unknown): RequestInit => body === undefined ? { method } : { method, headers: JSON_HEADERS, body: JSON.stringify(body) };

  return {
    listChats: (opts) => requestJson(fetchImpl, withQuery(`${base}/api/builder/chats`, { project_id: opts?.projectId, include_archived: opts?.includeArchived }), { method: 'GET' }, (raw) => expectArray(raw, 'BuilderChat[]').map((c, i) => parseBuilderChat(c, `BuilderChat[${String(i)}]`))),
    createChat: (req) => requestJson(fetchImpl, withQuery(`${base}/api/builder/chats`, { project_id: req.project_id }), jsonReq('POST', req), (raw) => {
      const r = expectRecord(raw, 'CreateBuilderChatResponse');
      return { chat: parseBuilderChat(r['chat'], 'chat'), draft: parseNullableDraft(r['draft'], 'draft') };
    }),
    getChat: (chatId, projectId) => requestJson(fetchImpl, withQuery(`${base}/api/builder/chats/${encodeURIComponent(chatId)}`, { project_id: projectId }), { method: 'GET' }, (raw) => {
      const r = expectRecord(raw, 'GetBuilderChatResponse');
      return { chat: parseBuilderChat(r['chat'], 'chat'), messages: expectArray(r['messages'], 'messages').map((m, i) => parseBuilderMessage(m, `messages[${String(i)}]`)), draft: parseNullableDraft(r['draft'], 'draft') };
    }),
    updateChat: (chatId, patch) => requestJson(fetchImpl, withQuery(`${base}/api/builder/chats/${encodeURIComponent(chatId)}`, { project_id: patch.project_id }), jsonReq('PATCH', patch), (raw) => parseBuilderChat(raw, 'BuilderChat')),
    deleteChat: (chatId, projectId) => requestVoid(fetchImpl, withQuery(`${base}/api/builder/chats/${encodeURIComponent(chatId)}`, { project_id: projectId }), { method: 'DELETE' }),
    sendMessage: (chatId, req) => requestJson(fetchImpl, withQuery(`${base}/api/builder/chats/${encodeURIComponent(chatId)}/messages`, { project_id: req.project_id }), jsonReq('POST', req), (raw) => {
      const r = expectRecord(raw, 'SendBuilderMessageResponse');
      return { user_message: parseBuilderMessage(r['user_message'], 'user_message'), assistant_message: parseBuilderMessage(r['assistant_message'], 'assistant_message'), draft: parseNullableDraft(r['draft'], 'draft') };
    }),
    getDraft: (draftId, projectId) => requestJson(fetchImpl, withQuery(`${base}/api/builder/drafts/${encodeURIComponent(draftId)}`, { project_id: projectId }), { method: 'GET' }, (raw) => parseBuilderDraft(raw, 'BuilderDraft')),
    updateDraftByHand: (draftId, snapshot, projectId) => requestJson(fetchImpl, withQuery(`${base}/api/builder/drafts/${encodeURIComponent(draftId)}`, { project_id: projectId }), jsonReq('PUT', snapshot), (raw) => parseBuilderDraft(raw, 'BuilderDraft')),
    revertDraftToStep: (draftId, stepId, projectId) => requestJson(fetchImpl, withQuery(`${base}/api/builder/drafts/${encodeURIComponent(draftId)}/revert/${encodeURIComponent(stepId)}`, { project_id: projectId }), { method: 'POST' }, (raw) => parseBuilderDraft(raw, 'BuilderDraft')),
    getSavePreview: (draftId, projectId) => requestJson(fetchImpl, withQuery(`${base}/api/builder/drafts/${encodeURIComponent(draftId)}/save-preview`, { project_id: projectId }), { method: 'GET' }, parseSavePreview),
    saveDraft: (draftId, req, projectId) => requestJson(fetchImpl, withQuery(`${base}/api/builder/drafts/${encodeURIComponent(draftId)}/save`, { project_id: projectId }), jsonReq('POST', req), parseSaveResponse),
    dropDraft: (draftId, projectId) => requestVoid(fetchImpl, withQuery(`${base}/api/builder/drafts/${encodeURIComponent(draftId)}`, { project_id: projectId }), { method: 'DELETE' }),
    subscribeChatStream: (chatId, onFrame, subOpts) => subscribeChatStream(chatId, onFrame, { ...subOpts, baseUrl: base }),
  };
}
