import { useMemo, useState } from 'react';
import type { ChangeEvent, FormEvent, ReactElement } from 'react';
import type { BrowseDirectoryResponse, CheckDirectoryResponse, CreateProjectRequest, Project, ProjectId } from '@prometheon/contracts';
import { Button, FieldErrorText, FolderPickerModal, getLocale, part, translate, useI18n } from '@prometheon/ui';
import { buildInputClassName, extractSubmissionError, mergeFieldErrors } from '../workspace/shared';

/** A field of the new project form, by its name on the wire. */
export type NewProjectField = 'name' | 'root_path' | 'description' | 'asset_output_subdir';

export interface ProjectEditorInput {
  readonly projectErrorMessage?: string | null | undefined;
  readonly projectFieldErrors?: Readonly<Record<string, string>> | undefined;
  readonly onCreateProject: (req: CreateProjectRequest) => Promise<Project | null | void>;
  readonly onDeleteProject: (projectId: ProjectId) => Promise<boolean | void> | void;
  readonly onClearProjectErrors?: (() => void) | undefined;
}

/** Making and removing projects from Home: the form's fields, its folder picker and one error line. */
export interface ProjectEditor {
  /** This form's own error, else the one the app passed in; `null` when there is none. */
  readonly errorMessage: string | null;
  readonly dismissError: () => void;
  /** Open when asked for, and while a field has an error. */
  readonly visible: boolean;
  readonly toggle: () => void;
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
  readonly setPickerOpen: (open: boolean) => void;
  /** The project being removed. */
  readonly deletingProjectId: ProjectId | null;
  readonly deleteProject: (projectId: ProjectId) => Promise<void>;
}

export function useProjectEditor(input: ProjectEditorInput): ProjectEditor {
  const { projectErrorMessage, projectFieldErrors, onCreateProject, onDeleteProject, onClearProjectErrors } = input;
  const { t } = useI18n();
  const [showNewProjectForm, setShowNewProjectForm] = useState<boolean>(false);
  const [isFolderPickerOpen, setIsFolderPickerOpen] = useState<boolean>(false);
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

  const mergedFieldErrors = useMemo<Record<string, string>>(
    () => mergeFieldErrors(projectFieldErrors, localFieldErrors),
    [projectFieldErrors, localFieldErrors],
  );

  const hasCreateFieldError =
    mergedFieldErrors['name'] !== undefined ||
    mergedFieldErrors['root_path'] !== undefined ||
    mergedFieldErrors['description'] !== undefined ||
    mergedFieldErrors['asset_output_subdir'] !== undefined;

  const resolvedErrorMessage =
    localErrorMessage ??
    (projectErrorMessage !== undefined &&
    projectErrorMessage !== null &&
    projectErrorMessage.trim().length > 0
      ? projectErrorMessage
      : null);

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
    onClearProjectErrors?.();
  }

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
      });
      if (created !== null && created !== undefined) {
        setName('');
        setRootPath('');
        setDescription('');
        setAssetOutputSubdir('outputs');
        setShowNewProjectForm(false);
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
    visible: showNewProjectForm || hasCreateFieldError,
    toggle: (): void => { setShowNewProjectForm((prev) => !prev); },
    close: (): void => { setShowNewProjectForm(false); },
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
    setPickerOpen: setIsFolderPickerOpen,
    deletingProjectId,
    deleteProject: runDeleteProject,
  };
}

/** The new project form: its folder (with Browse), name, description and output folder; nothing while closed. */
export function NewProjectFormPanel(props: { readonly editor: ProjectEditor }): ReactElement | null {
  const { editor } = props;
  const { t } = useI18n();
  if (!editor.visible) return null;
  const submittingProject = editor.submitting;
  const nameError = editor.fieldErrors['name'];
  const rootPathError = editor.fieldErrors['root_path'];
  const descriptionError = editor.fieldErrors['description'];
  const subdirError = editor.fieldErrors['asset_output_subdir'];

  function handleProjectFormSubmit(event: FormEvent<HTMLFormElement>): void {
    event.preventDefault();
    void editor.submit();
  }

  return (
    <section
      {...part('card')}
      data-testid="new-project-form-panel"
      aria-labelledby="home-new-project-heading"
      className="rounded-lg border border-border bg-card p-5 shadow-card"
    >
      <div className="mb-4 space-y-0.5">
        <h2
          id="home-new-project-heading"
          className="text-sm font-semibold tracking-tight text-card-foreground"
        >
          {t('home.newProject.title')}
        </h2>
        <p className="text-xs text-muted-foreground">
          {t('home.newProject.note')}
        </p>
      </div>

      <form
        onSubmit={handleProjectFormSubmit}
        noValidate
        className="space-y-4"
        data-testid="new-project-form"
      >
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
                {...part('field', { state: { invalid: rootPathError !== undefined } })}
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
                  editor.setPickerOpen(true);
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
              {...part('field', { state: { invalid: nameError !== undefined } })}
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
              {...part('field', { state: { invalid: descriptionError !== undefined } })}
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
              {...part('field', { state: { invalid: subdirError !== undefined } })}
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

        <div className="flex items-center justify-end gap-2">
          <Button
            type="button"
            variant="ghost"
            size="md"
            onClick={(): void => {
              editor.close();
            }}
          >
            {t('home.cancel')}
          </Button>
          <Button
            type="submit"
            variant="secondary"
            size="md"
            disabled={submittingProject}
            testId="create-project-submit"
          >
            {t(submittingProject ? 'home.newProject.creating' : 'home.newProject.create')}
          </Button>
        </div>
      </form>
    </section>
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
    | ((parentPath: string, name: string) => Promise<BrowseDirectoryResponse>)
    | undefined;
}

/** The folder picker of the new project form; a folder picked fills its root, and its name when empty. */
export function ProjectRootPicker(props: ProjectRootPickerProps): ReactElement {
  const { editor, onBrowseDirectory, onCheckDirectory, onCreateDirectory } = props;
  const { t } = useI18n();

  const browseHandler = useMemo(
    () =>
      onBrowseDirectory ??
      ((): Promise<BrowseDirectoryResponse> =>
        Promise.reject(
          new Error(
            translate(getLocale(), 'home.newProject.noDaemon'),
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
    <FolderPickerModal
      isOpen={editor.pickerOpen}
      title={t('home.newProject.pickRoot')}
      initialPath={editor.rootPath.trim().length > 0 ? editor.rootPath.trim() : undefined}
      requireWritable={true}
      onBrowse={browseHandler}
      onCheckFolder={onCheckDirectory}
      onCreateFolder={createFolderHandler}
      onSelect={(selectedPath, suggestedName): void => {
        editor.setRootPath(selectedPath);
        editor.clearFieldError('root_path');
        if (editor.name.trim().length === 0 && suggestedName.trim().length > 0) {
          editor.setName(suggestedName);
          editor.clearFieldError('name');
        }
        editor.setPickerOpen(false);
      }}
      onClose={(): void => {
        editor.setPickerOpen(false);
      }}
    />
  );
}
