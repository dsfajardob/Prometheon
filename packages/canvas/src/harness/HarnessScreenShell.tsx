import { useCallback, useEffect, useRef, useState } from 'react';
import type { ReactElement } from 'react';
import type {
  HarnessCapabilities,
  HarnessCommandReport,
  HarnessOverview,
  HarnessScreenModule,
  HarnessScreenPlugin,
} from '@prometheon/contracts';
import { Spec002ApiError } from '@prometheon/domain';
import { Button, PageContainer, PageHeader, SectionHeading } from '@prometheon/ui';
import { ArrowLeft } from 'lucide-react';
import { DefaultHarnessCommandDisplay, defaultHarnessScreenModule } from './DefaultHarnessScreen';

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
};

const CAPABILITY_KEYS: readonly (keyof HarnessCapabilities)[] = [
  'structured_stream', 'system_prompt', 'resume', 'fork', 'reasoning_stream',
  'mcp', 'sub_agents', 'plan_windows', 'list_models', 'asset_generation',
];

const pluginModuleCache = new WeakMap<HarnessScreenPlugin, Promise<HarnessScreenModule>>();

function loadPluginModule(plugin: HarnessScreenPlugin): Promise<HarnessScreenModule> {
  const cached = pluginModuleCache.get(plugin);
  if (cached !== undefined) return cached;
  const pending = plugin.load().catch((err: unknown) => {
    pluginModuleCache.delete(plugin);
    throw err;
  });
  pluginModuleCache.set(plugin, pending);
  return pending;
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
  const [commandStore, setCommandStore] = useState<{
    readonly harnessId: string;
    readonly byCommand: Readonly<Record<string, CommandRunState>>;
  }>({ harnessId: descriptor.harness_id, byCommand: {} });

  const activeHarnessRef = useRef<string | null>(descriptor.harness_id);
  useEffect(() => {
    activeHarnessRef.current = descriptor.harness_id;
    return (): void => {
      activeHarnessRef.current = null;
    };
  }, [descriptor.harness_id]);

  useEffect(() => {
    if (plugin === undefined) return undefined;
    let cancelled = false;
    void loadPluginModule(plugin)
      .then((mod) => { if (!cancelled) setLoadedPlugin({ plugin, module: mod, error: null }); })
      .catch((err: unknown) => { if (!cancelled) setLoadedPlugin({ plugin, module: null, error: extractDaemonError(err) }); });
    return (): void => { cancelled = true; };
  }, [plugin]);

  const activeModule =
    plugin === undefined
      ? defaultHarnessScreenModule
      : loadedPlugin?.plugin === plugin ? loadedPlugin.module : null;
  const pluginError = plugin !== undefined && loadedPlugin?.plugin === plugin ? loadedPlugin.error : null;
  const commandStates = commandStore.harnessId === descriptor.harness_id ? commandStore.byCommand : {};

  const handleRunCommand = useCallback(
    async (command: string): Promise<HarnessCommandReport> => {
      const id = descriptor.harness_id;
      const patch = (fn: (prev: CommandRunState | undefined) => CommandRunState): void => {
        setCommandStore((state) => {
          const base = state.harnessId === id ? state.byCommand : {};
          return { harnessId: id, byCommand: { ...base, [command]: fn(base[command]) } };
        });
      };
      patch((prev) => ({ pending: true, report: prev?.report ?? null, error: null }));
      try {
        const report = await runCommand(command);
        if (activeHarnessRef.current === id) patch(() => ({ pending: false, report, error: null }));
        return report;
      } catch (err: unknown) {
        const error = extractDaemonError(err);
        if (activeHarnessRef.current === id) patch((prev) => ({ pending: false, report: prev?.report ?? null, error }));
        throw err;
      }
    },
    [descriptor.harness_id, runCommand],
  );

  const version = detection.version?.trim() ?? '';
  const checked = descriptor.checked_versions?.trim() ?? '';
  const installHint = descriptor.install_hint?.trim() ?? '';
  const ScreenComponent = activeModule?.Screen ?? null;

  return (
    <main data-testid="harness-screen-shell" data-harness-id={descriptor.harness_id} className="prometheon-sidebar-scroll flex-1 overflow-y-auto bg-background text-foreground">
      <PageContainer>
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
                <span data-testid="harness-binary-name" className="font-mono text-foreground">{descriptor.binary_name}</span>
                {detection.installed && version.length > 0 ? (
                  <>
                    <span aria-hidden="true">·</span>
                    <span data-testid="harness-detected-version" className="font-mono tabular-nums">{version}</span>
                  </>
                ) : null}
                {checked.length > 0 ? (
                  <>
                    <span aria-hidden="true">·</span>
                    <span data-testid="harness-checked-versions">
                      {'Checked with '}
                      <span className="font-mono tabular-nums">{checked}</span>
                    </span>
                  </>
                ) : null}
              </span>
              {!detection.installed && installHint.length > 0 ? (
                <span data-testid="harness-install-hint" className="mt-1 block text-xs text-muted-foreground">{installHint}</span>
              ) : null}
            </>
          }
        />

        {pluginError !== null ? (
          <p role="alert" className="text-xs text-status-error">{pluginError}</p>
        ) : ScreenComponent !== null ? (
          <ScreenComponent descriptor={descriptor} detection={detection} runCommand={handleRunCommand} />
        ) : null}

        <section aria-label="Commands" data-testid="harness-section-commands" className="space-y-4">
          <SectionHeading title="Commands" count={descriptor.commands.length > 0 ? descriptor.commands.length : undefined} />
          {descriptor.commands.length === 0 ? (
            <p className="text-[13px] text-muted-foreground">No commands listed for this harness.</p>
          ) : (
            <ul className="space-y-5">
              {descriptor.commands.map((spec) => {
                const isRunnable = spec.args !== undefined && spec.args !== null;
                const entry = commandStates[spec.command];
                const isPending = entry?.pending ?? false;
                const CustomDisplay = activeModule?.commandDisplays[spec.command];
                return (
                  <li key={spec.command} data-testid={`harness-command-${spec.command}`} className="space-y-2.5">
                    <div className="flex flex-wrap items-start justify-between gap-x-6 gap-y-2">
                      <div className="min-w-0 flex-1 space-y-0.5">
                        <div className="flex flex-wrap items-baseline gap-2">
                          <span className="font-mono text-[13px] font-medium text-foreground">{spec.command}</span>
                          <span className="text-[13px] font-medium text-foreground">{spec.label}</span>
                        </div>
                        <p className="max-w-2xl text-xs leading-relaxed text-muted-foreground">{spec.description}</p>
                      </div>
                      {isRunnable ? (
                        <Button
                          variant="secondary"
                          size="sm"
                          disabled={isPending}
                          onClick={(): void => { void handleRunCommand(spec.command).catch((): void => undefined); }}
                          ariaLabel={`Run ${spec.command}`}
                          testId={`harness-command-run-${spec.command}`}
                        >
                          {isPending ? 'Running…' : 'Run'}
                        </Button>
                      ) : (
                        <span data-testid={`harness-command-interactive-${spec.command}`} className="shrink-0 pt-0.5 text-xs text-muted-foreground">
                          Interactive session only
                        </span>
                      )}
                    </div>
                    {entry?.error !== undefined && entry.error !== null ? (
                      <p role="alert" data-testid={`harness-command-error-${spec.command}`} className="text-xs text-status-error">{entry.error}</p>
                    ) : null}
                    {entry?.report !== undefined && entry.report !== null ? (
                      <div data-testid={`harness-command-report-${spec.command}`}>
                        {CustomDisplay !== undefined ? (
                          <CustomDisplay descriptor={descriptor} spec={spec} report={entry.report} />
                        ) : (
                          <DefaultHarnessCommandDisplay descriptor={descriptor} spec={spec} report={entry.report} />
                        )}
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
                  <li key={model.id} data-testid={`harness-model-${model.id}`} className="flex flex-wrap items-baseline justify-between gap-x-6 gap-y-1">
                    <div className="flex min-w-0 flex-wrap items-baseline gap-2">
                      <span className="text-[13px] font-medium text-foreground">{model.label}</span>
                      {model.label !== model.id ? <span className="font-mono text-xs text-muted-foreground">{model.id}</span> : null}
                      {descriptor.default_model === model.id ? (
                        <span data-testid={`harness-model-default-${model.id}`} className="text-xs font-medium text-primary">Default</span>
                      ) : null}
                    </div>
                    <span className="text-xs text-muted-foreground">{effortsText}</span>
                  </li>
                );
              })}
            </ul>
          )}
        </section>

        <section aria-label="Capabilities" data-testid="harness-section-capabilities" className="space-y-3">
          <SectionHeading title="Capabilities" />
          <dl className="grid grid-cols-1 gap-x-10 gap-y-2 sm:grid-cols-2">
            {CAPABILITY_KEYS.map((key) => {
              const available = descriptor.capabilities[key];
              const tone = available ? 'text-foreground' : 'text-muted-foreground';
              return (
                <div key={key} data-testid={`harness-capability-${key}`} className="flex items-center justify-between gap-4">
                  <dt className={`text-[13px] ${tone}`}>{CAPABILITY_LABELS[key]}</dt>
                  <dd className={`inline-flex shrink-0 items-center gap-1.5 text-xs ${tone}`}>
                    <span aria-hidden="true" className={`size-1.5 shrink-0 rounded-full ${available ? 'bg-status-success' : 'bg-status-idle'}`} />
                    <span>{available ? 'available' : 'not available'}</span>
                  </dd>
                </div>
              );
            })}
          </dl>
        </section>
      </PageContainer>
    </main>
  );
}
