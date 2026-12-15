import { useEffect, useState } from 'react';
import type { FormEvent, ReactElement } from 'react';
import type {
  AgentConfigFileDocument,
  AgentId,
  AgentProfile,
  CreateAgentProfileRequest,
  EffortId,
  HarnessCommandReport,
  HarnessId,
  HarnessOverview,
  InvocationPreview,
  InvocationPreviewRequest,
  ProjectId,
  RunHarnessCommandRequest,
  UpdateAgentProfileRequest,
} from '@prometheon/contracts';
import { ErrorBanner } from '@prometheon/ui';
import {
  getAvailableEffortsForProvider,
  getCatalogModelsForProvider,
  getSupportedEffortsForModel,
  matchSupportedEffort,
  pickDefaultHarnessModel,
  resolveProviderDisplayName,
} from './agentHelpers';
import { joinClassNames } from './classNames';
import {
  COMMAND_PREVIEW_DEBOUNCE_MS,
  INITIAL_COMMAND_PREVIEW_STATE,
  buildSubmissionPayload,
  classifyCommandPreviewError,
  createInitialFormValues,
  getEffectiveModel,
  isKnownInlineErrorField,
  validateFormValues,
} from './agentForm/helpers';
import type { CommandPreviewState } from './agentForm/helpers';
import { DrawerFooterActions, ScopeSection } from './agentForm/shared';
import type {
  AgentFormValues,
  AgentNamedItem,
  AgentVersionSnapshot,
} from './agentForm/shared';
import { PageHeaderSection } from './agentForm/PageHeaderSection';
import { IdentitySection } from './agentForm/IdentitySection';
import { ModelSection } from './agentForm/ModelSection';
import { CustomSourceSection } from './agentForm/CustomSourceSection';
import { PromptsSection } from './agentForm/PromptsSection';
import { SkillsAndToolsSection } from './agentForm/SkillsAndToolsSection';
import { OutputSection } from './agentForm/OutputSection';
import { LimitsSection } from './agentForm/LimitsSection';

export { AGENT_PROMPT_VARIABLES } from './agentForm/helpers';
export type {
  AgentFormValues,
  AgentNamedItem,
  AgentScopeChoice,
  AgentVersionSnapshot,
} from './agentForm/shared';

export interface AgentProfileFormProps {
  readonly initialAgent?: AgentProfile | null | undefined;
  readonly projectId?: ProjectId | null | undefined;
  readonly harnesses: readonly HarnessOverview[];
  readonly existingAgents: readonly AgentProfile[];
  readonly templateAgents?: readonly AgentProfile[] | undefined;
  readonly serverErrors?: Readonly<Record<string, string>> | undefined;
  readonly submitting?: boolean | undefined;
  readonly layout?: 'drawer' | 'page' | undefined;
  readonly onSubmit: (
    payload: CreateAgentProfileRequest | UpdateAgentProfileRequest,
  ) => void | Promise<void>;
  readonly onCancel: () => void;
  readonly onDelete?: ((agent: AgentProfile) => void) | undefined;
  readonly resolveAvatarUrl?: ((agentId: AgentId) => string) | undefined;
  readonly onUploadAvatar?:
    | ((agentId: AgentId, file: File) => Promise<AgentProfile | null | void>)
    | undefined;
  readonly onDeleteAvatar?:
    | ((agentId: AgentId) => Promise<boolean | void>)
    | undefined;
  readonly onExecuteHarnessCommand?:
    | ((
        harnessId: HarnessId,
        req: RunHarnessCommandRequest,
      ) => Promise<HarnessCommandReport>)
    | undefined;
  readonly onPreviewHarnessInvocation?:
    | ((
        harnessId: HarnessId,
        req: InvocationPreviewRequest,
      ) => Promise<InvocationPreview>)
    | undefined;
  readonly configDocument?: AgentConfigFileDocument | null | undefined;
  readonly availableFallbackModels?: readonly string[] | undefined;
  readonly librarySkills?: readonly AgentNamedItem[] | undefined;
  readonly mcpServers?: readonly AgentNamedItem[] | undefined;
  readonly versions?: readonly AgentVersionSnapshot[] | undefined;
  readonly className?: string | undefined;
}

