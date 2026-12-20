import type { ReactElement, ReactNode } from 'react';
import type {
  AgentConfigFileDocument,
  AgentId,
  AgentProfile,
  CreateAgentProfileRequest,
  DefaultCli,
  HarnessCommandReport,
  HarnessId,
  HarnessOverview,
  InvocationPreview,
  InvocationPreviewRequest,
  ModelCatalogOverridesFile,
  ProjectId,
  RunHarnessCommandRequest,
  UpdateAgentProfileRequest,
} from '@prometheon/contracts';
import { AgentProfileForm } from './AgentProfileForm';
import type { AgentNamedItem } from './AgentProfileForm';
import { joinClassNames } from './classNames';

export interface InsideAgentEditorProps {
  readonly agent?: AgentProfile | null | undefined;
  readonly projectId?: ProjectId | null | undefined;
  readonly harnesses: readonly HarnessOverview[];
  /** The CLI, model and effort a new agent starts from. */
  readonly defaultCli?: DefaultCli | null | undefined;
  /** Shown under a new agent's CLI select when it starts from another CLI than the chosen default. */
  readonly defaultCliNote?: string | undefined;
  readonly existingAgents: readonly AgentProfile[];
  readonly templateAgents?: readonly AgentProfile[] | undefined;
  readonly serverErrors?: Readonly<Record<string, string>> | undefined;
  readonly submitting?: boolean | undefined;
  readonly onSubmit: (
    payload: CreateAgentProfileRequest | UpdateAgentProfileRequest,
  ) => void | Promise<void>;
  readonly onCancel: () => void;
  readonly onTestAgent?: ((agent: AgentProfile) => void) | undefined;
  readonly onOpenVersions?: ((agent: AgentProfile) => void) | undefined;
  readonly onOpenBuilder?: (() => void) | undefined;
  readonly onDelete?: ((agent: AgentProfile) => void) | undefined;
  readonly resolveAvatarUrl?: ((agentId: AgentId, updatedAtUtcMs: number) => string) | undefined;
  readonly onUploadAvatar?: ((agentId: AgentId, file: File) => Promise<AgentProfile | null>) | undefined;
  readonly onDeleteAvatar?: ((agentId: AgentId) => Promise<boolean>) | undefined;
  readonly onExecuteHarnessCommand?:
    | ((
        harnessId: HarnessId,
        req: RunHarnessCommandRequest,
      ) => Promise<HarnessCommandReport>)
    | undefined;
  readonly onPreviewHarnessInvocation?:
    | ((
        harnessId: HarnessId,
        req: InvocationPreviewRequest,
      ) => Promise<InvocationPreview>)
    | undefined;
  readonly configDocument?: AgentConfigFileDocument | null | undefined;
  readonly catalog?: ModelCatalogOverridesFile | null | undefined;
  readonly librarySkills?: readonly AgentNamedItem[] | undefined;
  readonly mcpServers?: readonly AgentNamedItem[] | undefined;
  /** True while an enabled plugin declares the `brain_write` host grant. */
  readonly showBrainWriteGrant?: boolean | undefined;
  /** True while an enabled plugin declares the `knowledge_enabled` host grant. */
  readonly showKnowledgeGrant?: boolean | undefined;
  /** The agent's plugin section, built and passed in by the canvas (plugins it may turn on). */
  readonly pluginSection?: ReactNode;
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
}

export function InsideAgentEditor(
  props: InsideAgentEditorProps,
): ReactElement {
  const {
    agent,
    projectId,
    harnesses,
    defaultCli,
    defaultCliNote,
    existingAgents,
    templateAgents,
    serverErrors,
    submitting,
    onSubmit,
    onCancel,
    onTestAgent,
    onOpenVersions,
    onOpenBuilder,
    onDelete,
    resolveAvatarUrl,
    onUploadAvatar,
    onDeleteAvatar,
    onExecuteHarnessCommand,
    onPreviewHarnessInvocation,
    configDocument,
    catalog,
    librarySkills,
    mcpServers,
    showBrainWriteGrant,
    showKnowledgeGrant,
    pluginSection,
    className,
    testId,
  } = props;

  return (
    <div
      data-testid={testId ?? 'inside-agent-editor'}
      className={joinClassNames(
        'min-h-full w-full bg-background px-6 pt-4 pb-16 text-foreground',
        className,
      )}
    >
      <div className="mx-auto w-full max-w-3xl">
        <AgentProfileForm
          layout="page"
          initialAgent={agent}
          projectId={projectId}
          harnesses={harnesses}
          defaultCli={defaultCli}
          defaultCliNote={defaultCliNote}
          existingAgents={existingAgents}
          templateAgents={templateAgents}
          serverErrors={serverErrors}
          submitting={submitting}
          onSubmit={onSubmit}
          onCancel={onCancel}
          onTestAgent={onTestAgent}
          onOpenVersions={onOpenVersions}
          onOpenBuilder={onOpenBuilder}
          onDelete={onDelete}
          resolveAvatarUrl={resolveAvatarUrl}
          onUploadAvatar={onUploadAvatar}
          onDeleteAvatar={onDeleteAvatar}
          onExecuteHarnessCommand={onExecuteHarnessCommand}
          onPreviewHarnessInvocation={onPreviewHarnessInvocation}
          configDocument={configDocument}
          catalog={catalog}
          librarySkills={librarySkills}
          mcpServers={mcpServers}
          showBrainWriteGrant={showBrainWriteGrant}
          showKnowledgeGrant={showKnowledgeGrant}
        />
        {pluginSection}
      </div>
    </div>
  );
}
