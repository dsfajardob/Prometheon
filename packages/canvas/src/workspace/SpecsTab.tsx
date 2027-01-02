import { useEffect, useMemo, useRef, useState } from 'react';
import type { ChangeEvent, FormEvent, ReactElement } from 'react';
import type {
  CopySpecToProjectResponse, CreateProjectSpecRequest, ImportProjectSpecRequest, Project, ProjectSpecDetail,
  ProjectSpecStatus, ProjectSpecSummary, ProjectSpecVersion, SessionId, SessionViewTab, SpecDocument,
  SpecId, SpecProgressReport, SpecVersionDiff, UpdateProjectSpecRequest,
} from '@prometheon/contracts';
import { useDisclaimerStore, useNavigationStore, useProjectStore, useSessionStore } from '@prometheon/domain';
import type { Spec002ApiClient } from '@prometheon/domain';
import {
  AttachmentPasteZone,
  Badge,
  Button,
  ErrorBanner,
  FieldErrorText,
  Icon,
  NativeSelect,
  PageContainer,
  Panel,
  PictureThumbnails,
  PromptTextarea,
  SectionHeading,
  Tabs,
  TabsList,
  TabsTrigger,
  getLocale,
  part,
  translate,
  useI18n,
  withAttachmentLinks,
} from '@prometheon/ui';
import type { MessageKey, MessageParams, NativeSelectOption, PastedAttachment } from '@prometheon/ui';
import { projectPictureHost } from '../pictureHost';
import { SpecDiffPanel } from './SpecDiffPanel';
import { SpecProgressPanel } from './SpecProgressPanel';
import {
  buildInputClassName,
  extractSubmissionError,
  formatSubmissionErrorWithFields,
  formatUtcTimestamp,
  getSpecStatusMeta,
  mergeFieldErrors,
  parseSpecStatus,
} from './shared';

const tr = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);

export interface SpecsTabProps {
  readonly project: Project;
  readonly specs: readonly ProjectSpecSummary[];
  readonly activeSpecDetail: ProjectSpecDetail | null;
  readonly includeArchived: boolean;
  readonly loading?: boolean | undefined;
  readonly errorMessage?: string | null | undefined;
  readonly fieldErrors?: Readonly<Record<string, string>> | undefined;
  readonly onToggleIncludeArchived: (include: boolean) => void | Promise<void>;
  readonly onSelectSpec: (
    specId: SpecId,
  ) => void | Promise<ProjectSpecDetail | null | void>;
  readonly onCreateSpec: (
    req: CreateProjectSpecRequest,
  ) => Promise<ProjectSpecDetail | null | void>;
  readonly onUpdateSpec: (
    specId: SpecId,
    req: UpdateProjectSpecRequest,
  ) => Promise<ProjectSpecDetail | null | void>;
  readonly onCopyToProject: (specId: SpecId, version?: number, folderId?: string) => Promise<CopySpecToProjectResponse | null>;
  readonly onImportSpec?: ((req: ImportProjectSpecRequest) => Promise<ProjectSpecDetail | null | void>) | undefined;
  readonly onLoadSpecDiff?: ((specId: SpecId, verA: number, verB: number) => Promise<SpecVersionDiff | null>) | undefined;
  readonly onLoadSpecProgress?: ((specId: SpecId) => Promise<SpecProgressReport | null>) | undefined;
  readonly specProgressById?: Readonly<Record<string, SpecProgressReport>> | undefined;
  readonly specDiff?: SpecVersionDiff | null | undefined;
  readonly onStartSessionFromSpec?: ((spec: ProjectSpecSummary, version: number) => void | Promise<void>) | undefined;
  readonly onOpenSession?: ((sessionId: SessionId, tab?: SessionViewTab) => void) | undefined;
  readonly apiClient?: Spec002ApiClient | undefined;
  readonly onClearErrors?: (() => void) | undefined;
}

interface HeadingItem { readonly level: 1 | 2 | 3; readonly text: string; readonly offset: number }
const IMPORT_EXT_RE = /\.(md|markdown|txt)$/i;
const resolveVersionDocs = (ver: ProjectSpecVersion | undefined): readonly SpecDocument[] =>
  ver === undefined ? [{ path: 'product-spec.md', content: '' }] : ver.documents != null && ver.documents.length > 0 ? ver.documents : [{ path: 'product-spec.md', content: ver.markdown_body }];

