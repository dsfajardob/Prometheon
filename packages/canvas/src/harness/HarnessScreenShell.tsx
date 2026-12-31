import { useCallback, useEffect, useRef, useState } from 'react';
import type { ComponentType, ReactElement } from 'react';
import type {
  HarnessCapabilities,
  HarnessCommandDisplayProps,
  HarnessCommandReport,
  HarnessCommandSpec,
  HarnessOverview,
  HarnessReportSection,
  HarnessScreenModule,
  HarnessScreenPlugin,
  MultiAgentWay,
} from '@prometheon/contracts';
import { Spec002ApiError } from '@prometheon/domain';
import {
  Alert,
  AlertDescription,
  AlertTitle,
  Badge,
  Button,
  Icon,
  PageContainer,
  PageHeader,
  SectionHeading,
  part,
  useI18n,
} from '@prometheon/ui';
import type { MessageKey } from '@prometheon/ui';
import {
  DefaultHarnessCommandDisplay,
  ReportMeterItem,
  ReportOutcomeFooter,
  defaultHarnessScreenModule,
  renderReportSection,
} from './DefaultHarnessScreen';
import { answersHere, inTerminalNote, readMultiAgentWay, severalAgentsKey } from './harnessCommands';
import type { InTerminalNote } from './harnessCommands';

export interface HarnessScreenShellProps {
  readonly overview: HarnessOverview;
  readonly plugin?: HarnessScreenPlugin | undefined;
  readonly runCommand: (command: string) => Promise<HarnessCommandReport>;
  readonly onRefresh?: (() => Promise<unknown>) | undefined;
  readonly refreshing?: boolean | undefined;
  readonly onBack?: (() => void) | undefined;
}

interface CommandRunState {
  readonly pending: boolean;
  readonly report: HarnessCommandReport | null;
  readonly error: string | null;
}

const CAPABILITY_KEYS: readonly (keyof HarnessCapabilities)[] = [
  'structured_stream', 'system_prompt', 'resume', 'fork', 'reasoning_stream',
  'mcp', 'sub_agents', 'plan_windows', 'list_models', 'asset_generation',
  'reasoning', 'session_resume', 'session_fork', 'cost_reporting',
  'web_tools', 'permission_rules', 'local_model_server', 'live_tool_events',
  'holds_tool_limits',
];

export interface CommandDisplayOptions {
  readonly testId: string;
  /** Read at render, so the badge follows the chosen language. */
  readonly badgeLabel: MessageKey;
  readonly preferredKinds?: readonly HarnessReportSection['kind'][] | undefined;
  readonly showDiffLineStats?: boolean | undefined;
}

function countDiffChanges(sections: readonly HarnessReportSection[]): { readonly added: number; readonly removed: number } {
  let added = 0;
  let removed = 0;
  for (const section of sections) {
    if (section.kind !== 'diff') continue;
    for (const line of section.patch.split('\n')) {
      if (line.startsWith('+') && !line.startsWith('+++')) added += 1;
      else if (line.startsWith('-') && !line.startsWith('---')) removed += 1;
    }
  }
  return { added, removed };
}

