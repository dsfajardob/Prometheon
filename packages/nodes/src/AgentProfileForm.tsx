import { createContext, useContext, useEffect, useMemo, useState } from 'react';
import type { FormEvent, ReactElement, ReactNode } from 'react';
import type {
  AgentConfigFileDocument,
  AgentId,
  AgentProfile,
  CreateAgentProfileRequest,
  CustomAgentCodeResponse,
  DefaultCli,
  EffortId,
  EnableCustomAgentRequest,
  HarnessCommandReport,
  HarnessId,
  HarnessOverview,
  InvocationPreview,
  FallbackEntry,
  InvocationPreviewRequest,
  ModelCatalogOverridesFile,
  PrepareCustomAgentResponse,
  ProjectId,
  RunHarnessCommandRequest,
  UpdateAgentProfileRequest,
} from '@prometheon/contracts';
import { Badge, Button, ErrorBanner, FieldErrorText, Icon, NativeSelect, part, useAttachmentHost, useI18n } from '@prometheon/ui';
import { formatOverrideLayerLabel } from './ModelControl';
import {
  findHarnessOverview,
  getAvailableEffortsForProvider,
  getCatalogModelsForProvider,
  getSupportedEffortsForModel,
  matchSupportedEffort,
} from './agentHelpers';
import { resolveAgentControlAvailability } from './agentCapabilityRules';
import { joinClassNames } from './classNames';
import {
  COMMAND_PREVIEW_DEBOUNCE_MS,
  INITIAL_COMMAND_PREVIEW_STATE,
  assetWorkerProblems,
  buildSubmissionPayload,
  classifyCommandPreviewError,
  createInitialFormValues,
  getEffectiveModel,
  isKnownInlineErrorField,
  validateFormValues,
} from './agentForm/helpers';
import type { CommandPreviewState } from './agentForm/helpers';
import { DrawerFooterActions, INPUT_BASE_CLASS, ScopeSection } from './agentForm/shared';
import type {
  AgentFormValues,
  AgentNamedItem,
} from './agentForm/shared';
import { PageHeaderSection } from './agentForm/PageHeaderSection';
import { IdentitySection } from './agentForm/IdentitySection';
import { ModelSection } from './agentForm/ModelSection';
import { CustomSourceSection } from './agentForm/CustomSourceSection';
import { AssetWorkerFormSection } from './AssetWorkerFormSection';
import type { AssetFolderHost } from './AssetWorkerFormSection';
import { CustomAgentPanel } from './CustomAgentPanel';
import { RunSection } from './agentForm/RunSection';
import { PromptsSection } from './agentForm/PromptsSection';
import { SkillsAndToolsSection } from './agentForm/SkillsAndToolsSection';
import { OutputContractEditor } from './OutputContractEditor';
import { LimitsSection } from './agentForm/LimitsSection';
import { FallbackModelsPicker, LOCAL_MODEL_PREFIX } from './FallbackModelsPicker';
import { findHold, limitReasonLabel, useLimitHolds } from './NodeFallbackBadge';

export { AGENT_PROMPT_VARIABLES } from './agentForm/helpers';
export type {
  AgentFormValues,
  AgentNamedItem,
  AgentScopeChoice,
} from './agentForm/shared';

export interface CustomAgentActionsContextValue {
  readonly onLoadCustomCode?: ((agentId: AgentId) => Promise<CustomAgentCodeResponse>) | undefined;
  readonly onEnableCustomAgent?: ((agentId: AgentId, req: EnableCustomAgentRequest) => Promise<AgentProfile>) | undefined;
  /** Answers null when the host answered the refusal itself (a dialog): the panel shows nothing. */
  readonly onPrepareCustomAgent?: ((agentId: AgentId) => Promise<PrepareCustomAgentResponse | null>) | undefined;
  readonly helperDownloadUrl?: string | undefined;
  readonly onCustomAgentUpdated?: ((agent: AgentProfile) => void) | undefined;
}

const CustomAgentActionsContext = createContext<CustomAgentActionsContextValue>({});

export function CustomAgentActionsProvider(props: { readonly value: CustomAgentActionsContextValue; readonly children: ReactNode }): ReactElement {
  return <CustomAgentActionsContext.Provider value={props.value}>{props.children}</CustomAgentActionsContext.Provider>;
}

export { LOCAL_MODEL_PREFIX };

/** The chat models the user's local model server listed, as the app shell last probed them. */
const LocalChatModelsContext = createContext<readonly string[]>([]);

