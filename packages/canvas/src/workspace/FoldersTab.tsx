import { useMemo, useState } from 'react';
import type { ChangeEvent, FormEvent, ReactElement } from 'react';
import type {
  AgentProfile, BrowseDirectoryResponse, CheckDirectoryResponse, DeliveryPolicy, FolderAccessMode, FolderPreflightReport,
  LinkedFolder, LinkedFolderInput, Project, ProjectId, ProjectSettings, UpdateProjectRequest,
} from '@prometheon/contracts';
import type { GitDeliveryApiClient, Spec002ApiClient } from '@prometheon/domain';
import {
  ActionMenu,
  Badge,
  Button,
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
  DropdownMenuItem,
  ErrorBanner,
  FIELD_CLASS,
  FieldErrorText,
  FolderPickerModal,
  Icon,
  NativeSelect,
  PageContainer,
  Panel,
  SectionHeading,
  SettingRow,
  getLocale,
  part,
  translate,
  useI18n,
} from '@prometheon/ui';
import type { MessageKey, MessageParams, NativeSelectOption } from '@prometheon/ui';
import { FolderAssetRulesFields } from './FolderAssetRulesFields';
import { FolderPreflightPanel } from './FolderPreflightPanel';
import { FolderCommitsCell, useProjectIdentity } from '../home/CommitIdentityChip';
import { GitInitConfirmModal } from './GitInitConfirmModal';
import { ShellFolderWarning } from '../trust/ExecutionDisclaimerPanel';
import { DeliveryTimingSelect, TargetBranchPicker, branchReadError, folderHasGit } from './TargetBranchPicker';
import type { AssetRulesDraft } from './shared';
import { FolderUsageLine, useFolderUsage } from '../dashboard/dashboardLinks';
import {
  assetRulesToDraft, buildInputClassName, checkAssetRulesDraft, extractSubmissionError, folderLinkState, getFolderAccessMeta, getFolderLinkStatusMeta, getPrimaryFolder,
  linkedFolderToInput, mergeFieldErrors, normalizeIgnoredCopyPath, parseFolderAccessMode, resolveOutputSinkPreview, validateIgnoredCopyPath,
} from './shared';

const tr = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);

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
  /** Reads who Git commits as in each folder and lists its branches; without one nothing is read. */
  readonly identityClient?: GitDeliveryApiClient | undefined;
  /** The agents that can work in this project; those that can run shell commands are named. */
  readonly agents?: readonly AgentProfile[] | undefined;
}

