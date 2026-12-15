import { useMemo, useState } from 'react';
import type { ChangeEvent, FormEvent, ReactElement } from 'react';
import type {
  BrowseDirectoryResponse,
  CheckDirectoryResponse,
  CreateProjectRequest,
  Project,
  ProjectId,
} from '@prometheon/contracts';
import {
  ActionMenu,
  Badge,
  Button,
  DropdownMenuItem,
  ErrorBanner,
  FieldErrorText,
  FolderPickerModal,
  PageContainer,
  PageHeader,
  Panel,
  SectionHeading,
} from '@prometheon/ui';
import {
  ArrowRight,
  Clock,
  Folder,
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
  readonly onCheckDirectory?:
    | ((path: string) => Promise<CheckDirectoryResponse>)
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
    onCheckDirectory,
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
      className="prometheon-sidebar-scroll flex-1 overflow-y-auto bg-background text-foreground"
    >
      <PageContainer width="default">
        <PageHeader
          title="Projects"
          meta={
            <span
              data-testid="project-count-badge"
              className="text-[13px] tabular-nums text-muted-foreground"
            >
              {`${String(sortedProjects.length)} saved`}
            </span>
          }
          description={
            <>
              Bind a local folder as the place deliverables land, then set up
              its flows and agents.{' '}
              <span
                data-testid="project-home-zero-credential-pill"
                className="inline-flex items-center gap-1 text-status-success"
              >
                <ShieldCheck
                  className="h-3.5 w-3.5 shrink-0"
                  aria-hidden="true"
                />
                <span>Host-Native · Zero Credentials</span>
              </span>
            </>
          }
          actions={
            <Button
              variant={isCreateFormVisible ? 'secondary' : 'primary'}
              size="sm"
              onClick={(): void => {
                setShowCreateForm((prev) => !prev);
              }}
              testId="toggle-new-project-form"
            >
              <FolderPlus className="h-3.5 w-3.5" aria-hidden="true" />
              <span>
                {isCreateFormVisible ? 'Hide new project form' : 'Open folder'}
              </span>
            </Button>
          }
        />

        <ErrorBanner
          title="Project Workspace Error"
          messages={errorBannerMessages}
          onDismiss={handleDismissError}
          testId="project-home-error-banner"
        />

        {isCreateFormVisible ? (
          <Panel title="Open a folder as a project" testId="new-project-form-panel">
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
                    <span>Project name</span>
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
                    <span>Workspace root folder</span>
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
                    Asset output subfolder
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
                className="flex items-start gap-2 text-xs text-muted-foreground"
              >
                <ShieldCheck
                  className="mt-0.5 h-3.5 w-3.5 shrink-0 text-status-success"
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
                    {submitting ? 'Creating project...' : 'Create project'}
                  </span>
                </Button>
              </div>
            </form>
          </Panel>
        ) : null}

        <section data-testid="recent-projects-panel" className="space-y-3">
          <div className="space-y-1">
            <SectionHeading title="Recent projects" />
            <p className="text-xs text-muted-foreground">
              Most recently updated first. Removing a project only removes
              Prometheon metadata — files on disk are never deleted.
            </p>
          </div>

            {loading ? (
              <p
                data-testid="projects-loading"
                className="py-4 text-xs text-muted-foreground"
              >
                Loading saved project workspaces...
              </p>
            ) : sortedProjects.length === 0 ? (
              <p
                data-testid="projects-empty-state"
                className="text-[13px] text-muted-foreground"
              >
                No projects yet. Open any writable local folder to start your
                first one.
              </p>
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
                  const isUnavailable = project.available === false;

                  return (
                    <article
                      key={project.id}
                      data-testid={`project-card-${project.id}`}
                      data-available={isUnavailable ? 'false' : 'true'}
                      className={
                        isActive
                          ? 'rounded-lg border border-border bg-card p-4 shadow-card ring-1 ring-primary/50 transition-[border-color,box-shadow]'
                          : 'rounded-lg border border-border bg-card p-4 shadow-card transition-[border-color,box-shadow] hover:border-border-strong'
                      }
                    >
                      <div className="flex flex-wrap items-start justify-between gap-4">
                        <div className="min-w-0 flex-1 space-y-2">
                          <div className="flex flex-wrap items-center gap-2">
                            <h2 className="truncate text-sm font-semibold tracking-tight text-foreground">
                              {project.name}
                            </h2>
                            {isActive ? (
                              <Badge tone="info">Active</Badge>
                            ) : null}
                            {isUnavailable ? (
                              <span
                                data-testid={`project-unavailable-${project.id}`}
                                className="text-xs text-muted-foreground"
                              >
                                Folder unavailable
                              </span>
                            ) : null}
                          </div>

                          {project.description.trim().length > 0 ? (
                            <p className="text-xs leading-relaxed text-muted-foreground">
                              {project.description}
                            </p>
                          ) : null}

                          <div className="flex flex-wrap items-center gap-2">
                            <span
                              data-testid={`project-root-badge-${project.id}`}
                              title={project.root_path}
                              className="inline-flex min-w-0 max-w-full items-center gap-1 font-mono text-[11px] text-muted-foreground"
                            >
                              <Folder
                                className="h-3 w-3 shrink-0"
                                aria-hidden="true"
                              />
                              <span className="truncate">
                                {project.root_path}
                              </span>
                            </span>

                            <span
                              data-testid={`project-git-badge-${project.id}`}
                              className="inline-flex items-center gap-1 text-[11px] text-muted-foreground"
                            >
                              {hasGitBranch ? (
                                <>
                                  <GitBranch
                                    className="h-3 w-3 shrink-0"
                                    aria-hidden="true"
                                  />
                                  <span className="font-mono">{gitBranch}</span>
                                </>
                              ) : (
                                <>
                                  <HardDrive
                                    className="h-3 w-3 shrink-0"
                                    aria-hidden="true"
                                  />
                                  <span>Non-Git folder</span>
                                </>
                              )}
                            </span>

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

                        <div className="flex shrink-0 items-center gap-1">
                          <Button
                            variant="secondary"
                            size="sm"
                            onClick={(): void => {
                              void runOpenProject(project.id);
                            }}
                            testId={`open-project-${project.id}`}
                          >
                            <span>Open workspace</span>
                            <ArrowRight
                              className="h-3.5 w-3.5"
                              aria-hidden="true"
                            />
                          </Button>
                          {isDeleting ? (
                            <span className="px-2 text-[11px] text-muted-foreground">
                              Removing...
                            </span>
                          ) : (
                            <ActionMenu
                              ariaLabel={`More actions for ${project.name}`}
                              testId={`project-menu-${project.id}`}
                            >
                              <DropdownMenuItem
                                destructive
                                testId={`remove-project-${project.id}`}
                                onSelect={(): void => {
                                  void runDeleteProject(project.id);
                                }}
                              >
                                <span>Remove metadata</span>
                                <Trash2 aria-hidden="true" />
                              </DropdownMenuItem>
                            </ActionMenu>
                          )}
                        </div>
                      </div>
                    </article>
                  );
                })}
              </div>
            )}
        </section>
      </PageContainer>

      <FolderPickerModal
        isOpen={isFolderPickerOpen}
        title="Select Workspace Root Folder"
        initialPath={rootPath.trim().length > 0 ? rootPath.trim() : undefined}
        requireWritable={true}
        onBrowse={browseHandler}
        onCheckFolder={onCheckDirectory}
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
