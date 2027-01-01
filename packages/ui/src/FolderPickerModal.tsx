import { useCallback, useEffect, useRef, useState } from 'react';
import type { ChangeEvent, FormEvent, KeyboardEvent, ReactElement } from 'react';
import type {
  BrowseFileEntry,
  BrowseWithFilesResponse,
  CheckDirectoryResponse,
  FsDirectoryEntry,
  FsShortcut,
} from '@prometheon/contracts';
import { Button } from './Button';
import { ErrorBanner } from './ErrorBanner';
import { cn } from './classNames';
import { getLocale, translate, useI18n } from './i18n';
import { Dialog, DialogContent } from './overlays/Dialog';
import { part } from './theming/part';

export interface CreateFolderOptions {
  readonly initGit?: boolean | undefined;
}

export interface FolderPickerModalProps {
  readonly isOpen: boolean;
  readonly title?: string | undefined;
  readonly initialPath?: string | undefined;
  readonly requireWritable?: boolean | undefined;
  /** When true, asks `onCreateFolder` to initialize newly created empty folders as a Git repo (`init_git: true`). */
  readonly initGitOnCreate?: boolean | undefined;
  /** Pick a file instead of a folder: a folder opens on a double-click or Enter, a file is chosen and picked. */
  readonly pickFile?: boolean | undefined;
  readonly onBrowse: (
    path?: string,
    includeHidden?: boolean,
  ) => Promise<BrowseWithFilesResponse>;
  readonly onCheckFolder?:
    | ((path: string) => Promise<CheckDirectoryResponse>)
    | undefined;
  readonly onCreateFolder?:
    | ((
        parentPath: string,
        name: string,
        options?: CreateFolderOptions,
      ) => Promise<BrowseWithFilesResponse>)
    | undefined;
  readonly onSelect: (selectedPath: string, suggestedName: string) => void;
  readonly onClose: () => void;
}

interface PathBreadcrumbSegment {
  readonly label: string;
  readonly path: string;
}

function buildBreadcrumbSegments(
  rawPath: string,
): readonly PathBreadcrumbSegment[] {
  const trimmed = rawPath.trim();
  if (trimmed.length === 0) {
    return [];
  }

  if (trimmed.startsWith('/')) {
    const segments: PathBreadcrumbSegment[] = [{ label: '/', path: '/' }];
    const parts = trimmed.split('/').filter((piece) => piece.length > 0);
    let current = '';
    for (const piece of parts) {
      current = `${current}/${piece}`;
      segments.push({ label: piece, path: current });
    }
    return segments;
  }

  const separator = trimmed.includes('\\') ? '\\' : '/';
  const normalized = trimmed.replace(/[\\/]+$/, '');
  const parts = normalized.split(/[\\/]/).filter((piece) => piece.length > 0);
  const segments: PathBreadcrumbSegment[] = [];
  let current = '';
  for (let idx = 0; idx < parts.length; idx += 1) {
    const piece = parts[idx];
    if (piece === undefined) {
      continue;
    }
    if (idx === 0 && /^[A-Za-z]:$/.test(piece)) {
      current = `${piece}${separator}`;
      segments.push({ label: piece, path: current });
    } else if (current.endsWith(separator) || current.length === 0) {
      current = `${current}${piece}`;
      segments.push({ label: piece, path: current });
    } else {
      current = `${current}${separator}${piece}`;
      segments.push({ label: piece, path: current });
    }
  }
  return segments;
}

function deriveFolderBasename(folderPath: string): string {
  const trimmed = folderPath.trim().replace(/[\\/]+$/, '');
  if (trimmed.length === 0) {
    return 'root';
  }
  const parts = trimmed.split(/[\\/]/).filter((piece) => piece.length > 0);
  const last = parts[parts.length - 1];
  return last !== undefined && last.length > 0 ? last : trimmed;
}

