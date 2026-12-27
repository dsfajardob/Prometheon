import { Suspense, lazy, useEffect, useState } from 'react';
import type { ComponentType, ReactElement } from 'react';
import { CANONICAL_PORTS } from '@prometheon/contracts';
import type {
  FlowValue, InvocationRecord, LogLineEntry, NodeExecutionSnapshot, OutputCheckResult, OutputKind,
  OutputRendererPlugin, OutputRendererProps, PluginRegistry, RunId, RunStatus, TrialRunView,
} from '@prometheon/contracts';
import { DrawerShell, ErrorBanner, RunStatusBadge, Skeleton, Tabs, TabsContent, TabsList, TabsTrigger, TokenChip, getLocale, translate, useI18n } from '@prometheon/ui';
import { CustomMetricsSection } from './CustomMetricsSection';
import type { PluginTraceEntry } from './CustomMetricsSection';
import { STARTER_OUTPUT_RENDERER_PLUGINS, defaultOutputRendererPlugin } from './outputs';

const LazyXtermLogViewer = lazy(() => import('./XtermLogViewer').then((m) => ({ default: m.XtermLogViewer })));

export interface TrialRunPanelProps {
  readonly runId: RunId;
  readonly initialStatus?: RunStatus | undefined;
  readonly agentName?: string | undefined;
  readonly outputKind?: OutputKind | undefined;
  readonly trial: TrialRunView | null;
  readonly logs: readonly LogLineEntry[];
  readonly errorMessage?: string | null | undefined;
  readonly apiBaseUrl: string;
  readonly registry?: PluginRegistry | undefined;
  readonly invocation?: InvocationRecord | null | undefined;
  readonly pluginTraceEntries?: readonly PluginTraceEntry[] | undefined;
  readonly onClose: () => void;
}

function extractTrialOutputValue(kind: OutputKind, outputs?: Readonly<Record<string, FlowValue>>): FlowValue | null {
  if (outputs === undefined) return null;
  const textVal = outputs[CANONICAL_PORTS.HARNESS_OUT_TEXT];
  const hasText = textVal !== undefined && textVal !== 'Skip' && 'Text' in textVal && textVal.Text.trim().length > 0;
  const resultVal = outputs[CANONICAL_PORTS.HARNESS_OUT_RESULT];
  const assetVal = outputs[CANONICAL_PORTS.HARNESS_OUT_ASSET];
  const wsVal = outputs[CANONICAL_PORTS.HARNESS_OUT_WORKSPACE];
  if (kind === 'Asset' && assetVal !== undefined && assetVal !== 'Skip') return assetVal;
  if ((kind === 'Data' || kind === 'Cards' || kind === 'Verdict') && resultVal !== undefined && resultVal !== 'Skip') return resultVal;
  if (hasText) return textVal;
  if (assetVal !== undefined && assetVal !== 'Skip') return assetVal;
  if (resultVal !== undefined && resultVal !== 'Skip') return resultVal;
  if (kind === 'Code' && wsVal !== undefined && wsVal !== 'Skip') return wsVal;
  for (const [portId, val] of Object.entries(outputs)) {
    if (portId !== CANONICAL_PORTS.HARNESS_OUT_WORKSPACE && val !== 'Skip') return val;
  }
  return null;
}

function formatDuration(started?: number, finished?: number | null, status?: RunStatus): string {
  if (started === undefined || finished == null) return status === 'Queued' || status === 'Running' ? translate(getLocale(), 'trialPanel.inProgress') : '—';
  const ms = Math.max(0, finished - started);
  if (ms < 1000) return `${String(Math.round(ms))}ms`;
  if (ms < 60_000) return `${(ms / 1000).toFixed(1)}s`;
  return `${String(Math.floor(ms / 60_000))}m ${String(Math.round((ms % 60_000) / 1000))}s`;
}

function renderContractStatus(check: OutputCheckResult | null, status: RunStatus): ReactElement {
  const locale = getLocale();
  if (check === null) {
    return <p data-testid="trial-contract-status" className="text-xs text-muted-foreground">{translate(locale, status === 'Queued' || status === 'Running' ? 'trialPanel.contractWaiting' : 'trialPanel.contractUnchecked')}</p>;
  }
  if (!check.findings.some((f) => f.severity === 'error')) {
    const warnings = check.findings.map((f) => f.message).join(' · ');
    return <p data-testid="trial-contract-status" className="text-xs font-medium text-status-success">{warnings.length > 0 ? translate(locale, 'trialPanel.contractMetWith', { warnings }) : translate(locale, 'trialPanel.contractMet')}</p>;
  }
  const msgs = check.findings.map((f) => (f.path ? `${f.message} (${f.path})` : f.message)).join(' · ');
  return <p data-testid="trial-contract-status" className="text-xs font-medium text-status-error">{translate(locale, 'trialPanel.contractNotMet', { messages: msgs })}</p>;
}

