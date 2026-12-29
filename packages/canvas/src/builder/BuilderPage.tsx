import { useCallback, useEffect, useMemo, useState } from 'react';
import type { KeyboardEvent, ReactElement } from 'react';
import type {
  AgentId, AgentProfile, BrowseDirectoryResponse, BuilderChat, BuilderChatId,
  BuilderDraft, BuilderMessage, BuilderSaveRequest, BuilderSaveResponse,
  CheckDirectoryResponse, DefaultCliResolution, EdgeInteraction, EdgeKind, FlowSummary, HarnessOverview, PluginRegistry, ProjectId,
} from '@prometheon/contracts';
import {
  builderBlockedParts, cliDisplayName, createBuilderApiClient, createVersionsApiClient, createWorkerApiClient, defaultCliModelOptions, turnRoundFlowEngine,
  useAgentRosterStore, useAppSettingsStore, useBuilderStore, useFlowGraphStore, useNavigationStore,
} from '@prometheon/domain';
import type { BuilderApiClient, VersionsApiClient, WorkerApiClient } from '@prometheon/domain';
import {
  ActionMenu,
  Badge,
  Button,
  DropdownMenuItem,
  ErrorBanner,
  Icon,
  TokenChip,
  cn,
  getLocale,
  part,
  toast,
  translate,
  useI18n,
} from '@prometheon/ui';
import type { Locale } from '@prometheon/ui';
import { DedicatedFlowGraphView } from '../flows/DedicatedFlowGraphView';
import { resolveApiBaseUrl } from '../origin';
import { UndoBanner } from '../versions/UndoBanner';
import { BuilderDraftPreview } from './BuilderDraftPreview';
import { BuilderSaveDialog } from './BuilderSaveDialog';
import { defaultCliOptionsIn } from '../settings/defaultCliWords';

/** Why Builder chat cannot run on the default CLI, in `locale` (D-065). */
function builderBlockedReasonIn(resolution: DefaultCliResolution, harnesses: readonly HarnessOverview[], locale: Locale): string {
  const parts = builderBlockedParts(resolution, harnesses);
  const cli = (name: string | null): string => name ?? translate(locale, 'builder.blocked.theDefaultCli');
  switch (parts.kind) {
    case 'not_installed': return translate(locale, 'builder.blocked.notInstalled', { cli: cli(parts.cli) });
    case 'model_unavailable': return translate(locale, 'builder.blocked.modelUnavailable', { cli: cli(parts.cli), model: parts.model ?? translate(locale, 'builder.blocked.theChosenModel') });
    case 'none_installed': return translate(locale, 'builder.blocked.noneInstalled');
    case 'no_tools': return translate(locale, 'builder.blocked.noTools', { cli: cli(parts.cli) });
    default: return parts satisfies never;
  }
}

export type BuilderSettingsClient = Pick<WorkerApiClient, 'getSettings' | 'patchSettings' | 'getEffectivePreferences'>;

