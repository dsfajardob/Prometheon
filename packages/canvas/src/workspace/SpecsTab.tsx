import { useMemo, useState } from 'react';
import type { ChangeEvent, FormEvent, ReactElement } from 'react';
import type {
  CopySpecToProjectResponse,
  CreateProjectSpecRequest,
  Project,
  ProjectSpecDetail,
  ProjectSpecStatus,
  ProjectSpecSummary,
  ProjectSpecVersion,
  SpecId,
  UpdateProjectSpecRequest,
} from '@prometheon/contracts';
import {
  Badge,
  Button,
  ErrorBanner,
  FieldErrorText,
  NativeSelect,
  Panel,
  PromptTextarea,
} from '@prometheon/ui';
import type { NativeSelectOption } from '@prometheon/ui';
import {
  AlertTriangle,
  CheckCircle2,
  Copy,
  FileText,
  History,
  Save,
  X,
} from 'lucide-react';
import {
  buildInputClassName,
  extractSubmissionError,
  formatUtcTimestamp,
  getSpecStatusMeta,
  mergeFieldErrors,
  parseSpecStatus,
} from './shared';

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
  readonly onCopyToProject: (
    specId: SpecId,
    version?: number,
  ) => Promise<CopySpecToProjectResponse | null>;
  readonly onClearErrors?: (() => void) | undefined;
}

const SPEC_STATUS_OPTIONS: readonly NativeSelectOption[] = [
  { value: 'Draft', label: 'Draft' },
  { value: 'InProgress', label: 'InProgress' },
  { value: 'Done', label: 'Done' },
  { value: 'Archived', label: 'Archived' },
];