export function LocalChatModelsProvider(props: { readonly models: readonly string[]; readonly children: ReactNode }): ReactElement {
  return <LocalChatModelsContext.Provider value={props.models}>{props.children}</LocalChatModelsContext.Provider>;
}

/** Adds the local chat models, tagged `local`, to every harness that declares it can use a local model server. */
export function withLocalModels(harnesses: readonly HarnessOverview[], models: readonly string[]): readonly HarnessOverview[] {
  if (models.length === 0) return harnesses;
  return harnesses.map((h) => {
    if (h.descriptor.capabilities.local_model_server !== true) return h;
    const known = new Set(h.descriptor.models.map((m) => m.id));
    const local = models
      .map((id) => ({ id: `${LOCAL_MODEL_PREFIX}${id}`, label: `${id} · local`, efforts: [] }))
      .filter((m) => !known.has(m.id));
    return { ...h, descriptor: { ...h.descriptor, models: [...h.descriptor.models, ...local] } };
  });
}

/** A custom program's saved model hint when it points at the local model server; empty otherwise. */
function initialLocalModelHint(agent: AgentProfile | null | undefined): string {
  const hint = agent?.runtime.runtime_kind === 'custom_program' ? (agent.runtime.model_hint ?? '') : '';
  return hint.startsWith(LOCAL_MODEL_PREFIX) ? hint : '';
}

// ── Loop guard ──────────────────────────────────────────────────────────────────────────
/** The daemon's repeat threshold when an agent sets none (`DEFAULT_LOOP_GUARD_REPEAT_THRESHOLD`). */
const DEFAULT_LOOP_GUARD_REPEAT_THRESHOLD = 6;
/** The daemon's smallest accepted threshold (`MIN_LOOP_GUARD_REPEAT_THRESHOLD`). */
const MIN_LOOP_GUARD_REPEAT_THRESHOLD = 3;

interface LoopGuardDraft {
  readonly enabled: boolean;
  readonly threshold: string;
}

function initialLoopGuard(agent: AgentProfile | null | undefined): LoopGuardDraft {
  return {
    enabled: agent?.loop_guard?.enabled ?? true,
    threshold: String(agent?.loop_guard?.repeat_threshold ?? DEFAULT_LOOP_GUARD_REPEAT_THRESHOLD),
  };
}

function parseRepeatThreshold(text: string): number | null {
  const value = Number(text.trim());
  return Number.isInteger(value) && value >= MIN_LOOP_GUARD_REPEAT_THRESHOLD ? value : null;
}

function LoopGuardFields(props: {
  readonly draft: LoopGuardDraft;
  readonly error: string | undefined;
  readonly submitting: boolean;
  readonly onChange: (next: LoopGuardDraft) => void;
}): ReactElement {
  const { draft, error, submitting, onChange } = props;
  const { t } = useI18n();
  return (
    <div className="space-y-1.5 pt-1">
      <p className="text-xs font-medium text-foreground">{t('agentForm.loopGuard')}</p>
      <label htmlFor="agent-loop-guard-enabled" className="flex cursor-pointer items-start gap-2.5 text-xs">
        <input
          {...part('checkbox', { state: { checked: draft.enabled, disabled: submitting } })}
          id="agent-loop-guard-enabled"
          data-testid="agent-loop-guard-enabled"
          type="checkbox"
          disabled={submitting}
          checked={draft.enabled}
          onChange={(event): void => { onChange({ ...draft, enabled: event.currentTarget.checked }); }}
          className="mt-0.5 h-3.5 w-3.5 accent-primary"
        />
        <span className="leading-relaxed">
          <span className="font-medium text-foreground">{t('agentForm.loopGuardStop')}</span>{' '}
          <span className="text-muted-foreground">{t('agentForm.loopGuardHint')}</span>
        </span>
      </label>
      {draft.enabled ? (
        <div className="flex items-center gap-2 pl-6 text-xs text-muted-foreground">
          <label htmlFor="agent-loop-guard-threshold">{t('agentForm.after')}</label>
          <input
            {...part('field', { size: 'md', state: { disabled: submitting, invalid: error !== undefined } })}
            id="agent-loop-guard-threshold"
            data-testid="agent-loop-guard-threshold"
            type="number"
            min={MIN_LOOP_GUARD_REPEAT_THRESHOLD}
            step={1}
            inputMode="numeric"
            disabled={submitting}
            value={draft.threshold}
            aria-invalid={error !== undefined}
            onChange={(event): void => { onChange({ ...draft, threshold: event.currentTarget.value }); }}
            className={joinClassNames(INPUT_BASE_CLASS, 'w-20 tabular-nums', error !== undefined ? 'border-status-error/70' : 'border-input hover:border-border-strong')}
          />
          <span>{t('agentForm.repeats')}</span>
        </div>
      ) : null}
      <FieldErrorText id="agent-loop-guard-threshold-error" message={error} />
    </div>
  );
}

