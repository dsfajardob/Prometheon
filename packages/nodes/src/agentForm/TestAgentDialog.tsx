import { useId, useState } from 'react';
import type { FormEvent, ReactElement } from 'react';
import type { AgentProfile, BrowseDirectoryResponse, CheckDirectoryResponse, StartTrialRunRequest } from '@prometheon/contracts';
import {
  Button, Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle,
  ErrorBanner, Field, FieldErrorText, FieldGroup, FieldLabel, FolderPickerModal, Select, SelectGroup, SelectItem, Textarea, useI18n,
} from '@prometheon/ui';

export interface TestAgentWorkspaceOption { readonly path: string; readonly label: string }

export interface TestAgentDialogProps {
  readonly open: boolean;
  readonly agent: AgentProfile | null;
  readonly defaultWorkspaceRoot?: string | null | undefined;
  readonly workspaceOptions?: readonly TestAgentWorkspaceOption[] | undefined;
  readonly submitting?: boolean | undefined;
  readonly errorMessage?: string | null | undefined;
  readonly fieldErrors?: Readonly<Record<string, string>> | undefined;
  readonly onSubmit: (req: StartTrialRunRequest) => void | Promise<void>;
  readonly onClose: () => void;
  readonly onBrowseDirectory?: ((path?: string, includeHidden?: boolean) => Promise<BrowseDirectoryResponse>) | undefined;
  readonly onCheckDirectory?: ((path: string) => Promise<CheckDirectoryResponse>) | undefined;
  readonly onCreateDirectory?: ((parentPath: string, name: string) => Promise<BrowseDirectoryResponse>) | undefined;
}

