import { useCallback, useEffect, useRef, useState } from 'react';
import type { ComponentType, ReactElement } from 'react';
import type {
  HarnessCapabilities,
  HarnessCommandDisplayProps,
  HarnessCommandReport,
  HarnessCommandSpec,
  HarnessDetection,
  HarnessOverview,
  HarnessReportSection,
  HarnessScreenModule,
  HarnessScreenPlugin,
} from '@prometheon/contracts';
import { Spec002ApiError } from '@prometheon/domain';
import {
  Alert,
  AlertDescription,
  AlertTitle,
  Badge,
  Button,
  PageContainer,
  PageHeader,
  SectionHeading,
} from '@prometheon/ui';
import { ArrowLeft } from 'lucide-react';
import {
  DefaultHarnessCommandDisplay,
  ReportMeterItem,
  ReportOutcomeFooter,
  defaultHarnessScreenModule,
  renderReportSection,
} from './DefaultHarnessScreen';

export interface HarnessScreenShellProps {
  readonly overview: HarnessOverview;
  readonly plugin?: HarnessScreenPlugin | undefined;
  readonly runCommand: (command: string) => Promise<HarnessCommandReport>;
  readonly onBack?: (() => void) | undefined;
}

interface CommandRunState {
  readonly pending: boolean;
  readonly report: HarnessCommandReport | null;
  readonly error: string | null;
}

const CAPABILITY_LABELS: Readonly<Record<keyof HarnessCapabilities, string>> = {
  structured_stream: 'Structured stream',
  system_prompt: 'System prompt',
  resume: 'Resume conversation',
  fork: 'Fork conversation',
  reasoning_stream: 'Reasoning stream',
  mcp: 'MCP servers',
  sub_agents: 'Sub-agents',
  plan_windows: 'Plan usage windows',
  list_models: 'List models',
  asset_generation: 'Asset generation',
  reasoning: 'Reasoning',
  session_resume: 'Session resume',
  session_fork: 'Session fork',
  cost_reporting: 'Cost reporting',
  web_tools: 'Web tools',
  permission_rules: 'Permission rules',
  local_model_server: 'Local model server',
};

const CAPABILITY_KEYS: readonly (keyof HarnessCapabilities)[] = [
  'structured_stream', 'system_prompt', 'resume', 'fork', 'reasoning_stream',
  'mcp', 'sub_agents', 'plan_windows', 'list_models', 'asset_generation',
  'reasoning', 'session_resume', 'session_fork', 'cost_reporting',
  'web_tools', 'permission_rules', 'local_model_server',
];

function isRunnableCommand(spec: HarnessCommandSpec): boolean {
  return spec.args !== undefined && spec.args !== null;
}

function parseSemverParts(raw: string): readonly [number, number, number, number] | null {
  const cleaned = raw.trim().replace(/^v/i, '').split(/[-+\s]/, 1)[0] ?? '';
  const match = /^(\d+)(?:\.(\d+))?(?:\.(\d+))?$/.exec(cleaned);
  if (match === null) return null;
  const parts = [Number(match[1]), match[2] !== undefined ? Number(match[2]) : 0, match[3] !== undefined ? Number(match[3]) : 0];
  const specificity = match[3] !== undefined ? 3 : match[2] !== undefined ? 2 : 1;
  return [parts[0] ?? 0, parts[1] ?? 0, parts[2] ?? 0, specificity];
}

function compareSemver(a: readonly [number, number, number, number], b: readonly [number, number, number, number]): number {
  if (a[0] !== b[0]) return a[0] - b[0];
  if (a[1] !== b[1]) return a[1] - b[1];
  return a[2] - b[2];
}

function matchesVersionToken(version: string, token: string): boolean {
  const opMatch = /^(>=|<=|>|<|=|\^|~)?(.+)$/.exec(token.trim());
  if (opMatch === null) return false;
  const op = opMatch[1] ?? '';
  const targetRaw = (opMatch[2] ?? '').trim();
  const actual = parseSemverParts(version);
  const target = parseSemverParts(targetRaw);
  if (actual === null || target === null) {
    return op === '' && version.trim().replace(/^v/i, '') === targetRaw.replace(/^v/i, '');
  }
  const cmp = compareSemver(actual, target);
  if (op === '>=') return cmp >= 0;
  if (op === '<=') return cmp <= 0;
  if (op === '>') return cmp > 0;
  if (op === '<') return cmp < 0;
  if (op === '^') return actual[0] === target[0] && cmp >= 0;
  if (op === '~') return actual[0] === target[0] && actual[1] === target[1] && cmp >= 0;
  if (target[3] === 1) return actual[0] === target[0];
  if (target[3] === 2) return actual[0] === target[0] && actual[1] === target[1];
  return cmp === 0;
}

export function isVersionInCheckedRange(version: string, checkedVersions: string): boolean {
  const v = version.trim();
  const spec = checkedVersions.trim();
  if (v.length === 0 || spec.length === 0) return true;
  const clauses = spec.split(/,|\|\|/).map((c) => c.trim()).filter((c) => c.length > 0);
  if (clauses.length === 0) return true;
  return clauses.some((clause) => clause.split(/\s+/).every((tok) => matchesVersionToken(v, tok)));
}

