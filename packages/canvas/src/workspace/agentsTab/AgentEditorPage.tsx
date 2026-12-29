import { useEffect, useMemo, useRef, useState } from 'react';
import type { ReactElement, ReactNode } from 'react';
import type {
  AgentConfigFileDocument,
  AgentId,
  AgentProfile,
  CreateAgentProfileRequest,
  DefaultCli,
  DefinitionUpdate,
  HarnessCommandReport,
  HarnessId,
  HarnessOverview,
  InvocationPreview,
  InvocationPreviewRequest,
  ModelCatalogOverridesFile,
  PluginSwitchOption,
  ProjectId,
  RunHarnessCommandRequest,
  UpdateAgentProfileRequest,
} from '@prometheon/contracts';
import {
  exportAgentProfileJson,
  useAgentRosterStore,
  useDisclaimerStore,
} from '@prometheon/domain';
import type { CustomAgentsApiClient, WorkerApiClient } from '@prometheon/domain';
import { CustomAgentActionsProvider, InsideAgentEditor } from '@prometheon/nodes';
import type { AgentNamedItem } from '@prometheon/nodes';
import { AttachmentHostContext, Badge, Button, Icon, part, useI18n } from '@prometheon/ui';
import type { AttachmentHost } from '@prometheon/ui';
import { definitionUpdateLabel } from '../../flows/useDefinitionUpdates';
import { AgentPluginsSection } from '../../plugins/AgentPluginsSection';
import { triggerJsonFileDownload } from './agentsTabHelpers';
import type { EditorState } from './agentsTabHelpers';

export interface AgentEditorPageProps {
  readonly editorState: EditorState;
  readonly isProjectContext: boolean;
  readonly projectId: ProjectId | null;
  readonly harnesses: readonly HarnessOverview[];
  readonly defaultCli: DefaultCli | null;
  readonly defaultCliNote?: string | undefined;
  readonly existingAgents: readonly AgentProfile[];
  readonly templateAgents: readonly AgentProfile[];
  readonly serverErrors: Readonly<Record<string, string>>;
  readonly submitting: boolean;
  readonly configDocument: AgentConfigFileDocument | null;
  readonly catalog: ModelCatalogOverridesFile | null;
  readonly librarySkills: readonly AgentNamedItem[];
  readonly mcpServers: readonly AgentNamedItem[];
  readonly activeSwitches: readonly PluginSwitchOption[];
  readonly pictureHost: AttachmentHost | null;
  readonly workerClient: WorkerApiClient;
  readonly customAgentsClient: CustomAgentsApiClient;
  readonly updateOffer?: DefinitionUpdate | undefined;
  readonly resolveAvatarUrl: (id: AgentId, updatedAtUtcMs: number) => string;
  readonly onExecuteHarnessCommand?:
    | ((harnessId: HarnessId, req: RunHarnessCommandRequest) => Promise<HarnessCommandReport>)
    | undefined;
  readonly onPreviewHarnessInvocation?:
    | ((harnessId: HarnessId, req: InvocationPreviewRequest) => Promise<InvocationPreview>)
    | undefined;
  readonly onSyncLoadedAgent: (agent: AgentProfile, updateEditor: boolean) => void;
  readonly onSubmit: (payload: CreateAgentProfileRequest | UpdateAgentProfileRequest) => Promise<void>;
  readonly onClose: () => void;
  readonly onTestAgent: (agent: AgentProfile) => void;
  readonly onOpenBuilder: (agent?: AgentProfile) => void;
  readonly onOpenVersions: (agent: AgentProfile) => void;
  readonly onDelete: (agent: AgentProfile) => void;
  readonly onInstallUpdate: (agent: AgentProfile) => void;
  readonly children?: ReactNode;
}