function extractHeadings(md: string): readonly HeadingItem[] {
  const out: HeadingItem[] = [];
  let offset = 0;
  for (const line of md.split('\n')) {
    const m = /^(#{1,3})\s+(.+?)\s*#*$/.exec(line);
    const lvl = m?.[1]?.length;
    if (m?.[2] !== undefined && (lvl === 1 || lvl === 2 || lvl === 3)) out.push({ level: lvl, text: m[2], offset });
    offset += line.length + 1;
  }
  return out;
}
async function readBrowserFileText(file: File): Promise<string> {
  if (typeof file.text === 'function') return await file.text();
  return await new Promise<string>((resolve, reject) => {
    const r = new FileReader();
    r.onload = (): void => { resolve(typeof r.result === 'string' ? r.result : ''); };
    r.onerror = (): void => { reject(new Error(`Failed to read ${file.name}`)); };
    r.readAsText(file);
  });
}

const SPEC_STATUSES: readonly ProjectSpecStatus[] = ['Draft', 'InProgress', 'Done', 'Archived'];
/** A spec status in words; the value stays the wire one. */
const specStatusWord = (status: ProjectSpecStatus): string => tr(`specsTab.status.${status}`);

function getDefaultSelectedVersion(detail: ProjectSpecDetail | null): number {
  if (detail === null) {
    return 1;
  }
  const exact = detail.versions.find(
    (item) => item.version === detail.spec.current_version,
  );
  if (exact !== undefined) {
    return exact.version;
  }
  let highest = detail.spec.current_version;
  for (const item of detail.versions) {
    if (item.version > highest) {
      highest = item.version;
    }
  }
  return highest;
}

interface SpecEditorOverride {
  readonly snapshotKey: string;
  readonly selectedVersion: number;
  readonly title: string;
  readonly status: ProjectSpecStatus;
  readonly documents: readonly SpecDocument[];
  readonly activeDocPath: string;
}

interface CopyResultBannerState {
  readonly specId: SpecId;
  readonly response: CopySpecToProjectResponse;
}

export function SpecsTab(props: SpecsTabProps): ReactElement {
  const {
    project,
    specs,
    activeSpecDetail,
    includeArchived,
    loading = false,
    errorMessage,
    fieldErrors,
    onToggleIncludeArchived,
    onSelectSpec,
    onCreateSpec,
    onUpdateSpec,
    onCopyToProject, onImportSpec, onLoadSpecDiff, onLoadSpecProgress, specProgressById: propProgressById, specDiff: propDiff, onStartSessionFromSpec, onOpenSession, apiClient, onClearErrors,
  } = props;
  useI18n();
  const SPEC_STATUS_OPTIONS: readonly NativeSelectOption[] = SPEC_STATUSES.map((s) => ({ value: s, label: specStatusWord(s) }));
  const storeProgressById = useProjectStore((s) => s.specProgressById);
  const storeLoadingProgressId = useProjectStore((s) => s.loadingSpecProgressId);
  const storeDiff = useProjectStore((s) => s.specDiff);
  const storeLoadingDiff = useProjectStore((s) => s.loadingSpecDiff);

  const [isCreatingNew, setIsCreatingNew] = useState<boolean>(false);
  const [newTitle, setNewTitle] = useState<string>('');
  const [newBody, setNewBody] = useState<string>('');
  // Pictures pasted into the new spec or the open document, saved as Markdown picture lines at its end.
  const [newPictures, setNewPictures] = useState<readonly PastedAttachment[]>([]);
  // Per spec and document: a picture belongs to the document it was pasted in.
  const [docPictures, setDocPictures] = useState<Readonly<Record<string, readonly PastedAttachment[]>>>({});
  const pictureHost = useMemo(() => projectPictureHost(project.id), [project.id]);
  const pictureUpload = pictureHost?.upload ?? null;
  const [detailTab, setDetailTab] = useState<'editor' | 'diff' | 'progress'>('editor');
  const [activeHeadingOffset, setActiveHeadingOffset] = useState<number | null>(null);
  const importInputRef = useRef<HTMLInputElement | null>(null);
  const [localDiff, setLocalDiff] = useState<SpecVersionDiff | null>(null);
  const [loadingDiff, setLoadingDiff] = useState<boolean>(false);
  const [loadingProgress, setLoadingProgress] = useState<boolean>(false);
  const [startingSession, setStartingSession] = useState<boolean>(false);

  const [editorOverride, setEditorOverride] =
    useState<SpecEditorOverride | null>(null);
  const [submittingCreate, setSubmittingCreate] = useState<boolean>(false);
  const [submittingUpdate, setSubmittingUpdate] = useState<boolean>(false);
  const [copying, setCopying] = useState<boolean>(false);
  const [copyBanner, setCopyBanner] = useState<CopyResultBannerState | null>(
    null,
  );
  const [localErrorMessage, setLocalErrorMessage] = useState<string | null>(
    null,
  );
  const [localFieldErrors, setLocalFieldErrors] = useState<
    Record<string, string>
  >({});

  const snapshotKey =
    activeSpecDetail !== null
      ? `${activeSpecDetail.spec.id}\u0000${String(activeSpecDetail.spec.current_version)}\u0000${activeSpecDetail.spec.title}\u0000${activeSpecDetail.spec.status}`
      : null;

  const defaultSelectedVersion = getDefaultSelectedVersion(activeSpecDetail);
  const defaultTitle = activeSpecDetail?.spec.title ?? '';
  const defaultStatus: ProjectSpecStatus =
    activeSpecDetail?.spec.status ?? 'Draft';
  const defaultVersionRec = activeSpecDetail?.versions.find((v) => v.version === defaultSelectedVersion) ?? activeSpecDetail?.versions[activeSpecDetail.versions.length - 1];
  const defaultDocs = resolveVersionDocs(defaultVersionRec);

  const activeOverride =
    snapshotKey !== null &&
    editorOverride !== null &&
    editorOverride.snapshotKey === snapshotKey
      ? editorOverride
      : null;

  const selectedVersion =
    activeOverride !== null
      ? activeOverride.selectedVersion
      : defaultSelectedVersion;
  const draftTitle =
    activeOverride !== null ? activeOverride.title : defaultTitle;
  const draftStatus: ProjectSpecStatus =
    activeOverride !== null ? activeOverride.status : defaultStatus;
  const draftDocs = activeOverride !== null ? activeOverride.documents : defaultDocs;
  const activeDoc = draftDocs.find((d) => d.path === activeOverride?.activeDocPath) ?? draftDocs[0] ?? { path: 'product-spec.md', content: '' };
  const draftBody = activeDoc.content;
  const docPictureKey = (path: string): string => `${activeSpecDetail?.spec.id ?? ''}\n${path}`;
  const activeDocKey = docPictureKey(activeDoc.path);
  const headings = useMemo(() => extractHeadings(draftBody), [draftBody]);

  const progressById = propProgressById ?? storeProgressById;
  const activeProgress = activeSpecDetail !== null ? (progressById[activeSpecDetail.spec.id] ?? null) : null;
  const activeDiff = propDiff !== undefined ? propDiff : (localDiff ?? storeDiff);

  const copyResult =
    copyBanner !== null &&
    activeSpecDetail !== null &&
    copyBanner.specId === activeSpecDetail.spec.id
      ? copyBanner.response
      : null;

  function patchEditorOverride(
    patch: Partial<Omit<SpecEditorOverride, 'snapshotKey'>>,
  ): void {
    if (snapshotKey === null) {
      return;
    }
    setEditorOverride({
      snapshotKey,
      selectedVersion: patch.selectedVersion ?? selectedVersion,
      title: patch.title ?? draftTitle,
      status: patch.status ?? draftStatus,
      documents: patch.documents ?? draftDocs,
      activeDocPath: patch.activeDocPath ?? activeDoc.path,
    });
  }

  const activeSpecId = activeSpecDetail?.spec.id ?? null;
  useEffect(() => {
    if (activeSpecId === null) return;
    if (onLoadSpecProgress !== undefined) { void onLoadSpecProgress(activeSpecId); return; }
    if (apiClient?.getSpecProgress !== undefined) { void useProjectStore.getState().loadSpecProgress(apiClient, activeSpecId); }
  }, [activeSpecId, onLoadSpecProgress, apiClient]);

  const visibleSpecs = useMemo<readonly ProjectSpecSummary[]>(() => {
    if (includeArchived) {
      return specs;
    }
    return specs.filter((item) => item.status !== 'Archived');
  }, [specs, includeArchived]);

  const sortedVersions = useMemo<readonly ProjectSpecVersion[]>(() => {
    if (activeSpecDetail === null) {
      return [];
    }
    return [...activeSpecDetail.versions].sort((a, b) => b.version - a.version);
  }, [activeSpecDetail]);

  const versionSelectOptions = useMemo<readonly NativeSelectOption[]>(() => {
    if (activeSpecDetail === null) {
      return [];
    }
    return sortedVersions.map((ver) => {
      const latestTag =
        ver.version === activeSpecDetail.spec.current_version
          ? tr('specsTab.latestTag')
          : '';
      return {
        value: String(ver.version),
        label: `v${String(ver.version)}${latestTag} · ${ver.author_label} · ${formatUtcTimestamp(ver.created_at_utc_ms)}`,
      };
    });
  }, [activeSpecDetail, sortedVersions]);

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

  const targetCopyPath = `${project.root_path.replace(/\/+$/, '')}/docs/product-spec.md`;

  function handleDismissError(): void {
    setLocalErrorMessage(null);
    setLocalFieldErrors({});
    onClearErrors?.();
  }

  function handleOpenNewSpecForm(): void {
    setIsCreatingNew(true);
    setLocalErrorMessage(null);
    setLocalFieldErrors({});
    onClearErrors?.();
  }

  function handleCancelNewSpec(): void {
    setIsCreatingNew(false);
    setLocalErrorMessage(null);
    setLocalFieldErrors({});
  }

  async function runToggleIncludeArchived(checked: boolean): Promise<void> {
    setLocalErrorMessage(null);
    try {
      await onToggleIncludeArchived(checked);
    } catch (err: unknown) {
      const extracted = extractSubmissionError(err);
      setLocalErrorMessage(extracted.errorMessage);
    }
  }

  async function runSelectSpec(specId: SpecId): Promise<void> {
    setIsCreatingNew(false);
    setLocalErrorMessage(null);
    setLocalFieldErrors({});
    try {
      await onSelectSpec(specId);
    } catch (err: unknown) {
      const extracted = extractSubmissionError(err);
      setLocalErrorMessage(extracted.errorMessage);
    }
  }

  async function submitCreateSpec(): Promise<void> {
    const trimmedTitle = newTitle.trim();
    if (trimmedTitle.length === 0) {
      setLocalFieldErrors({ title: tr('specsTab.titleRequired') });
      setLocalErrorMessage(tr('specsTab.titleForNew'));
      return;
    }

    setLocalErrorMessage(null);
    setLocalFieldErrors({});
    onClearErrors?.();
    setSubmittingCreate(true);

    const request: CreateProjectSpecRequest = {
      title: trimmedTitle,
      markdown_body: withAttachmentLinks(newBody, newPictures),
      author_label: 'user',
    };

    try {
      const created = await onCreateSpec(request);
      if (created !== null && created !== undefined) {
        setNewTitle('');
        setNewBody('');
        setNewPictures([]);
        setIsCreatingNew(false);
      }
    } catch (err: unknown) {
      const extracted = extractSubmissionError(err);
      setLocalErrorMessage(extracted.errorMessage);
      setLocalFieldErrors(extracted.fieldErrors);
    } finally {
      setSubmittingCreate(false);
    }
  }

  function handleCreateSubmit(event: FormEvent<HTMLFormElement>): void {
    event.preventDefault();
    void submitCreateSpec();
  }

  function handleVersionChange(rawValue: string): void {
    if (activeSpecDetail === null) {
      return;
    }
    const parsed = Number.parseInt(rawValue, 10);
    if (!Number.isInteger(parsed)) {
      return;
    }
    const target = activeSpecDetail.versions.find(
      (item) => item.version === parsed,
    );
    if (target === undefined) {
      return;
    }
    const nextDocs = resolveVersionDocs(target);
    patchEditorOverride({
      selectedVersion: target.version,
      documents: nextDocs,
      activeDocPath: nextDocs[0]?.path ?? 'product-spec.md',
    });
  }

  function handleStatusChange(rawValue: string): void {
    const parsed = parseSpecStatus(rawValue);
    if (parsed !== null) {
      patchEditorOverride({ status: parsed });
    }
  }

  async function submitUpdateSpec(): Promise<void> {
    if (activeSpecDetail === null) {
      return;
    }
    const trimmedTitle = draftTitle.trim();
    if (trimmedTitle.length === 0) {
      setLocalFieldErrors({ title: tr('specsTab.titleRequired') });
      setLocalErrorMessage(tr('specsTab.titleEmpty'));
      return;
    }

    setLocalErrorMessage(null);
    setLocalFieldErrors({});
    onClearErrors?.();
    setSubmittingUpdate(true);

    const documents = draftDocs.map((d) => ({ ...d, content: withAttachmentLinks(d.content, docPictures[docPictureKey(d.path)] ?? []) }));
    const request: UpdateProjectSpecRequest = {
      title: trimmedTitle,
      status: draftStatus,
      markdown_body: documents[0]?.content ?? draftBody,
      documents,
      author_label: 'user',
    };

    try {
      if ((await onUpdateSpec(activeSpecDetail.spec.id, request)) !== null) {
        const saved = new Set(draftDocs.map((d) => docPictureKey(d.path)));
        setDocPictures((all) => Object.fromEntries(Object.entries(all).filter(([key]) => !saved.has(key))));
      }
    } catch (err: unknown) {
      const extracted = extractSubmissionError(err);
      setLocalErrorMessage(extracted.errorMessage);
      setLocalFieldErrors(extracted.fieldErrors);
    } finally {
      setSubmittingUpdate(false);
    }
  }

  function handleUpdateSubmit(event: FormEvent<HTMLFormElement>): void {
    event.preventDefault();
    void submitUpdateSpec();
  }

  async function runCopyToProject(folderId?: string): Promise<void> {
    if (activeSpecDetail === null) {
      return;
    }
    setLocalErrorMessage(null);
    setCopying(true);
    try {
      const result = folderId !== undefined
        ? await onCopyToProject(activeSpecDetail.spec.id, selectedVersion, folderId)
        : await onCopyToProject(activeSpecDetail.spec.id, selectedVersion);
      if (result !== null) {
        setCopyBanner({
          specId: activeSpecDetail.spec.id,
          response: result,
        });
      }
    } catch (err: unknown) {
      const extracted = extractSubmissionError(err);
      setLocalErrorMessage(extracted.errorMessage);
    } finally {
      setCopying(false);
    }
  }

  async function handleImportFiles(event: ChangeEvent<HTMLInputElement>): Promise<void> {
    const files = Array.from(event.currentTarget.files ?? []);
    event.currentTarget.value = '';
    if (files.length === 0) return;
    const bad = files.find((f) => !IMPORT_EXT_RE.test(f.name));
    if (bad !== undefined) { setLocalErrorMessage(tr('specsTab.unsupported', { name: bad.name })); return; }
    setLocalErrorMessage(null);
    try {
      const documents: SpecDocument[] = await Promise.all(files.map(async (f) => ({ path: f.name, content: await readBrowserFileText(f) })));
      const title = (files[0]?.name ?? 'Imported Spec').replace(IMPORT_EXT_RE, '').trim() || 'Imported Spec';
      const req: ImportProjectSpecRequest = { title, status: 'Draft', markdown_body: documents[0]?.content ?? '', documents, author_label: 'user' };
      if (onImportSpec !== undefined) await onImportSpec(req);
      else if (apiClient?.importProjectSpec !== undefined) await useProjectStore.getState().importSpec(apiClient, project.id, req);
      else await onCreateSpec({ title, markdown_body: req.markdown_body ?? '', author_label: 'user', documents });
      setIsCreatingNew(false);
      setDetailTab('editor');
    } catch (err: unknown) { setLocalErrorMessage(extractSubmissionError(err).errorMessage); }
  }

  async function handleLoadDiff(specId: SpecId, verA: number, verB: number): Promise<SpecVersionDiff | null> {
    setLoadingDiff(true);
    try {
      if (onLoadSpecDiff !== undefined) { const res = await onLoadSpecDiff(specId, verA, verB); setLocalDiff(res); return res; }
      if (apiClient?.diffSpecVersions !== undefined) return await useProjectStore.getState().loadSpecDiff(apiClient, specId, verA, verB);
      return null;
    } catch (err: unknown) { setLocalErrorMessage(extractSubmissionError(err).errorMessage); return null; }
    finally { setLoadingDiff(false); }
  }

  async function handleRefreshProgress(): Promise<void> {
    if (activeSpecDetail === null) return;
    setLoadingProgress(true);
    try {
      if (onLoadSpecProgress !== undefined) await onLoadSpecProgress(activeSpecDetail.spec.id);
      else if (apiClient?.getSpecProgress !== undefined) await useProjectStore.getState().loadSpecProgress(apiClient, activeSpecDetail.spec.id);
    } catch (err: unknown) { setLocalErrorMessage(extractSubmissionError(err).errorMessage); }
    finally { setLoadingProgress(false); }
  }

  function handleOpenLinkedSession(sessionId: SessionId): void {
    if (onOpenSession !== undefined) { onOpenSession(sessionId, 'graph'); return; }
    useNavigationStore.getState().openSession(sessionId, 'graph');
  }

  async function handleStartSessionFromSpec(): Promise<void> {
    if (activeSpecDetail === null || activeSpecDetail.spec.status === 'Archived') return;
    setStartingSession(true);
    setLocalErrorMessage(null);
    try {
      if (onStartSessionFromSpec !== undefined) { await onStartSessionFromSpec(activeSpecDetail.spec, selectedVersion); return; }
      const created = await useSessionStore.getState().createSession({
        project_id: project.id, project_name: project.name, title: activeSpecDetail.spec.title,
        brief: draftBody.slice(0, 500) || activeSpecDetail.spec.title, yolo_enabled: project.settings?.yolo_defaults ?? false,
        turns: [{ title: 'Implement spec', round: 1, requires: 'Workspace ready', output_spec: { requirement: 'Optional', expected_kind: 'Code', description: 'Spec output' }, human_gate: false, loop_label: null, agent_names: [] }],
        spec_id: activeSpecDetail.spec.id, spec_version: selectedVersion,
        ...(project.settings?.delivery_policy != null ? { delivery_policy: project.settings.delivery_policy } : {}),
        ...(project.settings?.commit_author_mode != null ? { commit_author_mode: project.settings.commit_author_mode } : {}),
      });
      handleOpenLinkedSession(created.id);
    } catch (err: unknown) {
      if (useDisclaimerStore.getState().promptIfRequired(err)) return;
      setLocalErrorMessage(formatSubmissionErrorWithFields(err));
    } finally { setStartingSession(false); }
  }

  async function handleMarkDone(): Promise<void> {
    if (activeSpecDetail === null) return;
    setSubmittingUpdate(true);
    try { await onUpdateSpec(activeSpecDetail.spec.id, { status: 'Done', author_label: 'user' }); await handleRefreshProgress(); }
    catch (err: unknown) { setLocalErrorMessage(extractSubmissionError(err).errorMessage); }
    finally { setSubmittingUpdate(false); }
  }

  function handleJumpToHeading(offset: number): void {
    setActiveHeadingOffset(offset);
    const el = document.getElementById('spec-editor-body');
    if (el instanceof HTMLTextAreaElement) { el.focus(); el.setSelectionRange(offset, offset); }
  }

  const isViewingHistoricalVersion =
    activeSpecDetail !== null &&
    selectedVersion < activeSpecDetail.spec.current_version;

  const isArchivedSpec =
    activeSpecDetail !== null && activeSpecDetail.spec.status === 'Archived';

  const selectedVersionRecord =
    activeSpecDetail !== null
      ? activeSpecDetail.versions.find(
          (item) => item.version === selectedVersion,
        )
      : undefined;

  const titleError = mergedFieldErrors['title'];
  const bodyError = mergedFieldErrors['markdown_body'];

  return (
    <section
      data-testid="specs-tab"
      className="prometheon-sidebar-scroll min-h-0 flex-1 overflow-y-auto text-foreground"
    >
      <PageContainer width="wide" className="gap-6">
        <div className="flex min-w-0 flex-col gap-1">
          <SectionHeading
            title={tr('specsTab.title')}
            count={visibleSpecs.length}
            actions={
              <div className="flex items-center gap-2">
                <input {...part('field')} ref={importInputRef} type="file" accept=".md,.markdown,.txt" multiple className="hidden" data-testid="spec-import-input" onChange={(e): void => { void handleImportFiles(e); }} />
                <Button variant="secondary" size="sm" onClick={(): void => { importInputRef.current?.click(); }} testId="spec-import-button">
                  <Icon name="upload" className="h-3.5 w-3.5" aria-hidden="true" /><span>{tr('specsTab.import')}</span>
                </Button>
                <Button variant={isCreatingNew || activeSpecDetail !== null ? 'secondary' : 'primary'} size="sm" onClick={handleOpenNewSpecForm} testId="new-spec-button">
                  <span>{tr('specsTab.new')}</span>
                </Button>
              </div>
            }
          />
          <p className="truncate text-xs text-muted-foreground">
            {tr('specsTab.intro')}{' '}
            <span title={targetCopyPath} className="font-mono text-2xs">
              {targetCopyPath}
            </span>
          </p>
        </div>

        <ErrorBanner
          title={tr('specsTab.error')}
          messages={errorBannerMessages}
          onDismiss={handleDismissError}
          testId="specs-error-banner"
        />

        <div className="grid grid-cols-1 items-start gap-6 lg:grid-cols-12">
          <div className="lg:col-span-4">
            <div data-testid="specs-list-panel" className="space-y-2">
              <div className="space-y-2">
                <div className="flex items-center justify-between gap-2 px-1">
                  <label
                    htmlFor="specs-show-archived"
                    className="inline-flex cursor-pointer items-center gap-2 text-xs text-secondary-foreground select-none hover:text-foreground"
                  >
                    <input
                      {...part('checkbox')}
                      id="specs-show-archived"
                      type="checkbox"
                      checked={includeArchived}
                      onChange={(
                        event: ChangeEvent<HTMLInputElement>,
                      ): void => {
                        void runToggleIncludeArchived(
                          event.currentTarget.checked,
                        );
                      }}
                      className="h-3.5 w-3.5 accent-primary"
                    />
                    <span>{tr('specsTab.showArchived')}</span>
                  </label>
                  <span className="text-2xs text-muted-foreground">
                    {includeArchived ? tr('specsTab.allStatuses') : tr('specsTab.activeOnly')}
                  </span>
                </div>

                {loading ? (
                  <p className="py-3 text-xs text-muted-foreground">
                    {tr('specsTab.loading')}
                  </p>
                ) : visibleSpecs.length === 0 ? (
                  <p
                    data-testid="specs-list-empty"
                    className="px-1 py-2 text-mid text-muted-foreground"
                  >
                    {tr('specsTab.empty')}
                  </p>
                ) : (
                  <ul className="space-y-0.5" data-testid="specs-list">
                    {visibleSpecs.map((item) => {
                      const statusMeta = getSpecStatusMeta(item.status);
                      const isSelected =
                        !isCreatingNew &&
                        activeSpecDetail !== null &&
                        activeSpecDetail.spec.id === item.id;

                      return (
                        <li key={item.id}>
                          <button
                            {...part('row', { state: isSelected ? 'selected' : undefined })}
                            type="button"
                            onClick={(): void => {
                              void runSelectSpec(item.id);
                            }}
                            data-testid={`spec-list-item-${item.id}`}
                            aria-current={isSelected ? 'true' : undefined}
                            className={
                              isSelected
                                ? 'w-full cursor-pointer rounded-md bg-primary/14 px-3 py-2.5 text-left transition-colors'
                                : 'w-full cursor-pointer rounded-md px-3 py-2.5 text-left transition-colors hover:bg-accent'
                            }
                          >
                            <div className="flex items-start justify-between gap-2">
                              <span className="truncate text-xs font-semibold text-foreground">
                                {item.title}
                              </span>
                              <span
                                data-testid={`spec-version-pill-${item.id}`}
                                className="shrink-0 text-2xs tabular-nums text-muted-foreground"
                              >
                                {`v${String(item.current_version)}`}
                              </span>
                            </div>
                            <div className="mt-1.5 flex flex-wrap items-center justify-between gap-2">
                              <Badge
                                tone={statusMeta.tone}
                                testId={`spec-status-pill-${item.id}`}
                              >
                                {specStatusWord(item.status)}
                              </Badge>
                              <div className="flex items-center gap-2 text-2xs tabular-nums text-muted-foreground">
                                {progressById[item.id] !== undefined ? (
                                  <span data-testid={`spec-list-progress-${item.id}`}>
                                    {tr('specsTab.listProgress', { sessions: progressById[item.id]?.linked_sessions.length ?? 0, done: progressById[item.id]?.done_cards ?? 0, total: progressById[item.id]?.total_cards ?? 0 })}
                                  </span>
                                ) : null}
                                <span>
                                  {formatUtcTimestamp(item.updated_at_utc_ms)}
                                </span>
                              </div>
                            </div>
                          </button>
                        </li>
                      );
                    })}
                  </ul>
                )}
              </div>
            </div>
          </div>

          <div className="lg:col-span-8">
            {isCreatingNew ? (
              <Panel title={tr('specsTab.newPanel')} testId="new-spec-panel">
                <form
                  onSubmit={handleCreateSubmit}
                  noValidate
                  className="space-y-4"
                  data-testid="new-spec-form"
                >
                  <div className="flex flex-col gap-1">
                    <label
                      htmlFor="new-spec-title"
                      className="flex items-center gap-1 text-xs font-medium text-foreground"
                    >
                      <span>{tr('specsTab.titleLabel')}</span>
                      <span aria-hidden="true" className="text-status-error">
                        *
                      </span>
                    </label>
                    <input
                      {...part('field')}
                      id="new-spec-title"
                      name="title"
                      type="text"
                      required
                      value={newTitle}
                      disabled={submittingCreate}
                      onChange={(
                        event: ChangeEvent<HTMLInputElement>,
                      ): void => {
                        setNewTitle(event.currentTarget.value);
                        setLocalFieldErrors({});
                      }}
                      placeholder={tr('specsTab.titlePlaceholder')}
                      aria-invalid={titleError !== undefined}
                      {...(titleError !== undefined
                        ? { 'aria-describedby': 'new-spec-title-error' }
                        : {})}
                      className={buildInputClassName(titleError !== undefined)}
                    />
                    <FieldErrorText
                      id="new-spec-title-error"
                      message={titleError}
                      testId="new-spec-title-error"
                    />
                  </div>

                  <AttachmentPasteZone upload={pictureUpload} attachments={newPictures} onAttachmentsChange={setNewPictures} disabled={submittingCreate} testId="new-spec-pictures">
                  <PromptTextarea
                    id="new-spec-body"
                    label={tr('specsTab.bodyLabel')}
                    value={newBody}
                    onChange={setNewBody}
                    rows={12}
                    disabled={submittingCreate}
                    showMetrics
                    error={bodyError}
                    placeholder={tr('specsTab.bodyPlaceholder')}
                    testId="new-spec-body"
                  />
                  </AttachmentPasteZone>

                  <div className="flex items-center justify-end gap-2 pt-1">
                    <Button
                      variant="ghost"
                      size="sm"
                      disabled={submittingCreate}
                      onClick={handleCancelNewSpec}
                      testId="new-spec-cancel"
                    >
                      {tr('ui.common.cancel')}
                    </Button>
                    <Button
                      type="submit"
                      variant="primary"
                      size="sm"
                      disabled={submittingCreate}
                      testId="new-spec-submit"
                    >
                      <Icon name="save" className="h-3.5 w-3.5" aria-hidden="true" />
                      <span>
                        {submittingCreate
                          ? tr('specsTab.creating')
                          : tr('specsTab.create')}
                      </span>
                    </Button>
                  </div>
                </form>
              </Panel>
            ) : activeSpecDetail !== null ? (
              <Panel
                title={`${activeSpecDetail.spec.title} · v${String(activeSpecDetail.spec.current_version)}`}
                testId="spec-editor-panel"
              >
                <div className="space-y-4">
                  <div className="flex flex-wrap items-center justify-between gap-3 border-b border-border pb-3">
                    <div className="flex flex-wrap items-center gap-2" data-testid="spec-detail-metrics">
                      <Badge tone={getSpecStatusMeta(activeSpecDetail.spec.status).tone} testId="spec-detail-status-badge">{specStatusWord(activeSpecDetail.spec.status)}</Badge>
                      <span data-testid="spec-detail-version-badge" className="text-xs font-medium tabular-nums text-foreground">{`v${String(activeSpecDetail.spec.current_version)}`}</span>
                      <span className="text-muted-foreground" aria-hidden="true">·</span>
                      <span data-testid="spec-detail-sessions-count" className="text-xs tabular-nums text-muted-foreground">{tr('specsTab.sessions', { n: activeProgress?.linked_sessions.length ?? 0 })}</span>
                      <span className="text-muted-foreground" aria-hidden="true">·</span>
                      <span data-testid="spec-detail-cards-count" className="text-xs tabular-nums text-muted-foreground">{tr('specsTab.cards', { done: activeProgress?.done_cards ?? 0, total: activeProgress?.total_cards ?? 0 })}</span>
                    </div>
                    <Button type="button" variant="primary" size="sm" disabled={isArchivedSpec || startingSession} onClick={(): void => { void handleStartSessionFromSpec(); }} testId="spec-start-session-button">
                      <Icon name="play" className="h-3.5 w-3.5" aria-hidden="true" />
                      <span>{startingSession ? tr('specsTab.starting') : tr('specsTab.startSession')}</span>
                    </Button>
                  </div>

                  <Tabs value={detailTab} onValueChange={(next): void => {
                    if (next === 'editor' || next === 'diff' || next === 'progress') {
                      setDetailTab(next);
                      if (next === 'progress') void handleRefreshProgress();
                    }
                  }}>
                    <TabsList>
                      <TabsTrigger value="editor" testId="spec-view-tab-editor">{tr('specsTab.tabDocuments')}</TabsTrigger>
                      <TabsTrigger value="diff" testId="spec-view-tab-diff">{tr('specsTab.tabDiff')}</TabsTrigger>
                      <TabsTrigger value="progress" testId="spec-view-tab-progress">{tr('specsTab.tabProgress')}</TabsTrigger>
                    </TabsList>
                  </Tabs>

                  {isArchivedSpec ? (
                    <div
                      role="status"
                      data-testid="spec-archived-banner"
                      className="flex items-start gap-2.5 rounded-md bg-status-warning/10 px-3 py-2.5 text-xs text-status-warning"
                    >
                      <Icon name="alert-triangle"
                        className="mt-0.5 h-4 w-4 shrink-0 text-status-warning"
                        aria-hidden="true"
                      />
                      <span>{tr('specsTab.archivedBanner')}</span>
                    </div>
                  ) : null}

                  {copyResult !== null ? (
                    <div
                      role="status"
                      data-testid="spec-copy-confirmation"
                      className="flex items-start justify-between gap-3 rounded-md bg-status-success/10 px-3 py-2.5 text-xs text-foreground"
                    >
                      <div className="flex items-start gap-2">
                        <Icon name="check-circle-2"
                          className="mt-0.5 h-4 w-4 shrink-0 text-status-success"
                          aria-hidden="true"
                        />
                        <div className="space-y-0.5">
                          <p className="font-semibold tabular-nums text-status-success">
                            {tr('specsTab.copied', { version: copyResult.version })}
                          </p>
                          <p className="font-mono text-2xs text-foreground break-all">
                            {copyResult.written_path}
                          </p>
                          <p className="text-2xs tabular-nums text-muted-foreground">
                            {tr('specsTab.bytesWritten', { n: copyResult.bytes_written })}
                          </p>
                        </div>
                      </div>
                      <Button
                        variant="ghost"
                        size="sm"
                        ariaLabel={tr('specsTab.dismissCopy')}
                        onClick={(): void => {
                          setCopyBanner(null);
                        }}
                        className="shrink-0 px-1.5 text-status-success hover:bg-status-success/20"
                      >
                        <Icon name="x" className="h-3.5 w-3.5" aria-hidden="true" />
                      </Button>
                    </div>
                  ) : null}

                    {detailTab === 'diff' ? (
                      <SpecDiffPanel specId={activeSpecDetail.spec.id} versions={activeSpecDetail.versions} currentVersion={activeSpecDetail.spec.current_version} diff={activeDiff} loading={loadingDiff || storeLoadingDiff} onLoadDiff={handleLoadDiff} />
                    ) : detailTab === 'progress' ? (
                      <SpecProgressPanel spec={activeSpecDetail.spec} report={activeProgress} linkedFolders={project.linked_folders} selectedVersion={selectedVersion} loading={loadingProgress || storeLoadingProgressId === activeSpecDetail.spec.id} copying={copying} markingDone={submittingUpdate} copyResult={copyResult} onRefresh={(): void => { void handleRefreshProgress(); }} onOpenSession={handleOpenLinkedSession} onMarkDone={(): void => { void handleMarkDone(); }} onCopyToProject={(folderId): void => { void runCopyToProject(folderId); }} />
                    ) : (
                    <form onSubmit={handleUpdateSubmit} noValidate className="space-y-4" data-testid="spec-editor-form">
                    <div className="grid grid-cols-1 gap-4 md:grid-cols-12">
                      <div className="flex flex-col gap-1 md:col-span-6">
                        <label
                          htmlFor="spec-editor-title"
                          className="flex items-center gap-1 text-xs font-medium text-foreground"
                        >
                          <span>{tr('specsTab.titleLabel')}</span>
                          <span
                            aria-hidden="true"
                            className="text-status-error"
                          >
                            *
                          </span>
                        </label>
                        <input
                          {...part('field')}
                          id="spec-editor-title"
                          name="title"
                          type="text"
                          required
                          value={draftTitle}
                          disabled={submittingUpdate}
                          onChange={(
                            event: ChangeEvent<HTMLInputElement>,
                          ): void => {
                            patchEditorOverride({
                              title: event.currentTarget.value,
                            });
                            setLocalFieldErrors({});
                          }}
                          aria-invalid={titleError !== undefined}
                          {...(titleError !== undefined
                            ? { 'aria-describedby': 'spec-editor-title-error' }
                            : {})}
                          className={buildInputClassName(
                            titleError !== undefined,
                          )}
                        />
                        <FieldErrorText
                          id="spec-editor-title-error"
                          message={titleError}
                          testId="spec-editor-title-error"
                        />
                      </div>

                      <div className="md:col-span-3">
                        <NativeSelect
                          id="spec-status-select"
                          label={tr('specsTab.status')}
                          value={draftStatus}
                          onChange={handleStatusChange}
                          options={SPEC_STATUS_OPTIONS}
                          disabled={submittingUpdate}
                          testId="spec-status-select"
                        />
                      </div>

                      <div className="md:col-span-3">
                        <NativeSelect
                          id="spec-version-select"
                          label={tr('specsTab.history')}
                          value={String(selectedVersion)}
                          onChange={handleVersionChange}
                          options={versionSelectOptions}
                          disabled={
                            submittingUpdate ||
                            versionSelectOptions.length === 0
                          }
                          testId="spec-version-select"
                        />
                      </div>
                    </div>

                    {selectedVersionRecord !== undefined ? (
                      <div {...part('well')} className="flex flex-wrap items-center justify-between gap-2 rounded-md bg-muted/50 px-3 py-2 text-2xs tabular-nums text-muted-foreground">
                        <span className="inline-flex items-center gap-1.5">
                          <Icon name="history"
                            className="h-3.5 w-3.5 text-primary"
                            aria-hidden="true"
                          />
                          <span>
                            {tr('specsTab.inspecting', { version: selectedVersionRecord.version, author: selectedVersionRecord.author_label, time: formatUtcTimestamp(selectedVersionRecord.created_at_utc_ms) })}
                          </span>
                        </span>
                        {isViewingHistoricalVersion ? (
                          <Badge
                            tone="warning"
                            testId="spec-historical-version-badge"
                            className="tabular-nums"
                          >
                            {tr('specsTab.historical', { version: activeSpecDetail.spec.current_version })}
                          </Badge>
                        ) : (
                          <span className="text-muted-foreground">{tr('specsTab.latest')}</span>
                        )}
                      </div>
                    ) : null}

                    <Tabs value={activeDoc.path} onValueChange={(nextPath): void => { setActiveHeadingOffset(null); patchEditorOverride({ activeDocPath: nextPath }); }}>
                      <TabsList data-testid="spec-doc-tabs" className="flex-wrap">
                        {draftDocs.map((doc) => (<TabsTrigger key={doc.path} value={doc.path} testId={`spec-doc-tab-${doc.path}`}><Icon name="file-text" className="mr-1 inline h-3 w-3" aria-hidden="true" /><span className="font-mono text-2xs">{doc.path}</span></TabsTrigger>))}
                      </TabsList>
                    </Tabs>

                    <div className="grid grid-cols-1 gap-4 md:grid-cols-12">
                      <div className="md:col-span-9">
                        <AttachmentPasteZone listKey={activeDocKey} upload={pictureUpload} attachments={docPictures[activeDocKey] ?? []} onAttachmentsChange={(next) => { setDocPictures((all) => ({ ...all, [activeDocKey]: next })); }} disabled={submittingUpdate} testId="spec-editor-pictures">
                        <PromptTextarea id="spec-editor-body" label={tr('specsTab.markdownOf', { path: activeDoc.path })} value={draftBody} onChange={(nextValue: string): void => { patchEditorOverride({ documents: draftDocs.map((d) => d.path === activeDoc.path ? { ...d, content: nextValue } : d) }); }} rows={14} disabled={submittingUpdate} showMetrics error={bodyError} hint={tr('specsTab.saveHint', { version: activeSpecDetail.spec.current_version + 1 })} testId="spec-editor-body" />
                        <PictureThumbnails text={draftBody} pictureUrl={pictureHost?.url ?? null} testId="spec-editor-picture-lines" />
                        </AttachmentPasteZone>
                      </div>
                      <aside {...part('panel')} data-testid="spec-heading-outline" className="rounded-md border border-border bg-muted/30 p-2.5 md:col-span-3">
                        <div className="mb-2 text-2xs font-semibold text-muted-foreground">{tr('specsTab.outline')}</div>
                        {headings.length === 0 ? <p className="text-2xs text-muted-foreground">{tr('specsTab.noHeadings')}</p> : (
                          <ul className="space-y-1">
                            {headings.map((h, idx) => (
                              <li key={`${String(h.offset)}-${h.text}`}><button {...part('row', { state: activeHeadingOffset === h.offset ? 'current' : undefined })} type="button" data-testid={`spec-outline-item-${String(idx)}`} aria-current={activeHeadingOffset === h.offset ? 'location' : undefined} onClick={(): void => { handleJumpToHeading(h.offset); }} className={`w-full cursor-pointer truncate rounded-sm px-1.5 py-1 text-left text-2xs transition-colors hover:bg-accent ${h.level === 2 ? 'pl-3' : h.level === 3 ? 'pl-5' : 'font-medium'} ${activeHeadingOffset === h.offset ? 'bg-primary/14 text-primary' : 'text-foreground'}`}>{h.text}</button></li>
                            ))}
                          </ul>
                        )}
                      </aside>
                    </div>

                    <div className="flex flex-wrap items-center justify-between gap-3 pt-1">
                      <Button
                        type="button"
                        variant="secondary"
                        size="sm"
                        disabled={copying || submittingUpdate}
                        onClick={(): void => {
                          void runCopyToProject();
                        }}
                        testId="spec-copy-to-project-button"
                      >
                        <Icon name="copy" className="h-3.5 w-3.5" aria-hidden="true" />
                        <span>
                          {copying ? tr('specsTab.copying') : tr('specsTab.copyToProject')}
                        </span>
                      </Button>

                      <div className="flex items-center gap-2">
                        <span className="text-2xs tabular-nums text-muted-foreground">
                          {tr('specsTab.next', { version: activeSpecDetail.spec.current_version + 1 })}
                        </span>
                        <Button
                          type="submit"
                          variant="secondary"
                          size="sm"
                          disabled={submittingUpdate}
                          testId="spec-save-version-button"
                        >
                          <Icon name="save" className="h-3.5 w-3.5" aria-hidden="true" />
                          <span>
                            {submittingUpdate
                              ? tr('specsTab.saving')
                              : tr('specsTab.saveVersion')}
                          </span>
                        </Button>
                      </div>
                    </div>
                  </form>
                    )}
                </div>
              </Panel>
            ) : (
              <p
                data-testid="spec-editor-empty"
                className="py-2 text-mid leading-relaxed text-muted-foreground"
              >
                {tr('specsTab.select', { path: 'docs/product-spec.md' })}
              </p>
            )}
          </div>
        </div>
      </PageContainer>
    </section>
  );
}
