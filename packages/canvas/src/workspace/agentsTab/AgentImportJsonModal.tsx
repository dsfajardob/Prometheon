import { useEffect, useState } from 'react';
import type { ChangeEvent, FormEvent, ReactElement } from 'react';
import type { AgentProfile, CreateAgentProfileRequest, PluginListEntry } from '@prometheon/contracts';
import { parseAndValidateAgentConfigJson } from '@prometheon/domain';
import type { HarnessConfigApiClient } from '@prometheon/domain';
import { Button, ErrorBanner, Icon, part, useI18n } from '@prometheon/ui';
import {
  collectRosterErrorMessages,
  collectStoreAgentErrors,
  readUploadedJsonFile,
  upsertAgentInRosterStore,
} from './agentsTabHelpers';

export interface AgentImportJsonModalProps {
  readonly open: boolean;
  readonly installedPlugins: readonly PluginListEntry[];
  readonly harnessClient?: HarnessConfigApiClient | undefined;
  readonly onCreateAgent: (
    req: CreateAgentProfileRequest,
  ) => Promise<AgentProfile | null | void> | void;
  readonly onImported: (profile: AgentProfile) => void;
  readonly onClose: () => void;
}

export function AgentImportJsonModal(props: AgentImportJsonModalProps): ReactElement | null {
  const { open, installedPlugins, harnessClient, onCreateAgent, onImported, onClose } = props;
  const { t } = useI18n();
  const [importJsonText, setImportJsonText] = useState<string>('');
  const [importFileName, setImportFileName] = useState<string | null>(null);
  const [importErrors, setImportErrors] = useState<readonly string[]>([]);
  const [isImporting, setIsImporting] = useState<boolean>(false);

  const handleClose = (): void => {
    if (isImporting) {
      return;
    }
    setImportJsonText('');
    setImportFileName(null);
    setImportErrors([]);
    onClose();
  };

  useEffect(() => {
    if (!open) {
      return undefined;
    }
    const handleKeyDown = (event: KeyboardEvent): void => {
      if (event.key === 'Escape' && !isImporting) {
        event.preventDefault();
        setImportJsonText('');
        setImportFileName(null);
        setImportErrors([]);
        onClose();
      }
    };
    window.addEventListener('keydown', handleKeyDown);
    return (): void => {
      window.removeEventListener('keydown', handleKeyDown);
    };
  }, [open, isImporting, onClose]);

  if (!open) {
    return null;
  }

  const handleImportFileChange = async (
    event: ChangeEvent<HTMLInputElement>,
  ): Promise<void> => {
    const file = event.currentTarget.files?.[0];
    event.currentTarget.value = '';
    if (file === undefined) {
      return;
    }
    try {
      const contents = await readUploadedJsonFile(file);
      setImportJsonText(contents);
      setImportFileName(file.name);
      setImportErrors([]);
    } catch (err: unknown) {
      setImportErrors(collectRosterErrorMessages(err));
    }
  };

  const handleImportSubmit = async (
    event: FormEvent<HTMLFormElement>,
  ): Promise<void> => {
    event.preventDefault();
    const parsed = parseAndValidateAgentConfigJson(importJsonText, Date.now(), installedPlugins);
    if (!parsed.ok) {
      setImportErrors(parsed.errors);
      return;
    }

    setImportErrors([]);
    setIsImporting(true);
    try {
      let resolvedProfile: AgentProfile;
      if (harnessClient?.importAgentConfig !== undefined) {
        resolvedProfile = await harnessClient.importAgentConfig(parsed.config);
        upsertAgentInRosterStore(resolvedProfile);
      } else {
        const createPayload: CreateAgentProfileRequest = {
          project_id: null,
          name: parsed.profile.name,
          role: parsed.profile.role,
          avatar_cas_hash: parsed.profile.avatar_cas_hash ?? null,
          runtime: parsed.profile.runtime,
          output_contract: parsed.profile.output_contract,
          budgets: parsed.profile.budgets,
          ui_meta: parsed.profile.ui_meta ?? null,
        };
        const created = await onCreateAgent(createPayload);
        if (created !== undefined && created !== null) {
          resolvedProfile = created;
          upsertAgentInRosterStore(resolvedProfile);
        } else if (created === null) {
          const storeErrors = collectStoreAgentErrors();
          if (storeErrors.length > 0) {
            setImportErrors(storeErrors);
            return;
          }
          resolvedProfile = parsed.profile;
          upsertAgentInRosterStore(resolvedProfile);
        } else {
          resolvedProfile = parsed.profile;
          upsertAgentInRosterStore(resolvedProfile);
        }
      }

      setImportJsonText('');
      setImportFileName(null);
      onImported(resolvedProfile);
    } catch (err: unknown) {
      setImportErrors(collectRosterErrorMessages(err));
    } finally {
      setIsImporting(false);
    }
  };

  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-scrim p-4 backdrop-blur-xs"
      onClick={(event): void => {
        if (event.target === event.currentTarget) {
          handleClose();
        }
      }}
    >
      <div
        {...part('dialog', { state: 'open' })}
        role="dialog"
        aria-modal="true"
        aria-labelledby="agent-import-modal-title"
        data-testid="agent-import-json-modal"
        className="w-full max-w-2xl rounded-xl border border-border bg-popover p-5 text-popover-foreground shadow-pop"
      >
        <div className="mb-2 flex items-center justify-between gap-2">
          <div className="flex items-center gap-2">
            <h3
              id="agent-import-modal-title"
              className="text-sm font-semibold text-popover-foreground"
            >
              {t('agentDialogs.import.title')}
            </h3>
          </div>
          <button
            {...part('button', { variant: 'ghost', size: 'icon-sm' })}
            type="button"
            aria-label={t('agentDialogs.import.close')}
            data-testid="agent-import-close"
            disabled={isImporting}
            onClick={handleClose}
            className="rounded-md p-1 text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground disabled:opacity-50"
          >
            <Icon name="x" className="h-4 w-4" aria-hidden="true" />
          </button>
        </div>

        <p className="mb-4 text-xs leading-relaxed text-muted-foreground">
          {t('agentDialogs.import.description')}
        </p>

        <form
          onSubmit={(event): void => {
            void handleImportSubmit(event);
          }}
          className="space-y-3"
        >
          <div className="flex flex-wrap items-center gap-3">
            <label
              htmlFor="agent-import-file-input"
              className="inline-flex cursor-pointer items-center gap-2 text-xs font-medium text-foreground hover:text-primary"
            >
              <Icon name="upload"
                className="h-3.5 w-3.5 text-muted-foreground"
                aria-hidden="true"
              />
              <span>{t('agentDialogs.import.choose')}</span>
            </label>
            <input
              {...part('field')}
              id="agent-import-file-input"
              data-testid="agent-import-file-input"
              type="file"
              accept=".json,application/json"
              disabled={isImporting}
              onChange={(event): void => {
                void handleImportFileChange(event);
              }}
              className="max-w-xs text-xs text-muted-foreground file:mr-2.5 file:cursor-pointer file:rounded-md file:border-0 file:bg-secondary file:px-2.5 file:py-1 file:text-xs file:font-medium file:text-secondary-foreground hover:file:bg-accent"
            />
            {importFileName !== null ? (
              <span
                title={importFileName}
                className="truncate font-mono text-2xs text-muted-foreground"
              >
                {importFileName}
              </span>
            ) : null}
          </div>

          <div className="space-y-1.5">
            <label
              htmlFor="agent-import-json-textarea"
              className="block text-xs font-medium text-foreground"
            >
              {t('agentDialogs.import.label')}
            </label>
            <textarea
              {...part('field')}
              id="agent-import-json-textarea"
              name="agent-import-json"
              data-testid="agent-import-json-textarea"
              rows={10}
              disabled={isImporting}
              value={importJsonText}
              onChange={(event): void => {
                setImportJsonText(event.currentTarget.value);
                if (importErrors.length > 0) {
                  setImportErrors([]);
                }
              }}
              placeholder={
                '{\n  "schema_version": 1,\n  "agent_id": "agt_custom",\n  "name": "Custom Agent",\n  "provider": "<harness_id>"\n}'
              }
              className="w-full rounded-md border border-input bg-field p-3 font-mono text-xs leading-relaxed text-foreground placeholder:text-muted-foreground transition-colors hover:border-border-strong focus:border-ring focus:outline-none focus:ring-2 focus:ring-ring/25"
            />
          </div>

          <ErrorBanner
            title={t('agentDialogs.import.invalid')}
            messages={importErrors}
            onDismiss={(): void => {
              setImportErrors([]);
            }}
            testId="agent-import-error-banner"
          />

          <div className="flex items-center justify-end gap-2 pt-2">
            <Button
              type="button"
              variant="ghost"
              size="sm"
              disabled={isImporting}
              onClick={handleClose}
              testId="agent-import-cancel"
            >
              {t('ui.common.cancel')}
            </Button>
            <Button
              type="submit"
              variant="primary"
              size="sm"
              disabled={isImporting}
              testId="agent-import-submit"
            >
              {t(isImporting ? 'agentDialogs.importing' : 'agentDialogs.import.submit')}
            </Button>
          </div>
        </form>
      </div>
    </div>
  );
}
