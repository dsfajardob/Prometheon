import { useMemo, useState } from 'react';
import type { ChangeEvent, FormEvent, ReactElement } from 'react';
import type {
  BrowseDirectoryResponse, CheckDirectoryResponse, FolderAccessMode, FolderPreflightReport, GitInitPreview,
  LinkedFolder, LinkedFolderInput, Project, ProjectId, UpdateProjectRequest,
} from '@prometheon/contracts';
import type { CreateLinkedFolderRequest, Spec002ApiClient } from '@prometheon/domain';
import {
  ActionMenu, Badge, Button, Command, CommandEmpty, CommandInput, CommandItem, CommandList,
  Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle,
  DropdownMenuItem, ErrorBanner, FieldErrorText, FolderPickerModal, NativeSelect, PageContainer,
  Panel, Popover, PopoverContent, PopoverTrigger, SectionHeading,
} from '@prometheon/ui';
import type { NativeSelectOption } from '@prometheon/ui';
import {
  CheckCircle2, ChevronDown, Folder, FolderPlus, GitBranch, HardDrive, Lock, Pencil, Plus, Save, ShieldCheck, Terminal, Trash2, Unlock, X,
} from 'lucide-react';
import { FolderPreflightPanel } from './FolderPreflightPanel';
import { GitInitConfirmModal } from './GitInitConfirmModal';
import {
  buildInputClassName, extractSubmissionError, getFolderAccessMeta, getFolderLinkStatusMeta, getPrimaryFolder,
  linkedFolderToInput, mergeFieldErrors, normalizeIgnoredCopyPath, parseFolderAccessMode, resolveOutputSinkPreview, validateIgnoredCopyPath,
} from './shared';

export interface FoldersTabProps {
  readonly project: Project;
  readonly saving?: boolean | undefined;
  readonly errorMessage?: string | null | undefined;
  readonly fieldErrors?: Readonly<Record<string, string>> | undefined;
  readonly onUpdateFolders: (
    req: UpdateProjectRequest,
  ) => Promise<Project | null | void>;
  readonly onClearErrors?: (() => void) | undefined;
  readonly onBrowseDirectory?:
    | ((
        path?: string,
        includeHidden?: boolean,
      ) => Promise<BrowseDirectoryResponse>)
    | undefined;
  readonly onCheckDirectory?:
    | ((path: string) => Promise<CheckDirectoryResponse>)
    | undefined;
  readonly onCreateDirectory?:
    | ((parentPath: string, name: string) => Promise<BrowseDirectoryResponse>)
    | undefined;
  readonly apiClient?: Spec002ApiClient | undefined;
}

interface FolderDraft {
  readonly editingId: string | null; readonly isPrimary: boolean; readonly path: string; readonly label: string;
  readonly access: FolderAccessMode; readonly description: string; readonly defaultTargetBranch: string;
  readonly checkCommand: string; readonly hooksEnabled: boolean; readonly allowSubmoduleCommits: boolean;
  readonly ignoredFilesToCopy: readonly string[]; readonly initGit: boolean;
}
function makeEmptyDraft(f?: LinkedFolder): FolderDraft {
  return f === undefined
    ? { editingId: null, isPrimary: false, path: '', label: '', access: 'ReadOnly', description: '', defaultTargetBranch: '', checkCommand: '', hooksEnabled: false, allowSubmoduleCommits: false, ignoredFilesToCopy: [], initGit: false }
    : { editingId: f.id, isPrimary: f.is_primary_output, path: f.path, label: f.label, access: f.access, description: f.description, defaultTargetBranch: f.default_target_branch ?? '', checkCommand: f.check_command ?? '', hooksEnabled: f.hooks_enabled ?? false, allowSubmoduleCommits: f.allow_submodule_commits ?? false, ignoredFilesToCopy: f.ignored_files_to_copy ?? [], initGit: false };
}

const FOLDER_ACCESS_OPTIONS: readonly NativeSelectOption[] = [
  { value: 'ReadOnly', label: 'ReadOnly' },
  { value: 'ReadWrite', label: 'ReadWrite' },
];

function findLinkedFolderFieldError(
  errors: Readonly<Record<string, string>>,
  suffix: string,
): string | undefined {
  const exact = errors[suffix];
  if (exact !== undefined) {
    return exact;
  }
  const directPrefixed = errors[`linked_folders.${suffix}`];
  if (directPrefixed !== undefined) {
    return directPrefixed;
  }
  for (const [key, value] of Object.entries(errors)) {
    if (key.startsWith('linked_folders[') && key.endsWith(`].${suffix}`)) {
      return value;
    }
  }
  return undefined;
}

function findLinkedFolderGeneralError(
  errors: Readonly<Record<string, string>>,
): string | undefined {
  const direct = errors['linked_folders'];
  if (direct !== undefined) {
    return direct;
  }
  for (const [key, value] of Object.entries(errors)) {
    if (key.startsWith('linked_folders[') && key.endsWith(']')) {
      return value;
    }
  }
  return undefined;
}