export function TrialRunPanel(props: TrialRunPanelProps): ReactElement {
  const { runId, initialStatus = 'Queued', agentName, outputKind = 'Any', trial, logs, errorMessage, apiBaseUrl, registry, invocation, pluginTraceEntries, onClose } = props;
  const { t } = useI18n();
  const [activeTab, setActiveTab] = useState<'output' | 'logs'>('output');
  const status: RunStatus = trial?.run.summary.status ?? initialStatus;
  const agentNode: NodeExecutionSnapshot | undefined =
    trial?.run.nodes.find((n) => n.node_id === 'trial_agent') ?? trial?.run.nodes.find((n) => n.node_id !== 'start' && n.node_id !== 'end');
  const tokens = trial?.run.summary.total_tokens ?? agentNode?.token_usage ?? { input_tokens: 0, output_tokens: 0 };
  const plugin: OutputRendererPlugin =
    registry?.getOutputRenderer(outputKind) ?? STARTER_OUTPUT_RENDERER_PLUGINS.find((p) => p.kind === outputKind) ?? defaultOutputRendererPlugin;
  const [loaded, setLoaded] = useState<{ readonly plugin: OutputRendererPlugin; readonly Component: ComponentType<OutputRendererProps> } | null>(null);

  useEffect(() => {
    let cancelled = false;
    void plugin.loadComponent().then((mod) => { if (!cancelled) setLoaded({ plugin, Component: mod.default }); });
    return (): void => { cancelled = true; };
  }, [plugin]);

  const ActiveRenderer = loaded !== null && loaded.plugin === plugin ? loaded.Component : null;
  const errors = [errorMessage?.trim(), agentNode?.error?.trim()].filter((m): m is string => Boolean(m));
  const title = agentName !== undefined && agentName.trim().length > 0 ? t('trialPanel.title', { name: agentName.trim() }) : t('trialPanel.untitled');

  return (
    <DrawerShell title={title} subtitle={runId} onClose={onClose} headerActions={<RunStatusBadge status={status} testId="trial-run-status-badge" />} testId="trial-run-drawer">
      <div className="flex flex-col gap-3">
        <div className="flex flex-wrap items-center justify-between gap-2 rounded-md bg-muted/50 px-3 py-2 text-xs">
          <TokenChip inputTokens={tokens.input_tokens} outputTokens={tokens.output_tokens} testId="trial-token-chip" />
          <span data-testid="trial-duration" className="tabular-nums text-muted-foreground">{formatDuration(trial?.run.summary.started_at_ms, trial?.run.summary.finished_at_ms, status)}</span>
        </div>
        {renderContractStatus(trial?.output_check ?? null, status)}
        {errors.length > 0 ? <ErrorBanner title={t('trialPanel.error')} messages={errors} testId="trial-error-banner" /> : null}
        <Tabs value={activeTab} onValueChange={(next): void => { setActiveTab(next === 'logs' ? 'logs' : 'output'); }} testId="trial-tabs">
          <TabsList ariaLabel={t('trialPanel.sections')} className="w-full">
            <TabsTrigger value="output" testId="trial-tab-output" className="flex-1">{t('outputEditor.title')}</TabsTrigger>
            <TabsTrigger value="logs" testId="trial-tab-logs" className="flex-1">{t('trialPanel.rawLog')}</TabsTrigger>
          </TabsList>
          <TabsContent value="output" testId="trial-panel-output">
            <div className="flex flex-col gap-3 pt-1">
              {ActiveRenderer !== null ? <ActiveRenderer kind={outputKind} name="output" value={extractTrialOutputValue(outputKind, agentNode?.outputs)} check={null} apiBaseUrl={apiBaseUrl} /> : <Skeleton className="h-16 w-full" />}
              <CustomMetricsSection
                invocation={invocation}
                partialTotals={tokens.input_tokens > 0 || tokens.output_tokens > 0 ? { inputTokens: tokens.input_tokens, outputTokens: tokens.output_tokens } : undefined}
                pluginTraceEntries={pluginTraceEntries}
                onViewStderrLogs={(): void => { setActiveTab('logs'); }}
              />
            </div>
          </TabsContent>
          <TabsContent value="logs" testId="trial-panel-logs">
            <div className="pt-1">
              <Suspense fallback={<Skeleton className="h-64 w-full" />}><LazyXtermLogViewer nodeId={agentNode?.node_id ?? 'trial_agent'} logs={logs} testId="trial-xterm-logs" /></Suspense>
            </div>
          </TabsContent>
        </Tabs>
      </div>
    </DrawerShell>
  );
}

export default TrialRunPanel;