function findVersionBody(
  versions: readonly ProjectSpecVersion[],
  versionNumber: number,
): string {
  const match = versions.find((item) => item.version === versionNumber);
  if (match !== undefined) {
    return match.markdown_body;
  }
  const latest = versions[versions.length - 1];
  return latest !== undefined ? latest.markdown_body : '';
}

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
  readonly body: string;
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
    onCopyToProject,
    onClearErrors,
  } = props;

  const [isCreatingNew, setIsCreatingNew] = useState<boolean>(false);
  const [newTitle, setNewTitle] = useState<string>('');
  const [newBody, setNewBody] = useState<string>('');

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
  const defaultBody =
    activeSpecDetail !== null
      ? findVersionBody(activeSpecDetail.versions, defaultSelectedVersion)
      : '';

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
  const draftBody = activeOverride !== null ? activeOverride.body : defaultBody;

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
      body: patch.body ?? draftBody,
    });
  }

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
          ? ' (latest)'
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
      setLocalFieldErrors({ title: 'Spec title is required.' });
      setLocalErrorMessage('Please enter a title for the new specification.');
      return;
    }

    setLocalErrorMessage(null);
    setLocalFieldErrors({});
    onClearErrors?.();
    setSubmittingCreate(true);

    const request: CreateProjectSpecRequest = {
      title: trimmedTitle,
      markdown_body: newBody,
      author_label: 'user',
    };

    try {
      const created = await onCreateSpec(request);
      if (created !== null && created !== undefined) {
        setNewTitle('');
        setNewBody('');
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
    patchEditorOverride({
      selectedVersion: target.version,
      body: target.markdown_body,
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
      setLocalFieldErrors({ title: 'Spec title is required.' });
      setLocalErrorMessage('Spec title cannot be empty.');
      return;
    }

    setLocalErrorMessage(null);
    setLocalFieldErrors({});
    onClearErrors?.();
    setSubmittingUpdate(true);

    const request: UpdateProjectSpecRequest = {
      title: trimmedTitle,
      status: draftStatus,
      markdown_body: draftBody,
      author_label: 'user',
    };

    try {
      await onUpdateSpec(activeSpecDetail.spec.id, request);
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

  async function runCopyToProject(): Promise<void> {
    if (activeSpecDetail === null) {
      return;
    }
    setLocalErrorMessage(null);
    setCopying(true);
    try {
      const result = await onCopyToProject(
        activeSpecDetail.spec.id,
        selectedVersion,
      );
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
      className="prometheon-sidebar-scroll flex-1 overflow-y-auto bg-background p-6 text-foreground"
    >
      <div className="mx-auto max-w-6xl space-y-5">
        <header className="flex flex-wrap items-start justify-between gap-4 border-b border-border pb-4">
          <div className="space-y-1.5">
            <div className="flex items-center gap-2">
              <span
                aria-hidden="true"
                className="flex h-7 w-7 items-center justify-center rounded-lg border border-border bg-card text-secondary-foreground shadow-2xs"
              >
                <FileText className="h-4 w-4" />
              </span>
              <h2 className="text-lg font-semibold tracking-tight text-foreground">
                Project Specifications
              </h2>
              <Badge tone="neutral" className="tabular-nums">
                {`${String(visibleSpecs.length)} specs`}
              </Badge>
            </div>
            <p className="text-xs text-muted-foreground">
              Append-only versioned Markdown specs stored in{' '}
              <code className="font-mono text-foreground">FLOW_DATA_DIR</code>.
              Use <strong className="text-foreground">Copy to project</strong>{' '}
              to materialize a chosen version into{' '}
              <code className="font-mono text-primary">{targetCopyPath}</code>.
            </p>
          </div>

          <Button
            variant="primary"
            size="sm"
            onClick={handleOpenNewSpecForm}
            testId="new-spec-button"
          >
            <span>+ New Spec</span>
          </Button>
        </header>

        <ErrorBanner
          title="Specification Error"
          messages={errorBannerMessages}
          onDismiss={handleDismissError}
          testId="specs-error-banner"
        />

        <div className="grid grid-cols-1 gap-5 lg:grid-cols-12">
          <div className="lg:col-span-4">
            <Panel title="Specifications" testId="specs-list-panel">
              <div className="space-y-3">
                <div className="flex items-center justify-between gap-2 border-b border-border pb-2.5">
                  <label
                    htmlFor="specs-show-archived"
                    className="inline-flex cursor-pointer items-center gap-2 text-xs text-secondary-foreground select-none hover:text-foreground"
                  >
                    <input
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
                      className="h-3.5 w-3.5 rounded border-input bg-card accent-primary focus:ring-2 focus:ring-ring/40"
                    />
                    <span>Show Archived</span>
                  </label>
                  <span className="text-[11px] text-muted-foreground">
                    {includeArchived ? 'All statuses' : 'Active only'}
                  </span>
                </div>

                {loading ? (
                  <p className="py-3 text-xs text-muted-foreground">
                    Loading specifications...
                  </p>
                ) : visibleSpecs.length === 0 ? (
                  <div
                    data-testid="specs-list-empty"
                    className="space-y-2 rounded-md border border-dashed border-border bg-muted/60 p-4 text-center"
                  >
                    <p className="text-xs font-medium text-foreground">
                      No specifications found
                    </p>
                    <p className="text-[11px] text-muted-foreground">
                      Create a v1 spec to version requirements and export to
                      your repository on demand.
                    </p>
                  </div>
                ) : (
                  <ul className="space-y-2" data-testid="specs-list">
                    {visibleSpecs.map((item) => {
                      const statusMeta = getSpecStatusMeta(item.status);
                      const isSelected =
                        !isCreatingNew &&
                        activeSpecDetail !== null &&
                        activeSpecDetail.spec.id === item.id;

                      return (
                        <li key={item.id}>
                          <button
                            type="button"
                            onClick={(): void => {
                              void runSelectSpec(item.id);
                            }}
                            data-testid={`spec-list-item-${item.id}`}
                            aria-current={isSelected ? 'true' : undefined}
                            className={
                              isSelected
                                ? 'w-full cursor-pointer rounded-md border border-primary/50 bg-primary/10 p-3 text-left transition-colors'
                                : 'w-full cursor-pointer rounded-md border border-border bg-muted/40 p-3 text-left transition-colors hover:border-border-strong hover:bg-accent/50'
                            }
                          >
                            <div className="flex items-start justify-between gap-2">
                              <span className="truncate text-xs font-semibold text-foreground">
                                {item.title}
                              </span>
                              <Badge
                                tone="info"
                                testId={`spec-version-pill-${item.id}`}
                                className="tabular-nums"
                              >
                                {`v${String(item.current_version)}`}
                              </Badge>
                            </div>
                            <div className="mt-2 flex flex-wrap items-center justify-between gap-2">
                              <Badge
                                tone={statusMeta.tone}
                                testId={`spec-status-pill-${item.id}`}
                              >
                                {statusMeta.label}
                              </Badge>
                              <span className="text-[10px] tabular-nums text-muted-foreground">
                                {formatUtcTimestamp(item.updated_at_utc_ms)}
                              </span>
                            </div>
                          </button>
                        </li>
                      );
                    })}
                  </ul>
                )}
              </div>
            </Panel>
          </div>

          <div className="lg:col-span-8">
            {isCreatingNew ? (
              <Panel title="New Specification (v1)" testId="new-spec-panel">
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
                      <span>Title</span>
                      <span aria-hidden="true" className="text-status-error">
                        *
                      </span>
                    </label>
                    <input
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
                      placeholder="e.g., SPEC-003 Multi-Turn Team Execution"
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

                  <PromptTextarea
                    id="new-spec-body"
                    label="Markdown Body"
                    value={newBody}
                    onChange={setNewBody}
                    rows={12}
                    disabled={submittingCreate}
                    showMetrics
                    error={bodyError}
                    placeholder="# Product Specification&#10;&#10;## Goals&#10;- Describe deliverables and acceptance criteria"
                    testId="new-spec-body"
                  />

                  <div className="flex items-center justify-end gap-2 pt-1">
                    <Button
                      variant="secondary"
                      size="sm"
                      disabled={submittingCreate}
                      onClick={handleCancelNewSpec}
                      testId="new-spec-cancel"
                    >
                      Cancel
                    </Button>
                    <Button
                      type="submit"
                      variant="primary"
                      size="sm"
                      disabled={submittingCreate}
                      testId="new-spec-submit"
                    >
                      <Save className="h-3.5 w-3.5" aria-hidden="true" />
                      <span>
                        {submittingCreate
                          ? 'Creating v1...'
                          : 'Create Spec (v1)'}
                      </span>
                    </Button>
                  </div>
                </form>
              </Panel>
            ) : activeSpecDetail !== null ? (
              <Panel
                title={`Active Spec Editor · v${String(activeSpecDetail.spec.current_version)}`}
                testId="spec-editor-panel"
              >
                <div className="space-y-4">
                  {isArchivedSpec ? (
                    <div
                      role="status"
                      data-testid="spec-archived-banner"
                      className="flex items-start gap-2.5 rounded-md border border-status-warning/45 bg-status-warning/10 px-3 py-2.5 text-xs text-status-warning"
                    >
                      <AlertTriangle
                        className="mt-0.5 h-4 w-4 shrink-0 text-status-warning"
                        aria-hidden="true"
                      />
                      <span>Archived specs cannot be launched in a Flow run</span>
                    </div>
                  ) : null}

                  {copyResult !== null ? (
                    <div
                      role="status"
                      data-testid="spec-copy-confirmation"
                      className="flex items-start justify-between gap-3 rounded-md border border-status-success/45 bg-status-success/10 px-3 py-2.5 text-xs text-foreground"
                    >
                      <div className="flex items-start gap-2">
                        <CheckCircle2
                          className="mt-0.5 h-4 w-4 shrink-0 text-status-success"
                          aria-hidden="true"
                        />
                        <div className="space-y-0.5">
                          <p className="font-semibold tabular-nums text-status-success">
                            {`Copied v${String(copyResult.version)} to project`}
                          </p>
                          <p className="font-mono text-[11px] text-foreground break-all">
                            {copyResult.written_path}
                          </p>
                          <p className="text-[11px] tabular-nums text-muted-foreground">
                            {`${String(copyResult.bytes_written)} bytes written`}
                          </p>
                        </div>
                      </div>
                      <Button
                        variant="ghost"
                        size="sm"
                        ariaLabel="Dismiss copy confirmation"
                        onClick={(): void => {
                          setCopyBanner(null);
                        }}
                        className="shrink-0 px-1.5 text-status-success hover:bg-status-success/20"
                      >
                        <X className="h-3.5 w-3.5" aria-hidden="true" />
                      </Button>
                    </div>
                  ) : null}

                  <form
                    onSubmit={handleUpdateSubmit}
                    noValidate
                    className="space-y-4"
                    data-testid="spec-editor-form"
                  >
                    <div className="grid grid-cols-1 gap-4 md:grid-cols-12">
                      <div className="flex flex-col gap-1 md:col-span-6">
                        <label
                          htmlFor="spec-editor-title"
                          className="flex items-center gap-1 text-xs font-medium text-foreground"
                        >
                          <span>Title</span>
                          <span
                            aria-hidden="true"
                            className="text-status-error"
                          >
                            *
                          </span>
                        </label>
                        <input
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
                          label="Status"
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
                          label="Version History"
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
                      <div className="flex flex-wrap items-center justify-between gap-2 rounded-md border border-border bg-muted px-3 py-2 text-[11px] tabular-nums text-muted-foreground">
                        <span className="inline-flex items-center gap-1.5">
                          <History
                            className="h-3.5 w-3.5 text-primary"
                            aria-hidden="true"
                          />
                          <span>
                            {`Inspecting v${String(selectedVersionRecord.version)} · Author: ${selectedVersionRecord.author_label} · ${formatUtcTimestamp(selectedVersionRecord.created_at_utc_ms)}`}
                          </span>
                        </span>
                        {isViewingHistoricalVersion ? (
                          <Badge
                            tone="warning"
                            testId="spec-historical-version-badge"
                            className="tabular-nums"
                          >
                            {`Historical snapshot (latest is v${String(activeSpecDetail.spec.current_version)})`}
                          </Badge>
                        ) : (
                          <Badge tone="info">Latest version</Badge>
                        )}
                      </div>
                    ) : null}

                    <PromptTextarea
                      id="spec-editor-body"
                      label="Markdown Body"
                      value={draftBody}
                      onChange={(nextValue: string): void => {
                        patchEditorOverride({ body: nextValue });
                      }}
                      rows={14}
                      disabled={submittingUpdate}
                      showMetrics
                      error={bodyError}
                      hint={`Saving appends v${String(activeSpecDetail.spec.current_version + 1)} without overwriting prior versions.`}
                      testId="spec-editor-body"
                    />

                    <div className="flex flex-wrap items-center justify-between gap-3 border-t border-border pt-3">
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
                        <Copy className="h-3.5 w-3.5" aria-hidden="true" />
                        <span>
                          {copying ? 'Copying...' : 'Copy to project'}
                        </span>
                      </Button>

                      <div className="flex items-center gap-2">
                        <Badge tone="neutral" className="tabular-nums">
                          {`Next: v${String(activeSpecDetail.spec.current_version + 1)}`}
                        </Badge>
                        <Button
                          type="submit"
                          variant="primary"
                          size="sm"
                          disabled={submittingUpdate}
                          testId="spec-save-version-button"
                        >
                          <Save className="h-3.5 w-3.5" aria-hidden="true" />
                          <span>
                            {submittingUpdate
                              ? 'Saving...'
                              : 'Save New Version'}
                          </span>
                        </Button>
                      </div>
                    </div>
                  </form>
                </div>
              </Panel>
            ) : (
              <Panel title="Active Spec Editor" testId="spec-editor-empty">
                <div className="flex flex-col items-start gap-3 py-4">
                  <p className="text-xs leading-relaxed text-muted-foreground">
                    Select a specification from the left list to inspect version
                    history, edit Markdown, or materialize{' '}
                    <code className="font-mono text-foreground">
                      docs/product-spec.md
                    </code>{' '}
                    into this project folder.
                  </p>
                  <Button
                    variant="primary"
                    size="sm"
                    onClick={handleOpenNewSpecForm}
                  >
                    <span>+ New Spec</span>
                  </Button>
                </div>
              </Panel>
            )}
          </div>
        </div>
      </div>
    </section>
  );
}
