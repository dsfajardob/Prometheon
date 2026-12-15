import type { ReactElement } from 'react';
import type {
  AgentConfigFileDocument,
  AgentId,
  AgentProfile,
  CreateAgentProfileRequest,
  DetectedProvider,
  ExecuteHarnessCommandRequest,
  ExecuteHarnessCommandResponse,
  HarnessClassDescriptor,
  ProjectId,
  UpdateAgentProfileRequest,
} from '@prometheon/contracts';
import { AgentProfileForm } from './AgentProfileForm';
import type {
  AgentNamedItem,
  AgentVersionSnapshot,
} from './AgentProfileForm';
import { joinClassNames } from './classNames';

export interface InsideAgentEditorProps {
  readonly agent?: AgentProfile | null | undefined;
  readonly projectId?: ProjectId | null | undefined;
  readonly providers: readonly DetectedProvider[];
  readonly existingAgents: readonly AgentProfile[];
  readonly templateAgents?: readonly AgentProfile[] | undefined;
  readonly serverErrors?: Readonly<Record<string, string>> | undefined;
  readonly submitting?: boolean | undefined;
  readonly onSubmit: (
    payload: CreateAgentProfileRequest | UpdateAgentProfileRequest,
  ) => void | Promise<void>;
  readonly onCancel: () => void;
  readonly onDelete?: ((agent: AgentProfile) => void) | undefined;
  readonly onExecuteHarnessCommand?:
    | ((
        agentId: AgentId,
        req: ExecuteHarnessCommandRequest,
      ) => Promise<ExecuteHarnessCommandResponse>)
    | undefined;
  readonly configDocument?: AgentConfigFileDocument | null | undefined;
  readonly harnessDescriptors?: readonly HarnessClassDescriptor[] | undefined;
  readonly availableFallbackModels?: readonly string[] | undefined;
  readonly librarySkills?: readonly AgentNamedItem[] | undefined;
  readonly mcpServers?: readonly AgentNamedItem[] | undefined;
  readonly versions?: readonly AgentVersionSnapshot[] | undefined;
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
}

export function InsideAgentEditor(
  props: InsideAgentEditorProps,
): ReactElement {
  const {
    agent,
    projectId,
    providers,
    existingAgents,
    templateAgents,
    serverErrors,
    submitting,
    onSubmit,
    onCancel,
    onDelete,
    onExecuteHarnessCommand,
    configDocument,
    harnessDescriptors,
    availableFallbackModels,
    librarySkills,
    mcpServers,
    versions,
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
          providers={providers}
          existingAgents={existingAgents}
          templateAgents={templateAgents}
          serverErrors={serverErrors}
          submitting={submitting}
          onSubmit={onSubmit}
          onCancel={onCancel}
          onDelete={onDelete}
          onExecuteHarnessCommand={onExecuteHarnessCommand}
          configDocument={configDocument}
          harnessDescriptors={harnessDescriptors}
          availableFallbackModels={availableFallbackModels}
          librarySkills={librarySkills}
          mcpServers={mcpServers}
          versions={versions}
        />
      </div>
    </div>
  );
}