function AgentPluginGrantsSection(props: {
  readonly showBrainWrite: boolean;
  readonly showKnowledge: boolean;
  readonly brainWrite: boolean;
  readonly knowledgeEnabled: boolean;
  readonly submitting: boolean;
  readonly onChangeBrainWrite: (next: boolean) => void;
  readonly onChangeKnowledgeEnabled: (next: boolean) => void;
}): ReactElement | null {
  const { showBrainWrite, showKnowledge, brainWrite, knowledgeEnabled, submitting, onChangeBrainWrite, onChangeKnowledgeEnabled } = props;
  const { t } = useI18n();
  if (!showBrainWrite && !showKnowledge) return null;
  const agentLayer = formatOverrideLayerLabel('agent');
  const rows = [
    ...(showBrainWrite ? [{
      id: 'agent-brain-write-toggle', label: t('agentForm.brainWrite'), checked: brainWrite, isOverridden: brainWrite,
      provTestId: 'agent-brain-write-provenance', resetTestId: 'agent-brain-write-reset',
      onChange: onChangeBrainWrite, onReset: (): void => { onChangeBrainWrite(false); },
    }] : []),
    ...(showKnowledge ? [{
      id: 'agent-knowledge-enabled-toggle', label: t('agentForm.knowledge'), checked: knowledgeEnabled, isOverridden: !knowledgeEnabled,
      provTestId: 'agent-knowledge-enabled-provenance', resetTestId: 'agent-knowledge-enabled-reset',
      onChange: onChangeKnowledgeEnabled, onReset: (): void => { onChangeKnowledgeEnabled(true); },
    }] : []),
  ];
  return (
    <section data-testid="agent-plugin-grants-section" className="space-y-3">
      <h2 className="text-sm font-semibold tracking-tight text-foreground">{t('agentForm.pluginPermissions')}</h2>
      <div className="flex flex-col gap-2">
        {rows.map((row) => (
          <div {...part('row')} key={row.id} className="flex items-center justify-between gap-2 rounded-md border border-border bg-muted/30 px-3 py-2">
            <label htmlFor={row.id} className="flex cursor-pointer items-center gap-2.5 text-xs text-foreground">
              <input {...part('checkbox', { state: { checked: row.checked, disabled: submitting } })} id={row.id} data-testid={row.id} type="checkbox" disabled={submitting} checked={row.checked}
                onChange={(e): void => { row.onChange(e.currentTarget.checked); }} className="h-3.5 w-3.5 accent-primary"
              />
              <span className="font-medium text-foreground">{row.label}</span>
            </label>
            <div className="flex items-center gap-1.5">
              <Badge variant="outline" testId={row.provTestId}>{row.isOverridden ? agentLayer : t('agentForm.default')}</Badge>
              {row.isOverridden ? (
                <Button type="button" variant="link" size="xs" disabled={submitting} testId={row.resetTestId} onClick={row.onReset} className="h-auto px-0 py-0 text-2xs">
                  <Icon name="rotate-ccw" className="h-3 w-3 shrink-0" aria-hidden="true" /><span>{t('ui.setting.reset')}</span>
                </Button>
              ) : null}
            </div>
          </div>
        ))}
      </div>
    </section>
  );
}

