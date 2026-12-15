import { useEffect, useState } from 'react';
import type { FormEvent, ReactElement } from 'react';
import { ALL_OUTPUT_KINDS } from '@prometheon/contracts';
import type {
  AgentConfigFileDocument,
  AgentProfile,
  CreateAgentProfileRequest,
  EffortId,
  HarnessCommandReport,
  HarnessId,
  HarnessOverview,
  InvocationPreview,
  InvocationPreviewRequest,
  OutputKind,
  ProjectId,
  RunHarnessCommandRequest,
  UpdateAgentProfileRequest,
} from '@prometheon/contracts';
import {
  Badge,
  ErrorBanner,
  FieldErrorText,
  NativeSelect,
  PromptTextarea,
} from '@prometheon/ui';
import type { NativeSelectOption } from '@prometheon/ui';
import { TriangleAlert } from 'lucide-react';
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
  AGENT_PROMPT_VARIABLES,
  COMMAND_PREVIEW_DEBOUNCE_MS,
  INITIAL_COMMAND_PREVIEW_STATE,
  KNOWN_INLINE_ERROR_FIELDS,
  buildSubmissionPayload,
  classifyCommandPreviewError,
  createInitialFormValues,
  getEffectiveModel,
  validateFormValues,
} from './agentForm/helpers';
import type { CommandPreviewState } from './agentForm/helpers';
import {
  DrawerFooterActions,
  INPUT_BASE_CLASS,
  ScopeSection,
} from './agentForm/shared';
import type {
  AgentFormValues,
  AgentNamedItem,
  AgentScopeChoice,
  AgentVersionSnapshot,
} from './agentForm/shared';
import { PageHeaderSection } from './agentForm/PageHeaderSection';
import { IdentitySection } from './agentForm/IdentitySection';
import { ModelSection } from './agentForm/ModelSection';
import { CustomSourceSection } from './agentForm/CustomSourceSection';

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

function parseOutputKind(raw: string): OutputKind {
  switch (raw) {
    case 'Any':
    case 'Text':
    case 'Code':
    case 'Data':
    case 'Verdict':
    case 'Asset':
    case 'Cards':
      return raw;
    default:
      return 'Text';
  }
}