export function createCommandDisplay(options: CommandDisplayOptions): ComponentType<HarnessCommandDisplayProps> {
  const { testId, badgeLabel, preferredKinds = [], showDiffLineStats = false } = options;
  return function BespokeHarnessCommandDisplay(props: HarnessCommandDisplayProps): ReactElement {
    const { spec, report } = props;
    const { t } = useI18n();
    const orderedSections =
      preferredKinds.length === 0
        ? report.sections
        : [
            ...report.sections.filter((s) => preferredKinds.includes(s.kind)),
            ...report.sections.filter((s) => !preferredKinds.includes(s.kind)),
          ];
    const diffStats = showDiffLineStats ? countDiffChanges(report.sections) : null;

    return (
      <div data-testid={testId} className="space-y-3">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex flex-wrap items-center gap-2">
            <Badge tone="neutral">{t(badgeLabel)}</Badge>
            <span className="font-mono text-xs text-muted-foreground">{spec.cli_args_preview}</span>
          </div>
          {diffStats !== null && (diffStats.added > 0 || diffStats.removed > 0) ? (
            <span data-testid={`${testId}-diff-stats`} className="inline-flex items-center gap-2 font-mono text-xs tabular-nums">
              <span className="text-status-success">{`+${String(diffStats.added)}`}</span>
              <span className="text-status-error">{`-${String(diffStats.removed)}`}</span>
            </span>
          ) : null}
        </div>
        {orderedSections.length === 0 ? (
          report.raw.length > 0 ? (
            <pre data-testid="harness-command-raw" className="max-h-72 overflow-auto font-mono text-xs leading-relaxed whitespace-pre-wrap text-foreground">
              {report.raw}
            </pre>
          ) : (
            <p className="text-xs text-muted-foreground">{t('harnessScreen.noOutput')}</p>
          )
        ) : (
          <div className="space-y-4">
            {orderedSections.map((section, idx) =>
              section.kind === 'meters' && section.meters.length > 0 ? (
                <div key={`${section.kind}-${String(idx)}`} className="space-y-2">
                  {section.title.trim().length > 0 ? <h3 className="text-xs font-medium text-foreground">{section.title}</h3> : null}
                  <div className="grid grid-cols-1 gap-x-6 gap-y-3 sm:grid-cols-2">
                    {section.meters.map((meter, mIdx) => (
                      <ReportMeterItem key={`${meter.label}-${String(mIdx)}`} meter={meter} />
                    ))}
                  </div>
                </div>
              ) : (
                <div key={`${section.kind}-${String(idx)}`}>{renderReportSection(section)}</div>
              ),
            )}
          </div>
        )}
        <ReportOutcomeFooter report={report} />
      </div>
    );
  };
}

interface CommandNotesProps {
  readonly insideCommands: readonly HarnessCommandSpec[];
  readonly terminalNote: InTerminalNote | null;
  readonly severalKey: MessageKey | null;
  readonly multiAgentWay: MultiAgentWay | null;
  /** The CLI's name, for a CLI with neither its own sentence nor a way ("Hermes cannot be asked…"). */
  readonly cli: string;
}

/**
 * The quiet lines under the commands that answer here: the ones that live inside the CLI (their
 * descriptions on request), what a terminal answers, and how this CLI runs several agents at once.
 */
function CommandNotes(props: CommandNotesProps): ReactElement | null {
  const { insideCommands, terminalNote, severalKey, multiAgentWay, cli } = props;
  const { t } = useI18n();
  const [detailsOpen, setDetailsOpen] = useState<boolean>(false);
  const several = [
    severalKey !== null ? t(severalKey) : multiAgentWay === null ? t('harnessScreen.severalAgents.none', { cli }) : null,
    multiAgentWay !== null ? t('harnessScreen.severalAgents.withSwitch', { line: multiAgentWay.prompt_line.trim() }) : null,
    multiAgentWay?.quota_heavy === true ? t('harnessScreen.severalAgents.quotaHeavy') : null,
  ].filter((text): text is string => text !== null).join(' ');
  if (insideCommands.length === 0 && terminalNote === null && several.length === 0) return null;

  return (
    <div data-testid="harness-command-notes" className="max-w-2xl space-y-2 text-xs leading-relaxed">
      {insideCommands.length > 0 ? (
        <div data-testid="harness-inside-cli" className="space-y-2">
          <p className="flex flex-wrap items-baseline gap-x-2.5 gap-y-1">
            <span className="font-medium text-foreground">{t('harnessScreen.insideCli')}</span>
            {insideCommands.map((spec) => (
              <span
                key={spec.command}
                data-testid={`harness-command-${spec.command}`}
                title={`${spec.label}: ${spec.description}`}
                className="font-mono text-muted-foreground"
              >
                {spec.command}
              </span>
            ))}
            <button
              type="button"
              aria-expanded={detailsOpen}
              data-testid="harness-inside-cli-toggle"
              {...part('button', { variant: 'link', size: 'xs', state: { open: detailsOpen } })}
              onClick={(): void => { setDetailsOpen((open) => !open); }}
              className="inline-flex cursor-pointer items-center gap-0.5 self-center rounded-sm font-medium text-muted-foreground underline decoration-dotted underline-offset-4 hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
            >
              {t('harnessScreen.whatEachDoes')}
              <Icon
                name="chevron-down"
                aria-hidden="true"
                className={`size-3 shrink-0 transition-transform ${detailsOpen ? 'rotate-180' : ''}`}
              />
            </button>
          </p>
          {detailsOpen ? (
            <dl data-testid="harness-inside-cli-details" className="space-y-1">
              {insideCommands.map((spec) => (
                <div key={spec.command} className="flex items-baseline gap-3">
                  <dt className="min-w-24 shrink-0 font-mono text-foreground">{spec.command}</dt>
                  <dd className="text-muted-foreground">
                    <span className="text-foreground">{spec.label}</span>
                    {` · ${spec.description}`}
                  </dd>
                </div>
              ))}
            </dl>
          ) : null}
        </div>
      ) : null}
      {terminalNote !== null ? (
        <p data-testid="harness-in-terminal">
          <span className="font-medium text-foreground">{t('harnessScreen.inTerminal')}</span>{' '}
          <code className="font-mono text-foreground select-all">{terminalNote.example}</code>{' '}
          <span className="text-muted-foreground">{t(terminalNote.key)}</span>
        </p>
      ) : null}
      {several.length > 0 ? (
        <p data-testid="harness-several-agents">
          <span className="font-medium text-foreground">{t('harnessScreen.severalAgents')}</span>{' '}
          <span className="text-muted-foreground">{several}</span>
        </p>
      ) : null}
    </div>
  );
}