export interface BuilderPageProps {
  readonly registry: PluginRegistry;
  readonly apiBaseUrl?: string | undefined;
  readonly builderClient?: BuilderApiClient | undefined;
  readonly versionsClient?: VersionsApiClient | undefined;
  /** Reads the project's settings; built from the same base URL as the other clients when absent. */
  readonly settingsClient?: BuilderSettingsClient | undefined;
  readonly projectId?: ProjectId | undefined;
  readonly savedFlows?: readonly FlowSummary[] | undefined;
  readonly hideChatSidebar?: boolean | undefined;
  readonly skipInitialLoad?: boolean | undefined;
  readonly onOpenInEditor?: ((draft: BuilderDraft) => void) | undefined;
  readonly onOpenSaveDialog?: (() => void) | undefined;
  readonly onSaved?: ((response: BuilderSaveResponse) => void) | undefined;
  readonly onBrowseDirectory?: ((path?: string, includeHidden?: boolean) => Promise<BrowseDirectoryResponse>) | undefined;
  readonly onCheckDirectory?: ((path: string) => Promise<CheckDirectoryResponse>) | undefined;
  readonly onCreateDirectory?: ((parentPath: string, name: string) => Promise<BrowseDirectoryResponse>) | undefined;
}
const isSaveItIntent = (text: string): boolean => /^save\s+it[.!]?$/i.test(text.trim());
const formatTimestamp = (utcMs: number, locale: Locale): string => (!Number.isFinite(utcMs) || utcMs <= 0 ? '—'
  : new Intl.DateTimeFormat(locale, { month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit' }).format(new Date(utcMs)));
/** The picker's first option: the CLI and model a chat without an agent runs on. */
function defaultCliLabel(res: DefaultCliResolution | null, harnesses: readonly HarnessOverview[]): string {
  const cli = res?.effective ?? null;
  const t = (key: 'builder.defaultCli' | 'builder.defaultCliNone' | 'builder.defaultCliWith', which?: string): string => translate(getLocale(), key, which === undefined ? undefined : { which });
  if (res === null) return t('builder.defaultCli');
  if (cli === null) return t('builder.defaultCliNone');
  const model = defaultCliOptionsIn(defaultCliModelOptions(harnesses, cli), getLocale()).find((o) => o.value === (cli.model ?? ''))?.label ?? cli.model ?? null;
  return t('builder.defaultCliWith', [cliDisplayName(harnesses, cli.harness_id), model].filter((p): p is string => p !== null).join(' · '));
}

const defaultBrowseDirectory = (): Promise<BrowseDirectoryResponse> => Promise.resolve({ current_path: '/', parent_path: null, is_writable_on_disk: false, shortcuts: [], entries: [] });

function BuilderMessageCard(props: {
  readonly message: BuilderMessage;
  readonly canRevert: boolean;
  readonly onRevert: (stepId: string) => void;
}): ReactElement {
  const { message, canRevert, onRevert } = props;
  const { locale, t } = useI18n();
  const roleLabel = message.role === 'user' ? t('builder.you') : message.role === 'assistant' ? 'Builder' : t('builder.system');

  return (
    <article
      {...part('card')}
      data-testid={`builder-message-${message.id}`}
      className={cn(
        'space-y-2 rounded-lg border p-3',
        message.role === 'user' ? 'ml-8 border-primary/30 bg-primary/8 text-foreground' : 'mr-8 border-border bg-card text-card-foreground',
      )}
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-2">
          <span className="text-xs font-semibold text-foreground">{roleLabel}</span>
          <span className="text-2xs tabular-nums text-muted-foreground">{formatTimestamp(message.created_at_utc_ms, locale)}</span>
        </div>
        {message.token_usage !== undefined && message.token_usage !== null ? (
          <TokenChip inputTokens={message.token_usage.input_tokens} outputTokens={message.token_usage.output_tokens} testId={`builder-msg-tokens-${message.id}`} />
        ) : null}
      </div>
      <p className="whitespace-pre-wrap text-xs leading-relaxed text-foreground">{message.content}</p>
      {(message.tool_summaries?.length ?? 0) > 0 ? (
        <div className="flex flex-wrap gap-1.5">
          {message.tool_summaries?.map((tool, idx) => (
            <Badge key={`${tool.tool_name}:${String(idx)}`} tone={tool.succeeded ? 'success' : 'danger'}>
              {`${tool.tool_name}: ${tool.summary}`}
            </Badge>
          ))}
        </div>
      ) : null}
      {(message.changed_items?.length ?? 0) > 0 ? (
        <div className="flex flex-wrap gap-1.5">
          {message.changed_items?.map((item, idx) => (
            <Badge key={`${item}:${String(idx)}`} variant="outline">{item}</Badge>
          ))}
        </div>
      ) : null}
      {canRevert && message.step_id_before !== undefined && message.step_id_before !== null ? (
        <div className="pt-1">
          <Button variant="ghost" size="xs" testId={`builder-revert-btn-${message.id}`} onClick={(): void => { if (message.step_id_before != null) onRevert(message.step_id_before); }}>
            <Icon name="rotate-ccw" aria-hidden="true" />
            <span>{t('builder.revert')}</span>
          </Button>
        </div>
      ) : null}
    </article>
  );
}

export function BuilderPage(props: BuilderPageProps): ReactElement {
  const {
    registry, apiBaseUrl, builderClient, versionsClient, settingsClient, projectId, savedFlows = [],
    hideChatSidebar = false, skipInitialLoad = false, onOpenInEditor, onOpenSaveDialog, onSaved,
    onBrowseDirectory, onCheckDirectory, onCreateDirectory,
  } = props;
  const { locale, t } = useI18n();
  const resolvedBaseUrl = useMemo<string>(() => apiBaseUrl ?? resolveApiBaseUrl(), [apiBaseUrl]);
  const client = useMemo<BuilderApiClient>(() => builderClient ?? createBuilderApiClient(resolvedBaseUrl), [builderClient, resolvedBaseUrl]);
  const resolvedVersionsClient = useMemo<VersionsApiClient>(() => versionsClient ?? createVersionsApiClient(resolvedBaseUrl), [resolvedBaseUrl, versionsClient]);
  const resolvedSettingsClient = useMemo<BuilderSettingsClient>(() => settingsClient ?? createWorkerApiClient(resolvedBaseUrl), [resolvedBaseUrl, settingsClient]);

  const chats = useBuilderStore((s) => s.chats);
  const activeChatId = useBuilderStore((s) => s.activeChatId);
  const messages = useBuilderStore((s) => s.messages);
  const activeDraft = useBuilderStore((s) => s.activeDraft);
  const savePreview = useBuilderStore((s) => s.savePreview);
  const streamingText = useBuilderStore((s) => s.streamingText);
  const streamingToolSummaries = useBuilderStore((s) => s.streamingToolSummaries);
  const streamingTokens = useBuilderStore((s) => s.streamingTokens);
  const isStreaming = useBuilderStore((s) => s.isStreaming);
  const loading = useBuilderStore((s) => s.loading);
  const error = useBuilderStore((s) => s.error);
  const includeArchived = useBuilderStore((s) => s.includeArchived);
  const defaultCliRefusal = useBuilderStore((s) => s.defaultCliRefusal);
  const rosterAgents: readonly AgentProfile[] = useAgentRosterStore((s) => s.agents);
  const harnesses = useAgentRosterStore((s) => s.harnesses);
  // D-066: in a project the project's layer decides; until it is loaded nothing is blocked here (the daemon's 422 still is).
  const defaultCli = useAppSettingsStore((s) => (projectId !== undefined ? s.projectEffective[projectId]?.default_cli ?? null : s.effective?.default_cli ?? null));
  const selectedNodeId = useFlowGraphStore((s) => s.selectedNodeId);
  const flowNodes = useFlowGraphStore((s) => s.nodes);

  const [composerText, setComposerText] = useState<string>('');
  // The agent a chat not started yet will run on; empty runs it on the default CLI.
  const [newChatOrchestratorId, setNewChatOrchestratorId] = useState<AgentId>('');
  const [renamingChatId, setRenamingChatId] = useState<BuilderChatId | null>(null);
  const [renameDraftTitle, setRenameDraftTitle] = useState<string>('');
  const [isEditingInGraph, setIsEditingInGraph] = useState<boolean>(false);
  const [editorEdgeMode, setEditorEdgeMode] = useState<EdgeKind>('Forward');
  const [editorEdgeInteraction, setEditorEdgeInteraction] = useState<EdgeInteraction>('OutputHandoff');
  const [editorTurnFilter, setEditorTurnFilter] = useState<string | null>(null);
  const [editorHideTalkLines, setEditorHideTalkLines] = useState<boolean>(false);
  const [isSaveDialogOpen, setIsSaveDialogOpen] = useState<boolean>(false);
  const [isSavingDraft, setIsSavingDraft] = useState<boolean>(false);
  const [saveDialogError, setSaveDialogError] = useState<string | null>(null);
  const [undoSaveState, setUndoSaveState] = useState<{
    readonly message: string;
    readonly items: readonly { readonly kind: 'agent' | 'flow'; readonly id: string; readonly prevRevision: number }[];
  } | null>(null);
  const [undoBusy, setUndoBusy] = useState<boolean>(false);

  const activeChat: BuilderChat | null = useMemo(() => chats.find((c) => c.id === activeChatId) ?? null, [chats, activeChatId]);
  const effectiveOrchestratorId = activeChat !== null ? (activeChat.orchestrator_agent_id ?? '') : newChatOrchestratorId;
  const composerBlocked = effectiveOrchestratorId.length === 0 && defaultCli !== null && !defaultCli.can_run_builder;
  const blockedReason = composerBlocked ? builderBlockedReasonIn(defaultCli, harnesses, locale) : defaultCliRefusal;
  const primaryFlow = activeDraft?.current.flows?.[0] ?? null;

  useEffect(() => {
    if (skipInitialLoad) return;
    void useBuilderStore.getState().loadChats(client, projectId, includeArchived);
  }, [client, projectId, includeArchived, skipInitialLoad]);

  useEffect((): void => {
    if (projectId === undefined) return;
    void useAppSettingsStore.getState().loadForProject(resolvedSettingsClient, projectId).catch((): void => undefined);
  }, [projectId, resolvedSettingsClient]);

  useEffect(() => {
    if (activeChatId === null) return undefined;
    try {
      return client.subscribeChatStream(activeChatId, (frame): void => { useBuilderStore.getState().applyStreamFrame(frame); }, projectId !== undefined ? { projectId } : undefined);
    } catch { return undefined; }
  }, [activeChatId, client, projectId]);

  const handleStartNewChat = useCallback(async (): Promise<void> => {
    await useBuilderStore.getState().startChat(client, {
      title: 'New builder chat',
      ...(projectId !== undefined ? { project_id: projectId } : {}),
      ...(newChatOrchestratorId.length > 0 ? { orchestrator_agent_id: newChatOrchestratorId } : {}),
    });
  }, [client, newChatOrchestratorId, projectId]);

  const openSaveDialogForDraft = useCallback((draftId: string): void => {
    if (onOpenSaveDialog !== undefined) { onOpenSaveDialog(); return; }
    setSaveDialogError(null);
    setIsSaveDialogOpen(true);
    void useBuilderStore.getState().loadSavePreview(client, draftId, projectId);
  }, [client, onOpenSaveDialog, projectId]);

  const handleSend = useCallback(async (): Promise<void> => {
    const trimmed = composerText.trim();
    if (trimmed.length === 0 || isStreaming || composerBlocked) return;
    const saveIntent = isSaveItIntent(trimmed);
    const store = useBuilderStore.getState();
    let targetChatId = store.activeChatId;
    if (targetChatId === null && !(saveIntent && store.activeDraft !== null)) {
      const created = await store.startChat(client, {
        title: trimmed.slice(0, 48),
        ...(projectId !== undefined ? { project_id: projectId } : {}),
        ...(effectiveOrchestratorId.length > 0 ? { orchestrator_agent_id: effectiveOrchestratorId } : {}),
      });
      if (created === null) return;
      targetChatId = created.id;
    }
    setComposerText('');
    if (targetChatId !== null) {
      await store.sendChatMessage(client, targetChatId, trimmed, {
        ...(projectId !== undefined ? { projectId } : {}),
        ...(effectiveOrchestratorId.length > 0 ? { orchestratorAgentId: effectiveOrchestratorId } : {}),
      });
    }
    if (saveIntent) {
      const latestDraft = useBuilderStore.getState().activeDraft;
      if (latestDraft !== null) openSaveDialogForDraft(latestDraft.id);
    }
  }, [client, composerBlocked, composerText, effectiveOrchestratorId, isStreaming, openSaveDialogForDraft, projectId]);

  const commitRename = useCallback(async (chatId: BuilderChatId): Promise<void> => {
    const trimmed = renameDraftTitle.trim();
    setRenamingChatId(null);
    if (trimmed.length > 0) await useBuilderStore.getState().renameChat(client, chatId, trimmed, projectId);
  }, [client, projectId, renameDraftTitle]);

  const handleOpenInEditor = useCallback((): void => {
    if (activeDraft === null || primaryFlow === null) return;
    useFlowGraphStore.getState().loadFlow(turnRoundFlowEngine.compileConfigToGraph(primaryFlow.config), primaryFlow.base_revision ?? null);
    if (onOpenInEditor !== undefined) { onOpenInEditor(activeDraft); return; }
    setIsEditingInGraph(true);
  }, [activeDraft, onOpenInEditor, primaryFlow]);

  const handleReviewSave = useCallback((): void => {
    if (activeDraft === null) return;
    openSaveDialogForDraft(activeDraft.id);
  }, [activeDraft, openSaveDialogForDraft]);

  const runUndoSavedEntities = useCallback(async (items: readonly { readonly kind: 'agent' | 'flow'; readonly id: string; readonly prevRevision: number }[]): Promise<void> => {
    setUndoBusy(true);
    try {
      for (const item of items) {
        await resolvedVersionsClient.restoreVersion(item.kind, item.id, item.prevRevision);
      }
      setUndoSaveState(null);
    } catch (err: unknown) {
      useBuilderStore.setState({ error: err instanceof Error ? err.message : translate(getLocale(), 'builder.undoFailed') });
    } finally {
      setUndoBusy(false);
    }
  }, [resolvedVersionsClient]);

  const handleConfirmSave = useCallback(async (request: BuilderSaveRequest): Promise<void> => {
    if (activeDraft === null || isSavingDraft) return;
    const snapshotBefore = activeDraft.current;
    setIsSavingDraft(true);
    setSaveDialogError(null);
    try {
      const response = await useBuilderStore.getState().commitDraftSave(client, activeDraft.id, request, projectId);
      if (response === null) {
        setSaveDialogError(useBuilderStore.getState().error ?? translate(getLocale(), 'builder.saveFailed'));
        return;
      }
      setIsSaveDialogOpen(false);
      const savedCount = response.saved_agent_ids.length + response.saved_flow_ids.length;
      const summaryMessage = translate(getLocale(), savedCount === 1 ? 'builder.saved.one' : 'builder.saved.other', { n: savedCount });
      const restorableItems = [
        ...(snapshotBefore.agents ?? [])
          .filter((a) => !a.is_new && a.base_revision != null && response.saved_agent_ids.includes(a.agent_id))
          .map((a) => ({ kind: 'agent' as const, id: a.agent_id, prevRevision: a.base_revision ?? 1 })),
        ...(snapshotBefore.flows ?? [])
          .filter((f) => !f.is_new && f.base_revision != null && response.saved_flow_ids.includes(f.flow_id))
          .map((f) => ({ kind: 'flow' as const, id: f.flow_id, prevRevision: f.base_revision ?? 1 })),
      ];
      setUndoSaveState({ message: summaryMessage, items: restorableItems });
      toast.success(summaryMessage, {
        action: { label: translate(getLocale(), 'builder.undo'), onClick: (): void => { void runUndoSavedEntities(restorableItems); } },
      });
      onSaved?.(response);
    } finally {
      setIsSavingDraft(false);
    }
  }, [activeDraft, client, isSavingDraft, onSaved, projectId, runUndoSavedEntities]);

  if (isEditingInGraph && activeDraft !== null) {
    const selectedNode = selectedNodeId !== null ? (flowNodes.find((n) => n.id === selectedNodeId) ?? null) : null;
    const exitEditor = (): void => { setIsEditingInGraph(false); };
    const noop = (): void => undefined;
    return (
      <DedicatedFlowGraphView
        registry={registry} apiBaseUrl={resolvedBaseUrl} rosterAgents={rosterAgents} savedFlows={savedFlows}
        edgeMode={editorEdgeMode} edgeInteraction={editorEdgeInteraction} activeTurnFilter={editorTurnFilter}
        hideTalkLines={editorHideTalkLines} isSaving={loading} isStartingRun={false} isCancellingRun={false}
        selectedNode={selectedNode} bannerTitle={t('builder.draft')} bannerMessages={error !== null ? [error] : []}
        canDismissBanner={true} onBackToFlows={exitEditor} onBackToBuilder={exitEditor}
        onChangeEdgeMode={setEditorEdgeMode} onChangeEdgeInteraction={setEditorEdgeInteraction}
        onChangeTurnFilter={setEditorTurnFilter} onToggleHideTalkLines={(): void => { setEditorHideTalkLines((prev) => !prev); }}
        onRefreshSavedFlows={noop} onSave={noop} onRun={async (): Promise<void> => undefined} onCancel={noop}
        onBrowseDirectory={onBrowseDirectory ?? defaultBrowseDirectory} onCheckDirectory={onCheckDirectory}
        onCreateDirectory={onCreateDirectory} onCloseInspector={(): void => { useFlowGraphStore.getState().selectNode(null); }}
        onUpdateNode={(updated): void => { useFlowGraphStore.getState().updateNode(updated); }}
        onDeleteNode={(nodeId): void => { useFlowGraphStore.getState().removeNode(nodeId); }}
        onDismissBanner={(): void => { useBuilderStore.setState({ error: null }); }}
        builderDraftId={activeDraft.id} isBuilderDraft={true} builderClient={client} builderProjectId={projectId}
      />
    );
  }

  return (
    <div data-testid="builder-page" className="relative flex h-full min-h-0 flex-1 overflow-hidden bg-canvas text-foreground">
      {!hideChatSidebar ? (
        <aside {...part('panel')} aria-label={t('builder.chats')} className="flex w-72 shrink-0 flex-col border-r border-border bg-card text-card-foreground">
        <div className="flex items-center justify-between gap-2 border-b border-border px-3 py-2.5">
          <h2 className="text-sm font-semibold tracking-tight text-foreground">Builder</h2>
          <Button variant="primary" size="sm" testId="builder-new-chat-btn" onClick={(): void => { void handleStartNewChat(); }}>
            <Icon name="plus" aria-hidden="true" />
            <span>{t('builder.newChat')}</span>
          </Button>
        </div>

        <label className="flex cursor-pointer items-center gap-2 border-b border-border px-3 py-2 text-xs text-muted-foreground">
          <input
            {...part('checkbox', { state: { checked: includeArchived } })}
            type="checkbox"
            data-testid="builder-include-archived"
            checked={includeArchived}
            onChange={(event): void => { void useBuilderStore.getState().loadChats(client, projectId, event.currentTarget.checked); }}
            className="h-3.5 w-3.5 rounded-sm border-input accent-primary"
          />
          <span>{t('builder.includeArchived')}</span>
        </label>

        <div data-testid="builder-chat-list" className="min-h-0 flex-1 space-y-1 overflow-y-auto p-2">
          {chats.length === 0 ? (
            <p className="px-2 py-4 text-center text-xs text-muted-foreground">{t('builder.noChats')}</p>
          ) : (
            chats.map((chat) => {
              const isActive = chat.id === activeChatId;
              const isRenaming = renamingChatId === chat.id;
              return (
                <div key={chat.id} {...part('row', { state: { current: isActive } })} data-testid={`builder-chat-item-${chat.id}`} className={cn('flex items-start gap-1.5 rounded-lg border p-2 transition-colors', isActive ? 'border-primary/40 bg-accent text-accent-foreground' : 'border-transparent hover:bg-muted/70')}>
                  {isRenaming ? (
                    <div className="flex min-w-0 flex-1 items-center gap-1">
                      <input
                        {...part('field', { size: 'xs' })}
                        type="text"
                        aria-label={t('builder.chatTitle')}
                        data-testid={`builder-chat-rename-input-${chat.id}`}
                        value={renameDraftTitle}
                        onChange={(event): void => { setRenameDraftTitle(event.currentTarget.value); }}
                        onKeyDown={(event): void => {
                          if (event.key === 'Enter') { event.preventDefault(); void commitRename(chat.id); }
                          else if (event.key === 'Escape') { setRenamingChatId(null); }
                        }}
                        className="h-7 min-w-0 flex-1 rounded-sm border border-input bg-field px-2 text-xs text-foreground focus:border-ring focus:outline-none"
                      />
                      <Button variant="secondary" size="xs" testId={`builder-chat-rename-save-${chat.id}`} onClick={(): void => { void commitRename(chat.id); }}>{t('builder.save')}</Button>
                    </div>
                  ) : (
                    <>
                      <button {...part('button', { variant: 'ghost' })} type="button" onClick={(): void => { void useBuilderStore.getState().selectChat(client, chat.id, projectId); }} className="min-w-0 flex-1 cursor-pointer text-left">
                        <div className="flex items-center gap-1.5">
                          <span className="truncate text-xs font-medium text-foreground">{chat.title}</span>
                          {chat.archived ? <Badge variant="outline">{t('builder.archived')}</Badge> : null}
                        </div>
                        {chat.summary !== undefined && chat.summary !== null && chat.summary.trim().length > 0 ? (
                          <p className="mt-0.5 line-clamp-2 text-2xs text-muted-foreground">{chat.summary}</p>
                        ) : null}
                        <span className="mt-1 block text-3xs tabular-nums text-muted-foreground">{formatTimestamp(chat.updated_at_utc_ms, locale)}</span>
                      </button>
                      <ActionMenu ariaLabel={t('builder.chatActions', { title: chat.title })} testId={`builder-chat-menu-${chat.id}`}>
                        <DropdownMenuItem testId={`builder-chat-rename-${chat.id}`} onSelect={(): void => { setRenamingChatId(chat.id); setRenameDraftTitle(chat.title); }}>{t('retention.rename')}</DropdownMenuItem>
                        <DropdownMenuItem testId={`builder-chat-archive-${chat.id}`} onSelect={(): void => { void useBuilderStore.getState().archiveChat(client, chat.id, !chat.archived, projectId); }}>{t(chat.archived ? 'retention.unarchive' : 'retention.archive')}</DropdownMenuItem>
                        <DropdownMenuItem destructive testId={`builder-chat-delete-${chat.id}`} onSelect={(): void => { void useBuilderStore.getState().deleteChat(client, chat.id, projectId); }}>{t('retention.delete')}</DropdownMenuItem>
                      </ActionMenu>
                    </>
                  )}
                </div>
              );
            })
          )}
        </div>
      </aside>
      ) : null}

      <section aria-label={t('builder.conversation')} className="flex min-w-0 flex-1 flex-col bg-background">
        <header className="flex flex-wrap items-center justify-between gap-2 border-b border-border px-4 py-2.5">
          <h1 className="truncate text-sm font-semibold text-foreground">{activeChat?.title ?? t('builder.start')}</h1>
          <label className="flex items-center gap-2 text-xs text-muted-foreground">
            <span>{t('glossary.orchestrator.label')}</span>
            <select
              {...part('field', { size: 'sm' })}
              aria-label={t('builder.orchestratorAgent')}
              data-testid="builder-orchestrator-select"
              value={effectiveOrchestratorId}
              onChange={(event): void => {
                const nextId = event.currentTarget.value;
                if (activeChat !== null) {
                  void useBuilderStore.getState().setChatOrchestrator(client, activeChat.id, nextId.length > 0 ? nextId : null, projectId);
                } else {
                  setNewChatOrchestratorId(nextId);
                  useBuilderStore.setState({ defaultCliRefusal: null });
                }
              }}
              className="h-8 rounded-md border border-input bg-field px-2 text-xs text-foreground focus:border-ring focus:ring-2 focus:ring-ring/25 focus:outline-none"
            >
              <option value="">{defaultCliLabel(defaultCli, harnesses)}</option>
              {rosterAgents.filter((a) => a.ui_meta?.archived !== true || a.id === effectiveOrchestratorId).map((a) => <option key={a.id} value={a.id}>{a.name}</option>)}
            </select>
          </label>
        </header>

        {error !== null ? (
          <div className="px-4 pt-3">
            <ErrorBanner title={t('builder.error')} messages={[error]} testId="builder-error-banner" onDismiss={(): void => { useBuilderStore.setState({ error: null }); }} />
          </div>
        ) : null}

        <div data-testid="builder-message-list" className="min-h-0 flex-1 space-y-3 overflow-y-auto p-4">
          {messages.length === 0 && !isStreaming ? (
            <div {...part('empty')} className="flex h-full items-center justify-center rounded-lg border border-dashed border-border bg-muted/30 p-6 text-center text-xs text-muted-foreground">
              {t('builder.empty')}
            </div>
          ) : null}
          {messages.map((message) => (
            <BuilderMessageCard
              key={message.id}
              message={message}
              canRevert={activeDraft !== null}
              onRevert={(stepId): void => { if (activeDraft !== null) void useBuilderStore.getState().revertToStep(client, activeDraft.id, stepId, projectId); }}
            />
          ))}
          {isStreaming ? (
            <article {...part('card')} data-testid="builder-streaming-bubble" className="mr-8 space-y-2 rounded-lg border border-primary/40 bg-card p-3 text-card-foreground">
              <div className="flex items-center justify-between gap-2">
                <div className="flex items-center gap-2">
                  <span className="text-xs font-semibold text-foreground">Builder</span>
                  <Badge tone="info">{t('builder.streaming')}</Badge>
                </div>
                {streamingTokens !== null ? <TokenChip inputTokens={streamingTokens.input_tokens} outputTokens={streamingTokens.output_tokens} testId="builder-streaming-tokens" /> : null}
              </div>
              <p className="whitespace-pre-wrap text-xs leading-relaxed text-foreground">{streamingText.length > 0 ? streamingText : t('builder.thinking')}</p>
              {streamingToolSummaries.length > 0 ? (
                <div className="flex flex-wrap gap-1.5">
                  {streamingToolSummaries.map((tool, idx) => (
                    <Badge key={`${tool.tool_name}:${String(idx)}`} tone={tool.succeeded ? 'success' : 'danger'}>{`${tool.tool_name}: ${tool.summary}`}</Badge>
                  ))}
                </div>
              ) : null}
            </article>
          ) : null}
        </div>

        <footer {...part('panel')} className="border-t border-border bg-card p-3">
          {blockedReason !== null ? (
            <div data-testid="builder-default-cli-blocked" className="mb-2 flex items-center justify-between gap-3 text-xs">
              <p role="status" className="text-status-warning">{blockedReason}</p>
              <Button variant="secondary" size="xs" testId="builder-default-cli-settings" onClick={(): void => { useNavigationStore.getState().openSettings('defaults'); }}>
                {t('builder.changeInSettings')}
              </Button>
            </div>
          ) : null}
          <div className="flex items-end gap-2">
            <textarea
              {...part('field')}
              data-testid="builder-composer-input"
              aria-label={t('builder.message')}
              rows={3}
              disabled={composerBlocked}
              value={composerText}
              onChange={(event): void => { setComposerText(event.currentTarget.value); }}
              onKeyDown={(event: KeyboardEvent<HTMLTextAreaElement>): void => {
                if (event.key === 'Enter' && !event.shiftKey) { event.preventDefault(); void handleSend(); }
              }}
              placeholder={t('builder.placeholder')}
              className="min-h-[68px] flex-1 resize-none rounded-md border border-input bg-field px-3 py-2 text-xs text-foreground placeholder:text-muted-foreground focus:border-ring focus:ring-2 focus:ring-ring/25 focus:outline-none disabled:cursor-not-allowed disabled:opacity-60"
            />
            <Button variant="primary" size="md" testId="builder-send-btn" disabled={isStreaming || composerBlocked || composerText.trim().length === 0} onClick={(): void => { void handleSend(); }}>
              <Icon name="send" aria-hidden="true" />
              <span>{t('builder.send')}</span>
            </Button>
          </div>
        </footer>
      </section>

      <aside {...part('panel')} aria-label={t('builder.draftPreview')} className="flex w-96 shrink-0 flex-col border-l border-border bg-card text-card-foreground">
        <div className="flex items-center justify-between gap-2 border-b border-border px-3 py-2.5">
          <h2 className="text-sm font-semibold tracking-tight text-foreground">{t('builder.draftPreview')}</h2>
          {activeDraft?.edited_by_hand_pending_note === true ? <Badge tone="warning" testId="builder-edited-by-hand-badge">{t('builder.editedByHand')}</Badge> : null}
        </div>
        <div className="flex min-h-0 flex-1 flex-col overflow-hidden p-3">
          <BuilderDraftPreview draft={activeDraft} savePreview={savePreview} registry={registry} />
        </div>
        <div className="flex items-center justify-end gap-2 border-t border-border px-3 py-2.5">
          <Button variant="secondary" size="md" testId="builder-open-in-editor-btn" disabled={activeDraft === null || primaryFlow === null} onClick={handleOpenInEditor}>
            {t('builder.openInEditor')}
          </Button>
          <Button variant="primary" size="md" testId="builder-review-save-btn" disabled={activeDraft === null} onClick={handleReviewSave}>
            {t('builder.reviewSave')}
          </Button>
        </div>
      </aside>

      <BuilderSaveDialog
        open={isSaveDialogOpen}
        draft={activeDraft}
        savePreview={savePreview}
        loadingPreview={loading && savePreview === null}
        saving={isSavingDraft}
        error={saveDialogError}
        existingAgents={rosterAgents}
        existingFlows={savedFlows}
        onConfirmSave={handleConfirmSave}
        onClose={(): void => { setIsSaveDialogOpen(false); setSaveDialogError(null); }}
      />

      {undoSaveState !== null ? (
        <div className="pointer-events-none fixed right-4 bottom-4 z-50">
          <UndoBanner
            testId="builder-save-undo-banner"
            message={undoSaveState.message}
            busy={undoBusy}
            onUndo={(): Promise<void> => runUndoSavedEntities(undoSaveState.items)}
            onDismiss={(): void => { setUndoSaveState(null); }}
          />
        </div>
      ) : null}
    </div>
  );
}