export interface AgentProfileFormProps extends CustomAgentActionsContextValue {
  readonly initialAgent?: AgentProfile | null | undefined;
  readonly projectId?: ProjectId | null | undefined;
  readonly harnesses: readonly HarnessOverview[];
  /** The CLI, model and effort a new agent starts from; ignored when its CLI is not installed. */
  readonly defaultCli?: DefaultCli | null | undefined;
  /** Shown under the CLI select of a new agent (never when editing) when it starts from another CLI than the chosen default. */
  readonly defaultCliNote?: string | undefined;
  readonly existingAgents: readonly AgentProfile[];
  readonly templateAgents?: readonly AgentProfile[] | undefined;
  readonly serverErrors?: Readonly<Record<string, string>> | undefined;
  readonly submitting?: boolean | undefined;
  readonly layout?: 'drawer' | 'page' | undefined;
  readonly onSubmit: (
    payload: CreateAgentProfileRequest | UpdateAgentProfileRequest,
  ) => void | Promise<void>;
  readonly onCancel: () => void;
  readonly onTestAgent?: ((agent: AgentProfile) => void) | undefined;
  readonly onOpenVersions?: ((agent: AgentProfile) => void) | undefined;
  readonly onOpenBuilder?: (() => void) | undefined;
  readonly onDelete?: ((agent: AgentProfile) => void) | undefined;
  readonly resolveAvatarUrl?: ((agentId: AgentId, updatedAtUtcMs: number) => string) | undefined;
  readonly onUploadAvatar?: ((agentId: AgentId, file: File) => Promise<AgentProfile | null>) | undefined;
  readonly onDeleteAvatar?: ((agentId: AgentId) => Promise<boolean>) | undefined;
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
  /** The daemon's merged model catalog: the typed fallback picker proposes its models. */
  readonly catalog?: ModelCatalogOverridesFile | null | undefined;
  readonly librarySkills?: readonly AgentNamedItem[] | undefined;
  readonly mcpServers?: readonly AgentNamedItem[] | undefined;
  /** True while an enabled plugin declares the `brain_write` host grant. */
  readonly showBrainWriteGrant?: boolean | undefined;
  /** True while an enabled plugin declares the `knowledge_enabled` host grant. */
  readonly showKnowledgeGrant?: boolean | undefined;
  /** Controlled value for 'Project knowledge' (defaults to true). */
  readonly knowledgeEnabled?: boolean | undefined;
  /** Called when the user toggles or resets 'Project knowledge'. */
  readonly onKnowledgeEnabledChange?: ((enabled: boolean) => void) | undefined;
  /** The project the agent is opened in, for an asset worker's folders. */
  readonly assetFolderHost?: AssetFolderHost | undefined;
  readonly className?: string | undefined;
}