export function extractDaemonError(err: unknown): string {
  if (err instanceof Spec002ApiError && err.detail.trim().length > 0) return err.detail;
  if (err instanceof Error && err.message.trim().length > 0) return err.message;
  return String(err);
}

export function HarnessScreenShell(props: HarnessScreenShellProps): ReactElement {
  const { overview, plugin, runCommand, onRefresh, refreshing = false, onBack } = props;
  const { descriptor, detection } = overview;
  const { t } = useI18n();
  const [refreshPending, setRefreshPending] = useState<boolean>(false);
  const [refreshError, setRefreshError] = useState<string | null>(null);

  const [loadedPlugin, setLoadedPlugin] = useState<{
    readonly plugin: HarnessScreenPlugin;
    readonly module: HarnessScreenModule | null;
    readonly error: string | null;
  } | null>(null);
  const [commandStates, setCommandStates] = useState<Readonly<Record<string, CommandRunState>>>({});
  const [rawOpenCommands, setRawOpenCommands] = useState<Readonly<Record<string, boolean>>>({});

  const mountedRef = useRef(true);
  useEffect(() => {
    mountedRef.current = true;
    return (): void => { mountedRef.current = false; };
  }, []);

  useEffect(() => {
    if (plugin === undefined) return undefined;
    let cancelled = false;
    void plugin
      .load()
      .then((mod) => { if (!cancelled) setLoadedPlugin({ plugin, module: mod, error: null }); })
      .catch((err: unknown) => { if (!cancelled) setLoadedPlugin({ plugin, module: null, error: extractDaemonError(err) }); });
    return (): void => { cancelled = true; };
  }, [plugin]);

  const activeModule =
    plugin === undefined
      ? defaultHarnessScreenModule
      : loadedPlugin?.plugin === plugin ? loadedPlugin.module : null;
  const pluginError = plugin !== undefined && loadedPlugin?.plugin === plugin ? loadedPlugin.error : null;

  const handleRunCommand = useCallback(
    async (command: string): Promise<HarnessCommandReport> => {
      const patch = (fn: (prev: CommandRunState | undefined) => CommandRunState): void => {
        setCommandStates((prev) => ({ ...prev, [command]: fn(prev[command]) }));
      };
      patch((prev) => ({ pending: true, report: prev?.report ?? null, error: null }));
      try {
        const report = await runCommand(command);
        if (mountedRef.current) patch(() => ({ pending: false, report, error: null }));
        return report;
      } catch (err: unknown) {
        const error = extractDaemonError(err);
        if (mountedRef.current) patch((prev) => ({ pending: false, report: prev?.report ?? null, error }));
        throw err;
      }
    },
    [runCommand],
  );

  const isRefreshing = refreshing || refreshPending;
  const handleRefreshModels = useCallback((): void => {
    if (onRefresh === undefined || isRefreshing) return;
    setRefreshPending(true);
    setRefreshError(null);
    void onRefresh()
      .catch((err: unknown): void => {
        if (mountedRef.current) setRefreshError(extractDaemonError(err));
      })
      .finally((): void => {
        if (mountedRef.current) setRefreshPending(false);
      });
  }, [isRefreshing, onRefresh]);

  const version = detection.version?.trim() ?? '';
  const resolvedPath = detection.resolved_path?.trim() ?? '';
  const checked = descriptor.checked_versions?.trim() ?? '';
  const installHint = descriptor.install_hint?.trim() ?? '';
  // Computed by the daemon (`with_checked_version_notice`); the UI only displays it.
  const versionNotice = detection.checked_version_notice?.trim() ?? '';
  const ScreenComponent = activeModule?.Screen ?? null;

  const answerCommands = descriptor.commands.filter(answersHere);
  const insideCommands = descriptor.commands.filter((spec) => !answersHere(spec));
  const severalKey = severalAgentsKey(descriptor.harness_id);
  const terminalNote = inTerminalNote(descriptor.harness_id);
  const multiAgentWay = readMultiAgentWay(descriptor);
  const orderedCapabilities = [
    ...CAPABILITY_KEYS.filter((key) => descriptor.capabilities[key]),
    ...CAPABILITY_KEYS.filter((key) => !descriptor.capabilities[key]),
  ];

  return (
    <div data-testid="harness-screen-shell" data-harness-id={descriptor.harness_id} className="prometheon-sidebar-scroll min-h-0 flex-1 overflow-y-auto text-foreground">
      <PageContainer width="wide">
        <PageHeader
          title={descriptor.display_name}
          titleTestId="harness-screen-title"
          {...(onBack !== undefined
            ? {
                eyebrow: (
                  <Button variant="ghost" size="sm" onClick={onBack} testId="harness-back-to-agents" className="-ml-2.5">
                    <Icon name="arrow-left" aria-hidden="true" />
                    <span>{t('harnessScreen.back')}</span>
                  </Button>
                ),
              }
            : {})}
          description={
            <>
              <span className="inline-flex flex-wrap items-center gap-x-2 gap-y-0.5">
                <span data-testid="harness-install-state" className="inline-flex items-center gap-1.5">
                  <span aria-hidden="true" className={`size-1.5 shrink-0 rounded-full ${detection.installed ? 'bg-status-success' : 'bg-status-idle'}`} />
                  <span className={detection.installed ? 'text-foreground' : 'text-muted-foreground'}>
                    {t(detection.installed ? 'harnessScreen.installed' : 'harnessScreen.notInstalled')}
                  </span>
                </span>
                <span aria-hidden="true">·</span>
                {detection.installed && version.length > 0 ? (
                  <span data-testid="harness-detected-version" className="font-mono tabular-nums text-foreground">{version}</span>
                ) : (
                  <span data-testid="harness-binary-name" className="font-mono text-foreground">{descriptor.binary_name}</span>
                )}
                <span aria-hidden="true">·</span>
                {checked.length > 0 ? (
                  <span data-testid="harness-checked-versions">
                    {t('harnessScreen.checkedWith')}{' '}
                    <span className="font-mono tabular-nums">{checked}</span>
                  </span>
                ) : (
                  <span
                    data-testid="harness-checked-versions"
                    className="text-muted-foreground"
                  >
                    {t('harnessScreen.notChecked')}
                  </span>
                )}
              </span>
              {detection.installed && resolvedPath.length > 0 ? (
                <span data-testid="harness-resolved-path" title={resolvedPath} className="mt-1 block truncate font-mono text-xs text-muted-foreground">
                  {resolvedPath}
                </span>
              ) : null}
              {!detection.installed && installHint.length > 0 ? (
                <span data-testid="harness-install-hint" className="mt-1 block text-xs text-muted-foreground">{installHint}</span>
              ) : null}
            </>
          }
        />

        {versionNotice.length > 0 ? (
          <Alert variant="warning" testId="harness-checked-version-mismatch">
            <AlertTitle>{t('harnessScreen.versionMismatch')}</AlertTitle>
            <AlertDescription>{versionNotice}</AlertDescription>
          </Alert>
        ) : null}

        {pluginError !== null ? (
          <p role="alert" className="text-xs text-status-error">{pluginError}</p>
        ) : ScreenComponent !== null ? (
          <ScreenComponent descriptor={descriptor} detection={detection} runCommand={handleRunCommand} />
        ) : null}

        <section aria-label={t('harnessScreen.commands')} data-testid="harness-section-commands" className="space-y-4">
          <SectionHeading title={t('harnessScreen.answersHere')} count={answerCommands.length > 0 ? answerCommands.length : undefined} />
          {answerCommands.length === 0 ? (
            <p data-testid="harness-answers-none" className="text-mid text-muted-foreground">
              {t(descriptor.commands.length === 0 ? 'harnessScreen.noCommands' : 'harnessScreen.answersHereNone')}
            </p>
          ) : (
            <ul className="space-y-5">
              {answerCommands.map((spec) => {
                const entry = commandStates[spec.command];
                const isPending = entry?.pending ?? false;
                const CustomDisplay = activeModule?.commandDisplays[spec.command];
                return (
                  <li key={spec.command} data-testid={`harness-command-${spec.command}`} className="max-w-2xl space-y-2.5">
                    <div className="flex flex-wrap items-start justify-between gap-x-6 gap-y-2">
                      <div className="min-w-0 flex-1 space-y-0.5">
                        <div className="flex flex-wrap items-baseline gap-2">
                          <span className="font-mono text-mid font-medium text-foreground">{spec.command}</span>
                          <span className="text-mid font-medium text-foreground">{spec.label}</span>
                        </div>
                        <p className="text-xs leading-relaxed text-muted-foreground">{spec.description}</p>
                      </div>
                      {detection.installed ? (
                        <Button
                          variant="secondary"
                          size="sm"
                          disabled={isPending}
                          ariaBusy={isPending}
                          onClick={(): void => { void handleRunCommand(spec.command).catch((): void => undefined); }}
                          ariaLabel={t('harnessScreen.runCommand', { command: spec.command })}
                          testId={`harness-command-run-${spec.command}`}
                        >
                          {t('harnessScreen.run')}
                        </Button>
                      ) : (
                        <span data-testid={`harness-command-uninstalled-${spec.command}`} className="shrink-0 pt-0.5 text-xs text-muted-foreground">
                          {t('harnessScreen.needsInstall', { binary: descriptor.binary_name })}
                        </span>
                      )}
                    </div>
                    {entry?.error !== undefined && entry.error !== null ? (
                      <p role="alert" data-testid={`harness-command-error-${spec.command}`} className="text-xs text-status-error">{entry.error}</p>
                    ) : null}
                    {entry?.report !== undefined && entry.report !== null ? (
                      <div {...part('well')} data-testid={`harness-command-report-${spec.command}`} className="space-y-2 rounded-md bg-muted/50 p-3">
                        {CustomDisplay !== undefined ? (
                          <CustomDisplay descriptor={descriptor} spec={spec} report={entry.report} />
                        ) : (
                          <DefaultHarnessCommandDisplay descriptor={descriptor} spec={spec} report={entry.report} />
                        )}
                        {entry.report.sections.length > 0 && entry.report.raw.trim().length > 0 ? (
                          <div className="space-y-1.5 border-t border-border/60 pt-2">
                            <Button
                              variant="ghost"
                              size="sm"
                              testId={`harness-command-raw-toggle-${spec.command}`}
                              onClick={(): void => {
                                setRawOpenCommands((prev) => ({
                                  ...prev,
                                  [spec.command]: !(prev[spec.command] ?? false),
                                }));
                              }}
                            >
                              {t(rawOpenCommands[spec.command] ? 'harnessScreen.hideRaw' : 'harnessScreen.showRaw')}
                            </Button>
                            {rawOpenCommands[spec.command] ? (
                              <pre
                                {...part('code')}
                                data-testid={`harness-command-raw-${spec.command}`}
                                className="max-h-60 overflow-auto rounded-sm border border-border bg-background/60 p-2 font-mono text-xs leading-relaxed whitespace-pre-wrap text-foreground"
                              >
                                {entry.report.raw}
                              </pre>
                            ) : null}
                          </div>
                        ) : null}
                      </div>
                    ) : null}
                  </li>
                );
              })}
            </ul>
          )}
          <CommandNotes
            insideCommands={insideCommands}
            terminalNote={terminalNote}
            severalKey={severalKey}
            multiAgentWay={multiAgentWay}
            cli={descriptor.display_name.trim().length > 0 ? descriptor.display_name : descriptor.harness_id}
          />
        </section>

        <section aria-label={t('harnessScreen.models')} data-testid="harness-section-models" className="space-y-3">
          <SectionHeading
            title={t('harnessScreen.models')}
            count={descriptor.models.length > 0 ? descriptor.models.length : undefined}
            actions={
              onRefresh !== undefined && detection.installed ? (
                <Button
                  type="button"
                  variant="secondary"
                  size="sm"
                  disabled={isRefreshing}
                  ariaBusy={isRefreshing}
                  testId="harness-refresh-models"
                  onClick={handleRefreshModels}
                >
                  <Icon
                    name="refresh-cw"
                    className={isRefreshing ? 'size-3.5 animate-spin' : 'size-3.5'}
                    aria-hidden="true"
                  />
                  <span>
                    {t(isRefreshing ? 'harnessScreen.refreshingModels' : 'harnessScreen.refreshModels')}
                  </span>
                </Button>
              ) : undefined
            }
          />
          {refreshError !== null ? (
            <p role="alert" data-testid="harness-refresh-models-error" className="text-xs text-status-error">
              {refreshError}
            </p>
          ) : null}
          {descriptor.models.length === 0 ? (
            <div data-testid="harness-models-empty" className="space-y-2">
              <p className="text-mid text-muted-foreground">
                {detection.installed
                  ? t('harnessScreen.modelsPromptRefresh')
                  : t('harnessScreen.modelsNotInstalled', { binary: descriptor.binary_name })}
              </p>
            </div>
          ) : (
            <ul className="space-y-2.5">
              {descriptor.models.map((model) => {
                const effortsText =
                  model.efforts.length > 0
                    ? t('harnessScreen.efforts', { efforts: model.efforts.map((e) => (model.default_effort === e ? t('harnessScreen.effortDefault', { effort: e }) : e)).join(', ') })
                    : t('harnessScreen.noEfforts');
                return (
                  <li key={model.id} data-testid={`harness-model-${model.id}`} className="flex flex-wrap items-baseline gap-x-2 gap-y-0.5">
                    <span className="text-mid font-medium text-foreground">{model.label}</span>
                    {descriptor.default_model === model.id ? (
                      <span data-testid={`harness-model-default-${model.id}`} className="text-xs font-medium text-primary">{t('harnessScreen.default')}</span>
                    ) : null}
                    {model.label !== model.id ? <span className="font-mono text-xs text-muted-foreground">{model.id}</span> : null}
                    <span className="text-xs text-muted-foreground">{`· ${effortsText}`}</span>
                  </li>
                );
              })}
            </ul>
          )}
        </section>

        <section aria-label={t('harnessScreen.capabilities')} data-testid="harness-section-capabilities" className="space-y-3">
          <SectionHeading title={t('harnessScreen.capabilities')} />
          <table data-testid="harness-capabilities-table" className="w-full max-w-2xl border-collapse text-left">
            <thead className="sr-only">
              <tr>
                <th>{t('harnessScreen.capability')}</th>
                <th>{t('harnessScreen.status')}</th>
              </tr>
            </thead>
            <tbody>
              {orderedCapabilities.map((key) => {
                const available = descriptor.capabilities[key];
                const tone = available ? 'text-foreground' : 'text-muted-foreground';
                return (
                  <tr key={key} data-testid={`harness-capability-${key}`} className="border-b border-border/60 last:border-b-0">
                    <td className={`py-1.5 pr-4 text-mid ${tone}`}>{t(`harnessScreen.cap.${key}`)}</td>
                    <td className="py-1.5 text-right">
                      <span className={`inline-flex shrink-0 items-center gap-1.5 text-xs ${tone}`}>
                        <span aria-hidden="true" className={`size-1.5 shrink-0 rounded-full ${available ? 'bg-status-success' : 'bg-status-idle'}`} />
                        <span>{t(available ? 'harnessScreen.available' : 'harnessScreen.notAvailable')}</span>
                      </span>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </section>
      </PageContainer>
    </div>
  );
}
