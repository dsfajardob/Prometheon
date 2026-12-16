import type { ReactElement } from 'react';
import type {
  AgentConfigFileDocument,
  AgentId,
  AgentProfile,
  CreateAgentProfileRequest,
  HarnessCommandReport,
  HarnessId,
  HarnessOverview,
  InvocationPreview,
  InvocationPreviewRequest,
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
  readonly availableFallbackModels?: readonly string[] | undefined;
  readonly librarySkills?: readonly AgentNamedItem[] | undefined;
  readonly mcpServers?: readonly AgentNamedItem[] | undefined;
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
    availableFallbackModels,
    librarySkills,
    mcpServers,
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
          availableFallbackModels={availableFallbackModels}
          librarySkills={librarySkills}
          mcpServers={mcpServers}
        />
      </div>
    </div>
  );
}