export function AgentProfileForm(props: AgentProfileFormProps): ReactElement {
  const {
    initialAgent,
    projectId,
    harnesses,
    existingAgents,
    templateAgents,
    serverErrors,
    submitting = false,
    layout = 'drawer',
    onSubmit,
    onCancel,
    onDelete,
    resolveAvatarUrl,
    onUploadAvatar,
    onDeleteAvatar,
    onExecuteHarnessCommand,
    onPreviewHarnessInvocation,
    configDocument,
    availableFallbackModels,
    librarySkills = [],
    mcpServers = [],
    versions = [],
    className,
  } = props;

  const isEditing = initialAgent !== undefined && initialAgent !== null;
  const isPageLayout = layout === 'page';
  const hasProjectContext =
    projectId !== undefined &&
    projectId !== null &&
    projectId.trim().length > 0;
  const trackedKey = isEditing
    ? `edit:${initialAgent.id}:${String(initialAgent.updated_at_utc_ms)}`
    : `create:${projectId ?? '__global__'}`;

  const [lastTrackedKey, setLastTrackedKey] = useState<string>(trackedKey);
  const [lastHarnesses, setLastHarnesses] =
    useState<readonly HarnessOverview[]>(harnesses);
  const [values, setValues] = useState<AgentFormValues>(() =>
    createInitialFormValues(initialAgent, projectId, harnesses),
  );
  const [localErrors, setLocalErrors] = useState<Record<string, string>>({});

  // Rich editor UI state
  const [isPicturePickerOpen, setIsPicturePickerOpen] = useState<boolean>(false);
  const [uploadingAvatar, setUploadingAvatar] = useState<boolean>(false);
  const [avatarRevision, setAvatarRevision] = useState<number>(0);
  const [isAddingFallback, setIsAddingFallback] = useState<boolean>(false);
  const [customFallbackInput, setCustomFallbackInput] = useState<string>('');
  const [isPromptLabOpen, setIsPromptLabOpen] = useState<boolean>(false);
  const [isBuilderOpen, setIsBuilderOpen] = useState<boolean>(false);
  const [isVersionsOpen, setIsVersionsOpen] = useState<boolean>(false);
  const [testResult, setTestResult] = useState<{
    readonly ok: boolean;
    readonly summary: string;
  } | null>(null);
  const [isConfigJsonOpen, setIsConfigJsonOpen] = useState<boolean>(false);
  const [isCommandPreviewOpen, setIsCommandPreviewOpen] =
    useState<boolean>(false);
  const [runningHarnessCmd, setRunningHarnessCmd] = useState<string | null>(
    null,
  );
  const [harnessCommandOutput, setHarnessCommandOutput] =
    useState<HarnessCommandReport | null>(null);
  const [harnessCommandError, setHarnessCommandError] = useState<string | null>(
    null,
  );
  const [commandPreviewState, setCommandPreviewState] =
    useState<CommandPreviewState>(INITIAL_COMMAND_PREVIEW_STATE);

  const hasOpenPopover =
    isPicturePickerOpen ||
    isPromptLabOpen ||
    isBuilderOpen ||
    isVersionsOpen;

  useEffect((): (() => void) | undefined => {
    if (!hasOpenPopover) {
      return undefined;
    }
    function handleEscapeKey(event: KeyboardEvent): void {
      if (event.key === 'Escape') {
        event.stopPropagation();
        setIsPicturePickerOpen(false);
        setIsPromptLabOpen(false);
        setIsBuilderOpen(false);
        setIsVersionsOpen(false);
      }
    }
    window.addEventListener('keydown', handleEscapeKey);
    return (): void => {
      window.removeEventListener('keydown', handleEscapeKey);
    };
  }, [hasOpenPopover]);

  if (lastTrackedKey !== trackedKey) {
    setLastTrackedKey(trackedKey);
    setLastHarnesses(harnesses);
    setValues(createInitialFormValues(initialAgent, projectId, harnesses));
    setLocalErrors({});
    setIsPicturePickerOpen(false);
    setUploadingAvatar(false);
    setAvatarRevision(0);
    setIsAddingFallback(false);
    setIsPromptLabOpen(false);
    setIsBuilderOpen(false);
    setIsVersionsOpen(false);
    setTestResult(null);
    setIsConfigJsonOpen(false);
    setIsCommandPreviewOpen(false);
    setRunningHarnessCmd(null);
    setHarnessCommandOutput(null);
    setHarnessCommandError(null);
    setCommandPreviewState(INITIAL_COMMAND_PREVIEW_STATE);
  } else if (lastHarnesses !== harnesses) {
    setLastHarnesses(harnesses);
    if (isEditing && values.provider !== '' && values.isCustomModel) {
      const loadedModels = getCatalogModelsForProvider(harnesses, values.provider);
      const matchedCatalog = loadedModels.find(
        (item) => item.id === values.customModel.trim(),
      );
      if (matchedCatalog !== undefined) {
        setValues((prev) => ({
          ...prev,
          isCustomModel: false,
          catalogModelId: matchedCatalog.id,
          customModel: '',
        }));
      }
    }
  }

  // If harnesses finish loading after mount on a fresh create form with no provider selected yet,
  // auto-select the first installed harness and its default catalog model.
  const firstInstalledHarness = harnesses.find(
    (item) => item.detection.installed,
  );
  if (
    !isEditing &&
    values.provider === '' &&
    firstInstalledHarness !== undefined
  ) {
    const firstModel = pickDefaultHarnessModel(
      firstInstalledHarness.descriptor,
    );
    setValues((prev) => ({
      ...prev,
      provider: firstInstalledHarness.descriptor.harness_id,
      isCustomModel: firstModel === undefined,
      catalogModelId: firstModel !== undefined ? firstModel.id : '',
      effort: null,
    }));
  }

  const effectiveProjectId: ProjectId | null = isEditing
    ? (initialAgent.project_id ?? null)
    : hasProjectContext && values.scope === 'project'
      ? projectId
      : null;

  const mergedErrors: Record<string, string> = {
    ...(serverErrors ?? {}),
    ...localErrors,
  };

  function getFieldError(field: string): string | undefined {
    const value = mergedErrors[field];
    return value !== undefined && value.trim().length > 0 ? value : undefined;
  }

  function clearLocalErrors(fields: readonly string[]): void {
    setLocalErrors((prev) => {
      let changed = false;
      const next: Record<string, string> = { ...prev };
      for (const field of fields) {
        if (field in next) {
          delete next[field];
          changed = true;
        }
      }
      return changed ? next : prev;
    });
  }

  const unmatchedServerErrors: string[] = [];
  if (serverErrors !== undefined) {
    for (const [field, message] of Object.entries(serverErrors)) {
      if (
        !isKnownInlineErrorField(field) &&
        message.trim().length > 0
      ) {
        unmatchedServerErrors.push(message.trim());
      }
    }
  }

  const effectiveModel = getEffectiveModel(values);
  const catalogSupportedEfforts =
    values.provider !== ''
      ? getSupportedEffortsForModel(
          harnesses,
          values.provider,
          effectiveModel,
        )
      : null;

  const effortNotSupportedByCatalog =
    catalogSupportedEfforts !== null && catalogSupportedEfforts.length === 0;

  const customModelEfforts = getAvailableEffortsForProvider(
    harnesses,
    values.provider,
    values.effort,
  );

  const resolvedEffortValue: EffortId | null = effortNotSupportedByCatalog
    ? null
    : catalogSupportedEfforts !== null
      ? matchSupportedEffort(catalogSupportedEfforts, values.effort)
      : matchSupportedEffort(customModelEfforts, values.effort) ??
        values.effort;

  function handleRunDryTest(): void {
    const normalizedValues: AgentFormValues = {
      ...values,
      effort: resolvedEffortValue,
    };
    const errs = validateFormValues(
      normalizedValues,
      effectiveProjectId,
      harnesses,
      existingAgents,
      isEditing ? initialAgent.id : undefined,
    );
    const errMessages = Object.values(errs);
    if (errMessages.length > 0) {
      setLocalErrors(errs);
      setTestResult({
        ok: false,
        summary: `Dry-run check failed (${String(errMessages.length)} issue${errMessages.length === 1 ? '' : 's'}): ${errMessages[0] ?? 'Check highlighted fields.'}`,
      });
      return;
    }
    if (values.agentKind === 'custom_program' && !values.customEnabled) {
      setTestResult({
        ok: false,
        summary:
          'Custom source file is not enabled yet. Check "I have read this code, enable" to run it.',
      });
      return;
    }

    const runtimeLabel =
      values.agentKind === 'cli_harness' && values.provider !== ''
        ? `${resolveProviderDisplayName(harnesses, values.provider)} · ${getEffectiveModel(values).trim()}`
        : `Custom (${values.customRecognizedFramework})`;
    setTestResult({
      ok: true,
      summary: `Ready to run via ${runtimeLabel} · Output: ${values.outputKind}`,
    });
  }

  function handleFormSubmit(event: FormEvent<HTMLFormElement>): void {
    event.preventDefault();
    if (submitting) {
      return;
    }

    const normalizedValues: AgentFormValues = {
      ...values,
      effort: resolvedEffortValue,
    };

    const validationErrors = validateFormValues(
      normalizedValues,
      effectiveProjectId,
      harnesses,
      existingAgents,
      isEditing ? initialAgent.id : undefined,
    );

    if (Object.keys(validationErrors).length > 0) {
      setLocalErrors(validationErrors);
      return;
    }

    setLocalErrors({});
    const payload = buildSubmissionPayload(
      normalizedValues,
      isEditing,
      effectiveProjectId,
      resolvedEffortValue,
      initialAgent?.ui_meta,
    );
    const maybePromise = onSubmit(payload);
    if (maybePromise !== undefined) {
      void maybePromise;
    }
  }

  const nameError = getFieldError('name');
  const roleError = getFieldError('role');
  const providerError = getFieldError('runtime.provider');
  const modelError = getFieldError('runtime.model');
  const effortError = getFieldError('runtime.effort');
  const sourcePathError = getFieldError('runtime.source_path');
  const expectedFilesError = getFieldError('output_contract.expected_files');
  const checkCommandError = getFieldError('output_contract.check_command');
  const acceptedMimesError = getFieldError('output_contract.accepted_mimes');
  const timeoutError = getFieldError('budgets.timeout_secs');
  const maxTurnsError = getFieldError('budgets.max_turns');
  const maxConsultsError = getFieldError('budgets.max_consults');

  const activeProvider: HarnessId | null =
    values.agentKind === 'cli_harness' && values.provider !== ''
      ? values.provider
      : null;

  useEffect((): (() => void) | undefined => {
    if (
      !isCommandPreviewOpen ||
      activeProvider === null ||
      onPreviewHarnessInvocation === undefined
    ) {
      return undefined;
    }
    let cancelled = false;
    const trimmedModel = effectiveModel.trim();
    const timer = setTimeout((): void => {
      setCommandPreviewState((prev) =>
        prev.error !== null ? { preview: prev.preview, error: null } : prev,
      );
      void onPreviewHarnessInvocation(activeProvider, {
        model: trimmedModel.length > 0 ? trimmedModel : null,
        effort: resolvedEffortValue,
        system_prompt: values.systemPrompt,
        prompt: values.mainPrompt,
      })
        .then((preview) => {
          if (!cancelled) {
            setCommandPreviewState({ preview, error: null });
          }
        })
        .catch((err: unknown): void => {
          if (!cancelled) {
            setCommandPreviewState({
              preview: null,
              error: classifyCommandPreviewError(err),
            });
          }
        });
    }, COMMAND_PREVIEW_DEBOUNCE_MS);
    return (): void => {
      cancelled = true;
      clearTimeout(timer);
    };
  }, [
    isCommandPreviewOpen,
    activeProvider,
    effectiveModel,
    resolvedEffortValue,
    values.systemPrompt,
    values.mainPrompt,
    onPreviewHarnessInvocation,
  ]);

  const activeAgentId: AgentId | null = isEditing ? initialAgent.id : null;
  const resolvedAvatarUrl: string | null =
    activeAgentId !== null &&
    values.avatarFile !== null &&
    values.avatarFile.trim().length > 0
      ? `${
          resolveAvatarUrl !== undefined
            ? resolveAvatarUrl(activeAgentId)
            : `/api/agents/${encodeURIComponent(activeAgentId)}/avatar`
        }${avatarRevision > 0 ? `?v=${String(avatarRevision)}` : ''}`
      : null;

  async function handleUploadAvatarFile(file: File): Promise<void> {
    if (activeAgentId === null || uploadingAvatar) {
      return;
    }
    setUploadingAvatar(true);
    clearLocalErrors(['avatar']);
    try {
      if (onUploadAvatar !== undefined) {
        const updated = await onUploadAvatar(activeAgentId, file);
        if (updated !== null) {
          const nextFile =
            updated !== undefined
              ? (updated.ui_meta?.avatar_file ?? file.name)
              : file.name;
          setValues((prev) => ({ ...prev, avatarFile: nextFile }));
          setAvatarRevision((prev) => prev + 1);
        }
      } else {
        const headers: Record<string, string> =
          file.type.length > 0 ? { 'Content-Type': file.type } : {};
        const response = await fetch(
          `/api/agents/${encodeURIComponent(activeAgentId)}/avatar`,
          { method: 'POST', headers, body: file },
        );
        if (!response.ok) {
          const text = await response.text();
          throw new Error(
            text.trim().length > 0
              ? text
              : `Avatar upload failed (${String(response.status)}).`,
          );
        }
        setValues((prev) => ({ ...prev, avatarFile: file.name }));
        setAvatarRevision((prev) => prev + 1);
      }
    } catch (err: unknown) {
      const message =
        err instanceof Error ? err.message : 'Failed to upload picture.';
      setLocalErrors((prev) => ({ ...prev, avatar: message }));
    } finally {
      setUploadingAvatar(false);
    }
  }

  async function handleRemoveAvatar(): Promise<void> {
    if (activeAgentId === null || uploadingAvatar) {
      return;
    }
    setUploadingAvatar(true);
    clearLocalErrors(['avatar']);
    try {
      if (onDeleteAvatar !== undefined) {
        const deleted = await onDeleteAvatar(activeAgentId);
        if (deleted !== false) {
          setValues((prev) => ({ ...prev, avatarFile: null }));
        }
      } else {
        const response = await fetch(
          `/api/agents/${encodeURIComponent(activeAgentId)}/avatar`,
          { method: 'DELETE' },
        );
        if (!response.ok) {
          throw new Error(
            `Failed to remove picture (${String(response.status)}).`,
          );
        }
        setValues((prev) => ({ ...prev, avatarFile: null }));
      }
    } catch (err: unknown) {
      const message =
        err instanceof Error ? err.message : 'Failed to remove picture.';
      setLocalErrors((prev) => ({ ...prev, avatar: message }));
    } finally {
      setUploadingAvatar(false);
    }
  }

  async function handleRunPersonalizedCommand(command: string): Promise<void> {
    if (
      activeProvider === null ||
      runningHarnessCmd !== null ||
      onExecuteHarnessCommand === undefined
    ) {
      return;
    }
    setRunningHarnessCmd(command);
    setHarnessCommandError(null);
    try {
      const result = await onExecuteHarnessCommand(activeProvider, {
        command,
      });
      setHarnessCommandOutput(result);
    } catch (err: unknown) {
      const message =
        err instanceof Error ? err.message : 'Failed to execute harness command.';
      setHarnessCommandOutput(null);
      setHarnessCommandError(message);
    } finally {
      setRunningHarnessCmd(null);
    }
  }

  return (
    <form
      noValidate
      onSubmit={handleFormSubmit}
      data-testid="agent-profile-form"
      data-layout={layout}
      className={joinClassNames('flex flex-col gap-9 text-foreground', className)}
    >
      {/* Top Action Bar for InsideAgentEditor / page layout */}
      {isPageLayout ? (
        <PageHeaderSection
          initialAgent={initialAgent}
          existingAgents={existingAgents}
          templateAgents={templateAgents}
          versions={versions}
          values={values}
          submitting={submitting}
          isVersionsOpen={isVersionsOpen}
          isPromptLabOpen={isPromptLabOpen}
          isBuilderOpen={isBuilderOpen}
          testResult={testResult}
          setValues={setValues}
          setIsVersionsOpen={setIsVersionsOpen}
          setIsPromptLabOpen={setIsPromptLabOpen}
          setIsBuilderOpen={setIsBuilderOpen}
          setTestResult={setTestResult}
          clearLocalErrors={clearLocalErrors}
          onRunDryTest={handleRunDryTest}
          onCancel={onCancel}
          onDelete={onDelete}
        />
      ) : null}

      {unmatchedServerErrors.length > 0 ? (
        <ErrorBanner
          title="Could not save agent profile"
          messages={unmatchedServerErrors}
          testId="agent-form-error-banner"
        />
      ) : null}

      {/* Scope Selection */}
      <ScopeSection
        isEditing={isEditing}
        hasProjectContext={hasProjectContext}
        effectiveProjectId={effectiveProjectId}
        scope={values.scope}
        submitting={submitting}
        setValues={setValues}
        clearLocalErrors={clearLocalErrors}
      />

      {/* Identity Section */}
      <IdentitySection
        agentId={activeAgentId}
        avatarUrl={resolvedAvatarUrl}
        values={values}
        submitting={submitting}
        uploadingAvatar={uploadingAvatar}
        isPicturePickerOpen={isPicturePickerOpen}
        avatarError={getFieldError('avatar')}
        nameError={nameError}
        roleError={roleError}
        onUploadAvatarFile={(file): void => {
          void handleUploadAvatarFile(file);
        }}
        onRemoveAvatar={(): void => {
          void handleRemoveAvatar();
        }}
        setValues={setValues}
        setIsPicturePickerOpen={setIsPicturePickerOpen}
        clearLocalErrors={clearLocalErrors}
      />

      {/* Runtime / Model Section */}
      {values.agentKind === 'cli_harness' ? (
        <ModelSection
          harnesses={harnesses}
          values={values}
          submitting={submitting}
          initialAgent={initialAgent}
          effectiveProjectId={effectiveProjectId}
          activeProvider={activeProvider}
          catalogSupportedEfforts={catalogSupportedEfforts}
          effortNotSupportedByCatalog={effortNotSupportedByCatalog}
          customModelEfforts={customModelEfforts}
          resolvedEffortValue={resolvedEffortValue}
          providerError={providerError}
          modelError={modelError}
          effortError={effortError}
          availableFallbackModels={availableFallbackModels}
          configDocument={configDocument}
          isAddingFallback={isAddingFallback}
          customFallbackInput={customFallbackInput}
          isCommandPreviewOpen={isCommandPreviewOpen}
          isConfigJsonOpen={isConfigJsonOpen}
          commandPreviewState={commandPreviewState}
          hasPreviewCallback={onPreviewHarnessInvocation !== undefined}
          hasExecuteCommandCallback={onExecuteHarnessCommand !== undefined}
          runningHarnessCmd={runningHarnessCmd}
          harnessCommandOutput={harnessCommandOutput}
          harnessCommandError={harnessCommandError}
          setValues={setValues}
          setIsAddingFallback={setIsAddingFallback}
          setCustomFallbackInput={setCustomFallbackInput}
          setIsCommandPreviewOpen={setIsCommandPreviewOpen}
          setIsConfigJsonOpen={setIsConfigJsonOpen}
          setCommandPreviewState={setCommandPreviewState}
          setHarnessCommandOutput={setHarnessCommandOutput}
          setHarnessCommandError={setHarnessCommandError}
          clearLocalErrors={clearLocalErrors}
          onRunPersonalizedCommand={handleRunPersonalizedCommand}
        />
      ) : (
        <CustomSourceSection
          values={values}
          submitting={submitting}
          sourcePathError={sourcePathError}
          setValues={setValues}
          clearLocalErrors={clearLocalErrors}
        />
      )}

      {/* Prompts Section */}
      <PromptsSection
        values={values}
        submitting={submitting}
        systemPromptError={getFieldError('runtime.system_prompt')}
        mainPromptError={getFieldError('runtime.main_prompt')}
        setValues={setValues}
        clearLocalErrors={clearLocalErrors}
      />

      {/* Skills and tools Section */}
      <SkillsAndToolsSection
        values={values}
        submitting={submitting}
        librarySkills={librarySkills}
        mcpServers={mcpServers}
        setValues={setValues}
      />

      {/* Output Section */}
      <OutputSection
        values={values}
        submitting={submitting}
        expectedFilesError={expectedFilesError}
        checkCommandError={checkCommandError}
        acceptedMimesError={acceptedMimesError}
        getFieldError={getFieldError}
        setValues={setValues}
        clearLocalErrors={clearLocalErrors}
      />

      {/* Limits & Loop guard Section */}
      <LimitsSection
        values={values}
        submitting={submitting}
        timeoutError={timeoutError}
        maxTurnsError={maxTurnsError}
        maxConsultsError={maxConsultsError}
        getFieldError={getFieldError}
        setValues={setValues}
        clearLocalErrors={clearLocalErrors}
      />

      {/* Form Footer Actions (in drawer layout; page layout puts Save/Cancel in Top Action Bar) */}
      {!isPageLayout ? (
        <DrawerFooterActions
          isEditing={isEditing}
          submitting={submitting}
          onCancel={onCancel}
        />
      ) : null}
    </form>
  );
}
