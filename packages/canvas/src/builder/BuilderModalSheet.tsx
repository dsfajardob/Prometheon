import { useEffect, useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import type {
  AgentId,
  BuilderChat,
  BuilderSaveResponse,
  FlowGraph,
  FlowId,
  FlowSummary,
  PluginRegistry,
  ProjectId,
} from '@prometheon/contracts';
import { createBuilderApiClient, useBuilderStore, useFlowGraphStore } from '@prometheon/domain';
import type { BuilderApiClient, VersionsApiClient } from '@prometheon/domain';
import {
  Badge,
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
  Icon,
  useI18n,
} from '@prometheon/ui';
import { resolveApiBaseUrl } from '../origin';
import { BuilderWorkspace } from './BuilderWorkspace';
import type { BuilderDraftEditorContext } from './BuilderWorkspace';

export interface BuilderModalSheetProps {
  readonly open: boolean;
  readonly onClose: () => void;
  readonly registry: PluginRegistry;
  readonly apiBaseUrl?: string | undefined;
  readonly builderClient?: BuilderApiClient | undefined;
  readonly versionsClient?: VersionsApiClient | undefined;
  readonly projectId?: ProjectId | undefined;
  readonly targetFlowId?: FlowId | undefined;
  readonly targetAgentId?: AgentId | undefined;
  readonly entityTitle?: string | undefined;
  readonly savedFlows?: readonly FlowSummary[] | undefined;
  readonly onSaved?: ((response: BuilderSaveResponse) => void) | undefined;
  readonly renderDraftEditor?: ((context: BuilderDraftEditorContext) => ReactElement) | undefined;
}

export function findNewestScopedOpenChat(
  chats: readonly BuilderChat[],
  targetFlowId?: FlowId,
  targetAgentId?: AgentId,
): BuilderChat | null {
  if (targetFlowId === undefined && targetAgentId === undefined) return null;
  const matches = chats.filter((chat) => {
    if (chat.archived) return false;
    if (targetFlowId !== undefined) return chat.target_flow_id === targetFlowId;
    return chat.target_agent_id === targetAgentId;
  });
  if (matches.length === 0) return null;
  const sorted = [...matches].sort((a, b) => b.updated_at_utc_ms - a.updated_at_utc_ms);
  return sorted[0] ?? null;
}

export function BuilderModalSheet(props: BuilderModalSheetProps): ReactElement | null {
  const {
    open,
    onClose,
    registry,
    apiBaseUrl,
    builderClient,
    versionsClient,
    projectId,
    targetFlowId,
    targetAgentId,
    entityTitle,
    savedFlows,
    onSaved,
    renderDraftEditor,
  } = props;

  const resolvedBaseUrl = useMemo<string>(() => apiBaseUrl ?? resolveApiBaseUrl(), [apiBaseUrl]);
  const client = useMemo<BuilderApiClient>(
    () => builderClient ?? createBuilderApiClient(resolvedBaseUrl),
    [builderClient, resolvedBaseUrl],
  );

  const [wasOpen, setWasOpen] = useState<boolean>(open);
  const [lockedScope, setLockedScope] = useState<{
    readonly targetFlowId?: FlowId | undefined;
    readonly targetAgentId?: AgentId | undefined;
    readonly entityTitle?: string | undefined;
  }>(() => ({ targetFlowId, targetAgentId, entityTitle }));
  if (open && !wasOpen) {
    setWasOpen(true);
    setLockedScope({ targetFlowId, targetAgentId, entityTitle });
  } else if (!open && wasOpen) {
    setWasOpen(false);
  }

  useEffect(() => {
    if (!open) return undefined;
    let cancelled = false;
    const { targetFlowId: scopedFlowId, targetAgentId: scopedAgentId, entityTitle: scopedTitle } = lockedScope;
    const flowStateBefore =
      scopedFlowId !== undefined
        ? { graph: useFlowGraphStore.getState().toFlowGraph(), revision: useFlowGraphStore.getState().loadedRevision }
        : null;
    const syncScopedChat = async (): Promise<void> => {
      const store = useBuilderStore.getState();
      await store.loadChats(client, projectId, false);
      if (cancelled) return;
      const openChats = useBuilderStore.getState().chats;
      const existing = findNewestScopedOpenChat(openChats, scopedFlowId, scopedAgentId);
      if (existing !== null) {
        await store.selectChat(client, existing.id, projectId);
        return;
      }
      const fallbackTitle =
        scopedTitle !== undefined && scopedTitle.trim().length > 0
          ? scopedTitle.trim()
          : scopedFlowId !== undefined
            ? `Flow ${scopedFlowId}`
            : scopedAgentId !== undefined
              ? `Agent ${scopedAgentId}`
              : 'New agent';
      await store.startChat(client, {
        title: fallbackTitle,
        ...(projectId !== undefined ? { project_id: projectId } : {}),
        ...(scopedFlowId !== undefined ? { target_flow_id: scopedFlowId } : {}),
        ...(scopedAgentId !== undefined ? { target_agent_id: scopedAgentId } : {}),
      });
    };
    void syncScopedChat();
    return (): void => {
      cancelled = true;
      if (flowStateBefore !== null) {
        const restore: { readonly graph: FlowGraph; readonly revision: number | null } = flowStateBefore;
        useFlowGraphStore.getState().loadFlow(restore.graph, restore.revision);
      }
    };
  }, [client, lockedScope, open, projectId]);

  const { t } = useI18n();
  if (!open) return null;

  const scopeBadge =
    lockedScope.targetFlowId !== undefined
      ? `${t('glossary.flow.label')} · ${lockedScope.entityTitle ?? lockedScope.targetFlowId}`
      : lockedScope.targetAgentId !== undefined
        ? `${t('flowGraph.toolbar.agent')} · ${lockedScope.entityTitle ?? lockedScope.targetAgentId}`
        : t('flows.builder.newAgent');

  return (
    <Dialog open={open} onOpenChange={(next): void => { if (!next) onClose(); }}>
      <DialogContent
        testId="builder-modal-sheet"
        ariaLabel={t('flows.builder.label')}
        className="h-[85vh] max-h-[85vh] w-[92vw] max-w-6xl"
      >
        <DialogHeader className="pr-10">
          <div className="flex flex-wrap items-center gap-2">
            <Icon name="sparkles" className="size-4 text-primary" aria-hidden="true" />
            <DialogTitle>Builder</DialogTitle>
            <Badge variant="outline" testId="builder-modal-scope-badge">{scopeBadge}</Badge>
          </div>
          <DialogDescription>
            {t('flows.builder.description')}
          </DialogDescription>
        </DialogHeader>
        <div className="flex min-h-0 flex-1 overflow-hidden">
          <BuilderWorkspace
            registry={registry}
            apiBaseUrl={resolvedBaseUrl}
            builderClient={client}
            versionsClient={versionsClient}
            projectId={projectId}
            savedFlows={savedFlows}
            hideChatSidebar={true}
            skipInitialLoad={true}
            renderDraftEditor={renderDraftEditor}
            onSaved={onSaved}
          />
        </div>
      </DialogContent>
    </Dialog>
  );
}