export function TestAgentDialog(props: TestAgentDialogProps): ReactElement | null {
  const {
    open, agent, defaultWorkspaceRoot, workspaceOptions = [], submitting = false,
    errorMessage, fieldErrors, onSubmit, onClose, onBrowseDirectory, onCheckDirectory, onCreateDirectory,
  } = props;
  const { t: tr } = useI18n();
  const baseId = useId();
  const dialogKey = open && agent !== null ? `${agent.id}:${defaultWorkspaceRoot ?? ''}` : 'closed';
  const [lastDialogKey, setLastDialogKey] = useState<string>(dialogKey);
  const [workspaceRoot, setWorkspaceRoot] = useState<string>(() => defaultWorkspaceRoot?.trim() ?? '');
  const [brief, setBrief] = useState<string>('');
  const [localErrors, setLocalErrors] = useState<Record<string, string>>({});
  const [isFolderPickerOpen, setIsFolderPickerOpen] = useState<boolean>(false);

  if (lastDialogKey !== dialogKey) {
    setLastDialogKey(dialogKey);
    setWorkspaceRoot(defaultWorkspaceRoot?.trim() ?? '');
    setBrief('');
    setLocalErrors({});
    setIsFolderPickerOpen(false);
  }
  if (!open || agent === null) return null;

  const merged: Record<string, string> = { ...(fieldErrors ?? {}), ...localErrors };
  const workspaceError = merged['workspace_root']?.trim() || undefined;
  const briefError = merged['brief']?.trim() || undefined;
  const bannerMessages: string[] = [];
  for (const [k, msg] of Object.entries(fieldErrors ?? {})) {
    const t = msg.trim();
    if (k !== 'workspace_root' && k !== 'brief' && t.length > 0 && !bannerMessages.includes(t)) bannerMessages.push(t);
  }
  const trimmedBanner = errorMessage?.trim() ?? '';
  if (trimmedBanner.length > 0 && trimmedBanner !== workspaceError && trimmedBanner !== briefError && !bannerMessages.includes(trimmedBanner)) {
    bannerMessages.unshift(trimmedBanner);
  }

  const seen = new Set<string>();
  const resolvedOptions: TestAgentWorkspaceOption[] = [];
  for (const opt of workspaceOptions) {
    const t = opt.path.trim();
    if (t.length > 0 && !seen.has(t)) { seen.add(t); resolvedOptions.push({ path: t, label: opt.label }); }
  }
  const currentWorkspace = workspaceRoot.trim();
  if (currentWorkspace.length > 0 && !seen.has(currentWorkspace)) resolvedOptions.unshift({ path: currentWorkspace, label: currentWorkspace });

  const clearField = (f: string): void => setLocalErrors((p) => { if (!(f in p)) return p; const c = { ...p }; delete c[f]; return c; });

  function handleSubmit(event: FormEvent<HTMLFormElement>): void {
    event.preventDefault();
    if (submitting) return;
    const next: Record<string, string> = {};
    if (currentWorkspace.length === 0) next['workspace_root'] = tr('agentDialogs.test.needWorkspace');
    if (brief.trim().length === 0) next['brief'] = tr('agentDialogs.test.needBrief');
    if (Object.keys(next).length > 0) { setLocalErrors(next); return; }
    setLocalErrors({});
    void onSubmit({ workspace_root: currentWorkspace, brief: brief.trim() });
  }

  return (
    <>
      <Dialog open={open} onOpenChange={(next): void => { if (!next && !submitting && !isFolderPickerOpen) onClose(); }}>
        <DialogContent testId="test-agent-dialog">
          <DialogHeader>
            <DialogTitle>{tr('agentDialogs.test.title', { name: agent.name })}</DialogTitle>
            <DialogDescription>{tr('agentDialogs.test.description')}</DialogDescription>
          </DialogHeader>
          <form onSubmit={handleSubmit} noValidate>
            <div className="flex flex-col gap-4 px-5 py-4">
              {bannerMessages.length > 0 ? <ErrorBanner title={tr('agentDialogs.test.startFailed')} messages={bannerMessages} testId="test-agent-error-banner" /> : null}
              <FieldGroup>
                <Field invalid={workspaceError !== undefined}>
                  <FieldLabel htmlFor={`${baseId}-workspace`} required={true}>{tr('agentDialogs.test.workspace')}</FieldLabel>
                  <div className="flex items-center gap-2">
                    <Select
                      id={`${baseId}-workspace`} value={currentWorkspace} disabled={submitting} ariaInvalid={workspaceError !== undefined}
                      testId="test-agent-workspace-select" className="min-w-0 flex-1"
                      onValueChange={(next): void => { setWorkspaceRoot(next); clearField('workspace_root'); }}
                    >
                      <SelectGroup>
                        <SelectItem value="">{tr('agentDialogs.test.pickWorkspace')}</SelectItem>
                        {resolvedOptions.map((opt) => <SelectItem key={opt.path} value={opt.path}>{opt.label}</SelectItem>)}
                      </SelectGroup>
                    </Select>
                    {onBrowseDirectory !== undefined ? (
                      <Button type="button" variant="secondary" size="sm" disabled={submitting} testId="test-agent-browse-folder" onClick={(): void => { setIsFolderPickerOpen(true); }}>{tr('agentDialogs.test.browse')}</Button>
                    ) : null}
                  </div>
                  {currentWorkspace.length > 0 ? <p data-testid="test-agent-workspace-path" className="truncate font-mono text-[11px] text-muted-foreground">{currentWorkspace}</p> : null}
                  <FieldErrorText message={workspaceError} testId="test-agent-workspace-error" />
                </Field>
                <Field invalid={briefError !== undefined}>
                  <FieldLabel htmlFor={`${baseId}-brief`} required={true}>{tr('agentDialogs.test.brief')}</FieldLabel>
                  <Textarea
                    id={`${baseId}-brief`} rows={4} required={true} disabled={submitting} value={brief} ariaInvalid={briefError !== undefined}
                    placeholder={tr('agentDialogs.test.briefPlaceholder')} testId="test-agent-brief-input"
                    onChange={(e): void => { setBrief(e.currentTarget.value); clearField('brief'); }}
                  />
                  <FieldErrorText message={briefError} testId="test-agent-brief-error" />
                </Field>
              </FieldGroup>
            </div>
            <DialogFooter>
              <Button type="button" variant="ghost" size="sm" disabled={submitting} testId="test-agent-cancel" onClick={onClose}>{tr('ui.common.cancel')}</Button>
              <Button type="submit" variant="primary" size="sm" disabled={submitting || currentWorkspace.length === 0} testId="test-agent-submit">{tr(submitting ? 'agentDialogs.test.starting' : 'agentDialogs.test.run')}</Button>
            </DialogFooter>
          </form>
        </DialogContent>
      </Dialog>
      {onBrowseDirectory !== undefined ? (
        <FolderPickerModal
          isOpen={isFolderPickerOpen} title={tr('agentDialogs.test.pickFolder')} initialPath={currentWorkspace || undefined} requireWritable={true}
          onBrowse={onBrowseDirectory} onCheckFolder={onCheckDirectory} onCreateFolder={onCreateDirectory}
          onSelect={(p): void => { setWorkspaceRoot(p); clearField('workspace_root'); setIsFolderPickerOpen(false); }}
          onClose={(): void => { setIsFolderPickerOpen(false); }}
        />
      ) : null}
    </>
  );
}
