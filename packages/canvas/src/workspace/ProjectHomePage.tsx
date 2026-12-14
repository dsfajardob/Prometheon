import { useMemo, useState } from 'react';
import type { ChangeEvent, FormEvent, ReactElement } from 'react';
import type {
  BrowseDirectoryResponse,
  CreateProjectRequest,
  Project,
  ProjectId,
} from '@prometheon/contracts';
import {
  Badge,
  Button,
  ErrorBanner,
  FieldErrorText,
  FolderPickerModal,
  Panel,
} from '@prometheon/ui';
import {
  ArrowRight,
  Clock,
  Folder,
  FolderGit2,
  FolderPlus,
  GitBranch,
  HardDrive,
  ShieldCheck,
  Trash2,
} from 'lucide-react';
import {
  buildInputClassName,
  extractSubmissionError,
  formatUtcTimestamp,
  getFolderAccessMeta,
  getPrimaryFolder,
  mergeFieldErrors,
  sortProjectsByRecency,
} from './shared';

export interface ProjectHomePageProps {
  readonly projects: readonly Project[];
  readonly activeProjectId?: ProjectId | null | undefined;
  readonly loading?: boolean | undefined;
  readonly errorMessage?: string | null | undefined;
  readonly fieldErrors?: Readonly<Record<string, string>> | undefined;
  readonly defaultShowCreateForm?: boolean | undefined;
  readonly onOpenProject: (projectId: ProjectId) => void | Promise<void>;
  readonly onCreateProject: (
    req: CreateProjectRequest,
  ) => Promise<Project | null | void>;
  readonly onDeleteProject: (
    projectId: ProjectId,
  ) => Promise<boolean | void> | void;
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

const CLEAN_REPO_GUARANTEE_NOTE: string =
  'Orchestrator SQLite data, spec history, and CAS blobs stay in FLOW_DATA_DIR — your folder remains clean.';

export function ProjectHomePage(props: ProjectHomePageProps): ReactElement {
  const {
    projects,
    activeProjectId = null,
    loading = false,
    errorMessage,
    fieldErrors,
    defaultShowCreateForm = true,
    onOpenProject,
    onCreateProject,
    onDeleteProject,
    onClearErrors,
    onBrowseDirectory,
    onCreateDirectory,
  } = props;

  const [showCreateForm, setShowCreateForm] = useState<boolean>(
    defaultShowCreateForm,
  );
  const [isFolderPickerOpen, setIsFolderPickerOpen] = useState<boolean>(false);
  const [name, setName] = useState<string>('');
  const [rootPath, setRootPath] = useState<string>('');
  const [description, setDescription] = useState<string>('');
  const [assetOutputSubdir, setAssetOutputSubdir] = useState<string>('outputs');

  const [submitting, setSubmitting] = useState<boolean>(false);
  const [deletingProjectId, setDeletingProjectId] = useState<ProjectId | null>(
    null,
  );
  const [localErrorMessage, setLocalErrorMessage] = useState<string | null>(
    null,
  );
  const [localFieldErrors, setLocalFieldErrors] = useState<
    Record<string, string>
  >({});

  const sortedProjects = useMemo<readonly Project[]>(
    () => sortProjectsByRecency(projects),
    [projects],
  );

  const mergedFieldErrors = useMemo<Record<string, string>>(
    () => mergeFieldErrors(fieldErrors, localFieldErrors),
    [fieldErrors, localFieldErrors],
  );

  const hasCreateFieldError =
    mergedFieldErrors['name'] !== undefined ||
    mergedFieldErrors['root_path'] !== undefined ||
    mergedFieldErrors['description'] !== undefined ||
    mergedFieldErrors['asset_output_subdir'] !== undefined;

  const isCreateFormVisible = showCreateForm || hasCreateFieldError;

  const resolvedErrorMessage =
    localErrorMessage ??
    (errorMessage !== undefined && errorMessage !== null && errorMessage.trim().length > 0
      ? errorMessage
      : null);

  const errorBannerMessages =
    resolvedErrorMessage !== null ? [resolvedErrorMessage] : [];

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

  async function submitCreateProject(): Promise<void> {
    const trimmedName = name.trim();
    const trimmedRootPath = rootPath.trim();
    const trimmedDescription = description.trim();
    const trimmedSubdir = assetOutputSubdir.trim();

    const validationErrors: Record<string, string> = {};
    if (trimmedName.length === 0) {
      validationErrors['name'] = 'Project name is required.';
    }
    if (trimmedRootPath.length === 0) {
      validationErrors['root_path'] = 'Workspace root folder path is required.';
    }

    if (Object.keys(validationErrors).length > 0) {
      setLocalFieldErrors(validationErrors);
      setLocalErrorMessage('Please fix the highlighted fields below.');
      return;
    }

    setLocalErrorMessage(null);
    setLocalFieldErrors({});
    onClearErrors?.();
    setSubmitting(true);

    const request: CreateProjectRequest = {
      name: trimmedName,
      description: trimmedDescription,
      root_path: trimmedRootPath,
      asset_output_subdir: trimmedSubdir.length > 0 ? trimmedSubdir : '.',
    };

    try {
      const created = await onCreateProject(request);
      if (created !== null && created !== undefined) {
        setName('');
        setRootPath('');
        setDescription('');
        setAssetOutputSubdir('outputs');
      }
    } catch (err: unknown) {
      const extracted = extractSubmissionError(err);
      setLocalErrorMessage(extracted.errorMessage);
      setLocalFieldErrors(extracted.fieldErrors);
    } finally {
      setSubmitting(false);
    }
  }

  function handleFormSubmit(event: FormEvent<HTMLFormElement>): void {
    event.preventDefault();
    void submitCreateProject();
  }

  async function runOpenProject(projectId: ProjectId): Promise<void> {
    setLocalErrorMessage(null);
    try {
      await onOpenProject(projectId);
    } catch (err: unknown) {
      const extracted = extractSubmissionError(err);
      setLocalErrorMessage(extracted.errorMessage);
    }
  }

  async function runDeleteProject(projectId: ProjectId): Promise<void> {
    setLocalErrorMessage(null);
    setDeletingProjectId(projectId);
    try {
      await onDeleteProject(projectId);
    } catch (err: unknown) {
      const extracted = extractSubmissionError(err);
      setLocalErrorMessage(extracted.errorMessage);
    } finally {
      setDeletingProjectId((current) =>
        current === projectId ? null : current,
      );
    }
  }

  const nameError = mergedFieldErrors['name'];
  const rootPathError = mergedFieldErrors['root_path'];
  const descriptionError = mergedFieldErrors['description'];
  const subdirError = mergedFieldErrors['asset_output_subdir'];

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
    <main
      data-testid="project-home-page"
      className="prometheon-sidebar-scroll flex-1 overflow-y-auto bg-background p-8 text-foreground"
    >
      <div className="mx-auto max-w-5xl space-y-6">
        <header className="flex flex-wrap items-start justify-between gap-4 border-b border-border pb-6">
          <div className="space-y-2">
            <div className="flex items-center gap-2.5">
              <span
                aria-hidden="true"
                className="flex h-8 w-8 items-center justify-center rounded-lg border border-border bg-card text-secondary-foreground shadow-2xs"
              >
                <FolderGit2 className="h-4 w-4" />
              </span>
              <h1 className="text-xl font-semibold tracking-tight text-foreground">
                Project Workspaces
              </h1>
              <Badge
                tone="neutral"
                testId="project-count-badge"
                className="tabular-nums"
              >
                {`${String(sortedProjects.length)} saved`}
              </Badge>
            </div>
            <p className="max-w-2xl text-sm text-muted-foreground">
              Bind a local folder as your deliverable sink, configure built-in
              Base Flows and Agent profiles, and keep workspace history neatly
              isolated from your repository.
            </p>
          </div>

          <div className="flex flex-wrap items-center gap-2.5">
            <Badge tone="success" testId="project-home-zero-credential-pill">
              <ShieldCheck
                className="h-3.5 w-3.5 shrink-0"
                aria-hidden="true"
              />
              <span>Host-Native · Zero Credentials</span>
            </Badge>
            <Button
              variant="primary"
              onClick={(): void => {
                setShowCreateForm((prev) => !prev);
              }}
              testId="toggle-new-project-form"
            >
              <FolderPlus className="h-3.5 w-3.5" aria-hidden="true" />
              <span>
                {isCreateFormVisible
                  ? 'Hide New Project Form'
                  : 'Open Folder / New Project'}
              </span>
            </Button>
          </div>
        </header>

        <ErrorBanner
          title="Project Workspace Error"
          messages={errorBannerMessages}
          onDismiss={handleDismissError}
          testId="project-home-error-banner"
        />

        {isCreateFormVisible ? (
          <Panel
            title="Open Folder / New Project"
            testId="new-project-form-panel"
          >
            <form
              onSubmit={handleFormSubmit}
              noValidate
              className="space-y-4"
              data-testid="new-project-form"
            >
              <div className="grid grid-cols-1 gap-4 md:grid-cols-2">
                <div className="flex flex-col gap-1">
                  <label
                    htmlFor="new-project-name"
                    className="flex items-center gap-1 text-xs font-medium text-foreground"
                  >
                    <span>Project Name</span>
                    <span aria-hidden="true" className="text-status-error">
                      *
                    </span>
                  </label>
                  <input
                    id="new-project-name"
                    name="name"
                    type="text"
                    required
                    value={name}
                    disabled={submitting}
                    onChange={(event: ChangeEvent<HTMLInputElement>): void => {
                      setName(event.currentTarget.value);
                      clearLocalFieldError('name');
                    }}
                    placeholder="e.g., Prometheon Web App"
                    aria-invalid={nameError !== undefined}
                    {...(nameError !== undefined
                      ? { 'aria-describedby': 'new-project-name-error' }
                      : {})}
                    className={buildInputClassName(nameError !== undefined)}
                  />
                  <FieldErrorText
                    id="new-project-name-error"
                    message={nameError}
                    testId="new-project-name-error"
                  />
                </div>

                <div className="flex flex-col gap-1">
                  <label
                    htmlFor="new-project-root-path"
                    className="flex items-center gap-1 text-xs font-medium text-foreground"
                  >
                    <span>Workspace Root Folder</span>
                    <span aria-hidden="true" className="text-status-error">
                      *
                    </span>
                  </label>
                  <div className="flex items-center gap-2">
                    <input
                      id="new-project-root-path"
                      name="root_path"
                      type="text"
                      required
                      value={rootPath}
                      disabled={submitting}
                      onChange={(event: ChangeEvent<HTMLInputElement>): void => {
                        setRootPath(event.currentTarget.value);
                        clearLocalFieldError('root_path');
                      }}
                      placeholder="/Users/you/projects/my-workspace"
                      aria-invalid={rootPathError !== undefined}
                      aria-describedby={
                        rootPathError !== undefined
                          ? 'new-project-root-path-hint new-project-root-path-error'
                          : 'new-project-root-path-hint'
                      }
                      className={buildInputClassName(
                        rootPathError !== undefined,
                        'font-mono text-xs',
                      )}
                    />
                    <Button
                      type="button"
                      variant="secondary"
                      size="md"
                      disabled={submitting}
                      testId="project-home-browse-folder"
                      onClick={(): void => {
                        setIsFolderPickerOpen(true);
                      }}
                      className="shrink-0"
                    >
                      Browse...
                    </Button>
                  </div>
                  <p
                    id="new-project-root-path-hint"
                    className="text-[11px] leading-4 text-muted-foreground"
                  >
                    Absolute path to an existing, writable local directory (Git
                    or non-Git).
                  </p>
                  <FieldErrorText
                    id="new-project-root-path-error"
                    message={rootPathError}
                    testId="new-project-root-path-error"
                  />
                </div>

                <div className="flex flex-col gap-1">
                  <label
                    htmlFor="new-project-description"
                    className="text-xs font-medium text-foreground"
                  >
                    Description
                  </label>
                  <input
                    id="new-project-description"
                    name="description"
                    type="text"
                    value={description}
                    disabled={submitting}
                    onChange={(event: ChangeEvent<HTMLInputElement>): void => {
                      setDescription(event.currentTarget.value);
                      clearLocalFieldError('description');
                    }}
                    placeholder="Short summary of this workspace and deliverables"
                    aria-invalid={descriptionError !== undefined}
                    {...(descriptionError !== undefined
                      ? { 'aria-describedby': 'new-project-description-error' }
                      : {})}
                    className={buildInputClassName(
                      descriptionError !== undefined,
                    )}
                  />
                  <FieldErrorText
                    id="new-project-description-error"
                    message={descriptionError}
                    testId="new-project-description-error"
                  />
                </div>

                <div className="flex flex-col gap-1">
                  <label
                    htmlFor="new-project-subdir"
                    className="text-xs font-medium text-foreground"
                  >
                    Asset Output Subfolder
                  </label>
                  <input
                    id="new-project-subdir"
                    name="asset_output_subdir"
                    type="text"
                    value={assetOutputSubdir}
                    disabled={submitting}
                    onChange={(event: ChangeEvent<HTMLInputElement>): void => {
                      setAssetOutputSubdir(event.currentTarget.value);
                      clearLocalFieldError('asset_output_subdir');
                    }}
                    placeholder="outputs"
                    aria-invalid={subdirError !== undefined}
                    aria-describedby={
                      subdirError !== undefined
                        ? 'new-project-subdir-hint new-project-subdir-error'
                        : 'new-project-subdir-hint'
                    }
                    className={buildInputClassName(
                      subdirError !== undefined,
                      'font-mono text-xs',
                    )}
                  />
                  <p
                    id="new-project-subdir-hint"
                    className="text-[11px] leading-4 text-muted-foreground"
                  >
                    Relative subfolder for generated assets (use{' '}
                    <code className="font-mono text-foreground">.</code> or{' '}
                    <code className="font-mono text-foreground">outputs</code>).
                  </p>
                  <FieldErrorText
                    id="new-project-subdir-error"
                    message={subdirError}
                    testId="new-project-subdir-error"
                  />
                </div>
              </div>

              <div
                data-testid="clean-repo-guarantee-note"
                className="flex items-start gap-2.5 rounded-md border border-border bg-muted px-3 py-2 text-xs text-secondary-foreground"
              >
                <ShieldCheck
                  className="mt-0.5 h-4 w-4 shrink-0 text-status-success"
                  aria-hidden="true"
                />
                <span>{CLEAN_REPO_GUARANTEE_NOTE}</span>
              </div>

              <div className="flex items-center justify-end gap-2 pt-1">
                <Button
                  type="submit"
                  variant="primary"
                  disabled={submitting}
                  testId="create-project-submit"
                >
                  <FolderPlus className="h-3.5 w-3.5" aria-hidden="true" />
                  <span>
                    {submitting
                      ? 'Creating Project...'
                      : 'Open Folder / Create Project'}
                  </span>
                </Button>
              </div>
            </form>
          </Panel>
        ) : null}

        <Panel title="Recent & Saved Projects" testId="recent-projects-panel">
          <div className="space-y-3">
            <p className="text-[11px] text-muted-foreground">
              Ordered by most recently updated. Removing a project removes only
              Prometheon metadata — files on disk are never deleted.
            </p>

            {loading ? (
              <p
                data-testid="projects-loading"
                className="py-4 text-xs text-muted-foreground"
              >
                Loading saved project workspaces...
              </p>
            ) : sortedProjects.length === 0 ? (
              <div
                data-testid="projects-empty-state"
                className="space-y-2 rounded-lg border border-dashed border-border bg-muted/60 p-6 text-center"
              >
                <p className="text-sm font-medium text-foreground">
                  No project workspaces yet
                </p>
                <p className="text-xs text-muted-foreground">
                  Bind any local writable folder above to launch your first Base
                  Flow workspace.
                </p>
              </div>
            ) : (
              <div className="space-y-3" data-testid="projects-list">
                {sortedProjects.map((project) => {
                  const primaryFolder = getPrimaryFolder(project);
                  const gitBranch = primaryFolder?.git_branch ?? null;
                  const hasGitBranch =
                    gitBranch !== null && gitBranch.trim().length > 0;
                  const primaryAccess = primaryFolder?.access ?? 'ReadWrite';
                  const accessMeta = getFolderAccessMeta(primaryAccess);
                  const isActive = activeProjectId === project.id;
                  const isDeleting = deletingProjectId === project.id;

                  return (
                    <article
                      key={project.id}
                      data-testid={`project-card-${project.id}`}
                      className={
                        isActive
                          ? 'rounded-lg border border-primary/50 bg-card p-4 shadow-2xs transition-colors'
                          : 'rounded-lg border border-border bg-muted/40 p-4 transition-colors hover:border-border-strong'
                      }
                    >
                      <div className="flex flex-wrap items-start justify-between gap-4">
                        <div className="min-w-0 flex-1 space-y-2">
                          <div className="flex flex-wrap items-center gap-2">
                            <FolderGit2
                              className="h-4 w-4 shrink-0 text-primary"
                              aria-hidden="true"
                            />
                            <h2 className="truncate text-sm font-semibold text-foreground">
                              {project.name}
                            </h2>
                            {isActive ? (
                              <Badge tone="info">Active</Badge>
                            ) : null}
                          </div>

                          {project.description.trim().length > 0 ? (
                            <p className="text-xs leading-relaxed text-muted-foreground">
                              {project.description}
                            </p>
                          ) : null}

                          <div className="flex flex-wrap items-center gap-2">
                            <Badge
                              tone="neutral"
                              testId={`project-root-badge-${project.id}`}
                              className="max-w-full font-mono text-[11px] text-secondary-foreground"
                            >
                              <Folder
                                className="h-3 w-3 shrink-0 text-primary"
                                aria-hidden="true"
                              />
                              <span className="truncate">
                                {project.root_path}
                              </span>
                            </Badge>

                            {hasGitBranch ? (
                              <Badge
                                tone="info"
                                testId={`project-git-badge-${project.id}`}
                              >
                                <GitBranch
                                  className="h-3 w-3 shrink-0"
                                  aria-hidden="true"
                                />
                                <span>{gitBranch}</span>
                              </Badge>
                            ) : (
                              <Badge
                                tone="neutral"
                                testId={`project-git-badge-${project.id}`}
                              >
                                <HardDrive
                                  className="h-3 w-3 shrink-0"
                                  aria-hidden="true"
                                />
                                <span>Non-Git folder</span>
                              </Badge>
                            )}

                            <Badge
                              tone={accessMeta.tone}
                              testId={`project-access-badge-${project.id}`}
                            >
                              {accessMeta.label}
                            </Badge>

                            <span
                              data-testid={`project-updated-${project.id}`}
                              className="inline-flex items-center gap-1 text-[11px] tabular-nums text-muted-foreground"
                            >
                              <Clock
                                className="h-3 w-3 shrink-0 text-muted-foreground"
                                aria-hidden="true"
                              />
                              <span>
                                {`Updated ${formatUtcTimestamp(project.updated_at_utc_ms)}`}
                              </span>
                            </span>
                          </div>
                        </div>

                        <div className="flex shrink-0 items-center gap-2">
                          <Button
                            variant="primary"
                            size="sm"
                            onClick={(): void => {
                              void runOpenProject(project.id);
                            }}
                            testId={`open-project-${project.id}`}
                          >
                            <span>Open Workspace</span>
                            <ArrowRight
                              className="h-3.5 w-3.5"
                              aria-hidden="true"
                            />
                          </Button>
                          <Button
                            variant="danger"
                            size="sm"
                            disabled={isDeleting}
                            onClick={(): void => {
                              void runDeleteProject(project.id);
                            }}
                            title="Removes only Prometheon metadata — files on disk are never deleted"
                            testId={`remove-project-${project.id}`}
                          >
                            <Trash2 className="h-3 w-3" aria-hidden="true" />
                            <span>
                              {isDeleting ? 'Removing...' : 'Remove Metadata'}
                            </span>
                          </Button>
                        </div>
                      </div>
                    </article>
                  );
                })}
              </div>
            )}
          </div>
        </Panel>
      </div>

      <FolderPickerModal
        isOpen={isFolderPickerOpen}
        title="Select Workspace Root Folder"
        initialPath={rootPath.trim().length > 0 ? rootPath.trim() : undefined}
        requireWritable={true}
        onBrowse={browseHandler}
        onCreateFolder={createFolderHandler}
        onSelect={(selectedPath, suggestedName): void => {
          setRootPath(selectedPath);
          clearLocalFieldError('root_path');
          if (name.trim().length === 0 && suggestedName.trim().length > 0) {
            setName(suggestedName);
            clearLocalFieldError('name');
          }
          setIsFolderPickerOpen(false);
        }}
        onClose={(): void => {
          setIsFolderPickerOpen(false);
        }}
      />
    </main>
  );
}