export function AgentProfileForm(props: AgentProfileFormProps): ReactElement {
  const { t } = useI18n();
  const {
    initialAgent,
    projectId,
    harnesses: shippedHarnesses,
    defaultCli,
    defaultCliNote,
    existingAgents,
    templateAgents,
    serverErrors,
    submitting = false,
    layout = 'drawer',
    onSubmit,
    onCancel,
    onTestAgent,
    onOpenVersions,
    onOpenBuilder,
    onDelete,
    resolveAvatarUrl,
    onUploadAvatar,
    onDeleteAvatar,
    onExecuteHarnessCommand,
    onPreviewHarnessInvocation,
    configDocument,
    catalog,
    librarySkills = [],
    mcpServers = [],
    showBrainWriteGrant = false,
    showKnowledgeGrant = false,
    knowledgeEnabled: knowledgeEnabledProp,
    onKnowledgeEnabledChange,
    onLoadCustomCode,
    onEnableCustomAgent,
    onPrepareCustomAgent,
    helperDownloadUrl,
    onCustomAgentUpdated,
    assetFolderHost,
    className,
  } = props;

  const localChatModels = useContext(LocalChatModelsContext);
  const harnesses = useMemo(() => withLocalModels(shippedHarnesses, localChatModels), [shippedHarnesses, localChatModels]);
  const customAgentCtx = useContext(CustomAgentActionsContext);
  const resolvedOnLoadCustomCode = onLoadCustomCode ?? customAgentCtx.onLoadCustomCode;
  const resolvedOnEnableCustomAgent =
    onEnableCustomAgent ?? customAgentCtx.onEnableCustomAgent;
  const resolvedOnPrepareCustomAgent =
    onPrepareCustomAgent ?? customAgentCtx.onPrepareCustomAgent;
  const resolvedHelperDownloadUrl = helperDownloadUrl ?? customAgentCtx.helperDownloadUrl;
  const resolvedOnCustomAgentUpdated =
    onCustomAgentUpdated ?? customAgentCtx.onCustomAgentUpdated;

  const isEditing = initialAgent !== undefined && initialAgent !== null;
  const isEditingCustomProgram =
    isEditing && initialAgent.runtime.runtime_kind === 'custom_program';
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
    createInitialFormValues(initialAgent, projectId, harnesses, defaultCli),
  );
  const [localErrors, setLocalErrors] = useState<Record<string, string>>({});
  const [localModelHint, setLocalModelHint] = useState<string>(() => initialLocalModelHint(initialAgent));
  const [loopGuard, setLoopGuard] = useState<LoopGuardDraft>(() => initialLoopGuard(initialAgent));
  const [localKnowledgeEnabled, setLocalKnowledgeEnabled] = useState<boolean>(knowledgeEnabledProp ?? true);

  // Rich editor UI state
  const [uploadingAvatar, setUploadingAvatar] = useState<boolean>(false);
  const [fallbacks, setFallbacks] = useState<readonly FallbackEntry[]>(() => initialAgent?.ui_meta?.fallbacks ?? []);
  const [heldTestNotice, setHeldTestNotice] = useState<string | null>(null);
  const limitHolds = useLimitHolds();
  const [isPromptLabOpen, setIsPromptLabOpen] = useState<boolean>(false);
  const [isBuilderOpen, setIsBuilderOpen] = useState<boolean>(false);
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
    isPromptLabOpen ||
    isBuilderOpen;

  useEffect((): (() => void) | undefined => {
    if (!hasOpenPopover) {
      return undefined;
    }
    function handleEscapeKey(event: KeyboardEvent): void {
      if (event.key === 'Escape') {
        event.stopPropagation();
        setIsPromptLabOpen(false);
        setIsBuilderOpen(false);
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
    setValues(createInitialFormValues(initialAgent, projectId, harnesses, defaultCli));
    setLocalErrors({});
    setLocalModelHint(initialLocalModelHint(initialAgent));
    setLoopGuard(initialLoopGuard(initialAgent));
    setLocalKnowledgeEnabled(knowledgeEnabledProp ?? true);
    setUploadingAvatar(false);
    setFallbacks(initialAgent?.ui_meta?.fallbacks ?? []);
    setHeldTestNotice(null);
    setIsPromptLabOpen(false);
    setIsBuilderOpen(false);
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
    const start = createInitialFormValues(null, projectId, harnesses, defaultCli);
    setValues((prev) => ({
      ...prev,
      provider: start.provider,
      isCustomModel: start.isCustomModel,
      catalogModelId: start.catalogModelId,
      effort: start.effort,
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

  const controls = resolveAgentControlAvailability(harnesses, values.provider !== '' ? values.provider : null, effectiveModel);
  const effortNotSupportedByCatalog = !controls.effort;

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

    const repeatThreshold = parseRepeatThreshold(loopGuard.threshold);
    if (loopGuard.enabled && repeatThreshold === null) {
      validationErrors['loop_guard.repeat_threshold'] = t('agentForm.wholeNumber', { min: MIN_LOOP_GUARD_REPEAT_THRESHOLD });
    }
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
    const hadLocalHint = initialLocalModelHint(initialAgent) !== '';
    const keepsFallbacks = fallbacks.length > 0 || (initialAgent?.ui_meta?.fallbacks ?? null) !== null;
    const withFallbacks = keepsFallbacks && payload.ui_meta !== undefined && payload.ui_meta !== null
      ? { ...payload, ui_meta: { ...payload.ui_meta, fallbacks: [...fallbacks] } }
      : payload;
    const withHint = withFallbacks.runtime.runtime_kind === 'custom_program' && (localModelHint !== '' || hadLocalHint)
      ? { ...withFallbacks, runtime: { ...withFallbacks.runtime, model_hint: localModelHint !== '' ? localModelHint : null } }
      : withFallbacks;
    // A switched-off guard keeps its last valid threshold.
    const keptThreshold = repeatThreshold ?? initialAgent?.loop_guard?.repeat_threshold ?? DEFAULT_LOOP_GUARD_REPEAT_THRESHOLD;
    const maybePromise = onSubmit({ ...withHint, loop_guard: { enabled: loopGuard.enabled, repeat_threshold: keptThreshold } });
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
  const timeoutError = getFieldError('budgets.timeout_secs');
  const maxTurnsError = getFieldError('budgets.max_turns');
  const maxConsultsError = getFieldError('budgets.max_consults');
  // An asset worker's block is checked as it is edited; Save stays off while it has a problem.
  const liveAssetProblems = assetWorkerProblems(values, harnesses);
  const saveDisabled = Object.keys(liveAssetProblems).length > 0;

  const activeProvider: HarnessId | null =
    values.agentKind !== 'custom_program' && values.provider !== ''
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
  // A project agent's picture is a picture of its project's CAS (avatar_cas_hash, saved with the
  // form); a global agent's is the file beside its definition, stored at once by its own route.
  const pictureHost = useAttachmentHost();
  const casPictures = effectiveProjectId !== null ? pictureHost : null;
  const resolvedAvatarUrl: string | null =
    casPictures !== null
      ? (values.avatarCasHash !== null ? casPictures.url(values.avatarCasHash) : null)
      : activeAgentId !== null &&
          resolveAvatarUrl !== undefined &&
          values.avatarFile !== null &&
          values.avatarFile.trim().length > 0
        ? resolveAvatarUrl(activeAgentId, values.avatarUpdatedAt)
        : null;

  async function changeAvatar(
    change: (agentId: AgentId) => Promise<Partial<AgentFormValues> | null>,
    failure: string,
  ): Promise<void> {
    if (activeAgentId === null || uploadingAvatar) return;
    setUploadingAvatar(true);
    clearLocalErrors(['avatar']);
    try {
      const next = await change(activeAgentId);
      if (next !== null) setValues((prev) => ({ ...prev, ...next }));
    } catch (err: unknown) {
      setLocalErrors((prev) => ({ ...prev, avatar: err instanceof Error ? err.message : failure }));
    } finally {
      setUploadingAvatar(false);
    }
  }

  const handleUploadAvatarFile = (file: File): Promise<void> => changeAvatar(async (agentId) => {
    if (casPictures !== null) return { avatarCasHash: (await casPictures.upload(file)).hash };
    const updated = onUploadAvatar === undefined ? null : await onUploadAvatar(agentId, file);
    return updated === null ? null : { avatarFile: updated.ui_meta?.avatar_file ?? null, avatarUpdatedAt: updated.updated_at_utc_ms };
  }, t('agentForm.uploadFailed'));

  // Back to the identicon: no picture and no glyph.
  const handleRemoveAvatar = (): Promise<void> => changeAvatar(async (agentId) => {
    if (casPictures !== null) return { avatarCasHash: null, iconGlyph: '' };
    if (onDeleteAvatar === undefined || !(await onDeleteAvatar(agentId))) return null;
    return { avatarFile: null, iconGlyph: '' };
  }, t('agentForm.removeFailed'));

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
        err instanceof Error ? err.message : t('agentForm.commandFailed');
      setHarnessCommandOutput(null);
      setHarnessCommandError(message);
    } finally {
      setRunningHarnessCmd(null);
    }
  }

  // Testing on a held CLI would only hit its limit again: warn instead of starting.
  const heldProviderHold = activeProvider !== null ? findHold(limitHolds, activeProvider) : undefined;
  const guardedOnTestAgent: ((agent: AgentProfile) => void) | undefined =
    onTestAgent === undefined || heldProviderHold === undefined
      ? onTestAgent
      : (): void => {
          const name = harnesses.find((h) => h.descriptor.harness_id === heldProviderHold.harness_id)?.descriptor.display_name ?? heldProviderHold.harness_id;
          setHeldTestNotice(t('agentForm.heldTest', { name, reason: limitReasonLabel(heldProviderHold.why) }));
        };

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
          values={values}
          submitting={submitting}
          saveDisabled={saveDisabled}
          isPromptLabOpen={isPromptLabOpen}
          isBuilderOpen={isBuilderOpen}
          setValues={setValues}
          setIsPromptLabOpen={setIsPromptLabOpen}
          setIsBuilderOpen={setIsBuilderOpen}
          clearLocalErrors={clearLocalErrors}
          onTestAgent={guardedOnTestAgent}
          onOpenVersions={onOpenVersions}
          onOpenBuilder={onOpenBuilder}
          onCancel={onCancel}
          onDelete={onDelete}
        />
      ) : (isEditing && onTestAgent !== undefined) || onOpenBuilder !== undefined ? (
        <div className="flex justify-end gap-2">
          {onOpenBuilder !== undefined ? (
            <Button type="button" variant="secondary" size="sm" disabled={submitting} testId="agent-editor-ask-builder-btn" onClick={onOpenBuilder}>{t('agentForm.askBuilder')}</Button>
          ) : null}
          {isEditing && guardedOnTestAgent !== undefined ? (
            <Button type="button" variant="secondary" size="sm" disabled={submitting} testId="agent-editor-test-btn" onClick={(): void => { guardedOnTestAgent(initialAgent); }}>{t('agentForm.test')}</Button>
          ) : null}
        </div>
      ) : null}

      {heldTestNotice !== null ? (
        <p data-testid="agent-test-held-warning" role="status" className="text-xs text-status-warning">{heldTestNotice}</p>
      ) : null}

      {unmatchedServerErrors.length > 0 ? (
        <ErrorBanner
          title={t('agentForm.saveFailed')}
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
        // The field shows a picture while it has a file name: for a project agent its hash is one.
        values={casPictures !== null ? { ...values, avatarFile: values.avatarCasHash } : values}
        submitting={submitting}
        uploadingAvatar={uploadingAvatar}
        avatarError={getFieldError('avatar')}
        nameError={nameError}
        roleError={roleError}
        kindFixed={isEditing}
        projectAssetSubdir={assetFolderHost?.assetSubdir}
        onUploadAvatarFile={(file): void => {
          void handleUploadAvatarFile(file);
        }}
        onRemoveAvatar={(): void => {
          void handleRemoveAvatar();
        }}
        setValues={setValues}
        clearLocalErrors={clearLocalErrors}
      />

      {/* Runtime / Model Section */}
      {isEditingCustomProgram ? (
        <>
          <CustomAgentPanel
            agent={initialAgent}
            framework={values.customRecognizedFramework}
            disabled={submitting}
            helperDownloadUrl={resolvedHelperDownloadUrl}
            onFrameworkChange={(nextFramework): void => {
              setValues((prev) => ({
                ...prev,
                customRecognizedFramework: nextFramework,
              }));
            }}
            onLoadCode={resolvedOnLoadCustomCode}
            onEnable={resolvedOnEnableCustomAgent}
            onPrepare={resolvedOnPrepareCustomAgent}
            onAgentUpdated={(updated): void => {
              if (updated.runtime.runtime_kind === 'custom_program') {
                const rt = updated.runtime;
                setValues((prev) => ({
                  ...prev,
                  customEnabled: rt.enabled,
                  customApprovedHash: rt.approved_hash ?? null,
                  customRecognizedFramework:
                    rt.recognized_framework ?? prev.customRecognizedFramework,
                }));
              }
              resolvedOnCustomAgentUpdated?.(updated);
            }}
          />
          <div
            {...part('alert', { tone: 'neutral' })}
            data-testid="custom-agent-cli-managed-hint"
            className="rounded-md border border-border bg-muted/40 px-3 py-2 text-xs text-muted-foreground"
          >
            {t('agentForm.pythonManaged')}
          </div>
        </>
      ) : values.agentKind !== 'custom_program' ? (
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
          providerNote={isEditing ? undefined : defaultCliNote}
          modelError={modelError}
          effortError={effortError}
          configDocument={configDocument}
          fallbackSlot={
            <FallbackModelsPicker
              harnesses={harnesses}
              catalog={catalog}
              primary={activeProvider !== null ? { harnessId: activeProvider, model: effectiveModel.trim() } : null}
              needs={{ shell: values.tools.shell, mcp: mcpServers.some((m) => values.tools.library_item_ids.includes(m.id)) }}
              value={fallbacks}
              whenJudging={values.fallbackWhenJudging}
              disabled={submitting}
              onChange={setFallbacks}
              onWhenJudgingChange={(next): void => { setValues((prev) => ({ ...prev, fallbackWhenJudging: next })); }}
            />
          }
          isCommandPreviewOpen={isCommandPreviewOpen}
          isConfigJsonOpen={isConfigJsonOpen}
          commandPreviewState={commandPreviewState}
          hasPreviewCallback={onPreviewHarnessInvocation !== undefined}
          hasExecuteCommandCallback={onExecuteHarnessCommand !== undefined}
          runningHarnessCmd={runningHarnessCmd}
          harnessCommandOutput={harnessCommandOutput}
          harnessCommandError={harnessCommandError}
          setValues={setValues}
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

      {values.agentKind === 'asset_worker' && values.assetWorker !== undefined ? (
        <AssetWorkerFormSection
          block={values.assetWorker}
          capabilities={findHarnessOverview(harnesses, values.provider)?.descriptor.capabilities ?? {}}
          libraryToolsOn={values.tools.library_item_ids}
          problemOf={(field): string | undefined => liveAssetProblems[field] ?? getFieldError(field)}
          folderHost={assetFolderHost}
          submitting={submitting}
          onChange={(next): void => {
            setValues((prev) => ({ ...prev, assetWorker: next }));
          }}
        />
      ) : null}

      {values.agentKind === 'custom_program' && (localChatModels.length > 0 || localModelHint !== '') ? (
        <NativeSelect
          id="agent-local-model" label={t('agentForm.localModel')} testId="agent-local-model"
          disabled={submitting} value={localModelHint} onChange={setLocalModelHint}
          hint={t('agentForm.localModelHint')}
          options={[
            { value: '', label: t('agentForm.asDeclared') },
            ...[...new Set([...localChatModels.map((id) => `${LOCAL_MODEL_PREFIX}${id}`), ...(localModelHint !== '' ? [localModelHint] : [])])]
              .map((value) => ({ value, label: t('agentForm.localOption', { model: value.slice(LOCAL_MODEL_PREFIX.length) }) })),
          ]}
        />
      ) : null}

      {/* Run Section */}
      <RunSection
        values={values}
        submitting={submitting}
        getFieldError={getFieldError}
        setValues={setValues}
        clearLocalErrors={clearLocalErrors}
        resumeSupported={values.agentKind === 'custom_program' || controls.resume}
      />

      {/* Prompts & Skills/Tools (CLI-only; disabled for Python custom agents) */}
      <fieldset
        disabled={isEditingCustomProgram}
        className={isEditingCustomProgram ? 'space-y-9 opacity-60' : 'space-y-9'}
      >
        <PromptsSection
          values={values}
          submitting={submitting || isEditingCustomProgram}
          systemPromptError={getFieldError('runtime.system_prompt')}
          mainPromptError={getFieldError('runtime.main_prompt')}
          setValues={setValues}
          clearLocalErrors={clearLocalErrors}
        />

        <SkillsAndToolsSection
          values={values}
          submitting={submitting || isEditingCustomProgram}
          librarySkills={librarySkills}
          mcpServers={mcpServers}
          mcpSupported={values.agentKind === 'custom_program' || controls.mcp}
          setValues={setValues}
        />
      </fieldset>

      <AgentPluginGrantsSection
        showBrainWrite={showBrainWriteGrant}
        showKnowledge={showKnowledgeGrant && onKnowledgeEnabledChange !== undefined}
        brainWrite={values.brainWrite}
        knowledgeEnabled={knowledgeEnabledProp ?? localKnowledgeEnabled}
        submitting={submitting}
        onChangeBrainWrite={(next): void => {
          setValues((prev) => ({ ...prev, brainWrite: next }));
        }}
        onChangeKnowledgeEnabled={(next): void => {
          setLocalKnowledgeEnabled(next);
          onKnowledgeEnabledChange?.(next);
        }}
      />

      {/* Output Section */}
      <OutputContractEditor
        outputKind={values.outputKind}
        expectedFilesText={values.expectedFilesText}
        checkCommand={values.checkCommand}
        acceptedMimesText={values.acceptedMimesText}
        dataFields={values.dataFields}
        disabled={submitting}
        getFieldError={getFieldError}
        clearLocalErrors={clearLocalErrors}
        onOutputKindChange={(nextKind): void => {
          setValues((prev) => ({ ...prev, outputKind: nextKind }));
        }}
        onExpectedFilesTextChange={(nextText): void => {
          setValues((prev) => ({ ...prev, expectedFilesText: nextText }));
        }}
        onAcceptedMimesTextChange={(nextMimes): void => {
          setValues((prev) => ({ ...prev, acceptedMimesText: nextMimes }));
        }}
        onDataFieldsChange={(nextFields): void => {
          setValues((prev) => ({ ...prev, dataFields: nextFields }));
        }}
      />

      {/* Limits & Loop guard Section */}
      <LimitsSection
        values={values}
        submitting={submitting}
        timeoutError={timeoutError}
        maxTurnsError={maxTurnsError}
        maxConsultsError={maxConsultsError}
        setValues={setValues}
        clearLocalErrors={clearLocalErrors}
      >
        <LoopGuardFields
          draft={loopGuard}
          error={getFieldError('loop_guard.repeat_threshold')}
          submitting={submitting}
          onChange={(next): void => {
            setLoopGuard(next);
            clearLocalErrors(['loop_guard.repeat_threshold']);
          }}
        />
      </LimitsSection>

      {/* Form Footer Actions (in drawer layout; page layout puts Save/Cancel in Top Action Bar) */}
      {!isPageLayout ? (
        <DrawerFooterActions
          isEditing={isEditing}
          submitting={submitting}
          saveDisabled={saveDisabled}
          onCancel={onCancel}
        />
      ) : null}
    </form>
  );
}
