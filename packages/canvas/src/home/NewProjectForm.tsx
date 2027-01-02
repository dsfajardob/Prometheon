import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import type { ChangeEvent, FormEvent, ReactElement } from 'react';
import type {
  BrowseDirectoryResponse,
  CheckDirectoryResponse,
  CreateProjectRequest,
  Project,
  ProjectId,
} from '@prometheon/contracts';
import { useProjectStore } from '@prometheon/domain';
import {
  Button,
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
  ErrorBanner,
  FieldErrorText,
  FolderPickerModal,
  getLocale,
  part,
  translate,
  useI18n,
} from '@prometheon/ui';
import type { CreateFolderOptions } from '@prometheon/ui';
import {
  deriveFolderName,
  findMatchingProjectByPath,
  isNativeFolderPickerAvailable,
  pickNativeFolder,
  resolveDefaultWorkspaceInitialPath,
} from '../projects/nativeFolderPicker';
import {
  buildInputClassName,
  extractSubmissionError,
  isProjectRootErrorKey,
  mergeFieldErrors,
  resolveProjectFormErrors,
} from '../workspace/shared';

/** A field of the new project form, by its name on the wire. */
export type NewProjectField =
  | 'name'
  | 'root_path'
  | 'description'
  | 'asset_output_subdir';

type FolderPickerMode = 'entry' | 'form';

export interface ProjectEditorInput {
  readonly projects?: readonly Project[] | undefined;
  readonly projectErrorMessage?: string | null | undefined;
  readonly projectFieldErrors?: Readonly<Record<string, string>> | undefined;
  readonly onOpenProject?:
    | ((projectId: ProjectId) => void | Promise<void>)
    | undefined;
  readonly onCreateProject: (
    req: CreateProjectRequest,
  ) => Promise<Project | null | void>;
  readonly onDeleteProject: (
    projectId: ProjectId,
  ) => Promise<boolean | void> | void;
  readonly onClearProjectErrors?: (() => void) | undefined;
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
    | ((
        parentPath: string,
        name: string,
        options?: CreateFolderOptions,
      ) => Promise<BrowseDirectoryResponse>)
    | undefined;
}

/** Explorer-first project creation and removal state: folder explorer, centered create dialog, and errors. */
export interface ProjectEditor {
  /** This form's own error, else the one the app passed in; `null` when there is none. */
  readonly errorMessage: string | null;
  readonly dismissError: () => void;
  /** True while the Create Project dialog is visible. */
  readonly visible: boolean;
  /** Launches the native OS explorer (Tauri) or `FolderPickerModal` (web) to open or create a project. */
  readonly openExplorer: () => void;
  /** Launches the native OS explorer or `FolderPickerModal` from inside the Create Project dialog. */
  readonly browseForForm: () => void;
  readonly close: () => void;
  readonly name: string;
  readonly setName: (value: string) => void;
  readonly rootPath: string;
  readonly setRootPath: (value: string) => void;
  readonly description: string;
  readonly setDescription: (value: string) => void;
  readonly assetOutputSubdir: string;
  readonly setAssetOutputSubdir: (value: string) => void;
  /** The app's field errors with this form's own on top. */
  readonly fieldErrors: Readonly<Record<string, string>>;
  readonly clearFieldError: (field: NewProjectField) => void;
  readonly submitting: boolean;
  readonly submit: () => Promise<void>;
  readonly pickerOpen: boolean;
  readonly pickerInitialPath: string | undefined;
  readonly closePicker: () => void;
  readonly handleModalFolderSelected: (
    selectedPath: string,
    suggestedName: string,
  ) => void;
  /** The project being removed. */
  readonly deletingProjectId: ProjectId | null;
  readonly deleteProject: (projectId: ProjectId) => Promise<void>;
}