export function AgentEditorPage(props: AgentEditorPageProps): ReactElement {
  const {
    editorState,
    isProjectContext,
    projectId,
    harnesses,
    defaultCli,
    defaultCliNote,
    existingAgents,
    templateAgents,
    serverErrors,
    submitting,
    configDocument,
    catalog,
    librarySkills,
    mcpServers,
    activeSwitches,
    pictureHost,
    workerClient,
    customAgentsClient,
    updateOffer,
    resolveAvatarUrl,
    onExecuteHarnessCommand,
    onPreviewHarnessInvocation,
    onSyncLoadedAgent,
    onSubmit,
    onClose,
    onTestAgent,
    onOpenBuilder,
    onOpenVersions,
    onDelete,
    onInstallUpdate,
    children,
  } = props;
  const { t } = useI18n();
  const [exportedAgentId, setExportedAgentId] = useState<AgentId | null>(null);
  const exportResetTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  useEffect(() => {
    return (): void => {
      if (exportResetTimerRef.current !== null) {
        clearTimeout(exportResetTimerRef.current);
      }
    };
  }, []);

  const exportableAgentJson = useMemo<string | null>(() => {
    if (
      editorState.mode !== 'edit' ||
      editorState.agent.runtime.runtime_kind !== 'cli_harness'
    ) {
      return null;
    }
    const providerId = editorState.agent.runtime.provider;
    const matchedHarness = harnesses.find(
      (item) => item.descriptor.harness_id === providerId,
    );
    return exportAgentProfileJson(
      editorState.agent,
      matchedHarness?.descriptor.harness_class ?? null,
    );
  }, [editorState, harnesses]);

  const handleExportAgentJson = (): void => {
    if (editorState.mode !== 'edit' || exportableAgentJson === null) {
      return;
    }
    triggerJsonFileDownload(
      `${editorState.agent.id}.json`,
      exportableAgentJson,
    );
    setExportedAgentId(editorState.agent.id);
    if (exportResetTimerRef.current !== null) {
      clearTimeout(exportResetTimerRef.current);
    }
    exportResetTimerRef.current = setTimeout(() => {
      setExportedAgentId(null);
      exportResetTimerRef.current = null;
    }, 1800);
  };

  return (
    <section
      data-testid="agents-tab"
      data-scope={isProjectContext ? 'project' : 'global'}
      className="relative flex min-h-0 flex-1 overflow-hidden text-foreground"
    >
      <div
        data-testid="agent-profile-drawer"
        className="prometheon-sidebar-scroll min-h-0 min-w-0 flex-1 overflow-y-auto"
      >
        <div className="mx-auto flex w-full max-w-3xl flex-wrap items-center justify-between gap-3 px-6 pt-6">
          <nav
            aria-label={t('agentDialogs.breadcrumb')}
            className="flex min-w-0 items-center gap-1.5 text-xs text-muted-foreground"
          >
            <button
              {...part('link')}
              type="button"
              onClick={onClose}
              className="inline-flex cursor-pointer items-center gap-1.5 rounded-sm transition-colors hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
            >
              <Icon name="arrow-left" className="h-3.5 w-3.5" aria-hidden="true" />
              <span>{t('agentDialogs.back')}</span>
            </button>
            <span aria-hidden="true">/</span>
            <span className="truncate">
              {editorState.mode === 'edit'
                ? t('agentDialogs.editTitle', { name: editorState.agent.name })
                : t('agentDialogs.newTitle')}
            </span>
          </nav>
          <div className="flex items-center gap-2">
            {updateOffer !== undefined && editorState.mode === 'edit' ? (
              <>
                <Badge variant="secondary" className="h-5 shrink-0" title={definitionUpdateLabel(updateOffer)} testId={`agent-page-update-badge-${editorState.agent.id}`}>
                  <span aria-hidden="true">{t('agentDialogs.update')}</span><span className="sr-only tabular-nums">{definitionUpdateLabel(updateOffer)}</span>
                </Badge>
                <Button type="button" variant="ghost" size="sm" testId="agent-page-install-update" onClick={(): void => { onInstallUpdate(editorState.agent); }}>
                  <Icon name="download" className="h-3.5 w-3.5" aria-hidden="true" />
                  <span>{t('agentDialogs.installUpdate')}</span>
                </Button>
              </>
            ) : null}
            {exportableAgentJson !== null && editorState.mode === 'edit' ? (
              <Button
                type="button"
                variant="ghost"
                size="sm"
                onClick={handleExportAgentJson}
                testId="agent-export-json-button"
              >
                {exportedAgentId === editorState.agent.id ? (
                  <Icon name="check"
                    className="h-3.5 w-3.5 text-status-success"
                    aria-hidden="true"
                  />
                ) : (
                  <Icon name="download" className="h-3.5 w-3.5" aria-hidden="true" />
                )}
                <span>
                  {t(exportedAgentId === editorState.agent.id ? 'agentDialogs.exported' : 'agentDialogs.export')}
                </span>
              </Button>
            ) : null}
          </div>
        </div>

        <AttachmentHostContext value={pictureHost}>
          <CustomAgentActionsProvider
            value={{
              onLoadCustomCode: (agentId) =>
                customAgentsClient.getCustomAgentCode(
                  agentId,
                  isProjectContext && projectId !== null ? projectId : undefined,
                ),
              onEnableCustomAgent: async (agentId, req) => {
                const updated = await customAgentsClient.enableCustomAgent(
                  agentId,
                  req,
                  isProjectContext && projectId !== null ? projectId : undefined,
                );
                onSyncLoadedAgent(updated, true);
                return updated;
              },
              onPrepareCustomAgent: async (agentId) => {
                try {
                  return await customAgentsClient.prepareCustomAgent(
                    agentId,
                    isProjectContext && projectId !== null ? projectId : undefined,
                  );
                } catch (err: unknown) {
                  // The disclaimer dialog is the one answer to a refusal, as for a trial.
                  if (useDisclaimerStore.getState().promptIfRequired(err)) return null;
                  throw err;
                }
              },
              helperDownloadUrl: customAgentsClient.getFactoryAgentHelperUrl(),
              onCustomAgentUpdated: (updated): void => {
                onSyncLoadedAgent(updated, true);
              },
            }}
          >
            <InsideAgentEditor
              agent={
                editorState.mode === 'edit'
                  ? editorState.agent
                  : (editorState.draftAgent ?? null)
              }
              projectId={isProjectContext ? projectId : null}
              harnesses={harnesses}
              defaultCli={defaultCli}
              defaultCliNote={defaultCliNote}
              existingAgents={existingAgents}
              templateAgents={templateAgents}
              serverErrors={serverErrors}
              submitting={submitting}
              configDocument={configDocument}
              catalog={catalog}
              librarySkills={librarySkills}
              mcpServers={mcpServers}
              pluginSwitches={activeSwitches}
              pluginSection={editorState.mode === 'edit' && isProjectContext && projectId !== null
                ? <AgentPluginsSection projectId={projectId} agentId={editorState.agent.id} />
                : undefined}
              resolveAvatarUrl={resolveAvatarUrl}
              onUploadAvatar={(id, file) => useAgentRosterStore.getState().uploadAgentAvatar(workerClient, id, file)}
              onDeleteAvatar={(id) => useAgentRosterStore.getState().deleteAgentAvatar(workerClient, id)}
              onExecuteHarnessCommand={onExecuteHarnessCommand}
              onPreviewHarnessInvocation={onPreviewHarnessInvocation}
              onSubmit={onSubmit}
              onCancel={onClose}
              onTestAgent={editorState.mode === 'edit' ? onTestAgent : undefined}
              onOpenBuilder={(): void => {
                onOpenBuilder(editorState.mode === 'edit' ? editorState.agent : undefined);
              }}
              onOpenVersions={editorState.mode === 'edit' ? onOpenVersions : undefined}
              onDelete={editorState.mode === 'edit' ? onDelete : undefined}
            />
          </CustomAgentActionsProvider>
        </AttachmentHostContext>
      </div>
      {children}
    </section>
  );
}