export function resolveCheckedVersionNotice(
  detection: HarnessDetection,
  checkedVersions: string | null | undefined,
  binaryName: string,
): { readonly reason: 'mismatch' | 'daemon'; readonly message: string } | null {
  const daemonNotice: unknown = Reflect.get(detection, 'checked_version_notice');
  if (typeof daemonNotice === 'string' && daemonNotice.trim().length > 0) {
    return { reason: 'daemon', message: daemonNotice.trim() };
  }
  const version = detection.version?.trim() ?? '';
  const checked = checkedVersions?.trim() ?? '';
  if (!detection.installed || version.length === 0 || checked.length === 0) return null;
  if (isVersionInCheckedRange(version, checked)) return null;
  return {
    reason: 'mismatch',
    message: `Detected ${binaryName} ${version} is outside checked versions (${checked}). Command output and behavior may differ.`,
  };
}

export interface CommandDisplayOptions {
  readonly testId: string;
  readonly badgeLabel: string;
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
            <Badge tone="neutral">{badgeLabel}</Badge>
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
            <p className="text-xs text-muted-foreground">No output.</p>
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

export function extractDaemonError(err: unknown): string {
  if (err instanceof Spec002ApiError && err.detail.trim().length > 0) return err.detail;
  if (err instanceof Error && err.message.trim().length > 0) return err.message;
  return String(err);
}

export function HarnessScreenShell(props: HarnessScreenShellProps): ReactElement {
  const { overview, plugin, runCommand, onBack } = props;
  const { descriptor, detection } = overview;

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

  const version = detection.version?.trim() ?? '';
  const resolvedPath = detection.resolved_path?.trim() ?? '';
  const checked = descriptor.checked_versions?.trim() ?? '';
  const installHint = descriptor.install_hint?.trim() ?? '';
  const versionNotice = resolveCheckedVersionNotice(detection, descriptor.checked_versions, descriptor.binary_name);
  const ScreenComponent = activeModule?.Screen ?? null;

  const runnableCommands = descriptor.commands.filter(isRunnableCommand);
  const interactiveCommands = descriptor.commands.filter((spec) => !isRunnableCommand(spec));
  const orderedCommands = [...runnableCommands, ...interactiveCommands];
  const orderedCapabilities = [
    ...CAPABILITY_KEYS.filter((key) => descriptor.capabilities[key]),
    ...CAPABILITY_KEYS.filter((key) => !descriptor.capabilities[key]),
  ];

  return (
    <main data-testid="harness-screen-shell" data-harness-id={descriptor.harness_id} className="prometheon-sidebar-scroll flex-1 overflow-y-auto text-foreground">
      <PageContainer width="wide">
        <PageHeader
          title={descriptor.display_name}
          titleTestId="harness-screen-title"
          {...(onBack !== undefined
            ? {
                eyebrow: (
                  <Button variant="ghost" size="sm" onClick={onBack} testId="harness-back-to-agents" className="-ml-2.5">
                    <ArrowLeft aria-hidden="true" />
                    <span>Back to Agents</span>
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
                    {detection.installed ? 'Installed' : 'Not installed'}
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
                    {'Checked with '}
                    <span className="font-mono tabular-nums">{checked}</span>
                  </span>
                ) : (
                  <span
                    data-testid="harness-checked-versions"
                    className="text-muted-foreground"
                  >
                    Not checked against the CLI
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

        {versionNotice !== null ? (
          <Alert variant="warning" testId="harness-checked-version-mismatch">
            <AlertTitle>Checked CLI version mismatch</AlertTitle>
            <AlertDescription>
              {versionNotice.reason === 'daemon' ? (
                versionNotice.message
              ) : (
                <>
                  {'Detected '}
                  <span className="font-mono">{descriptor.binary_name}</span>{' '}
                  <span className="font-mono tabular-nums">{version}</span>
                  {' is outside checked versions ('}
                  <span className="font-mono tabular-nums">{checked}</span>
                  {'). Command output and behavior may differ.'}
                </>
              )}
            </AlertDescription>
          </Alert>
        ) : null}

        {pluginError !== null ? (
          <p role="alert" className="text-xs text-status-error">{pluginError}</p>
        ) : ScreenComponent !== null ? (
          <ScreenComponent descriptor={descriptor} detection={detection} runCommand={handleRunCommand} />
        ) : null}

        <section aria-label="Commands" data-testid="harness-section-commands" className="space-y-4">
          <div className="space-y-1">
            <SectionHeading title="Commands" count={descriptor.commands.length > 0 ? descriptor.commands.length : undefined} />
            {interactiveCommands.length > 0 ? (
              <p data-testid="harness-interactive-commands-hint" className="text-xs text-muted-foreground">
                Commands without Run work only inside the CLI&apos;s interactive session.
              </p>
            ) : null}
          </div>
          {orderedCommands.length === 0 ? (
            <p className="text-[13px] text-muted-foreground">No commands listed for this harness.</p>
          ) : (
            <ul className="space-y-5">
              {orderedCommands.map((spec) => {
                const isRunnable = isRunnableCommand(spec);
                const entry = commandStates[spec.command];
                const isPending = entry?.pending ?? false;
                const CustomDisplay = activeModule?.commandDisplays[spec.command];
                return (
                  <li key={spec.command} data-testid={`harness-command-${spec.command}`} className="max-w-2xl space-y-2.5">
                    <div className="flex flex-wrap items-start justify-between gap-x-6 gap-y-2">
                      <div className="min-w-0 flex-1 space-y-0.5">
                        <div className="flex flex-wrap items-baseline gap-2">
                          <span className="font-mono text-[13px] font-medium text-foreground">{spec.command}</span>
                          <span className="text-[13px] font-medium text-foreground">{spec.label}</span>
                        </div>
                        <p className="text-xs leading-relaxed text-muted-foreground">{spec.description}</p>
                      </div>
                      {isRunnable ? (
                        detection.installed ? (
                          <Button
                            variant="secondary"
                            size="sm"
                            disabled={isPending}
                            ariaBusy={isPending}
                            onClick={(): void => { void handleRunCommand(spec.command).catch((): void => undefined); }}
                            ariaLabel={`Run ${spec.command}`}
                            testId={`harness-command-run-${spec.command}`}
                          >
                            Run
                          </Button>
                        ) : (
                          <span data-testid={`harness-command-uninstalled-${spec.command}`} className="shrink-0 pt-0.5 text-xs text-muted-foreground">
                            {`Needs ${descriptor.binary_name} installed`}
                          </span>
                        )
                      ) : null}
                    </div>
                    {entry?.error !== undefined && entry.error !== null ? (
                      <p role="alert" data-testid={`harness-command-error-${spec.command}`} className="text-xs text-status-error">{entry.error}</p>
                    ) : null}
                    {entry?.report !== undefined && entry.report !== null ? (
                      <div data-testid={`harness-command-report-${spec.command}`} className="space-y-2 rounded-md bg-muted/50 p-3">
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
                              {rawOpenCommands[spec.command] ? 'Hide raw output' : 'Show raw output'}
                            </Button>
                            {rawOpenCommands[spec.command] ? (
                              <pre
                                data-testid={`harness-command-raw-${spec.command}`}
                                className="max-h-60 overflow-auto rounded border border-border bg-background/60 p-2 font-mono text-xs leading-relaxed whitespace-pre-wrap text-foreground"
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
        </section>

        <section aria-label="Models" data-testid="harness-section-models" className="space-y-3">
          <SectionHeading title="Models" count={descriptor.models.length > 0 ? descriptor.models.length : undefined} />
          {descriptor.models.length === 0 ? (
            <p className="text-[13px] text-muted-foreground">No models listed for this harness.</p>
          ) : (
            <ul className="space-y-2.5">
              {descriptor.models.map((model) => {
                const effortsText =
                  model.efforts.length > 0
                    ? `Efforts: ${model.efforts.map((e) => (model.default_effort === e ? `${e} (default)` : e)).join(', ')}`
                    : 'No effort levels';
                return (
                  <li key={model.id} data-testid={`harness-model-${model.id}`} className="flex flex-wrap items-baseline gap-x-2 gap-y-0.5">
                    <span className="text-[13px] font-medium text-foreground">{model.label}</span>
                    {descriptor.default_model === model.id ? (
                      <span data-testid={`harness-model-default-${model.id}`} className="text-xs font-medium text-primary">Default</span>
                    ) : null}
                    {model.label !== model.id ? <span className="font-mono text-xs text-muted-foreground">{model.id}</span> : null}
                    <span className="text-xs text-muted-foreground">{`· ${effortsText}`}</span>
                  </li>
                );
              })}
            </ul>
          )}
        </section>

        <section aria-label="Capabilities" data-testid="harness-section-capabilities" className="space-y-3">
          <SectionHeading title="Capabilities" />
          <table data-testid="harness-capabilities-table" className="w-full max-w-2xl border-collapse text-left">
            <thead className="sr-only">
              <tr>
                <th>Capability</th>
                <th>Status</th>
              </tr>
            </thead>
            <tbody>
              {orderedCapabilities.map((key) => {
                const available = descriptor.capabilities[key];
                const tone = available ? 'text-foreground' : 'text-muted-foreground';
                return (
                  <tr key={key} data-testid={`harness-capability-${key}`} className="border-b border-border/60 last:border-b-0">
                    <td className={`py-1.5 pr-4 text-[13px] ${tone}`}>{CAPABILITY_LABELS[key]}</td>
                    <td className="py-1.5 text-right">
                      <span className={`inline-flex shrink-0 items-center gap-1.5 text-xs ${tone}`}>
                        <span aria-hidden="true" className={`size-1.5 shrink-0 rounded-full ${available ? 'bg-status-success' : 'bg-status-idle'}`} />
                        <span>{available ? 'available' : 'not available'}</span>
                      </span>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </section>
      </PageContainer>
    </main>
  );
}