export function useProjectEditor(input: ProjectEditorInput): ProjectEditor {
  const {
    projects,
    projectErrorMessage,
    projectFieldErrors,
    onOpenProject,
    onCreateProject,
    onDeleteProject,
    onClearProjectErrors,
    onBrowseDirectory,
    onCheckDirectory,
  } = input;
  const { t } = useI18n();
  const [showNewProjectDialog, setShowNewProjectDialog] =
    useState<boolean>(false);
  const [isFolderPickerOpen, setIsFolderPickerOpen] = useState<boolean>(false);
  const [pickerMode, setPickerMode] = useState<FolderPickerMode>('entry');
  const [pickerInitialPath, setPickerInitialPath] = useState<
    string | undefined
  >(undefined);
  const [name, setName] = useState<string>('');
  const [rootPath, setRootPath] = useState<string>('');
  const [description, setDescription] = useState<string>('');
  const [assetOutputSubdir, setAssetOutputSubdir] = useState<string>('outputs');
  const [submittingProject, setSubmittingProject] = useState<boolean>(false);
  const [deletingProjectId, setDeletingProjectId] = useState<ProjectId | null>(
    null,
  );
  const [localErrorMessage, setLocalErrorMessage] = useState<string | null>(
    null,
  );
  const [localFieldErrors, setLocalFieldErrors] = useState<
    Record<string, string>
  >({});
  const [clearedPropErrorState, setClearedPropErrorState] = useState<{
    readonly source: Readonly<Record<string, string>> | undefined;
    readonly fields: ReadonlySet<string>;
  }>({ source: undefined, fields: new Set() });

  const mountedRef = useRef<boolean>(true);
  const pickingNativeRef = useRef<boolean>(false);
  const lastAutoNameRef = useRef<string>('');

  useEffect(() => {
    mountedRef.current = true;
    return (): void => {
      mountedRef.current = false;
    };
  }, []);

  const visiblePropFieldErrors = useMemo<Readonly<Record<string, string>> | undefined>(() => {
    const cleared =
      clearedPropErrorState.source === projectFieldErrors
        ? clearedPropErrorState.fields
        : null;
    if (projectFieldErrors === undefined || cleared === null || cleared.size === 0) {
      return projectFieldErrors;
    }
    return Object.fromEntries(
      Object.entries(projectFieldErrors).filter(
        ([key]) => !cleared.has(isProjectRootErrorKey(key) ? 'root_path' : key),
      ),
    );
  }, [projectFieldErrors, clearedPropErrorState]);

  const mergedFieldErrors = useMemo<Record<string, string>>(
    () => mergeFieldErrors(visiblePropFieldErrors, localFieldErrors),
    [visiblePropFieldErrors, localFieldErrors],
  );

  const resolvedErrorMessage =
    localErrorMessage ??
    (projectErrorMessage !== undefined &&
    projectErrorMessage !== null &&
    projectErrorMessage.trim().length > 0
      ? projectErrorMessage
      : null);

  const clearLocalFieldError = useCallback(
    (field: NewProjectField): void => {
      setLocalFieldErrors((prev) => {
        const entries = Object.entries(prev);
        const kept = entries.filter(
          ([key]) => (isProjectRootErrorKey(key) ? 'root_path' : key) !== field,
        );
        return kept.length === entries.length ? prev : Object.fromEntries(kept);
      });
      if (projectFieldErrors !== undefined) {
        setClearedPropErrorState((prev) => {
          const base = prev.source === projectFieldErrors ? prev.fields : new Set<string>();
          if (base.has(field)) return prev;
          return { source: projectFieldErrors, fields: new Set([...base, field]) };
        });
      }
    },
    [projectFieldErrors],
  );

  const handleDismissError = useCallback((): void => {
    setLocalErrorMessage(null);
    setLocalFieldErrors({});
    onClearProjectErrors?.();
  }, [onClearProjectErrors]);

  const closeDialog = useCallback((): void => {
    setShowNewProjectDialog(false);
    setIsFolderPickerOpen(false);
    setLocalErrorMessage(null);
    setLocalFieldErrors({});
    onClearProjectErrors?.();
  }, [onClearProjectErrors]);

  const openDialogWithDraft = useCallback(
    (
      nextRootPath: string,
      suggestedName: string,
      writableWarning: string | null,
    ): void => {
      const derivedName =
        suggestedName.trim().length > 0
          ? suggestedName.trim()
          : nextRootPath.trim().length > 0
            ? deriveFolderName(nextRootPath)
            : '';
      lastAutoNameRef.current = derivedName;
      setRootPath(nextRootPath);
      setName(derivedName);
      setDescription('');
      setAssetOutputSubdir('outputs');
      setLocalErrorMessage(null);
      setLocalFieldErrors(
        writableWarning !== null ? { root_path: writableWarning } : {},
      );
      onClearProjectErrors?.();
      setShowNewProjectDialog(true);
    },
    [onClearProjectErrors],
  );

  const applyPickedFolderToForm = useCallback(
    (
      selectedPath: string,
      suggestedName: string,
      writableWarning: string | null,
    ): void => {
      const derivedName =
        suggestedName.trim().length > 0
          ? suggestedName.trim()
          : deriveFolderName(selectedPath);
      setRootPath(selectedPath);
      setLocalErrorMessage(null);
      onClearProjectErrors?.();
      setLocalFieldErrors((prev) => {
        const next: Record<string, string> = {};
        for (const [key, value] of Object.entries(prev)) {
          if (key !== 'root_path' && key !== 'name') {
            next[key] = value;
          }
        }
        if (writableWarning !== null) {
          next['root_path'] = writableWarning;
        }
        return next;
      });
      setName((prevName) => {
        const trimmedPrev = prevName.trim();
        if (trimmedPrev.length === 0 || trimmedPrev === lastAutoNameRef.current) {
          lastAutoNameRef.current = derivedName;
          return derivedName;
        }
        return prevName;
      });
    },
    [onClearProjectErrors],
  );

  const resolveEntryPickedFolder = useCallback(
    async (
      pickedPath: string,
      suggestedName: string,
      shouldCheckWritability: boolean,
    ): Promise<void> => {
      let resolvedPath = pickedPath;
      let writableWarning: string | null = null;
      if (shouldCheckWritability && onCheckDirectory !== undefined) {
        try {
          const checked = await onCheckDirectory(pickedPath);
          if (!mountedRef.current) {
            return;
          }
          resolvedPath = checked.canonical_path;
          if (!checked.is_writable_on_disk) {
            writableWarning = translate(getLocale(), 'ui.folder.readOnlyWarning');
          }
        } catch {
          if (!mountedRef.current) {
            return;
          }
        }
      }

      const knownProjects =
        projects ?? useProjectStore.getState().projects;
      const existing = findMatchingProjectByPath(knownProjects, [
        pickedPath,
        resolvedPath,
      ]);
      if (existing !== undefined && onOpenProject !== undefined) {
        setShowNewProjectDialog(false);
        setIsFolderPickerOpen(false);
        setLocalErrorMessage(null);
        setLocalFieldErrors({});
        onClearProjectErrors?.();
        void onOpenProject(existing.id);
        return;
      }

      const finalName =
        resolvedPath === pickedPath && suggestedName.trim().length > 0
          ? suggestedName
          : deriveFolderName(resolvedPath);
      openDialogWithDraft(resolvedPath, finalName, writableWarning);
    },
    [onCheckDirectory, onClearProjectErrors, onOpenProject, openDialogWithDraft, projects],
  );

  const openModalOrFallbackForm = useCallback(
    (mode: FolderPickerMode, initialPath: string | undefined): void => {
      if (onBrowseDirectory !== undefined) {
        setPickerMode(mode);
        setPickerInitialPath(initialPath);
        setIsFolderPickerOpen(true);
        return;
      }
      if (mode === 'entry') {
        openDialogWithDraft('', '', null);
      } else {
        setPickerMode('form');
        setPickerInitialPath(initialPath);
        setIsFolderPickerOpen(true);
      }
    },
    [onBrowseDirectory, openDialogWithDraft],
  );

  const runNativePick = useCallback(
    async (
      mode: FolderPickerMode,
      initialPath: string | undefined,
    ): Promise<void> => {
      if (pickingNativeRef.current) {
        return;
      }
      pickingNativeRef.current = true;
      try {
        const result = await pickNativeFolder({
          initialPath,
          title: translate(getLocale(), 'home.newProject.pickRoot'),
        });
        if (!mountedRef.current) {
          return;
        }
        switch (result.kind) {
          case 'cancelled':
          case 'busy':
            return;
          case 'fallback':
            openModalOrFallbackForm(mode, initialPath);
            return;
          case 'picked':
            if (mode === 'entry') {
              await resolveEntryPickedFolder(
                result.path,
                deriveFolderName(result.path),
                true,
              );
              return;
            }
            if (onCheckDirectory !== undefined) {
              try {
                const checked = await onCheckDirectory(result.path);
                if (!mountedRef.current) {
                  return;
                }
                applyPickedFolderToForm(
                  checked.canonical_path,
                  deriveFolderName(checked.canonical_path),
                  checked.is_writable_on_disk
                    ? null
                    : translate(getLocale(), 'ui.folder.readOnlyWarning'),
                );
                return;
              } catch {
                if (!mountedRef.current) {
                  return;
                }
              }
            }
            applyPickedFolderToForm(
              result.path,
              deriveFolderName(result.path),
              null,
            );
            return;
          default:
            result satisfies never;
        }
      } finally {
        pickingNativeRef.current = false;
      }
    },
    [
      applyPickedFolderToForm,
      onCheckDirectory,
      openModalOrFallbackForm,
      resolveEntryPickedFolder,
    ],
  );

  const openExplorer = useCallback((): void => {
    const initialPath = resolveDefaultWorkspaceInitialPath(undefined);
    if (isNativeFolderPickerAvailable()) {
      void runNativePick('entry', initialPath);
      return;
    }
    openModalOrFallbackForm('entry', initialPath);
  }, [openModalOrFallbackForm, runNativePick]);

  const browseForForm = useCallback((): void => {
    const initialPath = resolveDefaultWorkspaceInitialPath(rootPath);
    if (isNativeFolderPickerAvailable()) {
      void runNativePick('form', initialPath);
      return;
    }
    openModalOrFallbackForm('form', initialPath);
  }, [openModalOrFallbackForm, rootPath, runNativePick]);

  const handleModalFolderSelected = useCallback(
    (selectedPath: string, suggestedName: string): void => {
      setIsFolderPickerOpen(false);
      if (pickerMode === 'entry') {
        void resolveEntryPickedFolder(selectedPath, suggestedName, false);
        return;
      }
      applyPickedFolderToForm(selectedPath, suggestedName, null);
    },
    [applyPickedFolderToForm, pickerMode, resolveEntryPickedFolder],
  );

  const closePicker = useCallback((): void => {
    setIsFolderPickerOpen(false);
  }, []);

  async function submitCreateProject(): Promise<void> {
    const trimmedName = name.trim();
    const trimmedRootPath = rootPath.trim();
    const trimmedDescription = description.trim();
    const trimmedSubdir = assetOutputSubdir.trim();

    const validationErrors: Record<string, string> = {};
    if (trimmedName.length === 0) {
      validationErrors['name'] = t('home.newProject.nameRequired');
    }
    if (trimmedRootPath.length === 0) {
      validationErrors['root_path'] = t('home.newProject.rootRequired');
    }

    if (Object.keys(validationErrors).length > 0) {
      setLocalFieldErrors(validationErrors);
      setLocalErrorMessage(t('home.newProject.fixFields'));
      return;
    }

    setLocalErrorMessage(null);
    setLocalFieldErrors({});
    onClearProjectErrors?.();
    setSubmittingProject(true);

    try {
      const created = await onCreateProject({
        name: trimmedName,
        description: trimmedDescription,
        root_path: trimmedRootPath,
        asset_output_subdir: trimmedSubdir.length > 0 ? trimmedSubdir : '.',
        init_git: true,
      });
      if (created !== null && created !== undefined) {
        setName('');
        setRootPath('');
        setDescription('');
        setAssetOutputSubdir('outputs');
        lastAutoNameRef.current = '';
        setShowNewProjectDialog(false);
      }
    } catch (err: unknown) {
      const extracted = extractSubmissionError(err);
      setLocalErrorMessage(extracted.errorMessage);
      setLocalFieldErrors(extracted.fieldErrors);
    } finally {
      setSubmittingProject(false);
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

  return {
    errorMessage: resolvedErrorMessage,
    dismissError: handleDismissError,
    visible: showNewProjectDialog,
    openExplorer,
    browseForForm,
    close: closeDialog,
    name,
    setName,
    rootPath,
    setRootPath,
    description,
    setDescription,
    assetOutputSubdir,
    setAssetOutputSubdir,
    fieldErrors: mergedFieldErrors,
    clearFieldError: clearLocalFieldError,
    submitting: submittingProject,
    submit: submitCreateProject,
    pickerOpen: isFolderPickerOpen,
    pickerInitialPath,
    closePicker,
    handleModalFolderSelected,
    deletingProjectId,
    deleteProject: runDeleteProject,
  };
}

/** Portaled, centered Create Project dialog pre-filled from the folder explorer. */
export function NewProjectDialog(props: {
  readonly editor: ProjectEditor;
}): ReactElement | null {
  const { editor } = props;
  const { t } = useI18n();
  if (!editor.visible) return null;

  const submittingProject = editor.submitting;
  const {
    nameError,
    rootPathError,
    descriptionError,
    subdirError,
    bannerMessages,
  } = resolveProjectFormErrors(editor.errorMessage, editor.fieldErrors);

  function handleProjectFormSubmit(event: FormEvent<HTMLFormElement>): void {
    event.preventDefault();
    void editor.submit();
  }

  return (
    <Dialog
      open={editor.visible}
      onOpenChange={(next): void => {
        if (!next && !submittingProject && !editor.pickerOpen) {
          editor.close();
        }
      }}
    >
      <DialogContent
        testId="new-project-form-panel"
        showCloseButton={!submittingProject}
        className="max-w-2xl"
      >
        <DialogHeader>
          <DialogTitle>{t('home.newProject.title')}</DialogTitle>
          <DialogDescription>{t('home.newProject.note')}</DialogDescription>
        </DialogHeader>

        <form
          onSubmit={handleProjectFormSubmit}
          noValidate
          className="flex min-h-0 flex-1 flex-col"
          data-testid="new-project-form"
        >
          <div className="min-h-0 flex-1 space-y-4 overflow-y-auto px-5 py-4">
            {bannerMessages.length > 0 ? (
              <ErrorBanner
                title={t('home.projectError')}
                messages={bannerMessages}
                onDismiss={editor.dismissError}
                testId="new-project-error-banner"
              />
            ) : null}

            <div className="grid grid-cols-1 gap-4 md:grid-cols-2">
              <div className="flex flex-col gap-1.5">
                <label
                  htmlFor="home-new-project-root-path"
                  className="flex items-center gap-1 text-xs font-medium text-foreground"
                >
                  <span>{t('home.newProject.root')}</span>
                  <span aria-hidden="true" className="text-status-error">
                    *
                  </span>
                </label>
                <div className="flex items-stretch gap-2">
                  <input
                    {...part('field', {
                      state: { invalid: rootPathError !== undefined },
                    })}
                    id="home-new-project-root-path"
                    name="root_path"
                    type="text"
                    required
                    value={editor.rootPath}
                    disabled={submittingProject}
                    onChange={(event: ChangeEvent<HTMLInputElement>): void => {
                      editor.setRootPath(event.currentTarget.value);
                      editor.clearFieldError('root_path');
                    }}
                    placeholder={t('home.newProject.rootPlaceholder')}
                    aria-invalid={rootPathError !== undefined}
                    aria-describedby={
                      rootPathError !== undefined
                        ? 'home-new-project-root-path-hint new-project-root-path-error'
                        : 'home-new-project-root-path-hint'
                    }
                    className={buildInputClassName(
                      rootPathError !== undefined,
                      'font-mono text-xs',
                    )}
                  />
                  {/* Raw button so it stretches to the field's height. */}
                  <button
                    {...part('button', { variant: 'secondary', size: 'md' })}
                    type="button"
                    disabled={submittingProject}
                    data-testid="browse-root-folder-button"
                    onClick={(): void => {
                      editor.browseForForm();
                    }}
                    className="inline-flex shrink-0 cursor-pointer items-center gap-1.5 rounded-md bg-secondary px-3 text-xs font-medium text-secondary-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50 disabled:cursor-not-allowed disabled:opacity-45"
                  >
                    {t('home.newProject.browse')}
                  </button>
                </div>
                <p
                  id="home-new-project-root-path-hint"
                  className="text-2xs leading-4 text-muted-foreground"
                >
                  {t('home.newProject.rootHint')}
                </p>
                <FieldErrorText
                  id="new-project-root-path-error"
                  message={rootPathError}
                  testId="new-project-root-path-error"
                />
              </div>

              <div className="flex flex-col gap-1.5">
                <label
                  htmlFor="home-new-project-name"
                  className="flex items-center gap-1 text-xs font-medium text-foreground"
                >
                  <span>{t('home.newProject.name')}</span>
                  <span aria-hidden="true" className="text-status-error">
                    *
                  </span>
                </label>
                <input
                  {...part('field', {
                    state: { invalid: nameError !== undefined },
                  })}
                  id="home-new-project-name"
                  name="name"
                  type="text"
                  required
                  value={editor.name}
                  disabled={submittingProject}
                  onChange={(event: ChangeEvent<HTMLInputElement>): void => {
                    editor.setName(event.currentTarget.value);
                    editor.clearFieldError('name');
                  }}
                  placeholder={t('home.newProject.namePlaceholder')}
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

              <div className="flex flex-col gap-1.5">
                <label
                  htmlFor="home-new-project-description"
                  className="text-xs font-medium text-foreground"
                >
                  {t('home.newProject.description')}
                </label>
                <input
                  {...part('field', {
                    state: { invalid: descriptionError !== undefined },
                  })}
                  id="home-new-project-description"
                  name="description"
                  type="text"
                  value={editor.description}
                  disabled={submittingProject}
                  onChange={(event: ChangeEvent<HTMLInputElement>): void => {
                    editor.setDescription(event.currentTarget.value);
                    editor.clearFieldError('description');
                  }}
                  placeholder={t('home.newProject.descriptionPlaceholder')}
                  aria-invalid={descriptionError !== undefined}
                  {...(descriptionError !== undefined
                    ? {
                        'aria-describedby': 'new-project-description-error',
                      }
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

              <div className="flex flex-col gap-1.5">
                <label
                  htmlFor="home-new-project-subdir"
                  className="text-xs font-medium text-foreground"
                >
                  {t('home.newProject.subdir')}
                </label>
                <input
                  {...part('field', {
                    state: { invalid: subdirError !== undefined },
                  })}
                  id="home-new-project-subdir"
                  name="asset_output_subdir"
                  type="text"
                  value={editor.assetOutputSubdir}
                  disabled={submittingProject}
                  onChange={(event: ChangeEvent<HTMLInputElement>): void => {
                    editor.setAssetOutputSubdir(event.currentTarget.value);
                    editor.clearFieldError('asset_output_subdir');
                  }}
                  placeholder="outputs"
                  aria-invalid={subdirError !== undefined}
                  {...(subdirError !== undefined
                    ? { 'aria-describedby': 'new-project-subdir-error' }
                    : {})}
                  className={buildInputClassName(
                    subdirError !== undefined,
                    'font-mono text-xs',
                  )}
                />
                <FieldErrorText
                  id="new-project-subdir-error"
                  message={subdirError}
                  testId="new-project-subdir-error"
                />
              </div>
            </div>
          </div>

          <DialogFooter>
            <Button
              type="button"
              variant="ghost"
              size="md"
              disabled={submittingProject}
              onClick={(): void => {
                editor.close();
              }}
            >
              {t('home.cancel')}
            </Button>
            <Button
              type="submit"
              variant="primary"
              size="md"
              disabled={submittingProject}
              testId="create-project-submit"
            >
              {t(
                submittingProject
                  ? 'home.newProject.creating'
                  : 'home.newProject.create',
              )}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}

export interface ProjectRootPickerProps {
  readonly editor: ProjectEditor;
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
    | ((
        parentPath: string,
        name: string,
        options?: CreateFolderOptions,
      ) => Promise<BrowseDirectoryResponse>)
    | undefined;
}

/** The daemon-backed folder picker modal used in web mode or as native fallback. */
export function ProjectRootPicker(props: ProjectRootPickerProps): ReactElement {
  const { editor, onBrowseDirectory, onCheckDirectory, onCreateDirectory } =
    props;
  const { t } = useI18n();

  const browseHandler = useMemo(
    () =>
      onBrowseDirectory ??
      ((): Promise<BrowseDirectoryResponse> =>
        Promise.reject(
          new Error(translate(getLocale(), 'home.newProject.noDaemon')),
        )),
    [onBrowseDirectory],
  );

  return (
    <FolderPickerModal
      isOpen={editor.pickerOpen}
      title={t('home.newProject.pickRoot')}
      initialPath={editor.pickerInitialPath}
      requireWritable={true}
      initGitOnCreate={true}
      onBrowse={browseHandler}
      onCheckFolder={onCheckDirectory}
      onCreateFolder={onCreateDirectory}
      onSelect={editor.handleModalFolderSelected}
      onClose={editor.closePicker}
    />
  );
}

/** Combined overlay host rendering both the Create Project dialog and FolderPickerModal. */
export function AddProjectModalHost(
  props: ProjectRootPickerProps,
): ReactElement {
  return (
    <>
      <NewProjectDialog editor={props.editor} />
      <ProjectRootPicker {...props} />
    </>
  );
}
