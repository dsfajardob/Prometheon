import { useCallback, useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import type {
  BrowseDirectoryResponse, CheckDirectoryResponse, CopyExampleResponse,
} from '@prometheon/contracts';
import { createExamplesApiClient, useAgentRosterStore, useNavigationStore, useProjectStore } from '@prometheon/domain';
import type { ExamplesApiClient, Spec002ApiClient } from '@prometheon/domain';
import type { CreateFolderOptions } from '@prometheon/ui';
import { leaveNewSessionDraft } from '../session/newSession/newSessionDraft';
import { rememberSessionStart } from '../session/newSession/newSessionMemory';
import { TryExampleDialog } from './TryExampleDialog';
import { useTryExampleHost } from './tryExampleRequest';

export interface TryExampleHostProps {
  readonly apiBaseUrl: string;
  /** Tests hand in a fake; the app builds the client from `apiBaseUrl`. */
  readonly examplesClient?: ExamplesApiClient | undefined;
  readonly spec002Client: Spec002ApiClient;
  readonly onBrowseDirectory?: ((path?: string, includeHidden?: boolean) => Promise<BrowseDirectoryResponse>) | undefined;
  readonly onCheckDirectory?: ((path: string) => Promise<CheckDirectoryResponse>) | undefined;
  readonly onCreateDirectory?:
    | ((parentPath: string, name: string, options?: CreateFolderOptions) => Promise<BrowseDirectoryResponse>)
    | undefined;
  /** Opens the New session form, which reads the project, flow and brief left for it here. */
  readonly onOpenNewSession: () => void;
}

/**
 * Answers `openTryExample()`. After a copy the new project is the active one and the New session
 * form opens with the example's flow and brief, through what the form already reads: the
 * waiting brief, the flow last used in that project, and the active project as its default.
 */
export function TryExampleHost(props: TryExampleHostProps): ReactElement | null {
  const { apiBaseUrl, examplesClient, spec002Client, onBrowseDirectory, onCheckDirectory, onCreateDirectory, onOpenNewSession } = props;
  const [open, setOpen] = useState<boolean>(false);
  const show = useCallback((): void => { setOpen(true); }, []);
  useTryExampleHost(show);
  const harnesses = useAgentRosterStore((s) => s.harnesses);
  const client = useMemo(() => examplesClient ?? createExamplesApiClient(apiBaseUrl), [apiBaseUrl, examplesClient]);

  const openCreated = useCallback(async (result: CopyExampleResponse): Promise<void> => {
    setOpen(false);
    const project = result.project;
    if (project == null) return;
    leaveNewSessionDraft(result.brief);
    rememberSessionStart(project.id, result.flow_id);
    await useProjectStore.getState().loadProjects(spec002Client);
    useNavigationStore.getState().setActivePage('projects');
    void useProjectStore.getState().selectProject(spec002Client, project.id);
    onOpenNewSession();
  }, [onOpenNewSession, spec002Client]);

  if (!open) return null;
  return (
    <TryExampleDialog
      client={client}
      harnesses={harnesses}
      onBrowseDirectory={onBrowseDirectory}
      onCheckDirectory={onCheckDirectory}
      onCreateDirectory={onCreateDirectory}
      onCreated={(result): void => { void openCreated(result); }}
      onClose={(): void => { setOpen(false); }}
    />
  );
}