function getOutputKindDescription(kind: OutputKind): string {
  switch (kind) {
    case 'Any':
      return 'Unconstrained raw CLI harness output (text, code, files, or JSON).';
    case 'Text':
      return 'Produces markdown or text documents (e.g. specs, reports, summaries).';
    case 'Code':
      return "Commits on the card's branch";
    case 'Data':
      return 'Produces structured JSON data for downstream planning or routing steps.';
    case 'Verdict':
      return 'Emits an Approve / Reject review verdict for loop quality gates.';
    case 'Asset':
      return 'Produces binary or media deliverables (images, 3D models, videos, audio).';
    case 'Cards':
      return 'Emits structured Kanban board task cards.';
    default:
      return kind satisfies never;
  }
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
        !KNOWN_INLINE_ERROR_FIELDS.has(field) &&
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

  const outputKindOptions: readonly NativeSelectOption[] = ALL_OUTPUT_KINDS.map(
    (kind) => ({
      value: kind,
      label: kind,
    }),
  );

  function handleToolToggle(
    toolKey: 'read' | 'edit' | 'shell' | 'web',
    checked: boolean,
  ): void {
    setValues((prev) => ({
      ...prev,
      tools: {
        ...prev.tools,
        [toolKey]: checked,
      },
    }));
  }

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

  const inputBaseClass = INPUT_BASE_CLASS;

  const promptsAreEmpty =
    values.systemPrompt.trim() === '' && values.mainPrompt.trim() === '';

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
        values={values}
        submitting={submitting}
        isPicturePickerOpen={isPicturePickerOpen}
        nameError={nameError}
        roleError={roleError}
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
      <section className="space-y-4">
        <h2 className="text-sm font-semibold tracking-tight text-foreground">Prompts</h2>

        {promptsAreEmpty ? (
          <div
            data-testid="agent-empty-prompts-notice"
            className="text-[13px] text-muted-foreground"
          >
            Empty prompts keep this CLI&apos;s native built-in behavior without
            overriding its system prompt.
          </div>
        ) : null}

        <PromptTextarea
          id="agent-system-prompt"
          name="runtime.system_prompt"
          label="System prompt"
          rows={4}
          showMetrics
          disabled={submitting}
          value={values.systemPrompt}
          placeholder="System instructions for this agent..."
          error={getFieldError('runtime.system_prompt')}
          onChange={(nextValue): void => {
            setValues((prev) => ({ ...prev, systemPrompt: nextValue }));
            clearLocalErrors(['runtime.system_prompt']);
          }}
        />

        <PromptTextarea
          id="agent-main-prompt"
          name="runtime.main_prompt"
          label="Main prompt"
          rows={5}
          showMetrics
          disabled={submitting}
          value={values.mainPrompt}
          variables={AGENT_PROMPT_VARIABLES}
          placeholder="Task prompt template (supports {{brief}}, {{workspace_path}})..."
          hint="The template of every run. Click a variable chip to insert it at the cursor."
          error={getFieldError('runtime.main_prompt')}
          onChange={(nextValue): void => {
            setValues((prev) => ({ ...prev, mainPrompt: nextValue }));
            clearLocalErrors(['runtime.main_prompt']);
          }}
        />
      </section>

      {/* Skills and tools Section */}
      <section className="space-y-4">
        <h2 className="text-sm font-semibold tracking-tight text-foreground">Skills and tools</h2>

        <div className="space-y-1.5">
          <p className="text-xs font-medium text-foreground">Skills</p>
          {librarySkills.length > 0 ? (
            <div className="flex flex-wrap gap-1.5">
              {librarySkills.map((skill) => {
                const selected = values.tools.library_item_ids.includes(
                  skill.id,
                );
                return (
                  <button
                    key={skill.id}
                    type="button"
                    disabled={submitting}
                    onClick={(): void => {
                      setValues((prev) => ({
                        ...prev,
                        tools: {
                          ...prev.tools,
                          library_item_ids: selected
                            ? prev.tools.library_item_ids.filter(
                                (id) => id !== skill.id,
                              )
                            : [...prev.tools.library_item_ids, skill.id],
                        },
                      }));
                    }}
                    className={joinClassNames(
                      'cursor-pointer rounded-sm px-2 py-1 text-xs transition-colors',
                      selected
                        ? 'bg-primary/14 text-foreground'
                        : 'bg-secondary text-muted-foreground hover:bg-accent hover:text-foreground',
                    )}
                  >
                    {skill.name}
                  </button>
                );
              })}
            </div>
          ) : (
            <p className="text-xs text-muted-foreground">
              No skills in the library yet.
            </p>
          )}
        </div>

        <fieldset className="space-y-2.5">
          <legend className="text-xs font-medium text-foreground">
            Permissions
          </legend>
          <div className="flex flex-col gap-2">
            {(
              [
                {
                  key: 'read',
                  label: 'Read',
                  description: 'Read and search files',
                  id: 'agent-tool-read',
                },
                {
                  key: 'edit',
                  label: 'Edit',
                  description: 'Create and change files',
                  id: 'agent-tool-edit',
                },
                {
                  key: 'shell',
                  label: 'Shell',
                  description: 'Run commands',
                  id: 'agent-tool-shell',
                },
                {
                  key: 'web',
                  label: 'Web',
                  description: 'Search and fetch from the web',
                  id: 'agent-tool-web',
                },
              ] as const
            ).map((item) => {
              const checked = values.tools[item.key];
              return (
                <label
                  key={item.key}
                  htmlFor={item.id}
                  className="flex cursor-pointer items-center gap-2.5 text-xs text-foreground"
                >
                  <input
                    id={item.id}
                    type="checkbox"
                    disabled={submitting}
                    checked={checked}
                    onChange={(event): void => {
                      handleToolToggle(item.key, event.currentTarget.checked);
                    }}
                    className="h-3.5 w-3.5 accent-primary"
                  />
                  <span className="font-medium text-foreground">
                    {item.label}
                  </span>
                  <span className="text-muted-foreground">
                    {item.description}
                  </span>
                </label>
              );
            })}
          </div>

          {values.tools.shell ? (
            <div
              role="note"
              data-testid="agent-shell-warning"
              className="mt-2 flex items-start gap-2.5 rounded-md bg-status-warning/10 px-3 py-2.5 text-xs leading-relaxed text-status-warning"
            >
              <TriangleAlert
                className="mt-0.5 h-4 w-4 shrink-0 text-status-warning"
                aria-hidden="true"
              />
              <span>
                With Shell this agent can run any command you can, with your
                permissions. It is not in a sandbox on any CLI: commands can
                read, change or delete files anywhere on this machine, also in
                folders linked as read only.
              </span>
            </div>
          ) : null}
        </fieldset>

        {/* Project Brain */}
        <div className="space-y-1.5">
          <p className="text-xs font-medium text-foreground">Project Brain</p>
          <label
            htmlFor="agent-brain-write"
            className="flex cursor-pointer items-center gap-2.5 text-xs"
          >
            <input
              id="agent-brain-write"
              type="checkbox"
              disabled={submitting}
              checked={values.brainWrite}
              onChange={(event): void => {
                const checked = event.currentTarget.checked;
                setValues((prev) => ({ ...prev, brainWrite: checked }));
              }}
              className="h-3.5 w-3.5 accent-primary"
            />
            <span className="font-medium text-foreground underline decoration-dotted underline-offset-4">
              May write to the Brain
            </span>
            <span className="text-muted-foreground">
              A flow, a project or a session can say otherwise
            </span>
          </label>
        </div>

        {/* MCP servers */}
        <div className="space-y-1.5">
          <p className="text-xs font-medium text-foreground">MCP servers</p>
          {mcpServers.length > 0 ? (
            <div className="flex flex-wrap gap-1.5">
              {mcpServers.map((server) => (
                <Badge key={server.id} tone="neutral">
                  {server.name}
                </Badge>
              ))}
            </div>
          ) : (
            <p className="text-xs text-muted-foreground">
              No MCP servers registered yet.
            </p>
          )}
        </div>
      </section>

      {/* Output Section */}
      <section className="space-y-3">
        <h2 className="text-sm font-semibold tracking-tight text-foreground">Output</h2>

        <NativeSelect
          id="agent-output-kind"
          name="output_contract.kind"
          label="Output type"
          disabled={submitting}
          value={values.outputKind}
          options={outputKindOptions}
          hint={getOutputKindDescription(values.outputKind)}
          onChange={(raw): void => {
            setValues((prev) => ({
              ...prev,
              outputKind: parseOutputKind(raw),
            }));
            clearLocalErrors([
              'output_contract.expected_files',
              'output_contract.check_command',
              'output_contract.accepted_mimes',
            ]);
          }}
        />

        {values.outputKind === 'Text' ? (
          <div className="flex flex-col gap-1">
            <label
              htmlFor="agent-expected-files"
              className="text-xs font-medium text-foreground"
            >
              Expected Files (optional)
            </label>
            <textarea
              id="agent-expected-files"
              name="output_contract.expected_files"
              rows={2}
              disabled={submitting}
              value={values.expectedFilesText}
              placeholder="docs/product-spec.md, notes/summary.md"
              aria-invalid={expectedFilesError !== undefined}
              {...(expectedFilesError !== undefined
                ? { 'aria-describedby': 'agent-expected-files-error' }
                : {})}
              onChange={(event): void => {
                const nextText = event.currentTarget.value;
                setValues((prev) => ({
                  ...prev,
                  expectedFilesText: nextText,
                }));
                clearLocalErrors(['output_contract.expected_files']);
              }}
              className={joinClassNames(
                'w-full resize-y rounded-md border bg-field px-2.5 py-2 font-mono text-xs text-foreground placeholder:text-muted-foreground transition-colors focus:border-ring focus:outline-none focus:ring-2 focus:ring-ring/25 disabled:cursor-not-allowed disabled:opacity-50',
                expectedFilesError !== undefined
                  ? 'border-status-error/70 focus:border-status-error focus:ring-status-error/25'
                  : 'border-input hover:border-border-strong',
              )}
            />
            <p className="text-[11px] leading-4 text-muted-foreground">
              Comma or newline-separated safe relative paths (no{' '}
              <code className="font-mono text-foreground">..</code> or absolute
              paths).
            </p>
            <FieldErrorText
              id="agent-expected-files-error"
              message={expectedFilesError}
            />
          </div>
        ) : null}

        {values.outputKind === 'Code' ? (
          <div className="flex flex-col gap-1">
            <label
              htmlFor="agent-check-command"
              className="text-xs font-medium text-foreground"
            >
              Check Command (optional)
            </label>
            <input
              id="agent-check-command"
              name="output_contract.check_command"
              type="text"
              disabled={submitting}
              value={values.checkCommand}
              placeholder="e.g. pnpm test && cargo test"
              aria-invalid={checkCommandError !== undefined}
              {...(checkCommandError !== undefined
                ? { 'aria-describedby': 'agent-check-command-error' }
                : {})}
              onChange={(event): void => {
                const nextCommand = event.currentTarget.value;
                setValues((prev) => ({
                  ...prev,
                  checkCommand: nextCommand,
                }));
                clearLocalErrors(['output_contract.check_command']);
              }}
              className={joinClassNames(
                inputBaseClass,
                'font-mono text-xs',
                checkCommandError !== undefined
                  ? 'border-status-error/70 focus:border-status-error focus:ring-status-error/25'
                  : 'border-input hover:border-border-strong',
              )}
            />
            <FieldErrorText
              id="agent-check-command-error"
              message={checkCommandError}
            />
          </div>
        ) : null}

        {values.outputKind === 'Asset' ? (
          <div className="flex flex-col gap-1">
            <label
              htmlFor="agent-accepted-mimes"
              className="text-xs font-medium text-foreground"
            >
              Accepted MIME Types (optional)
            </label>
            <input
              id="agent-accepted-mimes"
              name="output_contract.accepted_mimes"
              type="text"
              disabled={submitting}
              value={values.acceptedMimesText}
              placeholder="image/png, model/gltf-binary, video/mp4"
              aria-invalid={acceptedMimesError !== undefined}
              {...(acceptedMimesError !== undefined
                ? { 'aria-describedby': 'agent-accepted-mimes-error' }
                : {})}
              onChange={(event): void => {
                const nextMimes = event.currentTarget.value;
                setValues((prev) => ({
                  ...prev,
                  acceptedMimesText: nextMimes,
                }));
                clearLocalErrors(['output_contract.accepted_mimes']);
              }}
              className={joinClassNames(
                inputBaseClass,
                'font-mono text-xs',
                acceptedMimesError !== undefined
                  ? 'border-status-error/70 focus:border-status-error focus:ring-status-error/25'
                  : 'border-input hover:border-border-strong',
              )}
            />
            <p className="text-[11px] leading-4 text-muted-foreground">
              Comma-separated MIME types accepted from this agent.
            </p>
            <FieldErrorText
              id="agent-accepted-mimes-error"
              message={acceptedMimesError}
            />
          </div>
        ) : null}

        {values.outputKind === 'Cards' ? (
          <div
            role="note"
            data-testid="cards-output-notice"
            className="rounded-md bg-primary/10 px-3 py-2 text-xs text-foreground"
          >
            Structured Kanban Cards — this output contract materializes typed
            board cards in the Session Board view.
          </div>
        ) : null}
      </section>

      {/* Limits & Loop guard Section */}
      <fieldset className="space-y-4">
        <legend className="mb-4 text-sm font-semibold tracking-tight text-foreground">Limits</legend>

        <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
          <div className="flex flex-col gap-1">
            <label
              htmlFor="agent-timeout-secs"
              className="text-xs font-medium text-foreground"
            >
              Timeout (seconds)
            </label>
            <input
              id="agent-timeout-secs"
              name="budgets.timeout_secs"
              type="number"
              min={1}
              step={1}
              required
              disabled={submitting}
              value={values.timeoutSecsText}
              aria-invalid={timeoutError !== undefined}
              {...(timeoutError !== undefined
                ? { 'aria-describedby': 'agent-timeout-secs-error' }
                : {})}
              onChange={(event): void => {
                const nextTimeout = event.currentTarget.value;
                setValues((prev) => ({
                  ...prev,
                  timeoutSecsText: nextTimeout,
                }));
                clearLocalErrors(['budgets.timeout_secs']);
              }}
              className={joinClassNames(
                inputBaseClass,
                'tabular-nums',
                timeoutError !== undefined
                  ? 'border-status-error/70 focus:border-status-error focus:ring-status-error/25'
                  : 'border-input hover:border-border-strong',
              )}
            />
            <FieldErrorText
              id="agent-timeout-secs-error"
              message={timeoutError}
            />
          </div>

          <div className="flex flex-col gap-1">
            <label
              htmlFor="agent-max-turns"
              className="text-xs font-medium text-foreground"
            >
              Max agent turns
            </label>
            <input
              id="agent-max-turns"
              name="budgets.max_turns"
              type="number"
              min={1}
              step={1}
              disabled={submitting}
              value={values.maxTurnsText}
              placeholder="Unlimited"
              aria-invalid={maxTurnsError !== undefined}
              {...(maxTurnsError !== undefined
                ? { 'aria-describedby': 'agent-max-turns-error' }
                : {})}
              onChange={(event): void => {
                const nextMaxTurns = event.currentTarget.value;
                setValues((prev) => ({
                  ...prev,
                  maxTurnsText: nextMaxTurns,
                }));
                clearLocalErrors(['budgets.max_turns']);
              }}
              className={joinClassNames(
                inputBaseClass,
                'tabular-nums',
                maxTurnsError !== undefined
                  ? 'border-status-error/70 focus:border-status-error focus:ring-status-error/25'
                  : 'border-input hover:border-border-strong',
              )}
            />
            <FieldErrorText
              id="agent-max-turns-error"
              message={maxTurnsError}
            />
          </div>

          <div className="flex flex-col gap-1">
            <label
              htmlFor="agent-max-consults"
              className="text-xs font-medium text-foreground"
            >
              Max consults per run
            </label>
            <input
              id="agent-max-consults"
              name="budgets.max_consults"
              type="number"
              min={0}
              step={1}
              disabled={submitting}
              value={values.maxConsultsText}
              placeholder="Unlimited"
              aria-invalid={maxConsultsError !== undefined}
              {...(maxConsultsError !== undefined
                ? { 'aria-describedby': 'agent-max-consults-error' }
                : {})}
              onChange={(event): void => {
                const nextMaxConsults = event.currentTarget.value;
                setValues((prev) => ({
                  ...prev,
                  maxConsultsText: nextMaxConsults,
                }));
                clearLocalErrors(['budgets.max_consults']);
              }}
              className={joinClassNames(
                inputBaseClass,
                'tabular-nums',
                maxConsultsError !== undefined
                  ? 'border-status-error/70 focus:border-status-error focus:ring-status-error/25'
                  : 'border-input hover:border-border-strong',
              )}
            />
            <FieldErrorText
              id="agent-max-consults-error"
              message={maxConsultsError}
            />
          </div>
        </div>

        {/* Loop guard */}
        <div className="space-y-1.5 pt-1">
          <p className="text-xs font-medium text-foreground">Loop guard</p>
          <label
            htmlFor="agent-stop-on-repeat"
            className="flex cursor-pointer items-start gap-2.5 text-xs"
          >
            <input
              id="agent-stop-on-repeat"
              data-testid="agent-stop-on-repeat"
              type="checkbox"
              disabled={submitting}
              checked={values.stopOnRepeat}
              onChange={(event): void => {
                const checked = event.currentTarget.checked;
                setValues((prev) => ({ ...prev, stopOnRepeat: checked }));
              }}
              className="mt-0.5 h-3.5 w-3.5 accent-primary"
            />
            <span className="leading-relaxed">
              <span className="font-medium text-foreground underline decoration-dotted underline-offset-4">
                Stop it when it repeats itself
              </span>{' '}
              <span className="text-muted-foreground">
                The same calls with the same results, and nothing written,
                answered or delivered between
              </span>
            </span>
          </label>
        </div>
      </fieldset>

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