export function FoldersTab(props: FoldersTabProps): ReactElement {
  const {
    project,
    saving = false,
    errorMessage,
    fieldErrors,
    onUpdateFolders,
    onClearErrors,
    onBrowseDirectory,
    onCheckDirectory,
    onCreateDirectory,
    apiClient,
  } = props;

  const subdirSourceKey = `${project.id}\u0000${project.asset_output_subdir}`;
  const [subdirOverride, setSubdirOverride] = useState<{
    readonly sourceKey: string;
    readonly value: string;
  } | null>(null);
  const [savingSubdir, setSavingSubdir] = useState<boolean>(false);
  const [subdirSavedProjectId, setSubdirSavedProjectId] =
    useState<ProjectId | null>(null);

  const subdirDraft =
    subdirOverride !== null && subdirOverride.sourceKey === subdirSourceKey
      ? subdirOverride.value
      : project.asset_output_subdir;
  const subdirSavedFeedback = subdirSavedProjectId === project.id;

  const [foldersOverride, setFoldersOverride] = useState<{ readonly propFolders: readonly LinkedFolder[]; readonly folders: readonly LinkedFolder[] } | null>(null);
  const displayedFolders = foldersOverride !== null && foldersOverride.propFolders === project.linked_folders ? foldersOverride.folders : project.linked_folders;

  const [newPath, setNewPath] = useState<string>('');
  const [newLabel, setNewLabel] = useState<string>('');
  const [newAccess, setNewAccess] = useState<FolderAccessMode>('ReadOnly');
  const [newDescription, setNewDescription] = useState<string>('');
  const [addingFolder, setAddingFolder] = useState<boolean>(false);
  const [removingFolderId, setRemovingFolderId] = useState<string | null>(null);
  const [pickerTarget, setPickerTarget] = useState<'inline' | 'dialog' | null>(null);

  const [dialogOpen, setDialogOpen] = useState<boolean>(false);
  const [dialogDraft, setDialogDraft] = useState<FolderDraft>(() => makeEmptyDraft());
  const [dialogSaving, setDialogSaving] = useState<boolean>(false);
  const [ignoredDraft, setIgnoredDraft] = useState<string>('');
  const [ignoredError, setIgnoredError] = useState<string | null>(null);
  const [branchMenuOpen, setBranchMenuOpen] = useState<boolean>(false);
  const [branchesByFolderId, setBranchesByFolderId] = useState<Readonly<Record<string, readonly string[]>>>({});
  const [loadingBranches, setLoadingBranches] = useState<boolean>(false);
  const [pendingGitInit, setPendingGitInit] = useState<{ readonly req: CreateLinkedFolderRequest; readonly preview: GitInitPreview } | null>(null);

  const [gitInitFolder, setGitInitFolder] = useState<LinkedFolder | null>(null);
  const [openPreflightId, setOpenPreflightId] = useState<string | null>(null);
  const [preflightByFolderId, setPreflightByFolderId] = useState<Readonly<Record<string, FolderPreflightReport>>>({});
  const [preflightLoadingId, setPreflightLoadingId] = useState<string | null>(null);
  const [preflightError, setPreflightError] = useState<string | null>(null);

  const [localErrorMessage, setLocalErrorMessage] = useState<string | null>(
    null,
  );
  const [localFieldErrors, setLocalFieldErrors] = useState<
    Record<string, string>
  >({});

  const primaryFolder = useMemo(
    () => getPrimaryFolder({ ...project, linked_folders: [...displayedFolders] }),
    [project, displayedFolders],
  );

  const primaryAccess = primaryFolder?.access ?? 'ReadWrite';
  const primaryAccessMeta = getFolderAccessMeta(primaryAccess);
  const isPrimaryWritableOnDisk = primaryFolder?.is_writable_on_disk ?? true;
  const primaryGitBranch = primaryFolder?.git_branch ?? null;
  const hasPrimaryGitBranch =
    primaryGitBranch !== null && primaryGitBranch.trim().length > 0;

  const isBusy =
    saving || savingSubdir || addingFolder || dialogSaving || removingFolderId !== null;
  const isSubdirDirty = subdirDraft.trim() !== project.asset_output_subdir;

  const mergedFieldErrors = useMemo<Record<string, string>>(
    () => mergeFieldErrors(fieldErrors, localFieldErrors),
    [fieldErrors, localFieldErrors],
  );

  const resolvedErrorMessage =
    localErrorMessage ??
    (errorMessage !== undefined &&
    errorMessage !== null &&
    errorMessage.trim().length > 0
      ? errorMessage
      : null);

  const errorBannerMessages =
    resolvedErrorMessage !== null ? [resolvedErrorMessage] : [];

  const subdirError = mergedFieldErrors['asset_output_subdir'];
  const linkPathError = findLinkedFolderFieldError(mergedFieldErrors, 'path');
  const linkLabelError = findLinkedFolderFieldError(mergedFieldErrors, 'label');
  const linkAccessError = findLinkedFolderFieldError(
    mergedFieldErrors,
    'access',
  );
  const linkDescriptionError = findLinkedFolderFieldError(
    mergedFieldErrors,
    'description',
  );
  const linkGeneralError = findLinkedFolderGeneralError(mergedFieldErrors);

  function setLocalFolders(updater: (prev: readonly LinkedFolder[]) => readonly LinkedFolder[]): void {
    setFoldersOverride({ propFolders: project.linked_folders, folders: updater(displayedFolders) });
  }

  function clearLocalFieldError(field: string): void {
    setLocalFieldErrors((prev) => {
      if (prev[field] === undefined) {
        return prev;
      }
      const next: Record<string, string> = {};
      for (const [key, value] of Object.entries(prev)) {
        if (key !== field) {
          next[key] = value;
        }
      }
      return next;
    });
  }

  function handleDismissError(): void {
    setLocalErrorMessage(null);
    setLocalFieldErrors({});
    onClearErrors?.();
  }

  async function submitSaveSubdir(): Promise<void> {
    const trimmed = subdirDraft.trim();
    if (trimmed.length === 0) {
      setLocalFieldErrors({
        asset_output_subdir:
          'Asset output subfolder is required (use "." for project root).',
      });
      setLocalErrorMessage('Please specify a valid asset output subfolder.');
      return;
    }

    setLocalErrorMessage(null);
    setLocalFieldErrors({});
    setSubdirSavedProjectId(null);
    onClearErrors?.();
    setSavingSubdir(true);

    try {
      const updated = await onUpdateFolders({
        asset_output_subdir: trimmed,
      });
      if (updated !== null) {
        setSubdirSavedProjectId(project.id);
      }
    } catch (err: unknown) {
      const extracted = extractSubmissionError(err);
      setLocalErrorMessage(extracted.errorMessage);
      setLocalFieldErrors(extracted.fieldErrors);
    } finally {
      setSavingSubdir(false);
    }
  }

  function handleSubdirSubmit(event: FormEvent<HTMLFormElement>): void {
    event.preventDefault();
    void submitSaveSubdir();
  }

  async function runRemoveLinkedFolder(folderId: string): Promise<void> {
    setLocalErrorMessage(null);
    setLocalFieldErrors({});
    onClearErrors?.();
    setRemovingFolderId(folderId);

    const nextLinkedFolders: LinkedFolderInput[] = displayedFolders
      .filter((folder) => folder.id !== folderId)
      .map(linkedFolderToInput);

    try {
      if (apiClient?.deleteFolder !== undefined) {
        await apiClient.deleteFolder(folderId);
        setLocalFolders((prev) => prev.filter((f) => f.id !== folderId));
      } else {
        await onUpdateFolders({ linked_folders: nextLinkedFolders });
      }
    } catch (err: unknown) {
      const extracted = extractSubmissionError(err);
      setLocalErrorMessage(extracted.errorMessage);
      setLocalFieldErrors(extracted.fieldErrors);
    } finally {
      setRemovingFolderId((current) => (current === folderId ? null : current));
    }
  }

  function handleAccessChange(rawValue: string): void {
    const parsed = parseFolderAccessMode(rawValue);
    if (parsed !== null) {
      setNewAccess(parsed);
      clearLocalFieldError('access');
    }
  }

  async function createViaApiOrUpdate(req: CreateLinkedFolderRequest): Promise<'linked' | 'preview' | 'failed'> {
    if (apiClient?.createProjectFolder !== undefined) {
      const res = await apiClient.createProjectFolder(project.id, req);
      if (res.kind === 'git_init_preview') { setPendingGitInit({ req, preview: res.preview }); setDialogOpen(true); return 'preview'; }
      setLocalFolders((prev) => [...prev, res.folder]);
      return 'linked';
    }
    const updated = await onUpdateFolders({ linked_folders: [...displayedFolders.map(linkedFolderToInput), req] });
    return updated !== null && updated !== undefined ? 'linked' : 'failed';
  }

  async function submitAddLinkedFolder(): Promise<void> {
    const trimmedPath = newPath.trim();
    const trimmedLabel = newLabel.trim();
    const trimmedDescription = newDescription.trim();

    const validationErrors: Record<string, string> = {};
    if (trimmedPath.length === 0) {
      validationErrors['path'] = 'Folder path is required.';
    }
    if (trimmedLabel.length === 0) {
      validationErrors['label'] = 'Folder label is required.';
    }

    if (Object.keys(validationErrors).length > 0) {
      setLocalFieldErrors(validationErrors);
      setLocalErrorMessage('Please fix the highlighted folder fields.');
      return;
    }

    setLocalErrorMessage(null);
    setLocalFieldErrors({});
    onClearErrors?.();
    setAddingFolder(true);

    const newFolderInput: LinkedFolderInput = {
      id: null,
      path: trimmedPath,
      label: trimmedLabel,
      is_primary_output: false,
      access: newAccess,
      description: trimmedDescription,
    };

    try {
      const outcome = await createViaApiOrUpdate(newFolderInput);
      if (outcome === 'linked') {
        setNewPath('');
        setNewLabel('');
        setNewAccess('ReadOnly');
        setNewDescription('');
      }
    } catch (err: unknown) {
      const extracted = extractSubmissionError(err);
      setLocalErrorMessage(extracted.errorMessage);
      setLocalFieldErrors(extracted.fieldErrors);
    } finally {
      setAddingFolder(false);
    }
  }

  function handleAddFolderSubmit(event: FormEvent<HTMLFormElement>): void {
    event.preventDefault();
    void submitAddLinkedFolder();
  }

  function openFolderDialog(folder?: LinkedFolder): void {
    handleDismissError(); setPendingGitInit(null); setIgnoredDraft(''); setIgnoredError(null); setBranchMenuOpen(false);
    setDialogDraft(makeEmptyDraft(folder)); setDialogOpen(true);
    if (folder !== undefined && apiClient?.listFolderBranches !== undefined) {
      setLoadingBranches(true);
      void apiClient.listFolderBranches(folder.id).then((b) => setBranchesByFolderId((p) => ({ ...p, [folder.id]: b }))).catch(() => undefined).finally(() => setLoadingBranches(false));
    }
  }
  function handleAddIgnoredPath(): void {
    const err = validateIgnoredCopyPath(ignoredDraft);
    if (err !== null) { setIgnoredError(err); return; }
    const norm = normalizeIgnoredCopyPath(ignoredDraft);
    setDialogDraft((p) => ({ ...p, ignoredFilesToCopy: p.ignoredFilesToCopy.includes(norm) ? p.ignoredFilesToCopy : [...p.ignoredFilesToCopy, norm] }));
    setIgnoredDraft(''); setIgnoredError(null);
  }
  async function submitDialog(confirmGitInit?: boolean): Promise<void> {
    if (pendingGitInit === null) {
      const errs: Record<string, string> = {};
      if (dialogDraft.path.trim().length === 0) errs['path'] = 'Folder path is required.';
      if (dialogDraft.label.trim().length === 0) errs['label'] = 'Folder label is required.';
      if (Object.keys(errs).length > 0) { setLocalFieldErrors(errs); return; }
    }
    handleDismissError(); setDialogSaving(true);
    const req: CreateLinkedFolderRequest = pendingGitInit !== null && confirmGitInit === true
      ? { ...pendingGitInit.req, confirm_git_init: true }
      : {
          id: dialogDraft.editingId, path: dialogDraft.path.trim(), label: dialogDraft.label.trim(), is_primary_output: dialogDraft.isPrimary,
          access: dialogDraft.access, description: dialogDraft.description.trim(), default_target_branch: dialogDraft.defaultTargetBranch.trim() || null,
          check_command: dialogDraft.checkCommand.trim() || null, hooks_enabled: dialogDraft.hooksEnabled, allow_submodule_commits: dialogDraft.allowSubmoduleCommits,
          ignored_files_to_copy: [...dialogDraft.ignoredFilesToCopy], ...(dialogDraft.initGit ? { init_git: true, confirm_git_init: confirmGitInit ?? false } : {}),
        };
    try {
      if (dialogDraft.editingId !== null) {
        if (apiClient?.updateFolder !== undefined) {
          const updated = await apiClient.updateFolder(dialogDraft.editingId, req);
          setLocalFolders((prev) => prev.map((f) => (f.id === dialogDraft.editingId ? updated : f)));
        } else {
          await onUpdateFolders({ linked_folders: displayedFolders.map((f) => (f.id === dialogDraft.editingId ? req : linkedFolderToInput(f))) });
        }
        setDialogOpen(false);
      } else if ((await createViaApiOrUpdate(req)) !== 'preview') {
        setPendingGitInit(null); setDialogOpen(false);
      }
    } catch (err: unknown) {
      const extracted = extractSubmissionError(err); setLocalErrorMessage(extracted.errorMessage); setLocalFieldErrors(extracted.fieldErrors);
    } finally { setDialogSaving(false); }
  }
  async function runPreflight(folderId: string): Promise<void> {
    setOpenPreflightId(folderId); setPreflightError(null);
    if (apiClient?.getFolderPreflight === undefined) return;
    setPreflightLoadingId(folderId);
    try {
      const report = await apiClient.getFolderPreflight(folderId);
      setPreflightByFolderId((prev) => ({ ...prev, [folderId]: report }));
    } catch (err: unknown) { setPreflightError(extractSubmissionError(err).errorMessage); }
    finally { setPreflightLoadingId((cur) => (cur === folderId ? null : cur)); }
  }

  const branchOptions = useMemo<readonly string[]>(() => {
    const raw = dialogDraft.editingId !== null ? (branchesByFolderId[dialogDraft.editingId] ?? []) : [];
    const set = new Set<string>(raw);
    if (dialogDraft.defaultTargetBranch.trim().length > 0) set.add(dialogDraft.defaultTargetBranch.trim());
    return [...set];
  }, [branchesByFolderId, dialogDraft.defaultTargetBranch, dialogDraft.editingId]);

  const outputSinkPreview = resolveOutputSinkPreview(
    project.root_path,
    subdirDraft,
  );

  const browseHandler = useMemo(
    () =>
      onBrowseDirectory ??
      ((): Promise<BrowseDirectoryResponse> =>
        Promise.reject(
          new Error(
            'Unable to reach the local daemon to browse folders. Start the daemon or enter a folder path directly.',
          ),
        )),
    [onBrowseDirectory],
  );

  const createFolderHandler = useMemo(
    () =>
      onCreateDirectory !== undefined
        ? (
            parentPath: string,
            folderName: string,
          ): Promise<BrowseDirectoryResponse> =>
            onCreateDirectory(parentPath, folderName)
        : undefined,
    [onCreateDirectory],
  );

  return (
    <section
      data-testid="folders-tab"
      className="prometheon-sidebar-scroll flex-1 overflow-y-auto text-foreground"
    >
      <PageContainer width="wide" className="gap-6 [&>*]:max-w-5xl">
        <div className="flex min-w-0 flex-col gap-1">
          <SectionHeading
            title="Folders"
            count={displayedFolders.length}
          />
          <p className="max-w-2xl text-xs leading-relaxed text-muted-foreground">
            Where deliverables and generated assets land, plus extra reference
            or output folders every agent is told about.
          </p>
        </div>

        <ErrorBanner
          title="Folder Configuration Error"
          messages={errorBannerMessages}
          onDismiss={handleDismissError}
          testId="folders-error-banner"
        />

        <Panel title="Project root" testId="primary-folder-panel">
          <div className="space-y-4">
            <div className="flex flex-wrap items-start justify-between gap-3">
              <div className="min-w-0 flex-1 space-y-2">
                <div className="flex flex-wrap items-center gap-2">
                  <Folder
                    className="h-4 w-4 shrink-0 text-muted-foreground"
                    aria-hidden="true"
                  />
                  <span
                    data-testid="primary-root-path"
                    className="font-mono text-xs text-foreground break-all"
                  >
                    {project.root_path}
                  </span>
                </div>

                <div className="flex flex-wrap items-center gap-2">
                  <Badge
                    tone={primaryAccessMeta.tone}
                    testId="primary-access-badge"
                  >
                    {primaryAccessMeta.label}
                  </Badge>

                  {isPrimaryWritableOnDisk ? (
                    <Badge tone="success" testId="primary-writable-indicator">
                      <Unlock className="h-3 w-3" aria-hidden="true" />
                      <span>Writable on disk</span>
                    </Badge>
                  ) : (
                    <Badge tone="danger" testId="primary-writable-indicator">
                      <Lock className="h-3 w-3" aria-hidden="true" />
                      <span>Read-only on disk</span>
                    </Badge>
                  )}

                  {hasPrimaryGitBranch ? (
                    <span
                      data-testid="primary-git-branch-pill"
                      className="inline-flex items-center gap-1 text-[11px] text-muted-foreground"
                    >
                      <GitBranch className="h-3 w-3" aria-hidden="true" />
                      <span className="font-mono">{primaryGitBranch}</span>
                    </span>
                  ) : (
                    <span
                      data-testid="primary-git-branch-pill"
                      className="inline-flex items-center gap-1 text-[11px] text-muted-foreground"
                    >
                      <HardDrive className="h-3 w-3" aria-hidden="true" />
                      <span>Non-Git workspace</span>
                    </span>
                  )}
                </div>
              </div>
            </div>

            <form
              onSubmit={handleSubdirSubmit}
              noValidate
              className="space-y-2 border-t border-border pt-4"
              data-testid="subdir-form"
            >
              <div className="flex flex-col gap-3 sm:flex-row sm:items-end">
                <div className="flex flex-1 flex-col gap-1">
                  <label
                    htmlFor="folders-asset-output-subdir"
                    className="text-xs font-medium text-foreground"
                  >
                    Asset output subfolder
                  </label>
                  <input
                    id="folders-asset-output-subdir"
                    name="asset_output_subdir"
                    type="text"
                    value={subdirDraft}
                    disabled={isBusy}
                    onChange={(event: ChangeEvent<HTMLInputElement>): void => {
                      setSubdirOverride({
                        sourceKey: subdirSourceKey,
                        value: event.currentTarget.value,
                      });
                      setSubdirSavedProjectId(null);
                      clearLocalFieldError('asset_output_subdir');
                    }}
                    placeholder="outputs"
                    aria-invalid={subdirError !== undefined}
                    aria-describedby={
                      subdirError !== undefined
                        ? 'folders-subdir-hint folders-subdir-error'
                        : 'folders-subdir-hint'
                    }
                    className={buildInputClassName(
                      subdirError !== undefined,
                      'font-mono text-xs',
                    )}
                  />
                </div>

                <Button
                  type="submit"
                  variant="secondary"
                  size="md"
                  disabled={isBusy || !isSubdirDirty}
                  testId="save-subdir-button"
                  className="shrink-0"
                >
                  <Save className="h-3.5 w-3.5" aria-hidden="true" />
                  <span>{savingSubdir ? 'Saving...' : 'Save subfolder'}</span>
                </Button>
              </div>

              <div className="flex flex-wrap items-center justify-between gap-2">
                <p
                  id="folders-subdir-hint"
                  className="text-[11px] leading-4 text-muted-foreground"
                >
                  Standalone generated assets materialize under{' '}
                  <span className="font-mono break-all text-foreground">
                    {outputSinkPreview}
                  </span>
                </p>

                {subdirSavedFeedback && !isSubdirDirty ? (
                  <span
                    role="status"
                    data-testid="subdir-saved-feedback"
                    className="inline-flex items-center gap-1 text-[11px] text-status-success"
                  >
                    <CheckCircle2 className="h-3 w-3" aria-hidden="true" />
                    <span>Subfolder saved</span>
                  </span>
                ) : null}
              </div>

              <FieldErrorText
                id="folders-subdir-error"
                message={subdirError}
                testId="folders-subdir-error"
              />
            </form>
          </div>
        </Panel>

        <Panel
          title="Linked folders"
          testId="linked-folders-panel"
          headerRight={
            <Button type="button" variant="secondary" size="xs" disabled={isBusy} testId="add-folder-dialog-button" onClick={(): void => openFolderDialog()}>
              <Plus className="h-3 w-3" aria-hidden="true" /><span>Add folder</span>
            </Button>
          }
        >
          {displayedFolders.length === 0 ? (
            <p className="text-[13px] text-muted-foreground">
              No linked folders configured for this workspace yet.
            </p>
          ) : (
            <div className="-my-1" data-testid="linked-folders-list">
              {displayedFolders.map((folder) => {
                const accessMeta = getFolderAccessMeta(folder.access);
                const statusMeta = getFolderLinkStatusMeta(folder);
                const folderGitBranch = folder.git_branch ?? null;
                const hasFolderGit =
                  folderGitBranch !== null && folderGitBranch.trim().length > 0;
                const targetBranch = folder.default_target_branch ?? null;
                const checkCmd = folder.check_command ?? null;
                const isRemoving = removingFolderId === folder.id;
                // Git init is offered only on a writable linked folder that is not a Git repository.
                const offersGitInit = apiClient?.initFolderGit !== undefined && folder.access === 'ReadWrite' && folder.is_writable_on_disk && statusMeta.label === 'Non-Git';

                return (
                  <div
                    key={folder.id}
                    data-testid={`linked-folder-item-${folder.id}`}
                    className="border-t border-border py-3 first:border-t-0"
                  >
                    <div className="flex flex-wrap items-start justify-between gap-3">
                    <div className="min-w-0 flex-1 space-y-1.5">
                      <div className="flex flex-wrap items-center gap-2">
                        <Folder
                          className="h-3.5 w-3.5 shrink-0 text-muted-foreground"
                          aria-hidden="true"
                        />
                        <span className="text-xs font-semibold text-foreground">
                          {folder.label}
                        </span>
                        {folder.is_primary_output ? (
                          <Badge
                            tone="info"
                            testId={`linked-folder-primary-badge-${folder.id}`}
                          >
                            Primary output
                          </Badge>
                        ) : null}
                        <Badge
                          tone={accessMeta.tone}
                          testId={`linked-folder-access-${folder.id}`}
                        >
                          {accessMeta.label}
                        </Badge>
                        <Badge tone={statusMeta.tone} testId={`linked-folder-status-${folder.id}`}>
                          {statusMeta.label}
                        </Badge>
                        {targetBranch !== null && targetBranch.trim().length > 0 ? (
                          <Badge variant="outline" testId={`linked-folder-target-branch-${folder.id}`}>
                            <GitBranch className="h-3 w-3" aria-hidden="true" /><span>Target: {targetBranch}</span>
                          </Badge>
                        ) : hasFolderGit ? (
                          <span className="inline-flex items-center gap-1 text-[11px] text-muted-foreground">
                            <GitBranch
                              className="h-3 w-3"
                              aria-hidden="true"
                            />
                            <span className="font-mono">{folderGitBranch}</span>
                          </span>
                        ) : null}
                        {!folder.is_writable_on_disk && folder.link_status !== 'NotWritable' && folder.link_status !== 'NotFound' ? (
                          <Badge
                            tone={
                              folder.access === 'ReadWrite'
                                ? 'danger'
                                : 'neutral'
                            }
                          >
                            Read-only on disk
                          </Badge>
                        ) : null}
                      </div>

                      <p
                        title={folder.path}
                        className="font-mono text-[11px] text-muted-foreground break-all"
                      >
                        {folder.path}
                      </p>

                      {checkCmd !== null && checkCmd.trim().length > 0 ? (
                        <p data-testid={`linked-folder-check-cmd-${folder.id}`} className="inline-flex items-center gap-1.5 text-[11px] text-muted-foreground">
                          <Terminal className="h-3 w-3 shrink-0" aria-hidden="true" /><span>Check:</span><code className="font-mono text-foreground">{checkCmd}</code>
                        </p>
                      ) : null}

                      {folder.description.trim().length > 0 ? (
                        <p className="text-xs text-muted-foreground">
                          {folder.description}
                        </p>
                      ) : null}
                    </div>

                    <div className="flex shrink-0 items-center gap-1.5">
                      <Button type="button" variant="ghost" size="xs" disabled={isBusy} testId={`preflight-trigger-${folder.id}`} onClick={(): void => { if (openPreflightId === folder.id) { setOpenPreflightId(null); } else { void runPreflight(folder.id); } }}>
                        <ShieldCheck className="h-3.5 w-3.5" aria-hidden="true" /><span>Can agents work here?</span>
                      </Button>
                      {offersGitInit ? (
                        <Button type="button" variant="ghost" size="xs" disabled={isBusy} testId={`git-init-offer-${folder.id}`} onClick={(): void => setGitInitFolder(folder)}>
                          <GitBranch className="h-3.5 w-3.5" aria-hidden="true" /><span>Set up Git</span>
                        </Button>
                      ) : null}
                      {isRemoving ? (
                        <span className="text-[11px] text-muted-foreground">
                          Removing...
                        </span>
                      ) : (
                        <ActionMenu
                          ariaLabel={`More actions for folder ${folder.label}`}
                          testId={`linked-folder-menu-${folder.id}`}
                        >
                          <DropdownMenuItem disabled={isBusy} testId={`edit-linked-folder-${folder.id}`} onSelect={(): void => openFolderDialog(folder)}>
                            <span>Edit folder</span><Pencil aria-hidden="true" />
                          </DropdownMenuItem>
                          {!folder.is_primary_output ? (
                            <DropdownMenuItem
                              destructive
                              disabled={isBusy}
                              testId={`remove-linked-folder-${folder.id}`}
                              onSelect={(): void => {
                                void runRemoveLinkedFolder(folder.id);
                              }}
                            >
                              <span>Remove folder</span>
                              <Trash2 aria-hidden="true" />
                            </DropdownMenuItem>
                          ) : null}
                        </ActionMenu>
                      )}
                    </div>
                    </div>
                    {openPreflightId === folder.id ? (
                      <FolderPreflightPanel
                        folderLabel={folder.label}
                        report={preflightByFolderId[folder.id] ?? null}
                        loading={preflightLoadingId === folder.id}
                        errorMessage={preflightError}
                        onRefresh={(): void => { void runPreflight(folder.id); }}
                        onClose={(): void => setOpenPreflightId(null)}
                      />
                    ) : null}
                  </div>
                );
              })}
            </div>
          )}
        </Panel>

        <Panel title="Link a folder" testId="link-folder-panel">
          <form
            onSubmit={handleAddFolderSubmit}
            noValidate
            className="space-y-4"
            data-testid="link-folder-form"
          >
            <div className="grid grid-cols-1 gap-4 md:grid-cols-2">
              <div className="flex flex-col gap-1">
                <label
                  htmlFor="link-folder-path"
                  className="flex items-center gap-1 text-xs font-medium text-foreground"
                >
                  <span>Folder path</span>
                  <span aria-hidden="true" className="text-status-error">
                    *
                  </span>
                </label>
                <div className="flex items-center gap-2">
                  <input
                    id="link-folder-path"
                    name="path"
                    type="text"
                    required
                    value={newPath}
                    disabled={isBusy}
                    onChange={(event: ChangeEvent<HTMLInputElement>): void => {
                      setNewPath(event.currentTarget.value);
                      clearLocalFieldError('path');
                    }}
                    placeholder="/Users/you/shared-reference"
                    aria-invalid={linkPathError !== undefined}
                    {...(linkPathError !== undefined
                      ? { 'aria-describedby': 'link-folder-path-error' }
                      : {})}
                    className={buildInputClassName(
                      linkPathError !== undefined,
                      'font-mono text-xs',
                    )}
                  />
                  <Button
                    type="button"
                    variant="secondary"
                    size="md"
                    disabled={isBusy}
                    testId="link-folder-browse-button"
                    onClick={(): void => {
                      setPickerTarget('inline');
                    }}
                    className="shrink-0"
                  >
                    Browse...
                  </Button>
                </div>
                <FieldErrorText
                  id="link-folder-path-error"
                  message={linkPathError}
                  testId="link-folder-path-error"
                />
              </div>

              <div className="flex flex-col gap-1">
                <label
                  htmlFor="link-folder-label"
                  className="flex items-center gap-1 text-xs font-medium text-foreground"
                >
                  <span>Label</span>
                  <span aria-hidden="true" className="text-status-error">
                    *
                  </span>
                </label>
                <input
                  id="link-folder-label"
                  name="label"
                  type="text"
                  required
                  value={newLabel}
                  disabled={isBusy}
                  onChange={(event: ChangeEvent<HTMLInputElement>): void => {
                    setNewLabel(event.currentTarget.value);
                    clearLocalFieldError('label');
                  }}
                  placeholder="e.g., Shared Assets"
                  aria-invalid={linkLabelError !== undefined}
                  {...(linkLabelError !== undefined
                    ? { 'aria-describedby': 'link-folder-label-error' }
                    : {})}
                  className={buildInputClassName(linkLabelError !== undefined)}
                />
                <FieldErrorText
                  id="link-folder-label-error"
                  message={linkLabelError}
                  testId="link-folder-label-error"
                />
              </div>

              <NativeSelect
                id="link-folder-access"
                label="Access mode"
                value={newAccess}
                onChange={handleAccessChange}
                options={FOLDER_ACCESS_OPTIONS}
                disabled={isBusy}
                error={linkAccessError}
                hint="ReadWrite requires the target directory to be writable on disk."
                testId="link-folder-access"
              />

              <div className="flex flex-col gap-1">
                <label
                  htmlFor="link-folder-description"
                  className="text-xs font-medium text-foreground"
                >
                  Description
                </label>
                <input
                  id="link-folder-description"
                  name="description"
                  type="text"
                  value={newDescription}
                  disabled={isBusy}
                  onChange={(event: ChangeEvent<HTMLInputElement>): void => {
                    setNewDescription(event.currentTarget.value);
                    clearLocalFieldError('description');
                  }}
                  placeholder="Optional guidance for how agents should use this folder"
                  aria-invalid={linkDescriptionError !== undefined}
                  {...(linkDescriptionError !== undefined
                    ? { 'aria-describedby': 'link-folder-description-error' }
                    : {})}
                  className={buildInputClassName(
                    linkDescriptionError !== undefined,
                  )}
                />
                <FieldErrorText
                  id="link-folder-description-error"
                  message={linkDescriptionError}
                  testId="link-folder-description-error"
                />
              </div>
            </div>

            <FieldErrorText
              id="link-folder-general-error"
              message={linkGeneralError}
              testId="link-folder-general-error"
            />

            <div className="flex items-center justify-end pt-1">
              <Button
                type="submit"
                variant="primary"
                size="sm"
                disabled={isBusy}
                testId="link-folder-submit"
              >
                <FolderPlus className="h-3.5 w-3.5" aria-hidden="true" />
                <span>
                  {addingFolder ? 'Linking folder...' : 'Link folder'}
                </span>
              </Button>
            </div>
          </form>
        </Panel>
      </PageContainer>

      {gitInitFolder !== null && apiClient?.previewFolderGitInit !== undefined && apiClient.initFolderGit !== undefined ? (
        <GitInitConfirmModal
          key={gitInitFolder.id}
          folder={gitInitFolder}
          onPreview={apiClient.previewFolderGitInit}
          onConfirm={apiClient.initFolderGit}
          onInitialized={(updated): void => { setLocalFolders((prev) => prev.map((f) => (f.id === updated.id ? updated : f))); setGitInitFolder(null); }}
          onClose={(): void => setGitInitFolder(null)}
        />
      ) : null}

      <Dialog open={dialogOpen} onOpenChange={(open): void => { if (!open) setPendingGitInit(null); setDialogOpen(open); }}>
        <DialogContent testId="folder-editor-dialog" className="max-w-xl overflow-y-auto">
          <DialogHeader>
            <DialogTitle>{pendingGitInit !== null ? 'Initialize Git repository?' : dialogDraft.editingId !== null ? 'Edit linked folder' : 'Add linked folder'}</DialogTitle>
            <DialogDescription>{pendingGitInit !== null ? 'Review what will be committed before initializing Git.' : 'Configure folder path, target branch, check command, hooks, and copied files.'}</DialogDescription>
          </DialogHeader>
          {pendingGitInit !== null ? (
            <div data-testid="git-init-preview-panel" className="space-y-3 px-5 py-4 text-xs">
              <div className="rounded-md border border-border bg-muted/40 p-3 space-y-1.5">
                <p className="font-mono text-[11px] break-all text-foreground">{pendingGitInit.preview.path}</p>
                <div className="flex flex-wrap gap-4 text-[11px] text-muted-foreground">
                  <span className="tabular-nums">Files: <strong className="text-foreground">{String(pendingGitInit.preview.file_count)}</strong></span>
                  <span className="tabular-nums">Ignored: <strong className="text-foreground">{String(pendingGitInit.preview.ignored_count)}</strong></span>
                  <span>Branch: <code className="font-mono text-foreground">{pendingGitInit.preview.proposed_branch}</code></span>
                </div>
              </div>
              {pendingGitInit.preview.sample_files.length > 0 ? <ul className="max-h-32 overflow-y-auto rounded-md border border-border bg-card p-2 font-mono text-[11px] text-foreground space-y-0.5">{pendingGitInit.preview.sample_files.map((f) => <li key={f}>{f}</li>)}</ul> : null}
              <DialogFooter className="border-t-0 px-0 pb-0">
                <Button type="button" variant="secondary" size="sm" disabled={dialogSaving} testId="git-init-cancel-button" onClick={(): void => setPendingGitInit(null)}>Back</Button>
                <Button type="button" variant="primary" size="sm" disabled={dialogSaving} testId="git-init-confirm-button" onClick={(): void => { void submitDialog(true); }}>{dialogSaving ? 'Initializing...' : 'Confirm & Initialize Git'}</Button>
              </DialogFooter>
            </div>
          ) : (
            <form data-testid="folder-editor-form" onSubmit={(e: FormEvent<HTMLFormElement>): void => { e.preventDefault(); void submitDialog(); }} className="space-y-3 px-5 py-4">
              <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
                <div className="flex flex-col gap-1 sm:col-span-2">
                  <label htmlFor="dialog-folder-path" className="text-xs font-medium text-foreground">Folder path</label>
                  <div className="flex items-center gap-2">
                    <input id="dialog-folder-path" data-testid="dialog-folder-path" type="text" value={dialogDraft.path} disabled={dialogSaving} onChange={(e: ChangeEvent<HTMLInputElement>): void => { const v = e.currentTarget.value; setDialogDraft((p) => ({ ...p, path: v })); clearLocalFieldError('path'); }} className={buildInputClassName(linkPathError !== undefined, 'font-mono text-xs')} />
                    <Button type="button" variant="secondary" size="md" disabled={dialogSaving} testId="dialog-folder-browse-button" onClick={(): void => setPickerTarget('dialog')}>Browse...</Button>
                  </div>
                  <FieldErrorText message={linkPathError} testId="dialog-folder-path-error" />
                </div>
                <div className="flex flex-col gap-1">
                  <label htmlFor="dialog-folder-label" className="text-xs font-medium text-foreground">Label</label>
                  <input id="dialog-folder-label" data-testid="dialog-folder-label" type="text" value={dialogDraft.label} disabled={dialogSaving} onChange={(e: ChangeEvent<HTMLInputElement>): void => { const v = e.currentTarget.value; setDialogDraft((p) => ({ ...p, label: v })); clearLocalFieldError('label'); }} className={buildInputClassName(linkLabelError !== undefined)} />
                  <FieldErrorText message={linkLabelError} testId="dialog-folder-label-error" />
                </div>
                <NativeSelect id="dialog-folder-access" label="Access mode" value={dialogDraft.access} onChange={(raw: string): void => { const parsed = parseFolderAccessMode(raw); if (parsed !== null) setDialogDraft((p) => ({ ...p, access: parsed })); }} options={FOLDER_ACCESS_OPTIONS} disabled={dialogSaving || dialogDraft.isPrimary} testId="dialog-folder-access" />
                <div className="flex flex-col gap-1">
                  <span className="text-xs font-medium text-foreground">Default target branch</span>
                  <Popover open={branchMenuOpen} onOpenChange={setBranchMenuOpen}>
                    <PopoverTrigger variant="secondary" testId="branch-selector-trigger" className="w-full justify-between border border-input bg-field font-mono text-xs">
                      <span className="truncate">{dialogDraft.defaultTargetBranch || (loadingBranches ? 'Loading branches...' : 'Select branch...')}</span>
                      <ChevronDown className="h-3.5 w-3.5 shrink-0 text-muted-foreground" aria-hidden="true" />
                    </PopoverTrigger>
                    <PopoverContent className="w-64 p-0" testId="branch-selector-popover">
                      <Command>
                        <CommandInput placeholder="Search branches..." testId="branch-selector-search" />
                        <CommandList>
                          <CommandEmpty>No matching branches.</CommandEmpty>
                          <CommandItem keywords={['none', 'clear', 'default']} testId="branch-option-none" onSelect={(): void => { setDialogDraft((p) => ({ ...p, defaultTargetBranch: '' })); setBranchMenuOpen(false); }}><span className="text-muted-foreground">None (use repo default)</span></CommandItem>
                          {branchOptions.map((b) => <CommandItem key={b} keywords={[b]} testId={`branch-option-${b}`} onSelect={(): void => { setDialogDraft((p) => ({ ...p, defaultTargetBranch: b })); setBranchMenuOpen(false); }}><span className="font-mono">{b}</span></CommandItem>)}
                        </CommandList>
                      </Command>
                    </PopoverContent>
                  </Popover>
                </div>
                <div className="flex flex-col gap-1">
                  <label htmlFor="dialog-folder-check-command" className="text-xs font-medium text-foreground">Check command</label>
                  <input id="dialog-folder-check-command" data-testid="dialog-folder-check-command" type="text" value={dialogDraft.checkCommand} disabled={dialogSaving} onChange={(e: ChangeEvent<HTMLInputElement>): void => { const v = e.currentTarget.value; setDialogDraft((p) => ({ ...p, checkCommand: v })); }} placeholder="e.g., cargo test" className={buildInputClassName(false, 'font-mono text-xs')} />
                </div>
              </div>
              <div className="flex flex-col gap-1">
                <label htmlFor="dialog-folder-description" className="text-xs font-medium text-foreground">Description</label>
                <input id="dialog-folder-description" data-testid="dialog-folder-description" type="text" value={dialogDraft.description} disabled={dialogSaving} onChange={(e: ChangeEvent<HTMLInputElement>): void => { const v = e.currentTarget.value; setDialogDraft((p) => ({ ...p, description: v })); }} className={buildInputClassName(false)} />
              </div>
              <div className="flex flex-wrap items-center gap-4 pt-1 text-xs">
                <label className="inline-flex items-center gap-2 cursor-pointer"><input type="checkbox" role="switch" aria-checked={dialogDraft.hooksEnabled} checked={dialogDraft.hooksEnabled} data-testid="dialog-folder-hooks-toggle" onChange={(e: ChangeEvent<HTMLInputElement>): void => { const c = e.currentTarget.checked; setDialogDraft((p) => ({ ...p, hooksEnabled: c })); }} /><span>Run Git hooks</span></label>
                <label className="inline-flex items-center gap-2 cursor-pointer"><input type="checkbox" role="switch" aria-checked={dialogDraft.allowSubmoduleCommits} checked={dialogDraft.allowSubmoduleCommits} data-testid="dialog-folder-submodules-toggle" onChange={(e: ChangeEvent<HTMLInputElement>): void => { const c = e.currentTarget.checked; setDialogDraft((p) => ({ ...p, allowSubmoduleCommits: c })); }} /><span>Allow submodule commits</span></label>
                {dialogDraft.editingId === null ? <label className="inline-flex items-center gap-2 cursor-pointer"><input type="checkbox" checked={dialogDraft.initGit} data-testid="dialog-folder-init-git-toggle" onChange={(e: ChangeEvent<HTMLInputElement>): void => { const c = e.currentTarget.checked; setDialogDraft((p) => ({ ...p, initGit: c })); }} /><span>Initialize Git repository</span></label> : null}
              </div>
              <div className="space-y-1.5 border-t border-border pt-3">
                <label htmlFor="ignored-files-input" className="text-xs font-medium text-foreground">Ignored files to copy into worktrees</label>
                <div className="flex items-center gap-2">
                  <input id="ignored-files-input" data-testid="ignored-files-input" type="text" value={ignoredDraft} onChange={(e: ChangeEvent<HTMLInputElement>): void => { const v = e.currentTarget.value; setIgnoredDraft(v); setIgnoredError(v.trim().length > 0 ? validateIgnoredCopyPath(v) : null); }} placeholder="e.g., .env.local or config/dev.json" aria-invalid={ignoredError !== null} className={buildInputClassName(ignoredError !== null, 'font-mono text-xs')} />
                  <Button type="button" variant="secondary" size="sm" disabled={ignoredError !== null || ignoredDraft.trim().length === 0} testId="ignored-files-add-button" onClick={handleAddIgnoredPath}>Add</Button>
                </div>
                <FieldErrorText message={ignoredError ?? undefined} testId="ignored-files-error" />
                {dialogDraft.ignoredFilesToCopy.length > 0 ? (
                  <div className="flex flex-wrap gap-1.5 pt-1" data-testid="ignored-files-list">
                    {dialogDraft.ignoredFilesToCopy.map((relPath, idx) => (
                      <span key={relPath} data-testid={`ignored-file-item-${String(idx)}`} className="inline-flex items-center gap-1 rounded-sm border border-border bg-muted px-2 py-0.5 font-mono text-[11px] text-foreground">
                        <span>{relPath}</span>
                        <button type="button" aria-label={`Remove ${relPath}`} data-testid={`ignored-file-remove-${String(idx)}`} onClick={(): void => setDialogDraft((p) => ({ ...p, ignoredFilesToCopy: p.ignoredFilesToCopy.filter((item) => item !== relPath) }))} className="text-muted-foreground hover:text-foreground"><X className="h-3 w-3" aria-hidden="true" /></button>
                      </span>
                    ))}
                  </div>
                ) : null}
              </div>
              <DialogFooter className="px-0 pb-0">
                <Button type="button" variant="secondary" size="sm" disabled={dialogSaving} testId="folder-editor-cancel" onClick={(): void => setDialogOpen(false)}>Cancel</Button>
                <Button type="submit" variant="primary" size="sm" disabled={dialogSaving} testId="folder-editor-submit">{dialogSaving ? 'Saving...' : dialogDraft.editingId !== null ? 'Save changes' : 'Add folder'}</Button>
              </DialogFooter>
            </form>
          )}
        </DialogContent>
      </Dialog>

      <FolderPickerModal
        isOpen={pickerTarget !== null}
        title="Select Linked Folder"
        initialPath={
          pickerTarget === 'dialog' && dialogDraft.path.trim().length > 0
            ? dialogDraft.path.trim()
            : newPath.trim().length > 0
              ? newPath.trim()
              : project.root_path
        }
        requireWritable={(pickerTarget === 'dialog' ? dialogDraft.access : newAccess) === 'ReadWrite'}
        onBrowse={browseHandler}
        onCheckFolder={onCheckDirectory}
        onCreateFolder={createFolderHandler}
        onSelect={(selectedPath, suggestedName): void => {
          if (pickerTarget === 'dialog') {
            setDialogDraft((p) => ({ ...p, path: selectedPath, label: p.label.trim().length === 0 && suggestedName.trim().length > 0 ? suggestedName : p.label }));
            clearLocalFieldError('path');
            clearLocalFieldError('label');
          } else {
            setNewPath(selectedPath);
            clearLocalFieldError('path');
            if (newLabel.trim().length === 0 && suggestedName.trim().length > 0) {
              setNewLabel(suggestedName);
              clearLocalFieldError('label');
            }
          }
          setPickerTarget(null);
        }}
        onClose={(): void => {
          setPickerTarget(null);
        }}
      />
    </section>
  );
}
