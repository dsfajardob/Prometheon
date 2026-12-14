import { useMemo, useState } from 'react';
import type { ChangeEvent, FormEvent, ReactElement } from 'react';
import type {
  BrowseDirectoryResponse,
  FolderAccessMode,
  LinkedFolderInput,
  Project,
  ProjectId,
  UpdateProjectRequest,
} from '@prometheon/contracts';
import {
  Badge,
  Button,
  ErrorBanner,
  FieldErrorText,
  FolderPickerModal,
  NativeSelect,
  Panel,
} from '@prometheon/ui';
import type { NativeSelectOption } from '@prometheon/ui';
import {
  CheckCircle2,
  Folder,
  FolderGit2,
  FolderPlus,
  GitBranch,
  HardDrive,
  Lock,
  Save,
  Trash2,
  Unlock,
} from 'lucide-react';
import {
  buildInputClassName,
  extractSubmissionError,
  getFolderAccessMeta,
  getPrimaryFolder,
  linkedFolderToInput,
  mergeFieldErrors,
  parseFolderAccessMode,
  resolveOutputSinkPreview,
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
  readonly onCreateDirectory?:
    | ((parentPath: string, name: string) => Promise<BrowseDirectoryResponse>)
    | undefined;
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
    onCreateDirectory,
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

  const [newPath, setNewPath] = useState<string>('');
  const [newLabel, setNewLabel] = useState<string>('');
  const [newAccess, setNewAccess] = useState<FolderAccessMode>('ReadOnly');
  const [newDescription, setNewDescription] = useState<string>('');
  const [addingFolder, setAddingFolder] = useState<boolean>(false);
  const [removingFolderId, setRemovingFolderId] = useState<string | null>(null);
  const [isFolderPickerOpen, setIsFolderPickerOpen] = useState<boolean>(false);

  const [localErrorMessage, setLocalErrorMessage] = useState<string | null>(
    null,
  );
  const [localFieldErrors, setLocalFieldErrors] = useState<
    Record<string, string>
  >({});

  const primaryFolder = useMemo(
    () => getPrimaryFolder(project),
    [project],
  );

  const primaryAccess = primaryFolder?.access ?? 'ReadWrite';
  const primaryAccessMeta = getFolderAccessMeta(primaryAccess);
  const isPrimaryWritableOnDisk = primaryFolder?.is_writable_on_disk ?? true;
  const primaryGitBranch = primaryFolder?.git_branch ?? null;
  const hasPrimaryGitBranch =
    primaryGitBranch !== null && primaryGitBranch.trim().length > 0;

  const isBusy =
    saving || savingSubdir || addingFolder || removingFolderId !== null;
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

    const nextLinkedFolders: LinkedFolderInput[] = project.linked_folders
      .filter((folder) => folder.id !== folderId)
      .map(linkedFolderToInput);

    try {
      await onUpdateFolders({
        linked_folders: nextLinkedFolders,
      });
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

    const existingInputs: LinkedFolderInput[] =
      project.linked_folders.map(linkedFolderToInput);

    const newFolderInput: LinkedFolderInput = {
      id: null,
      path: trimmedPath,
      label: trimmedLabel,
      is_primary_output: false,
      access: newAccess,
      description: trimmedDescription,
    };

    try {
      const updated = await onUpdateFolders({
        linked_folders: [...existingInputs, newFolderInput],
      });
      if (updated !== null && updated !== undefined) {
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
      className="prometheon-sidebar-scroll flex-1 overflow-y-auto bg-background p-6 text-foreground"
    >
      <div className="mx-auto max-w-5xl space-y-5">
        <header className="flex flex-wrap items-start justify-between gap-4 border-b border-border pb-4">
          <div className="space-y-1.5">
            <div className="flex items-center gap-2">
              <span
                aria-hidden="true"
                className="flex h-7 w-7 items-center justify-center rounded-lg border border-border bg-card text-secondary-foreground shadow-2xs"
              >
                <FolderGit2 className="h-4 w-4" />
              </span>
              <h2 className="text-lg font-semibold tracking-tight text-foreground">
                Workspace Folders &amp; Deliverable Sink
              </h2>
            </div>
            <p className="max-w-2xl text-xs text-muted-foreground">
              Manage the primary deliverable folder, standalone generated asset
              subfolder, and additional linked reference or output directories
              injected into Layer 3 of every agent system prompt.
            </p>
          </div>
          <Badge tone="neutral" className="tabular-nums">
            {`${String(project.linked_folders.length)} linked folder${project.linked_folders.length === 1 ? '' : 's'}`}
          </Badge>
        </header>

        <ErrorBanner
          title="Folder Configuration Error"
          messages={errorBannerMessages}
          onDismiss={handleDismissError}
          testId="folders-error-banner"
        />

        <Panel
          title="Primary Workspace Root (Deliverable Sink)"
          testId="primary-folder-panel"
        >
          <div className="space-y-4">
            <div className="flex flex-wrap items-start justify-between gap-3 rounded-lg border border-border bg-muted/60 p-4">
              <div className="min-w-0 flex-1 space-y-2">
                <div className="flex flex-wrap items-center gap-2">
                  <Folder
                    className="h-4 w-4 shrink-0 text-muted-foreground"
                    aria-hidden="true"
                  />
                  <span
                    data-testid="primary-root-path"
                    className="font-mono text-xs font-semibold text-foreground break-all"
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
                    <Badge tone="info" testId="primary-git-branch-pill">
                      <GitBranch className="h-3 w-3" aria-hidden="true" />
                      <span>{primaryGitBranch}</span>
                    </Badge>
                  ) : (
                    <Badge tone="neutral" testId="primary-git-branch-pill">
                      <HardDrive className="h-3 w-3" aria-hidden="true" />
                      <span>Non-Git workspace</span>
                    </Badge>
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
                    Asset Output Subfolder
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
                  variant="primary"
                  size="md"
                  disabled={isBusy || !isSubdirDirty}
                  testId="save-subdir-button"
                  className="shrink-0"
                >
                  <Save className="h-3.5 w-3.5" aria-hidden="true" />
                  <span>{savingSubdir ? 'Saving...' : 'Save Subfolder'}</span>
                </Button>
              </div>

              <div className="flex flex-wrap items-center justify-between gap-2">
                <p
                  id="folders-subdir-hint"
                  className="text-[11px] leading-4 text-muted-foreground"
                >
                  Standalone generated assets materialize under{' '}
                  <code className="font-mono text-primary">
                    {outputSinkPreview}
                  </code>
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

        <Panel title="Linked Folders" testId="linked-folders-panel">
          {project.linked_folders.length === 0 ? (
            <p className="text-xs text-muted-foreground">
              No linked folders configured for this workspace yet.
            </p>
          ) : (
            <div className="space-y-2.5" data-testid="linked-folders-list">
              {project.linked_folders.map((folder) => {
                const accessMeta = getFolderAccessMeta(folder.access);
                const folderGitBranch = folder.git_branch ?? null;
                const hasFolderGit =
                  folderGitBranch !== null && folderGitBranch.trim().length > 0;
                const isRemoving = removingFolderId === folder.id;

                return (
                  <div
                    key={folder.id}
                    data-testid={`linked-folder-item-${folder.id}`}
                    className="flex flex-wrap items-start justify-between gap-3 rounded-lg border border-border bg-muted/40 p-3.5"
                  >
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
                            Primary Output
                          </Badge>
                        ) : null}
                        <Badge
                          tone={accessMeta.tone}
                          testId={`linked-folder-access-${folder.id}`}
                        >
                          {accessMeta.label}
                        </Badge>
                        {hasFolderGit ? (
                          <Badge tone="info">
                            <GitBranch
                              className="h-3 w-3"
                              aria-hidden="true"
                            />
                            <span>{folderGitBranch}</span>
                          </Badge>
                        ) : (
                          <Badge tone="neutral">Non-Git</Badge>
                        )}
                        {!folder.is_writable_on_disk ? (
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

                      <p className="font-mono text-[11px] text-primary break-all">
                        {folder.path}
                      </p>

                      {folder.description.trim().length > 0 ? (
                        <p className="text-xs text-muted-foreground">
                          {folder.description}
                        </p>
                      ) : null}
                    </div>

                    {!folder.is_primary_output ? (
                      <Button
                        variant="danger"
                        size="sm"
                        disabled={isBusy}
                        onClick={(): void => {
                          void runRemoveLinkedFolder(folder.id);
                        }}
                        ariaLabel={`Remove folder ${folder.label}`}
                        testId={`remove-linked-folder-${folder.id}`}
                      >
                        <Trash2 className="h-3 w-3" aria-hidden="true" />
                        <span>{isRemoving ? 'Removing...' : 'Remove'}</span>
                      </Button>
                    ) : null}
                  </div>
                );
              })}
            </div>
          )}
        </Panel>

        <Panel title="Link Additional Folder" testId="link-folder-panel">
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
                  <span>Folder Path</span>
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
                      setIsFolderPickerOpen(true);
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
                label="Access Mode"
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
                  {addingFolder ? 'Linking Folder...' : 'Link Additional Folder'}
                </span>
              </Button>
            </div>
          </form>
        </Panel>
      </div>

      <FolderPickerModal
        isOpen={isFolderPickerOpen}
        title="Select Linked Folder"
        initialPath={
          newPath.trim().length > 0 ? newPath.trim() : project.root_path
        }
        requireWritable={newAccess === 'ReadWrite'}
        onBrowse={browseHandler}
        onCreateFolder={createFolderHandler}
        onSelect={(selectedPath, suggestedName): void => {
          setNewPath(selectedPath);
          clearLocalFieldError('path');
          if (newLabel.trim().length === 0 && suggestedName.trim().length > 0) {
            setNewLabel(suggestedName);
            clearLocalFieldError('label');
          }
          setIsFolderPickerOpen(false);
        }}
        onClose={(): void => {
          setIsFolderPickerOpen(false);
        }}
      />
    </section>
  );
}