interface FolderDraft extends AssetRulesDraft {
  readonly editingId: string | null; readonly isPrimary: boolean; readonly path: string; readonly label: string;
  readonly access: FolderAccessMode; readonly description: string; readonly defaultTargetBranch: string;
  readonly checkCommand: string; readonly junitReportPath: string; readonly previewCommand: string; readonly previewPath: string;
  readonly hooksEnabled: boolean; readonly allowSubmoduleCommits: boolean; readonly ignoredFilesToCopy: readonly string[];
}
function makeEmptyDraft(f?: LinkedFolder): FolderDraft {
  return f === undefined
    ? { editingId: null, isPrimary: false, path: '', label: '', access: 'ReadOnly', description: '', defaultTargetBranch: '', checkCommand: '', junitReportPath: '', previewCommand: '', previewPath: '', hooksEnabled: false, allowSubmoduleCommits: false, ignoredFilesToCopy: [], ...assetRulesToDraft(undefined) }
    : { editingId: f.id, isPrimary: f.is_primary_output, path: f.path, label: f.label, access: f.access, description: f.description, defaultTargetBranch: f.default_target_branch ?? '', checkCommand: f.check_command ?? '', junitReportPath: f.junit_report_path ?? '', previewCommand: f.preview_command ?? '', previewPath: f.preview_path ?? '', hooksEnabled: f.hooks_enabled ?? false, allowSubmoduleCommits: f.allow_submodule_commits ?? false, ignoredFilesToCopy: f.ignored_files_to_copy ?? [], ...assetRulesToDraft(f.asset_rules) };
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

const NO_AGENTS: readonly AgentProfile[] = [];
/** The daemon's `DEFAULT_DOCUMENTS_PATH`: where synced documents go when the project names no path. */
const DEFAULT_DOCUMENTS_PATH = 'docs/';

export function FoldersTab(props: FoldersTabProps): ReactElement {
  useI18n();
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
    identityClient,
    agents = NO_AGENTS,
  } = props;
  const identity = useProjectIdentity(identityClient, project.id);
  const folderUsage = useFolderUsage(project.id);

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
  const [acceptingPreviewId, setAcceptingPreviewId] = useState<string | null>(null);
  const [pickerTarget, setPickerTarget] = useState<'inline' | 'dialog' | null>(null);

  const [dialogOpen, setDialogOpen] = useState<boolean>(false);
  const [dialogDraft, setDialogDraft] = useState<FolderDraft>(() => makeEmptyDraft());
  const [dialogSaving, setDialogSaving] = useState<boolean>(false);
  const [ignoredDraft, setIgnoredDraft] = useState<string>('');
  const [ignoredError, setIgnoredError] = useState<string | null>(null);
  const [branchesByFolderId, setBranchesByFolderId] = useState<Readonly<Record<string, readonly string[]>>>({});
  const [loadingBranches, setLoadingBranches] = useState<boolean>(false);
  const [branchErrorByFolderId, setBranchErrorByFolderId] = useState<Readonly<Record<string, string>>>({});

  const [gitInitFolder, setGitInitFolder] = useState<LinkedFolder | null>(null);
  const [openPreflightId, setOpenPreflightId] = useState<string | null>(null);
  const [preflightByFolderId, setPreflightByFolderId] = useState<Readonly<Record<string, FolderPreflightReport>>>({});
  const [preflightLoadingId, setPreflightLoadingId] = useState<string | null>(null);
  const [preflightError, setPreflightError] = useState<string | null>(null);

  // Project settings shown while their save is under way; dropped once the project changes.
  const [settingsOverride, setSettingsOverride] = useState<{ readonly propSettings: Project['settings']; readonly settings: ProjectSettings } | null>(null);
  const shownSettings: ProjectSettings = settingsOverride !== null && settingsOverride.propSettings === project.settings
    ? settingsOverride.settings
    : (project.settings ?? {});
  const deliveryShown = { policy: shownSettings.delivery_policy ?? 'AfterEachCard', tidyUp: shownSettings.tidy_up ?? false };
  // Documents stay out of the repository unless the project turns sync on (CON-002).
  const docsSync = shownSettings.documents_of_record ?? false;
  const docsFolders = displayedFolders.filter((f) => f.access === 'ReadWrite' && folderHasGit(f));
  const [docsPathDraft, setDocsPathDraft] = useState<string | null>(null);
  const docsPathShown = docsPathDraft ?? shownSettings.documents_folder ?? DEFAULT_DOCUMENTS_PATH;
  const [docsPathError, setDocsPathError] = useState<string | null>(null);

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
    saving || savingSubdir || addingFolder || dialogSaving || removingFolderId !== null || acceptingPreviewId !== null;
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
  const linkJunitPathError = findLinkedFolderFieldError(mergedFieldErrors, 'junit_report_path');
  const linkPreviewCommandError = findLinkedFolderFieldError(mergedFieldErrors, 'preview_command');
  const linkPreviewPathError = findLinkedFolderFieldError(mergedFieldErrors, 'preview_path');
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

  // Delivery and document settings save on change, the rest of the settings unchanged.
  async function saveSettings(change: ProjectSettings): Promise<void> {
    const { git_name: _ignoredName, git_email: _ignoredEmail, ...kept } = shownSettings;
    const settings: ProjectSettings = { ...kept, ...change };
    setSettingsOverride({ propSettings: project.settings, settings });
    try {
      await onUpdateFolders({ settings });
    } catch (err: unknown) {
      setSettingsOverride(null);
      setLocalErrorMessage(extractSubmissionError(err).errorMessage);
    }
  }

  async function saveDelivery(change: { readonly policy?: DeliveryPolicy; readonly tidyUp?: boolean }): Promise<void> {
    await saveSettings({ delivery_policy: change.policy ?? deliveryShown.policy, tidy_up: change.tidyUp ?? deliveryShown.tidyUp });
  }

  // The path is checked here as on the server: relative, inside the folder, never .git or .prometheon.
  function commitDocsPath(): void {
    if (docsPathDraft === null) return;
    const error = validateIgnoredCopyPath(docsPathDraft);
    setDocsPathError(error);
    if (error !== null) return;
    setDocsPathDraft(null);
    if (docsPathDraft.trim() !== (shownSettings.documents_folder ?? DEFAULT_DOCUMENTS_PATH)) void saveSettings({ documents_folder: docsPathDraft.trim() });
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
          tr('folders.subdirRequired'),
      });
      setLocalErrorMessage(tr('folders.subdirInvalid'));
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

  // Git init is offered only on a writable linked folder that is not a Git repository.
  function offersGitInit(folder: LinkedFolder): boolean {
    return apiClient?.initFolderGit !== undefined && folder.access === 'ReadWrite' && folder.is_writable_on_disk && folderLinkState(folder) === 'non_git';
  }

  async function createViaApiOrUpdate(req: LinkedFolderInput): Promise<'linked' | 'failed'> {
    if (apiClient?.createProjectFolder !== undefined) {
      const res = await apiClient.createProjectFolder(project.id, req);
      if (res.kind !== 'linked') return 'failed';
      setLocalFolders((prev) => [...prev, res.folder]);
      // The one Git init path: a newly linked writable non-Git folder gets the guided modal.
      if (offersGitInit(res.folder)) setGitInitFolder(res.folder);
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
      validationErrors['path'] = tr('folders.pathRequired');
    }
    if (trimmedLabel.length === 0) {
      validationErrors['label'] = tr('folders.labelRequired');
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
    handleDismissError(); setIgnoredDraft(''); setIgnoredError(null);
    setDialogDraft(makeEmptyDraft(folder)); setDialogOpen(true);
    if (folder !== undefined) loadBranches(folder.id);
  }
  function loadBranches(folderId: string): void {
    const list = identityClient?.listFolderBranches;
    if (list === undefined) return;
    setLoadingBranches(true);
    setBranchErrorByFolderId(({ [folderId]: _cleared, ...rest }) => rest);
    void list(project.id, folderId)
      .then((b) => setBranchesByFolderId((p) => ({ ...p, [folderId]: b })))
      .catch((err: unknown) => setBranchErrorByFolderId((p) => ({ ...p, [folderId]: branchReadError(err) })))
      .finally(() => setLoadingBranches(false));
  }
  function handleAddIgnoredPath(): void {
    const err = validateIgnoredCopyPath(ignoredDraft);
    if (err !== null) { setIgnoredError(err); return; }
    const norm = normalizeIgnoredCopyPath(ignoredDraft);
    setDialogDraft((p) => ({ ...p, ignoredFilesToCopy: p.ignoredFilesToCopy.includes(norm) ? p.ignoredFilesToCopy : [...p.ignoredFilesToCopy, norm] }));
    setIgnoredDraft(''); setIgnoredError(null);
  }
  const assetRules = checkAssetRulesDraft(dialogDraft);
  async function submitDialog(): Promise<void> {
    if (!assetRules.ok) return;
    const errs: Record<string, string> = {};
    if (dialogDraft.path.trim().length === 0) errs['path'] = tr('folders.pathRequired');
    if (dialogDraft.label.trim().length === 0) errs['label'] = tr('folders.labelRequired');
    if (Object.keys(errs).length > 0) { setLocalFieldErrors(errs); return; }
    handleDismissError(); setDialogSaving(true);
    const trimmedPreviewCmd = dialogDraft.previewCommand.trim();
    const samePreviewCmd = trimmedPreviewCmd.length > 0 && editedFolder?.preview_command === trimmedPreviewCmd;
    const req: LinkedFolderInput = {
      id: dialogDraft.editingId, path: dialogDraft.path.trim(), label: dialogDraft.label.trim(), is_primary_output: dialogDraft.isPrimary,
      access: dialogDraft.access, description: dialogDraft.description.trim(), default_target_branch: dialogDraft.defaultTargetBranch.trim() || null,
      check_command: dialogDraft.checkCommand.trim() || null, junit_report_path: dialogDraft.junitReportPath.trim() || null,
      preview_command: trimmedPreviewCmd || null, preview_path: dialogDraft.previewPath.trim() || null, proposed_preview_command: editedFolder?.proposed_preview_command ?? null,
      preview_command_read_at_utc_ms: trimmedPreviewCmd.length > 0 ? (samePreviewCmd && editedFolder?.preview_command_read_at_utc_ms != null ? editedFolder.preview_command_read_at_utc_ms : Date.now()) : null,
      preview_first_start_warned_at_utc_ms: samePreviewCmd ? (editedFolder?.preview_first_start_warned_at_utc_ms ?? null) : null,
      hooks_enabled: dialogDraft.hooksEnabled, allow_submodule_commits: dialogDraft.allowSubmoduleCommits, ignored_files_to_copy: [...dialogDraft.ignoredFilesToCopy],
      asset_rules: assetRules.rules,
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
      } else if ((await createViaApiOrUpdate(req)) === 'linked') {
        setDialogOpen(false);
      }
    } catch (err: unknown) {
      const extracted = extractSubmissionError(err); setLocalErrorMessage(extracted.errorMessage); setLocalFieldErrors(extracted.fieldErrors);
    } finally { setDialogSaving(false); }
  }
  async function acceptPreviewCommand(folder: LinkedFolder): Promise<void> {
    const proposed = folder.proposed_preview_command?.trim() ?? '';
    const current = folder.preview_command?.trim() ?? '';
    const acceptedCmd = proposed || current;
    if (acceptedCmd.length === 0) return;
    handleDismissError(); setAcceptingPreviewId(folder.id);
    try {
      if (apiClient?.acceptFolderPreview !== undefined) {
        const updated = await apiClient.acceptFolderPreview(folder.id);
        setLocalFolders((prev) => prev.map((f) => (f.id === folder.id ? updated : f)));
      } else {
        const nextFolder: LinkedFolder = {
          ...folder, preview_command: acceptedCmd, proposed_preview_command: null, preview_command_read_at_utc_ms: Date.now(),
          preview_first_start_warned_at_utc_ms: current === acceptedCmd ? (folder.preview_first_start_warned_at_utc_ms ?? null) : null,
        };
        await onUpdateFolders({ linked_folders: displayedFolders.map((f) => linkedFolderToInput(f.id === folder.id ? nextFolder : f)) });
        setLocalFolders((prev) => prev.map((f) => (f.id === folder.id ? nextFolder : f)));
      }
    } catch (err: unknown) { const e = extractSubmissionError(err); setLocalErrorMessage(e.errorMessage); setLocalFieldErrors(e.fieldErrors); }
    finally { setAcceptingPreviewId((cur) => (cur === folder.id ? null : cur)); }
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

  const editedFolder = displayedFolders.find((f) => f.id === dialogDraft.editingId);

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
            tr('folders.noDaemon'),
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
      className="prometheon-sidebar-scroll min-h-0 flex-1 overflow-y-auto text-foreground"
    >
      <PageContainer width="wide" className="gap-6 [&>*]:max-w-5xl">
        <div className="flex min-w-0 flex-col gap-1">
          <SectionHeading
            title={tr('folders.title')}
            count={displayedFolders.length}
          />
          <p className="max-w-2xl text-xs leading-relaxed text-muted-foreground">
            {tr('folders.intro')}
          </p>
        </div>

        <ShellFolderWarning folders={displayedFolders} agents={agents} testId="folders-shell-warning" />

        <ErrorBanner
          title={tr('folders.errorTitle')}
          messages={errorBannerMessages}
          onDismiss={handleDismissError}
          testId="folders-error-banner"
        />

        <Panel title={tr('folders.root')} testId="primary-folder-panel">
          <div className="space-y-4">
            <div className="flex flex-wrap items-start justify-between gap-3">
              <div className="min-w-0 flex-1 space-y-2">
                <div className="flex flex-wrap items-center gap-2">
                  <Icon name="folder"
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
                      <Icon name="unlock" className="h-3 w-3" aria-hidden="true" />
                      <span>{tr('folders.writable')}</span>
                    </Badge>
                  ) : (
                    <Badge tone="danger" testId="primary-writable-indicator">
                      <Icon name="lock" className="h-3 w-3" aria-hidden="true" />
                      <span>{tr('folders.readOnly')}</span>
                    </Badge>
                  )}

                  {hasPrimaryGitBranch ? (
                    <span
                      data-testid="primary-git-branch-pill"
                      className="inline-flex items-center gap-1 text-2xs text-muted-foreground"
                    >
                      <Icon name="git-branch" className="h-3 w-3" aria-hidden="true" />
                      <span className="font-mono">{primaryGitBranch}</span>
                    </span>
                  ) : (
                    <span
                      data-testid="primary-git-branch-pill"
                      className="inline-flex items-center gap-1 text-2xs text-muted-foreground"
                    >
                      <Icon name="hard-drive" className="h-3 w-3" aria-hidden="true" />
                      <span>{tr('folders.nonGitWorkspace')}</span>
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
                    {tr('folders.subdir')}
                  </label>
                  <input
                    {...part('field')}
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
                  <Icon name="save" className="h-3.5 w-3.5" aria-hidden="true" />
                  <span>{savingSubdir ? tr('folders.saving') : tr('folders.saveSubdir')}</span>
                </Button>
              </div>

              <div className="flex flex-wrap items-center justify-between gap-2">
                <p
                  id="folders-subdir-hint"
                  className="text-2xs leading-4 text-muted-foreground"
                >
                  {tr('folders.subdirHint')}{' '}
                  <span className="font-mono break-all text-foreground">
                    {outputSinkPreview}
                  </span>
                </p>

                {subdirSavedFeedback && !isSubdirDirty ? (
                  <span
                    role="status"
                    data-testid="subdir-saved-feedback"
                    className="inline-flex items-center gap-1 text-2xs text-status-success"
                  >
                    <Icon name="check-circle-2" className="h-3 w-3" aria-hidden="true" />
                    <span>{tr('folders.subdirSaved')}</span>
                  </span>
                ) : null}
              </div>

              <FieldErrorText
                id="folders-subdir-error"
                message={subdirError}
                testId="folders-subdir-error"
              />
            </form>

            <div className="border-t border-border" data-testid="folders-delivery">
              <SettingRow
                label={tr('folders.deliveryLabel')}
                description={tr('folders.deliveryHint')}
                source={shownSettings.delivery_policy != null ? 'project' : 'app_default'}
                inProject
                testId="folders-delivery-timing"
              >
                {(control) => (
                  <DeliveryTimingSelect {...control} value={deliveryShown.policy} disabled={isBusy} testId="folders-delivery-timing-select" onChange={(policy): void => { void saveDelivery({ policy }); }} />
                )}
              </SettingRow>
              <SettingRow
                label={tr('folders.tidyLabel')}
                description={tr('folders.tidyHint')}
                source={shownSettings.tidy_up != null ? 'project' : 'app_default'}
                inProject
                testId="folders-tidy-up"
              >
                {(control) => (
                  <input
                    {...control}
                    {...part('switch')}
                    type="checkbox"
                    role="switch"
                    aria-checked={deliveryShown.tidyUp}
                    checked={deliveryShown.tidyUp}
                    disabled={isBusy}
                    data-testid="folders-tidy-up-toggle"
                    className="size-4 accent-primary"
                    onChange={(e: ChangeEvent<HTMLInputElement>): void => { void saveDelivery({ tidyUp: e.currentTarget.checked }); }}
                  />
                )}
              </SettingRow>
              <SettingRow
                label={tr('folders.docsLabel')}
                description={tr('folders.docsHint')}
                source={shownSettings.documents_of_record != null ? 'project' : 'app_default'}
                inProject
                testId="folders-documents-sync"
              >
                {(control) => (
                  <input
                    {...control}
                    {...part('switch')}
                    type="checkbox"
                    role="switch"
                    aria-checked={docsSync}
                    checked={docsSync}
                    disabled={isBusy}
                    data-testid="folders-documents-sync-toggle"
                    className="size-4 accent-primary"
                    onChange={(e: ChangeEvent<HTMLInputElement>): void => { void saveSettings({ documents_of_record: e.currentTarget.checked }); }}
                  />
                )}
              </SettingRow>
              {docsSync ? (
                <>
                  <SettingRow
                    label={tr('folders.docsFolder')}
                    description={tr('folders.docsFolderHint')}
                    source={shownSettings.documents_folder_id != null ? 'project' : 'app_default'}
                    inProject
                    testId="folders-documents-folder"
                  >
                    {(control) => (
                      <select
                        {...control}
                        {...part('field')}
                        data-testid="folders-documents-folder-select"
                        value={shownSettings.documents_folder_id ?? ''}
                        disabled={isBusy}
                        className={FIELD_CLASS}
                        onChange={(e): void => { const v = e.currentTarget.value; void saveSettings({ documents_folder_id: v.length > 0 ? v : null }); }}
                      >
                        <option value="">{tr('folders.firstWritable')}</option>
                        {docsFolders.map((f) => <option key={f.id} value={f.id}>{f.label}</option>)}
                      </select>
                    )}
                  </SettingRow>
                  <SettingRow
                    label={tr('folders.docsPath')}
                    source={shownSettings.documents_folder != null ? 'project' : 'app_default'}
                    inProject
                    error={docsPathError}
                    testId="folders-documents-path"
                  >
                    {(control) => (
                      <input
                        {...control}
                        {...part('field')}
                        type="text"
                        data-testid="folders-documents-path-input"
                        value={docsPathShown}
                        disabled={isBusy}
                        className={FIELD_CLASS}
                        onChange={(e): void => { setDocsPathDraft(e.currentTarget.value); setDocsPathError(null); }}
                        onBlur={commitDocsPath}
                        onKeyDown={(e): void => { if (e.key === 'Enter') { e.preventDefault(); commitDocsPath(); } }}
                      />
                    )}
                  </SettingRow>
                </>
              ) : null}
            </div>
          </div>
        </Panel>

        <Panel
          title={tr('folders.linked')}
          testId="linked-folders-panel"
          headerRight={
            <div className="flex items-center gap-1.5">
              <Button type="button" variant="ghost" size="xs" testId="folders-identity-check" title={tr('folders.checkAgainHint')} onClick={identity.checkAgain}>
                <Icon name="refresh-cw" className="h-3 w-3" aria-hidden="true" /><span>{tr('folders.checkAgain')}</span>
              </Button>
              <Button type="button" variant="secondary" size="xs" disabled={isBusy} testId="add-folder-dialog-button" onClick={(): void => openFolderDialog()}>
                <Icon name="plus" className="h-3 w-3" aria-hidden="true" /><span>{tr('folders.add')}</span>
              </Button>
            </div>
          }
        >
          {displayedFolders.length === 0 ? (
            <p className="text-mid text-muted-foreground">
              {tr('folders.none')}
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
                const junitPath = folder.junit_report_path ?? null;
                const previewCmd = folder.preview_command?.trim() ?? '';
                const previewPath = folder.preview_path?.trim() ?? '';
                const proposedPreviewCmd = folder.proposed_preview_command?.trim() ?? '';
                const needsPreviewAccept = proposedPreviewCmd.length > 0 || (previewCmd.length > 0 && folder.preview_command_read_at_utc_ms == null);
                const pendingPreviewCmd = proposedPreviewCmd.length > 0 ? proposedPreviewCmd : previewCmd;
                const isRemoving = removingFolderId === folder.id;

                return (
                  <div
                    key={folder.id}
                    data-testid={`linked-folder-item-${folder.id}`}
                    className="border-t border-border py-3 first:border-t-0"
                  >
                    <div className="flex flex-wrap items-start justify-between gap-3">
                    <div className="min-w-0 flex-1 space-y-1.5">
                      <div className="flex flex-wrap items-center gap-2">
                        <Icon name="folder"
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
                            {tr('folders.primary')}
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
                            <Icon name="git-branch" className="h-3 w-3" aria-hidden="true" /><span>{tr('folders.target', { branch: targetBranch })}</span>
                          </Badge>
                        ) : hasFolderGit ? (
                          <span className="inline-flex items-center gap-1 text-2xs text-muted-foreground">
                            <Icon name="git-branch"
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
                            {tr('folders.readOnly')}
                          </Badge>
                        ) : null}
                      </div>

                      <p
                        title={folder.path}
                        className="font-mono text-2xs text-muted-foreground break-all"
                      >
                        {folder.path}
                      </p>
                      {folderUsage === null ? null : <FolderUsageLine projectId={project.id} folderId={folder.id} row={folderUsage.get(folder.id)} />}

                      {checkCmd !== null && checkCmd.trim().length > 0 ? (
                        <p data-testid={`linked-folder-check-cmd-${folder.id}`} className="inline-flex items-center gap-1.5 text-2xs text-muted-foreground">
                          <Icon name="terminal" className="h-3 w-3 shrink-0" aria-hidden="true" /><span>{tr('folders.check')}</span><code className="font-mono text-foreground">{checkCmd}</code>
                        </p>
                      ) : null}

                      {junitPath !== null && junitPath.trim().length > 0 ? (
                        <p data-testid={`linked-folder-junit-path-${folder.id}`} className="inline-flex items-center gap-1.5 text-2xs text-muted-foreground">
                          <span>JUnit:</span><code className="font-mono text-foreground">{junitPath}</code>
                        </p>
                      ) : null}

                      {previewCmd.length > 0 || previewPath.length > 0 ? (
                        <p data-testid={`linked-folder-preview-cmd-${folder.id}`} className="inline-flex flex-wrap items-center gap-1.5 text-2xs text-muted-foreground">
                          <Icon name="terminal" className="h-3 w-3 shrink-0" aria-hidden="true" /><span>{tr('folders.preview')}</span>
                          {previewCmd.length > 0 ? <code className="font-mono text-foreground">{previewCmd}</code> : null}
                          {previewPath.length > 0 ? <code className="font-mono text-foreground">{previewPath}</code> : null}
                        </p>
                      ) : null}
                      {needsPreviewAccept ? (
                        <div {...part('alert', { tone: 'warning' })} data-testid={`linked-folder-proposed-preview-${folder.id}`} className="flex flex-wrap items-center justify-between gap-2 rounded-md bg-muted/50 px-2.5 py-2 text-2xs">
                          <div className="min-w-0 flex-1 space-y-0.5">
                            <span className="font-medium text-status-warning">{proposedPreviewCmd.length > 0 ? tr('folders.proposedPreview') : tr('folders.acceptBefore')}</span>
                            <code className="block font-mono text-foreground break-all">{pendingPreviewCmd}</code>
                          </div>
                          <Button type="button" variant="secondary" size="xs" disabled={isBusy} testId={`accept-folder-preview-${folder.id}`} onClick={(): void => { void acceptPreviewCommand(folder); }}>
                            {acceptingPreviewId === folder.id ? tr('folders.accepting') : tr('folders.acceptPreview')}
                          </Button>
                        </div>
                      ) : null}

                      {folder.description.trim().length > 0 ? (
                        <p className="text-xs text-muted-foreground">
                          {folder.description}
                        </p>
                      ) : null}
                    </div>

                    <FolderCommitsCell folder={folder} identity={identity.overview?.folders.find((f) => f.folder_id === folder.id)} />

                    <div className="flex shrink-0 items-center gap-1.5">
                      <Button type="button" variant="ghost" size="xs" disabled={isBusy} testId={`preflight-trigger-${folder.id}`} onClick={(): void => { if (openPreflightId === folder.id) { setOpenPreflightId(null); } else { void runPreflight(folder.id); } }}>
                        <Icon name="shield-check" className="h-3.5 w-3.5" aria-hidden="true" /><span>{tr('folders.canWork')}</span>
                      </Button>
                      {offersGitInit(folder) ? (
                        <Button type="button" variant="ghost" size="xs" disabled={isBusy} testId={`git-init-offer-${folder.id}`} onClick={(): void => setGitInitFolder(folder)}>
                          <Icon name="git-branch" className="h-3.5 w-3.5" aria-hidden="true" /><span>{tr('folders.setUpGit')}</span>
                        </Button>
                      ) : null}
                      {isRemoving ? (
                        <span className="text-2xs text-muted-foreground">
                          {tr('folders.removing')}
                        </span>
                      ) : (
                        <ActionMenu
                          ariaLabel={tr('folders.moreActions', { label: folder.label })}
                          testId={`linked-folder-menu-${folder.id}`}
                        >
                          <DropdownMenuItem disabled={isBusy} testId={`edit-linked-folder-${folder.id}`} onSelect={(): void => openFolderDialog(folder)}>
                            <span>{tr('folders.edit')}</span><Icon name="pencil" aria-hidden="true" />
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
                              <span>{tr('folders.remove')}</span>
                              <Icon name="trash-2" aria-hidden="true" />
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

        <Panel title={tr('folders.link')} testId="link-folder-panel">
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
                  <span>{tr('folders.path')}</span>
                  <span aria-hidden="true" className="text-status-error">
                    *
                  </span>
                </label>
                <div className="flex items-center gap-2">
                  <input
                    {...part('field')}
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
                    {tr('folders.browse')}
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
                  <span>{tr('folders.label')}</span>
                  <span aria-hidden="true" className="text-status-error">
                    *
                  </span>
                </label>
                <input
                  {...part('field')}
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
                  placeholder={tr('folders.labelPlaceholder')}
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
                label={tr('folders.access')}
                value={newAccess}
                onChange={handleAccessChange}
                options={FOLDER_ACCESS_OPTIONS}
                disabled={isBusy}
                error={linkAccessError}
                hint={tr('folders.accessHint')}
                testId="link-folder-access"
              />

              <div className="flex flex-col gap-1">
                <label
                  htmlFor="link-folder-description"
                  className="text-xs font-medium text-foreground"
                >
                  {tr('folders.description')}
                </label>
                <input
                  {...part('field')}
                  id="link-folder-description"
                  name="description"
                  type="text"
                  value={newDescription}
                  disabled={isBusy}
                  onChange={(event: ChangeEvent<HTMLInputElement>): void => {
                    setNewDescription(event.currentTarget.value);
                    clearLocalFieldError('description');
                  }}
                  placeholder={tr('folders.descriptionPlaceholder')}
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
                <Icon name="folder-plus" className="h-3.5 w-3.5" aria-hidden="true" />
                <span>
                  {addingFolder ? tr('folders.linking') : tr('folders.linkButton')}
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

      <Dialog open={dialogOpen} onOpenChange={setDialogOpen}>
        <DialogContent testId="folder-editor-dialog" className="max-w-xl overflow-y-auto">
          <DialogHeader>
            <DialogTitle>{dialogDraft.editingId !== null ? tr('folders.editTitle') : tr('folders.addTitle')}</DialogTitle>
            <DialogDescription>{tr('folders.dialogHint')}</DialogDescription>
          </DialogHeader>
          <form data-testid="folder-editor-form" onSubmit={(e: FormEvent<HTMLFormElement>): void => { e.preventDefault(); void submitDialog(); }} className="space-y-3 px-5 py-4">
              <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
                <div className="flex flex-col gap-1 sm:col-span-2">
                  <label htmlFor="dialog-folder-path" className="text-xs font-medium text-foreground">{tr('folders.path')}</label>
                  <div className="flex items-center gap-2">
                    <input {...part('field')} id="dialog-folder-path" data-testid="dialog-folder-path" type="text" value={dialogDraft.path} disabled={dialogSaving} onChange={(e: ChangeEvent<HTMLInputElement>): void => { const v = e.currentTarget.value; setDialogDraft((p) => ({ ...p, path: v })); clearLocalFieldError('path'); }} className={buildInputClassName(linkPathError !== undefined, 'font-mono text-xs')} />
                    <Button type="button" variant="secondary" size="md" disabled={dialogSaving} testId="dialog-folder-browse-button" onClick={(): void => setPickerTarget('dialog')}>{tr('folders.browse')}</Button>
                  </div>
                  <FieldErrorText message={linkPathError} testId="dialog-folder-path-error" />
                </div>
                <div className="flex flex-col gap-1">
                  <label htmlFor="dialog-folder-label" className="text-xs font-medium text-foreground">{tr('folders.label')}</label>
                  <input {...part('field')} id="dialog-folder-label" data-testid="dialog-folder-label" type="text" value={dialogDraft.label} disabled={dialogSaving} onChange={(e: ChangeEvent<HTMLInputElement>): void => { const v = e.currentTarget.value; setDialogDraft((p) => ({ ...p, label: v })); clearLocalFieldError('label'); }} className={buildInputClassName(linkLabelError !== undefined)} />
                  <FieldErrorText message={linkLabelError} testId="dialog-folder-label-error" />
                </div>
                <NativeSelect id="dialog-folder-access" label={tr('folders.access')} value={dialogDraft.access} onChange={(raw: string): void => { const parsed = parseFolderAccessMode(raw); if (parsed !== null) setDialogDraft((p) => ({ ...p, access: parsed })); }} options={FOLDER_ACCESS_OPTIONS} disabled={dialogSaving || dialogDraft.isPrimary} testId="dialog-folder-access" />
                {editedFolder !== undefined ? (
                  <div className="flex flex-col gap-1">
                    <span className="text-xs font-medium text-foreground">{tr('folders.defaultTarget')}</span>
                    <TargetBranchPicker
                      folder={editedFolder}
                      value={dialogDraft.defaultTargetBranch}
                      branches={branchesByFolderId[editedFolder.id] ?? []}
                      loading={loadingBranches}
                      error={branchErrorByFolderId[editedFolder.id]}
                      onRetry={(): void => loadBranches(editedFolder.id)}
                      noneLabel={tr('folders.noneTarget')}
                      testIdPrefix="branch-selector"
                      onChange={(b): void => setDialogDraft((p) => ({ ...p, defaultTargetBranch: b }))}
                    />
                  </div>
                ) : null}
                <div className="flex flex-col gap-1">
                  <label htmlFor="dialog-folder-check-command" className="text-xs font-medium text-foreground">{tr('folders.checkCommand')}</label>
                  <input {...part('field')} id="dialog-folder-check-command" data-testid="dialog-folder-check-command" type="text" value={dialogDraft.checkCommand} disabled={dialogSaving} onChange={(e: ChangeEvent<HTMLInputElement>): void => { const v = e.currentTarget.value; setDialogDraft((p) => ({ ...p, checkCommand: v })); }} placeholder="e.g., cargo test" className={buildInputClassName(false, 'font-mono text-xs')} />
                </div>
                <div className="flex flex-col gap-1">
                  <label htmlFor="dialog-folder-junit-report-path" className="text-xs font-medium text-foreground">{tr('folders.junit')}</label>
                  <input {...part('field')} id="dialog-folder-junit-report-path" data-testid="dialog-folder-junit-report-path" type="text" value={dialogDraft.junitReportPath} disabled={dialogSaving} onChange={(e: ChangeEvent<HTMLInputElement>): void => { const v = e.currentTarget.value; setDialogDraft((p) => ({ ...p, junitReportPath: v })); clearLocalFieldError('junit_report_path'); }} placeholder="e.g., target/junit.xml" className={buildInputClassName(linkJunitPathError !== undefined, 'font-mono text-xs')} />
                  <FieldErrorText message={linkJunitPathError} testId="dialog-folder-junit-report-path-error" />
                </div>
                <div className="flex flex-col gap-1">
                  <label htmlFor="dialog-folder-preview-command" className="text-xs font-medium text-foreground">{tr('folders.previewCommand')}</label>
                  <input {...part('field')} id="dialog-folder-preview-command" data-testid="dialog-folder-preview-command" type="text" value={dialogDraft.previewCommand} disabled={dialogSaving} onChange={(e: ChangeEvent<HTMLInputElement>): void => { const v = e.currentTarget.value; setDialogDraft((p) => ({ ...p, previewCommand: v })); clearLocalFieldError('preview_command'); }} placeholder="e.g., pnpm dev --port $PORT" className={buildInputClassName(linkPreviewCommandError !== undefined, 'font-mono text-xs')} />
                  <FieldErrorText message={linkPreviewCommandError} testId="dialog-folder-preview-command-error" />
                </div>
                <div className="flex flex-col gap-1">
                  <label htmlFor="dialog-folder-preview-path" className="text-xs font-medium text-foreground">{tr('folders.previewPath')}</label>
                  <input {...part('field')} id="dialog-folder-preview-path" data-testid="dialog-folder-preview-path" type="text" value={dialogDraft.previewPath} disabled={dialogSaving} onChange={(e: ChangeEvent<HTMLInputElement>): void => { const v = e.currentTarget.value; setDialogDraft((p) => ({ ...p, previewPath: v })); clearLocalFieldError('preview_path'); }} placeholder="e.g., / or index.html" className={buildInputClassName(linkPreviewPathError !== undefined, 'font-mono text-xs')} />
                  <FieldErrorText message={linkPreviewPathError} testId="dialog-folder-preview-path-error" />
                </div>
              </div>
              <div className="flex flex-col gap-1">
                <label htmlFor="dialog-folder-description" className="text-xs font-medium text-foreground">{tr('folders.description')}</label>
                <input {...part('field')} id="dialog-folder-description" data-testid="dialog-folder-description" type="text" value={dialogDraft.description} disabled={dialogSaving} onChange={(e: ChangeEvent<HTMLInputElement>): void => { const v = e.currentTarget.value; setDialogDraft((p) => ({ ...p, description: v })); }} className={buildInputClassName(false)} />
              </div>
              <FolderAssetRulesFields draft={dialogDraft} checked={assetRules} disabled={dialogSaving} onChange={(patch): void => setDialogDraft((p) => ({ ...p, ...patch }))} />
              <div className="flex flex-wrap items-center gap-4 pt-1 text-xs">
                <label className="inline-flex items-center gap-2 cursor-pointer"><input {...part('switch')} type="checkbox" role="switch" aria-checked={dialogDraft.hooksEnabled} checked={dialogDraft.hooksEnabled} data-testid="dialog-folder-hooks-toggle" onChange={(e: ChangeEvent<HTMLInputElement>): void => { const c = e.currentTarget.checked; setDialogDraft((p) => ({ ...p, hooksEnabled: c })); }} /><span>{tr('folders.hooks')}</span></label>
                <label className="inline-flex items-center gap-2 cursor-pointer"><input {...part('switch')} type="checkbox" role="switch" aria-checked={dialogDraft.allowSubmoduleCommits} checked={dialogDraft.allowSubmoduleCommits} data-testid="dialog-folder-submodules-toggle" onChange={(e: ChangeEvent<HTMLInputElement>): void => { const c = e.currentTarget.checked; setDialogDraft((p) => ({ ...p, allowSubmoduleCommits: c })); }} /><span>{tr('folders.submodules')}</span></label>
              </div>
              <div className="space-y-1.5 border-t border-border pt-3">
                <label htmlFor="ignored-files-input" className="text-xs font-medium text-foreground">{tr('folders.ignored')}</label>
                <div className="flex items-center gap-2">
                  <input {...part('field')} id="ignored-files-input" data-testid="ignored-files-input" type="text" value={ignoredDraft} onChange={(e: ChangeEvent<HTMLInputElement>): void => { const v = e.currentTarget.value; setIgnoredDraft(v); setIgnoredError(v.trim().length > 0 ? validateIgnoredCopyPath(v) : null); }} placeholder={tr('folders.ignoredPlaceholder')} aria-invalid={ignoredError !== null} className={buildInputClassName(ignoredError !== null, 'font-mono text-xs')} />
                  <Button type="button" variant="secondary" size="sm" disabled={ignoredError !== null || ignoredDraft.trim().length === 0} testId="ignored-files-add-button" onClick={handleAddIgnoredPath}>{tr('folders.addPath')}</Button>
                </div>
                <FieldErrorText message={ignoredError ?? undefined} testId="ignored-files-error" />
                {dialogDraft.ignoredFilesToCopy.length > 0 ? (
                  <div className="flex flex-wrap gap-1.5 pt-1" data-testid="ignored-files-list">
                    {dialogDraft.ignoredFilesToCopy.map((relPath, idx) => (
                      <span key={relPath} {...part('chip')} data-testid={`ignored-file-item-${String(idx)}`} className="inline-flex items-center gap-1 rounded-sm border border-border bg-muted px-2 py-0.5 font-mono text-2xs text-foreground">
                        <span>{relPath}</span>
                        <button {...part('button', { variant: 'ghost', size: 'icon-sm' })} type="button" aria-label={tr('folders.removePath', { path: relPath })} data-testid={`ignored-file-remove-${String(idx)}`} onClick={(): void => setDialogDraft((p) => ({ ...p, ignoredFilesToCopy: p.ignoredFilesToCopy.filter((item) => item !== relPath) }))} className="text-muted-foreground hover:text-foreground"><Icon name="x" className="h-3 w-3" aria-hidden="true" /></button>
                      </span>
                    ))}
                  </div>
                ) : null}
              </div>
              <DialogFooter className="px-0 pb-0">
                <Button type="button" variant="secondary" size="sm" disabled={dialogSaving} testId="folder-editor-cancel" onClick={(): void => setDialogOpen(false)}>{tr('ui.common.cancel')}</Button>
                <Button type="submit" variant="primary" size="sm" disabled={dialogSaving || !assetRules.ok} testId="folder-editor-submit">{dialogSaving ? tr('folders.saving') : dialogDraft.editingId !== null ? tr('folders.saveChanges') : tr('folders.add')}</Button>
              </DialogFooter>
          </form>
        </DialogContent>
      </Dialog>

      <FolderPickerModal
        isOpen={pickerTarget !== null}
        title={tr('folders.pickerTitle')}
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
