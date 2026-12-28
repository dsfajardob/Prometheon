import type { Dispatch, ReactElement, SetStateAction } from 'react';
import { buildAgentOutputContract } from '@prometheon/contracts';
import type {
  AgentBackingKind,
  AgentConfigFileDocument,
  AgentProfile,
  AgentUiMetadata,
  EffortId,
  HarnessCommandReport,
  HarnessId,
  HarnessOverview,
  InvocationPreview,
  ProjectId,
} from '@prometheon/contracts';
import { Button, Icon, part, useI18n } from '@prometheon/ui';
import {
  buildPreviewAgentConfigJson,
  findHarnessOverview,
  getDefaultProviderBinaryName,
  getHarnessClassNameForProvider,
  isRunnableHarnessCommand,
} from '../agentHelpers';
import { joinClassNames } from '../classNames';
import {
  DEFAULT_TIMEOUT_SECS,
  buildRuntimePayload,
  parseStrictNonNegInt,
} from './helpers';
import type {
  CommandPreviewState,
  EffectiveCommandPreview,
} from './helpers';
import type { AgentFormValues } from './shared';

function formatInvocationPreview(preview: InvocationPreview): string {
  return [preview.program, ...preview.args]
    .map((token) =>
      token.length === 0
        ? "''"
        : /[\s"'\\]/.test(token)
          ? JSON.stringify(token)
          : token,
    )
    .join(' ');
}

function buildPreviewProfileSnapshot(
  values: AgentFormValues,
  initialAgent: AgentProfile | null | undefined,
  effectiveProjectId: ProjectId | null,
  effectiveEffort: EffortId | null,
): AgentProfile {
  const parsedTimeout =
    parseStrictNonNegInt(values.timeoutSecsText) ?? DEFAULT_TIMEOUT_SECS;
  const parsedMaxTurns =
    values.maxTurnsText.trim().length > 0
      ? parseStrictNonNegInt(values.maxTurnsText)
      : null;
  const parsedMaxConsults =
    values.maxConsultsText.trim().length > 0
      ? parseStrictNonNegInt(values.maxConsultsText)
      : null;

  const existingMeta = initialAgent?.ui_meta;
  const uiMeta: AgentUiMetadata = {
    category: values.category,
    archived: values.archived,
    icon_glyph: values.iconGlyph.trim().length > 0 ? values.iconGlyph : null,
    icon_color: values.iconColor.trim().length > 0 ? values.iconColor : null,
    brain_write: values.brainWrite,
    stop_on_repeat: values.stopOnRepeat,
    fallback_models: [...values.fallbackModels],
    fallback_when_judging: values.fallbackWhenJudging,
    quota_windows: [...values.quotaWindows],
    ...(existingMeta?.backing_kind !== undefined
      ? { backing_kind: existingMeta.backing_kind }
      : {}),
    ...(existingMeta?.harness_class !== undefined
      ? { harness_class: existingMeta.harness_class }
      : {}),
    ...(existingMeta?.config_file_path !== undefined
      ? { config_file_path: existingMeta.config_file_path }
      : {}),
    ...(existingMeta?.capabilities !== undefined
      ? { capabilities: existingMeta.capabilities }
      : {}),
  };

  return {
    id: initialAgent?.id ?? 'agt_preview_draft',
    project_id: effectiveProjectId,
    name: values.name.trim() || 'Draft Agent',
    role: values.role.trim() || 'Configured Agent',
    avatar_cas_hash: values.avatarCasHash,
    runtime: buildRuntimePayload(values, effectiveEffort),
    output_contract: buildAgentOutputContract(values),
    budgets: {
      timeout_secs: parsedTimeout,
      max_turns: parsedMaxTurns,
      max_consults: parsedMaxConsults,
    },
    ui_meta: uiMeta,
    created_at_utc_ms: initialAgent?.created_at_utc_ms ?? 0,
    updated_at_utc_ms: initialAgent?.updated_at_utc_ms ?? 0,
  };
}

export interface HarnessCommandsPanelProps {
  readonly activeProvider: HarnessId | null;
  readonly harnesses: readonly HarnessOverview[];
  readonly values: AgentFormValues;
  readonly initialAgent?: AgentProfile | null | undefined;
  readonly effectiveProjectId: ProjectId | null;
  readonly resolvedEffortValue: EffortId | null;
  readonly configDocument?: AgentConfigFileDocument | null | undefined;
  readonly isCommandPreviewOpen: boolean;
  readonly isConfigJsonOpen: boolean;
  readonly commandPreviewState: CommandPreviewState;
  readonly hasPreviewCallback: boolean;
  readonly hasExecuteCommandCallback: boolean;
  readonly runningHarnessCmd: string | null;
  readonly harnessCommandOutput: HarnessCommandReport | null;
  readonly harnessCommandError: string | null;
  readonly setIsCommandPreviewOpen: Dispatch<SetStateAction<boolean>>;
  readonly setIsConfigJsonOpen: Dispatch<SetStateAction<boolean>>;
  readonly setCommandPreviewState: Dispatch<
    SetStateAction<CommandPreviewState>
  >;
  readonly onRunPersonalizedCommand: (command: string) => Promise<void>;
}

export function HarnessCommandsPanel(
  props: HarnessCommandsPanelProps,
): ReactElement | null {
  const {
    activeProvider,
    harnesses,
    values,
    initialAgent,
    effectiveProjectId,
    resolvedEffortValue,
    configDocument,
    isCommandPreviewOpen,
    isConfigJsonOpen,
    commandPreviewState,
    hasPreviewCallback,
    hasExecuteCommandCallback,
    runningHarnessCmd,
    harnessCommandOutput,
    harnessCommandError,
    setIsCommandPreviewOpen,
    setIsConfigJsonOpen,
    setCommandPreviewState,
    onRunPersonalizedCommand,
  } = props;
  const { t } = useI18n();

  const isEditing = initialAgent !== undefined && initialAgent !== null;

  const effectiveCommandPreview: EffectiveCommandPreview =
    !hasPreviewCallback || activeProvider === null
      ? { status: 'offline' }
      : commandPreviewState.error !== null
        ? commandPreviewState.error.kind === 'offline'
          ? { status: 'offline' }
          : { status: 'error', message: commandPreviewState.error.message }
        : commandPreviewState.preview !== null
          ? { status: 'ready', preview: commandPreviewState.preview }
          : { status: 'loading' };

  const backingKind: AgentBackingKind =
    configDocument?.backing_kind ??
    initialAgent?.ui_meta?.backing_kind ??
    'ConfigFile';

  const selectedHarness =
    activeProvider !== null
      ? findHarnessOverview(harnesses, activeProvider)
      : undefined;

  const resolvedHarnessClass: string | null =
    activeProvider !== null
      ? (configDocument?.harness_class ??
        initialAgent?.ui_meta?.harness_class ??
        getHarnessClassNameForProvider(activeProvider, harnesses))
      : null;

  const resolvedBinaryName: string | null =
    activeProvider !== null
      ? getDefaultProviderBinaryName(activeProvider, harnesses)
      : null;

  const resolvedConfigPath: string =
    configDocument?.file_path ??
    initialAgent?.ui_meta?.config_file_path ??
    (isEditing ? `agents/${initialAgent.id}.json` : 'agents/draft-agent.json');

  const personalizedCommands = selectedHarness?.descriptor.commands ?? [];

  const previewConfigJson: string =
    configDocument?.raw_json !== undefined &&
    configDocument.raw_json.trim().length > 0
      ? configDocument.raw_json
      : activeProvider !== null
        ? buildPreviewAgentConfigJson(
            buildPreviewProfileSnapshot(
              {
                ...values,
                effort: resolvedEffortValue,
              },
              initialAgent,
              effectiveProjectId,
              resolvedEffortValue,
            ),
            harnesses,
          )
        : '';

  if (activeProvider === null || resolvedHarnessClass === null) {
    return null;
  }

  return (
    <div
      data-testid="agent-personalized-commands"
      className="space-y-3"
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex min-w-0 flex-wrap items-center gap-2">
          <Icon name="terminal"
            className="h-3.5 w-3.5 shrink-0 text-muted-foreground"
            aria-hidden="true"
          />
          <span className="font-mono text-xs font-medium text-foreground">
            {`${resolvedHarnessClass} (${resolvedBinaryName ?? ''})`}
          </span>
          <span
            {...part('badge', { tone: backingKind === 'CliHarnessClass' ? 'info' : 'neutral' })}
            className={joinClassNames(
              'inline-flex items-center rounded-sm px-1.5 py-0.5 text-2xs font-medium leading-4',
              backingKind === 'CliHarnessClass'
                ? 'bg-status-running/14 text-status-running'
                : 'bg-secondary text-secondary-foreground',
            )}
          >
            {backingKind === 'CliHarnessClass'
              ? t('agentDialogs.cmd.direct')
              : t('agentDialogs.cmd.configFile', { harnessClass: resolvedHarnessClass })}
          </span>
          {backingKind !== 'CliHarnessClass' ? (
            <span className="font-mono text-2xs text-muted-foreground">
              {resolvedConfigPath}
            </span>
          ) : null}
        </div>

        <div className="flex flex-wrap items-center gap-1.5">
          <Button
            type="button"
            variant="ghost"
            size="sm"
            testId="agent-toggle-command-preview"
            onClick={(): void => {
              if (!isCommandPreviewOpen) {
                setCommandPreviewState((prev) =>
                  prev.error !== null
                    ? { preview: prev.preview, error: null }
                    : prev,
                );
              }
              setIsCommandPreviewOpen((prev) => !prev);
            }}
          >
            <Icon name="terminal"
              className="h-3.5 w-3.5 shrink-0"
              aria-hidden="true"
            />
            <span>
              {t(isCommandPreviewOpen ? 'agentDialogs.cmd.hidePreview' : 'agentDialogs.cmd.viewPreview')}
            </span>
          </Button>
          {backingKind !== 'CliHarnessClass' ? (
            <Button
              type="button"
              variant="ghost"
              size="sm"
              testId="agent-toggle-config-json"
              onClick={(): void => {
                setIsConfigJsonOpen((prev) => !prev);
              }}
            >
              <Icon name="code-2" className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
              <span>
                {t(isConfigJsonOpen ? 'agentDialogs.cmd.hideJson' : 'agentDialogs.cmd.viewJson')}
              </span>
            </Button>
          ) : null}
        </div>
      </div>

      {isCommandPreviewOpen ? (
        <pre
          {...part('code')}
          data-testid="agent-invocation-preview"
          className={joinClassNames(
            'min-h-10 max-h-40 overflow-auto whitespace-pre-wrap break-words rounded-md bg-muted p-3 font-mono text-2xs leading-relaxed',
            effectiveCommandPreview.status === 'ready'
              ? 'text-foreground'
              : effectiveCommandPreview.status === 'error'
                ? 'text-status-error'
                : 'text-muted-foreground',
          )}
        >
          {effectiveCommandPreview.status === 'ready' ? (
            <span data-testid="agent-invocation-preview-command">
              {formatInvocationPreview(effectiveCommandPreview.preview)}
            </span>
          ) : effectiveCommandPreview.status === 'loading' ? (
            <span data-testid="agent-invocation-preview-loading">
              {t('agentDialogs.cmd.previewLoading')}
            </span>
          ) : effectiveCommandPreview.status === 'error' ? (
            <span data-testid="agent-invocation-preview-error">
              {effectiveCommandPreview.message}
            </span>
          ) : (
            <span data-testid="agent-invocation-preview-offline">
              {t('agentDialogs.cmd.previewOffline')}
            </span>
          )}
        </pre>
      ) : null}

      {isConfigJsonOpen && previewConfigJson.length > 0 ? (
        <pre
          {...part('code')}
          data-testid="agent-config-json-preview"
          className="max-h-64 overflow-auto rounded-md bg-muted p-3 font-mono text-2xs leading-relaxed text-foreground"
        >
          {previewConfigJson}
        </pre>
      ) : null}

      <div className="space-y-1.5">
        <p className="text-xs font-medium text-muted-foreground">
          {t('agentDialogs.cmd.title')}
        </p>
        <div className="space-y-1.5">
          {personalizedCommands.map((cmd) => {
            const runnable = isRunnableHarnessCommand(cmd);
            const isRunningThis = runningHarnessCmd === cmd.command;
            return (
              <div
                {...part('row')}
                key={cmd.command}
                data-testid={
                  runnable ? undefined : `harness-cmd-info-${cmd.command}`
                }
                className="flex flex-wrap items-center justify-between gap-2 rounded-md bg-muted/50 px-2.5 py-1.5 text-xs"
              >
                <div className="min-w-0 flex-1">
                  <div className="flex flex-wrap items-center gap-2">
                    <span className="font-mono text-foreground">
                      {cmd.command}
                    </span>
                    <span className="font-medium text-foreground">
                      {cmd.label}
                    </span>
                    {!runnable ? (
                      <span className="text-2xs text-muted-foreground">
                        {t('agentDialogs.cmd.interactiveOnly')}
                      </span>
                    ) : null}
                  </div>
                  <p className="text-2xs text-muted-foreground">
                    {cmd.description}
                  </p>
                </div>
                {runnable ? (
                  <Button
                    type="button"
                    variant="secondary"
                    size="sm"
                    testId={`harness-cmd-${cmd.command}`}
                    disabled={
                      runningHarnessCmd !== null || !hasExecuteCommandCallback
                    }
                    onClick={(): void => {
                      void onRunPersonalizedCommand(cmd.command);
                    }}
                  >
                    {t(isRunningThis ? 'agentDialogs.cmd.running' : 'agentDialogs.cmd.run')}
                  </Button>
                ) : null}
              </div>
            );
          })}
        </div>
      </div>

      {harnessCommandError !== null ? (
        <div
          data-testid="harness-command-output"
          className="rounded-md bg-status-error/10 p-2.5 font-mono text-2xs text-status-error"
        >
          {harnessCommandError}
        </div>
      ) : harnessCommandOutput !== null ? (
        <div
          {...part('well')}
          data-testid="harness-command-output"
          className="space-y-1.5 rounded-md bg-muted p-2.5"
        >
          <div className="flex flex-wrap items-center justify-between gap-2 text-2xs">
            <span className="font-mono text-foreground">
              {harnessCommandOutput.invoked}
            </span>
            <div className="flex flex-wrap items-center gap-2 tabular-nums text-muted-foreground">
              {harnessCommandOutput.exit_code !== undefined &&
              harnessCommandOutput.exit_code !== null ? (
                <span
                  className={
                    harnessCommandOutput.exit_code === 0
                      ? 'text-muted-foreground'
                      : 'text-status-error'
                  }
                >
                  {t('agentDialogs.cmd.exit', { code: harnessCommandOutput.exit_code })}
                </span>
              ) : !harnessCommandOutput.timed_out ? (
                <span className="text-status-error">
                  {t('agentDialogs.cmd.signal')}
                </span>
              ) : null}
              {harnessCommandOutput.timed_out ? (
                <span className="text-status-warning">{t('agentDialogs.cmd.timedOut')}</span>
              ) : null}
            </div>
          </div>
          <pre className="whitespace-pre-wrap font-mono text-2xs leading-relaxed text-foreground">
            {harnessCommandOutput.raw.length > 0
              ? harnessCommandOutput.raw
              : t('agentDialogs.cmd.noOutput')}
          </pre>
        </div>
      ) : null}
    </div>
  );
}