function formatErrorMessage(error: unknown): string {
  if (error instanceof Error && error.message.trim().length > 0) {
    return error.message;
  }
  return translate(getLocale(), 'ui.folder.browseFailed');
}

type FolderPickerDialogContentProps = Omit<FolderPickerModalProps, 'isOpen'>;

function FolderPickerDialogContent(
  props: FolderPickerDialogContentProps,
): ReactElement {
  const { t } = useI18n();
  const {
    pickFile = false,
    title = t(pickFile ? 'ui.file.title' : 'ui.folder.select'),
    initialPath,
    requireWritable = false,
    initGitOnCreate = false,
    onBrowse,
    onCheckFolder,
    onCreateFolder,
    onSelect,
    onClose,
  } = props;

  const [response, setResponse] = useState<BrowseWithFilesResponse | null>(
    null,
  );
  const [selectedFile, setSelectedFile] = useState<BrowseFileEntry | null>(null);
  const [selectedEntry, setSelectedEntry] = useState<FsDirectoryEntry | null>(
    null,
  );
  const [includeHidden, setIncludeHidden] = useState<boolean>(false);
  const [filterQuery, setFilterQuery] = useState<string>('');
  const [pathInput, setPathInput] = useState<string>(initialPath ?? '');
  const [isLoading, setIsLoading] = useState<boolean>(true);
  const [isChecking, setIsChecking] = useState<boolean>(false);
  const [checkedNonWritablePath, setCheckedNonWritablePath] = useState<
    string | null
  >(null);
  const [isCreating, setIsCreating] = useState<boolean>(false);
  const [isNewFolderOpen, setIsNewFolderOpen] = useState<boolean>(false);
  const [newFolderName, setNewFolderName] = useState<string>('');
  const [errorMessage, setErrorMessage] = useState<string | null>(null);

  const browseSeqRef = useRef<number>(0);
  const checkSeqRef = useRef<number>(0);
  const targetPathRef = useRef<string>('');
  const mountedRef = useRef<boolean>(true);

  useEffect(() => {
    mountedRef.current = true;
    return (): void => {
      mountedRef.current = false;
    };
  }, []);

  const loadDirectory = useCallback(
    async (
      targetPath: string | undefined,
      showHidden: boolean,
    ): Promise<void> => {
      const requestId = browseSeqRef.current + 1;
      browseSeqRef.current = requestId;
      setIsLoading(true);
      setIsChecking(false);
      setErrorMessage(null);

      try {
        const nextResponse = await onBrowse(targetPath, showHidden);
        if (browseSeqRef.current !== requestId) {
          return;
        }
        setResponse(nextResponse);
        setPathInput(nextResponse.current_path);
        setSelectedEntry(null);
        setSelectedFile(null);
        setCheckedNonWritablePath(null);
      } catch (err: unknown) {
        if (browseSeqRef.current !== requestId) {
          return;
        }
        setErrorMessage(formatErrorMessage(err));
      } finally {
        if (browseSeqRef.current === requestId) {
          setIsLoading(false);
        }
      }
    },
    [onBrowse],
  );

  useEffect(() => {
    let active = true;
    const requestId = browseSeqRef.current + 1;
    browseSeqRef.current = requestId;

    void onBrowse(initialPath, false).then(
      (nextResponse) => {
        if (!active || browseSeqRef.current !== requestId) {
          return;
        }
        setResponse(nextResponse);
        setPathInput(nextResponse.current_path);
        setSelectedEntry(null);
        setSelectedFile(null);
        setCheckedNonWritablePath(null);
        setIsLoading(false);
      },
      (err: unknown) => {
        if (!active || browseSeqRef.current !== requestId) {
          return;
        }
        setErrorMessage(formatErrorMessage(err));
        setIsLoading(false);
      },
    );

    return (): void => {
      active = false;
    };
  }, [initialPath, onBrowse]);

  const normalizedFilter = filterQuery.trim().toLowerCase();
  const visibleEntries = (response?.entries ?? []).filter((entry) => {
    if (normalizedFilter.length === 0) {
      return true;
    }
    return entry.name.toLowerCase().includes(normalizedFilter);
  });
  const visibleFiles = pickFile
    ? (response?.files ?? []).filter((file) => normalizedFilter.length === 0 || file.name.toLowerCase().includes(normalizedFilter))
    : [];

  const breadcrumbs =
    response !== null ? buildBreadcrumbSegments(response.current_path) : [];

  const targetPath = selectedEntry?.path ?? response?.current_path ?? '';

  useEffect(() => {
    targetPathRef.current = targetPath;
  }, [targetPath]);
  const targetWritable =
    selectedEntry !== null
      ? selectedEntry.is_writable_on_disk
      : (response?.is_writable_on_disk ?? false);
  const blockedByReadOnly =
    requireWritable &&
    response !== null &&
    (!targetWritable || checkedNonWritablePath === targetPath);
  const canConfirm = pickFile
    ? !isLoading && selectedFile !== null
    : !isLoading &&
      !isCreating &&
      !isChecking &&
      targetPath.length > 0 &&
      !blockedByReadOnly;

  const canGoUp =
    !isLoading &&
    response !== null &&
    response.parent_path !== undefined &&
    response.parent_path !== null &&
    response.parent_path.trim().length > 0;

  function handlePathSubmit(event: FormEvent<HTMLFormElement>): void {
    event.preventDefault();
    const trimmed = pathInput.trim();
    if (trimmed.length === 0) {
      return;
    }
    void loadDirectory(trimmed, includeHidden);
  }

  function handleShowHiddenChange(event: ChangeEvent<HTMLInputElement>): void {
    const nextHidden = event.currentTarget.checked;
    setIncludeHidden(nextHidden);
    void loadDirectory(response?.current_path ?? initialPath, nextHidden);
  }

  async function handleCreateFolderSubmit(): Promise<void> {
    if (onCreateFolder === undefined || response === null || isCreating) {
      return;
    }
    const trimmedName = newFolderName.trim();
    if (
      trimmedName.length === 0 ||
      trimmedName.includes('/') ||
      trimmedName.includes('\\') ||
      trimmedName === '.' ||
      trimmedName === '..'
    ) {
      setErrorMessage(
        t('ui.folder.invalidName'),
      );
      return;
    }

    setIsCreating(true);
    setErrorMessage(null);
    try {
      const nextResponse = initGitOnCreate
        ? await onCreateFolder(response.current_path, trimmedName, {
            initGit: true,
          })
        : await onCreateFolder(response.current_path, trimmedName);
      setResponse(nextResponse);
      setPathInput(nextResponse.current_path);
      const createdEntry = nextResponse.entries.find(
        (entry) => entry.name === trimmedName,
      );
      if (createdEntry !== undefined) {
        handleSelectEntry(createdEntry);
      } else {
        targetPathRef.current = nextResponse.current_path;
        checkSeqRef.current += 1;
        setSelectedEntry(null);
        setIsChecking(false);
      }
      setIsNewFolderOpen(false);
      setNewFolderName('');
    } catch (err: unknown) {
      setErrorMessage(formatErrorMessage(err));
    } finally {
      setIsCreating(false);
    }
  }

  function handleNewFolderKeyDown(
    event: KeyboardEvent<HTMLInputElement>,
  ): void {
    if (event.key === 'Enter') {
      event.preventDefault();
      void handleCreateFolderSubmit();
    } else if (event.key === 'Escape') {
      event.preventDefault();
      event.stopPropagation();
      event.currentTarget
        .closest('[role="dialog"]')
        ?.querySelector<HTMLElement>('[data-testid="folder-picker-new-folder-toggle"]')
        ?.focus();
      setIsNewFolderOpen(false);
      setNewFolderName('');
    }
  }

  function handleSelectEntry(entry: FsDirectoryEntry): void {
    targetPathRef.current = entry.path;
    checkSeqRef.current += 1;
    setSelectedEntry(entry);
    setIsChecking(false);
  }

  async function handleConfirmSelection(): Promise<void> {
    if (!canConfirm) {
      return;
    }
    if (pickFile) {
      if (selectedFile !== null) onSelect(selectedFile.path, selectedFile.name);
      return;
    }
    if (requireWritable && onCheckFolder !== undefined) {
      const candidatePath = targetPath;
      const requestId = browseSeqRef.current;
      const checkId = checkSeqRef.current + 1;
      checkSeqRef.current = checkId;
      setIsChecking(true);
      setErrorMessage(null);
      const isCurrent = (): boolean =>
        mountedRef.current &&
        browseSeqRef.current === requestId &&
        checkSeqRef.current === checkId &&
        targetPathRef.current === candidatePath;
      try {
        const checked = await onCheckFolder(candidatePath);
        if (!isCurrent()) {
          return;
        }
        if (!checked.is_writable_on_disk) {
          setCheckedNonWritablePath(candidatePath);
          return;
        }
        const confirmedPath = checked.canonical_path;
        onSelect(confirmedPath, deriveFolderBasename(confirmedPath));
      } catch (err: unknown) {
        if (!isCurrent()) {
          return;
        }
        setErrorMessage(formatErrorMessage(err));
      } finally {
        if (
          mountedRef.current &&
          browseSeqRef.current === requestId &&
          checkSeqRef.current === checkId
        ) {
          setIsChecking(false);
        }
      }
      return;
    }
    const suggestedName = deriveFolderBasename(targetPath);
    onSelect(targetPath, suggestedName);
  }

  return (
    <Dialog
      open={true}
      onOpenChange={(open): void => {
        if (!open) {
          const active = document.activeElement;
          if (
            isNewFolderOpen &&
            active instanceof HTMLElement &&
            active.getAttribute('data-testid') ===
              'folder-picker-new-folder-input'
          ) {
            active
              .closest('[role="dialog"]')
              ?.querySelector<HTMLElement>('[data-testid="folder-picker-new-folder-toggle"]')
              ?.focus();
            setIsNewFolderOpen(false);
            setNewFolderName('');
            return;
          }
          onClose();
        }
      }}
    >
      <DialogContent
        ariaLabel={title}
        showCloseButton={false}
        testId="folder-picker-modal"
        className="h-[560px] max-w-3xl"
      >
        <header className="flex items-center justify-between gap-3 border-b border-border px-5 py-4">
          <div className="flex min-w-0 items-center gap-2">
            <svg
              aria-hidden="true"
              viewBox="0 0 16 16"
              fill="none"
              stroke="currentColor"
              strokeWidth={1.6}
              strokeLinecap="round"
              strokeLinejoin="round"
              className="size-4 shrink-0 text-muted-foreground"
            >
              <path d="M1.75 3.75a1 1 0 0 1 1-1h3.3l1.2 1.5h6a1 1 0 0 1 1 1v7a1 1 0 0 1-1 1h-10.5a1 1 0 0 1-1-1v-8.5Z" />
            </svg>
            <h2 className="truncate text-sm font-semibold tracking-tight text-card-foreground">
              {title}
            </h2>
          </div>

          <Button
            variant="ghost"
            size="icon-sm"
            onClick={(): void => {
              onClose();
            }}
            ariaLabel={t('ui.folder.close')}
            title={t('ui.common.close')}
          >
            <svg
              aria-hidden="true"
              viewBox="0 0 16 16"
              fill="none"
              stroke="currentColor"
              strokeWidth={1.75}
              strokeLinecap="round"
            >
              <path d="M4 4l8 8M12 4l-8 8" />
            </svg>
          </Button>
        </header>

        <div {...part('toolbar')} className="flex flex-col gap-2 border-b border-border bg-muted/65 px-4 py-2.5">
          <div className="flex items-center gap-2">
            <Button
              variant="secondary"
              size="sm"
              disabled={!canGoUp}
              testId="folder-picker-up"
              ariaLabel={t('ui.folder.parent')}
              onClick={(): void => {
                if (
                  response?.parent_path !== undefined &&
                  response.parent_path !== null
                ) {
                  void loadDirectory(response.parent_path, includeHidden);
                }
              }}
            >
              <svg
                aria-hidden="true"
                viewBox="0 0 16 16"
                fill="none"
                stroke="currentColor"
                strokeWidth={1.75}
                strokeLinecap="round"
                strokeLinejoin="round"
              >
                <path d="M8 12.5V3.5M4.5 7L8 3.5 11.5 7" />
              </svg>
              <span>{t('ui.folder.up')}</span>
            </Button>

            <nav
              aria-label={t('ui.folder.breadcrumbs')}
              className="flex min-w-0 flex-1 items-center gap-0.5 overflow-x-auto py-1"
            >
              {breadcrumbs.length > 0 ? (
                breadcrumbs.map((segment, index) => (
                  <span
                    key={segment.path}
                    className="flex shrink-0 items-center gap-0.5"
                  >
                    {index > 0 && breadcrumbs[index - 1]?.label !== '/' ? (
                      <span aria-hidden="true" className="text-muted-foreground">
                        /
                      </span>
                    ) : null}
                    <button
                      type="button"
                      {...part('link')}
                      disabled={isLoading}
                      onClick={(): void => {
                        void loadDirectory(segment.path, includeHidden);
                      }}
                      className="rounded-sm px-1.5 py-0.5 font-mono text-xs text-foreground transition-colors hover:bg-accent hover:text-accent-foreground disabled:opacity-50"
                    >
                      {segment.label}
                    </button>
                  </span>
                ))
              ) : (
                <span className="px-1 font-mono text-xs text-muted-foreground">
                  {t(isLoading ? 'ui.folder.loading' : 'ui.folder.noPath')}
                </span>
              )}
            </nav>
          </div>

          <form
            onSubmit={handlePathSubmit}
            className="flex items-center gap-2"
          >
            <input
              type="text"
              {...part('field', { size: 'md' })}
              data-testid="folder-picker-path-input"
              aria-label={t('ui.folder.path')}
              value={pathInput}
              onChange={(event): void => {
                setPathInput(event.currentTarget.value);
              }}
              placeholder="/path/to/folder"
              className="h-8 min-w-0 flex-1 rounded-md border border-input bg-field px-3 font-mono text-xs text-card-foreground placeholder:text-muted-foreground transition-colors focus:border-ring focus:outline-none focus:ring-2 focus:ring-ring/25"
            />
            <Button
              type="submit"
              variant="secondary"
              size="sm"
              disabled={isLoading || pathInput.trim().length === 0}
            >
              {t('ui.folder.go')}
            </Button>
          </form>
        </div>

        <div className="flex min-h-0 flex-1">
          <aside {...part('panel')} className="w-44 shrink-0 overflow-y-auto border-r border-border bg-muted/45 p-2.5">
            <p className="px-2 pb-1.5 text-xs font-medium text-muted-foreground">
              {t('ui.folder.locations')}
            </p>
            <div className="flex flex-col gap-0.5">
              {(response?.shortcuts ?? []).map((shortcut: FsShortcut) => {
                const isActive = response?.current_path === shortcut.path;
                return (
                  <button
                    key={shortcut.path}
                    type="button"
                    {...part('row', { state: { current: isActive } })}
                    disabled={isLoading}
                    onClick={(): void => {
                      void loadDirectory(shortcut.path, includeHidden);
                    }}
                    title={shortcut.path}
                    className={cn(
                      'flex w-full items-center gap-2 rounded-md px-2.5 py-1.5 text-left text-xs transition-colors',
                      isActive
                        ? 'bg-accent font-medium text-accent-foreground'
                        : 'text-muted-foreground hover:bg-accent/60 hover:text-foreground',
                    )}
                  >
                    <svg
                      aria-hidden="true"
                      viewBox="0 0 16 16"
                      fill="none"
                      stroke="currentColor"
                      strokeWidth={1.6}
                      strokeLinecap="round"
                      strokeLinejoin="round"
                      className="size-3.5 shrink-0 text-muted-foreground"
                    >
                      <path d="M1.75 3.75a1 1 0 0 1 1-1h3.3l1.2 1.5h6a1 1 0 0 1 1 1v7a1 1 0 0 1-1 1h-10.5a1 1 0 0 1-1-1v-8.5Z" />
                    </svg>
                    <span className="truncate">{shortcut.label}</span>
                  </button>
                );
              })}
            </div>
          </aside>

          <div className="flex min-w-0 flex-1 flex-col">
            <div className="flex flex-wrap items-center justify-between gap-2 border-b border-border px-3 py-2">
              <input
                type="text"
                {...part('field', { size: 'sm' })}
                data-testid="folder-picker-filter"
                aria-label={t(pickFile ? 'ui.file.filter' : 'ui.folder.filter')}
                value={filterQuery}
                onChange={(event): void => {
                  setFilterQuery(event.currentTarget.value);
                }}
                placeholder={t(pickFile ? 'ui.file.filterPlaceholder' : 'ui.folder.filterPlaceholder')}
                className="h-7 min-w-[160px] flex-1 rounded-md border border-input bg-field px-2.5 text-xs text-card-foreground placeholder:text-muted-foreground focus:border-ring focus:outline-none focus:ring-2 focus:ring-ring/25"
              />

              <label className="flex cursor-pointer items-center gap-1.5 text-xs text-foreground select-none">
                <input
                  type="checkbox"
                  {...part('checkbox')}
                  data-testid="folder-picker-show-hidden"
                  checked={includeHidden}
                  onChange={handleShowHiddenChange}
                  className="size-3.5 rounded-xs border-input bg-card accent-primary"
                />
                <span>{t('ui.folder.showHidden')}</span>
              </label>

              {onCreateFolder !== undefined ? (
                <Button
                  variant="secondary"
                  size="sm"
                  testId="folder-picker-new-folder-toggle"
                  disabled={
                    isLoading ||
                    response === null ||
                    !response.is_writable_on_disk
                  }
                  onClick={(): void => {
                    setIsNewFolderOpen((prev) => !prev);
                    setErrorMessage(null);
                  }}
                >
                  {t('ui.folder.newFolder')}
                </Button>
              ) : null}
            </div>

            {isNewFolderOpen && onCreateFolder !== undefined ? (
              <div {...part('well')} className="flex items-center gap-2 border-b border-border bg-muted/60 px-3 py-2">
                <input
                  type="text"
                  {...part('field', { size: 'sm' })}
                  data-testid="folder-picker-new-folder-input"
                  aria-label={t('ui.folder.newFolderName')}
                  value={newFolderName}
                  disabled={isCreating}
                  onChange={(event): void => {
                    setNewFolderName(event.currentTarget.value);
                  }}
                  onKeyDown={handleNewFolderKeyDown}
                  placeholder={t('ui.folder.newFolderPlaceholder')}
                  className="h-7 min-w-0 flex-1 rounded-md border border-input bg-field px-2.5 text-xs text-card-foreground placeholder:text-muted-foreground focus:border-ring focus:outline-none focus:ring-2 focus:ring-ring/25"
                />
                <Button
                  variant="primary"
                  size="sm"
                  disabled={isCreating || newFolderName.trim().length === 0}
                  testId="folder-picker-create-folder"
                  onClick={(): void => {
                    void handleCreateFolderSubmit();
                  }}
                >
                  {t(isCreating ? 'ui.folder.creating' : 'ui.folder.create')}
                </Button>
              </div>
            ) : null}

            {errorMessage !== null ? (
              <div className="px-3 pt-2">
                <ErrorBanner
                  messages={[errorMessage]}
                  onDismiss={(): void => {
                    setErrorMessage(null);
                  }}
                />
              </div>
            ) : null}

            <div
              data-testid="folder-picker-entries"
              className="prometheon-sidebar-scroll min-h-0 flex-1 overflow-y-auto p-2"
            >
              {isLoading && response === null ? (
                <div className="flex h-full items-center justify-center text-xs text-muted-foreground">
                  {t('ui.folder.loadingFolders')}
                </div>
              ) : visibleEntries.length === 0 && visibleFiles.length === 0 ? (
                <div className="flex h-full items-center justify-center text-xs text-muted-foreground">
                  {t(normalizedFilter.length > 0 ? 'ui.folder.noMatch' : pickFile ? 'ui.file.empty' : 'ui.folder.empty')}
                </div>
              ) : (
                <ul className="flex flex-col gap-0.5">
                  {visibleEntries.map((entry) => {
                    const isSelected = selectedEntry?.path === entry.path;
                    const hasGitBranch =
                      entry.git_branch !== undefined &&
                      entry.git_branch !== null &&
                      entry.git_branch.trim().length > 0;

                    return (
                      <li key={entry.path}>
                        <div
                          role="button"
                          {...part('row', { state: { selected: isSelected } })}
                          tabIndex={0}
                          aria-pressed={isSelected}
                          onClick={(event): void => {
                            // The second click of a double-click opens the folder (below); it never lands on the next listing.
                            if (event.detail > 1) return;
                            handleSelectEntry(entry);
                            if (pickFile) setSelectedFile(null);
                          }}
                          onDoubleClick={(): void => {
                            void loadDirectory(entry.path, includeHidden);
                          }}
                          onKeyDown={(event): void => {
                            if (event.key === 'Enter') {
                              event.preventDefault();
                              void loadDirectory(entry.path, includeHidden);
                            } else if (event.key === ' ') {
                              event.preventDefault();
                              handleSelectEntry(entry);
                            }
                          }}
                          className={cn(
                            'group flex cursor-pointer items-center justify-between gap-2 rounded-md border px-2.5 py-1.5 text-xs transition-colors',
                            isSelected
                              ? 'border-primary/45 bg-primary/10 text-foreground'
                              : 'border-transparent text-foreground hover:bg-accent hover:text-accent-foreground',
                          )}
                        >
                          <div className="flex min-w-0 flex-1 items-center gap-2">
                            <svg
                              aria-hidden="true"
                              viewBox="0 0 16 16"
                              fill="none"
                              stroke="currentColor"
                              strokeWidth={1.6}
                              strokeLinecap="round"
                              strokeLinejoin="round"
                              className={cn(
                                'size-4 shrink-0',
                                isSelected
                                  ? 'text-primary'
                                  : 'text-muted-foreground',
                              )}
                            >
                              <path d="M1.75 3.75a1 1 0 0 1 1-1h3.3l1.2 1.5h6a1 1 0 0 1 1 1v7a1 1 0 0 1-1 1h-10.5a1 1 0 0 1-1-1v-8.5Z" />
                            </svg>
                            <span className="truncate font-medium">
                              {entry.name}
                            </span>
                            {hasGitBranch ? (
                              <span {...part('pill', { tone: 'neutral' })} className="inline-flex shrink-0 items-center rounded-sm border border-border bg-secondary px-2 py-0.5 font-mono text-3xs text-secondary-foreground">
                                {entry.git_branch}
                              </span>
                            ) : null}
                            {!entry.is_writable_on_disk ? (
                              <span {...part('pill', { tone: 'warning' })} className="inline-flex shrink-0 items-center rounded-sm border border-status-warning/40 bg-status-warning/12 px-2 py-0.5 text-3xs text-status-warning">
                                {t('ui.folder.readOnly')}
                              </span>
                            ) : null}
                          </div>

                          <button
                            type="button"
                            {...part('button', { variant: 'ghost' })}
                            data-testid={`folder-picker-enter-${entry.name}`}
                            aria-label={t('ui.folder.open', { name: entry.name })}
                            title={t('ui.folder.open', { name: entry.name })}
                            onClick={(event): void => {
                              event.stopPropagation();
                              void loadDirectory(entry.path, includeHidden);
                            }}
                            className="inline-flex size-6 shrink-0 items-center justify-center rounded-sm text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground"
                          >
                            <svg
                              aria-hidden="true"
                              viewBox="0 0 16 16"
                              fill="none"
                              stroke="currentColor"
                              strokeWidth={1.75}
                              strokeLinecap="round"
                              strokeLinejoin="round"
                              className="size-3.5"
                            >
                              <path d="M6 4l4 4-4 4" />
                            </svg>
                          </button>
                        </div>
                      </li>
                    );
                  })}
                  {visibleFiles.map((file) => {
                    const isPicked = selectedFile?.path === file.path;
                    return (
                      <li key={file.path}>
                        <div
                          role="button"
                          {...part('row', { state: { selected: isPicked } })}
                          tabIndex={0}
                          aria-pressed={isPicked}
                          data-testid={`folder-picker-file-${file.name}`}
                          onClick={(event): void => {
                            // A later click of a double-click picks only a file the first click chose.
                            if (event.detail > 1 && !isPicked) return;
                            setSelectedEntry(null);
                            setSelectedFile(file);
                          }}
                          onDoubleClick={(): void => { if (isPicked) onSelect(file.path, file.name); }}
                          onKeyDown={(event): void => {
                            if (event.key === 'Enter') { event.preventDefault(); onSelect(file.path, file.name); }
                            else if (event.key === ' ') { event.preventDefault(); setSelectedEntry(null); setSelectedFile(file); }
                          }}
                          className={cn(
                            'flex cursor-pointer items-center gap-2 rounded-md border px-2.5 py-1.5 text-xs transition-colors',
                            isPicked ? 'border-primary/45 bg-primary/10 text-foreground' : 'border-transparent text-foreground hover:bg-accent hover:text-accent-foreground',
                          )}
                        >
                          <svg aria-hidden="true" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth={1.6} strokeLinecap="round" strokeLinejoin="round" className={cn('size-4 shrink-0', isPicked ? 'text-primary' : 'text-muted-foreground')}>
                            <path d="M4 1.75h5l3 3v9.5H4z" />
                            <path d="M9 1.75v3h3" />
                          </svg>
                          <span className="truncate font-mono">{file.name}</span>
                        </div>
                      </li>
                    );
                  })}
                </ul>
              )}
            </div>
          </div>
        </div>

        <footer className="flex flex-wrap items-center justify-between gap-3 border-t border-border px-5 py-3">
          <div className="min-w-0 flex-1">
            {blockedByReadOnly ? (
              <p
                data-testid="folder-picker-writable-warning"
                className="text-2xs text-status-warning"
              >
                {t('ui.folder.readOnlyWarning')}
              </p>
            ) : null}
          </div>

          <div className="flex shrink-0 items-center gap-2">
            <Button
              variant="secondary"
              size="md"
              onClick={(): void => {
                onClose();
              }}
            >
              {t('ui.common.cancel')}
            </Button>
            <Button
              variant="primary"
              size="md"
              disabled={!canConfirm}
              testId="folder-picker-confirm"
              onClick={(): void => {
                void handleConfirmSelection();
              }}
            >
              {t(pickFile ? 'ui.file.select' : isChecking ? 'ui.folder.checking' : 'ui.folder.select')}
            </Button>
          </div>
        </footer>
      </DialogContent>
    </Dialog>
  );
}

export function FolderPickerModal(
  props: FolderPickerModalProps,
): ReactElement | null {
  const { isOpen, initialPath, ...rest } = props;
  if (!isOpen) {
    return null;
  }

  return (
    <FolderPickerDialogContent
      key={initialPath ?? '__default__'}
      initialPath={initialPath}
      {...rest}
    />
  );
}
