import { useState } from 'react';
import type { FormEvent, ReactElement } from 'react';
import type { AgentProfile, ProjectId } from '@prometheon/contracts';
import type { CustomAgentsApiClient, Spec003ApiClient } from '@prometheon/domain';
import {
  Button,
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
  ErrorBanner,
  FolderPickerModal,
  Input,
  useI18n,
} from '@prometheon/ui';
import { extractSubmissionError } from '../shared';
import { upsertAgentInRosterStore } from './agentsTabHelpers';

export interface AgentImportCustomPyDialogProps {
  readonly open: boolean;
  readonly projectId: ProjectId | null;
  readonly defaultWorkspaceRoot: string | null;
  readonly customAgentsClient: CustomAgentsApiClient;
  readonly spec003Client: Spec003ApiClient;
  readonly onImported: (profile: AgentProfile) => void;
  readonly onClose: () => void;
}

export function AgentImportCustomPyDialog(props: AgentImportCustomPyDialogProps): ReactElement | null {
  const { open, projectId, defaultWorkspaceRoot, customAgentsClient, spec003Client, onImported, onClose } = props;
  const { t } = useI18n();
  const [customPyPath, setCustomPyPath] = useState<string>('');
  const [customPyError, setCustomPyError] = useState<string | null>(null);
  const [importingCustomPy, setImportingCustomPy] = useState<boolean>(false);
  const [isFolderOpen, setIsFolderOpen] = useState<boolean>(false);

  if (!open) {
    return null;
  }

  const handleClose = (): void => {
    if (importingCustomPy) return;
    setCustomPyPath('');
    setCustomPyError(null);
    setIsFolderOpen(false);
    onClose();
  };

  const handleSubmit = async (event: FormEvent<HTMLFormElement>): Promise<void> => {
    event.preventDefault();
    const trimmed = customPyPath.trim();
    if (trimmed.length === 0 || importingCustomPy) return;
    setImportingCustomPy(true);
    setCustomPyError(null);
    try {
      const imported = await customAgentsClient.importCustomAgent({
        source_path: trimmed,
        project_id: projectId,
      });
      upsertAgentInRosterStore(imported);
      setCustomPyPath('');
      setIsFolderOpen(false);
      onImported(imported);
    } catch (err: unknown) {
      setCustomPyError(extractSubmissionError(err).errorMessage);
    } finally {
      setImportingCustomPy(false);
    }
  };

  return (
    <Dialog open onOpenChange={(next): void => { if (!next) handleClose(); }}>
      <DialogContent testId="agent-import-custom-py-modal" className="max-w-lg">
        <DialogHeader>
          <DialogTitle>{t('agentsPage.importPython')}</DialogTitle>
          <DialogDescription>
            {t('agentDialogs.py.description')}
          </DialogDescription>
        </DialogHeader>
        <form onSubmit={(e): void => { void handleSubmit(e); }} className="space-y-3 px-5 py-4">
          <div className="flex items-center gap-2">
            <Input
              testId="agents-import-custom-py-input"
              ariaLabel={t('agentDialogs.py.pathLabel')}
              placeholder="/path/to/my_agent.py"
              disabled={importingCustomPy}
              value={customPyPath}
              onChange={(e): void => {
                setCustomPyPath(e.currentTarget.value);
                if (customPyError !== null) setCustomPyError(null);
              }}
            />
            <Button type="button" variant="secondary" size="md" disabled={importingCustomPy} onClick={(): void => { setIsFolderOpen(true); }}>
              {t('agentDialogs.py.browse')}
            </Button>
          </div>
          {customPyError !== null ? <ErrorBanner messages={[customPyError]} /> : null}
          <DialogFooter>
            <Button type="button" variant="ghost" size="sm" disabled={importingCustomPy} onClick={handleClose}>{t('ui.common.cancel')}</Button>
            <Button type="submit" variant="primary" size="sm" disabled={importingCustomPy || customPyPath.trim().length === 0} testId="agents-import-custom-py-submit">
              {t(importingCustomPy ? 'agentDialogs.importing' : 'agentDialogs.py.submit')}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
      <FolderPickerModal
        isOpen={isFolderOpen}
        title={t('agentDialogs.py.pickFolder')}
        initialPath={defaultWorkspaceRoot ?? undefined}
        onBrowse={(path, includeHidden) => spec003Client.browseDirectory(path, includeHidden)}
        onSelect={(selectedPath): void => {
          setCustomPyPath(`${selectedPath.replace(/\/+$/, '')}/agent.py`);
          setIsFolderOpen(false);
        }}
        onClose={(): void => { setIsFolderOpen(false); }}
      />
    </Dialog>
  );
}
