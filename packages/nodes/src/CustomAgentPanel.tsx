import { useCallback, useEffect, useState } from 'react';
import type { ReactElement } from 'react';
import type {
  AgentId,
  AgentProfile,
  CustomAgentCodeResponse,
  EnableCustomAgentRequest,
  PrepareCustomAgentResponse,
} from '@prometheon/contracts';
import { Alert, AlertDescription, AlertTitle, Badge, Button, ErrorBanner, NativeSelect } from '@prometheon/ui';
import type { NativeSelectOption } from '@prometheon/ui';
import { Download, Play, RefreshCw, ShieldAlert } from 'lucide-react';

const FRAMEWORK_OPTIONS: readonly NativeSelectOption[] = [
  { value: 'Python', label: 'Python' },
  { value: 'ADK', label: 'ADK' },
  { value: 'CrewAI', label: 'CrewAI' },
  { value: 'LangGraph', label: 'LangGraph' },
];

export interface CustomAgentPanelProps {
  readonly agent: AgentProfile;
  readonly framework: string;
  readonly disabled?: boolean | undefined;
  readonly helperDownloadUrl?: string | undefined;
  readonly onFrameworkChange?: ((framework: string) => void) | undefined;
  readonly onLoadCode?: ((agentId: AgentId) => Promise<CustomAgentCodeResponse>) | undefined;
  readonly onEnable?: ((agentId: AgentId, req: EnableCustomAgentRequest) => Promise<AgentProfile>) | undefined;
  /** Answers null when the host answered the refusal itself (a dialog): the panel shows nothing. */
  readonly onPrepare?: ((agentId: AgentId) => Promise<PrepareCustomAgentResponse | null>) | undefined;
  readonly onAgentUpdated?: ((agent: AgentProfile) => void) | undefined;
}

const errorMsg = (err: unknown, fallback: string): string =>
  err instanceof Error && err.message.trim().length > 0 ? err.message : fallback;

export function CustomAgentPanel(props: CustomAgentPanelProps): ReactElement {
  const { agent, framework, disabled = false, helperDownloadUrl, onFrameworkChange, onLoadCode, onEnable, onPrepare, onAgentUpdated } = props;
  const runtime = agent.runtime;
  const [lastAgentId, setLastAgentId] = useState<AgentId>(agent.id);
  const [codeResponse, setCodeResponse] = useState<CustomAgentCodeResponse | null>(null);
  const [loadingCode, setLoadingCode] = useState<boolean>(onLoadCode !== undefined);
  const [codeError, setCodeError] = useState<string | null>(null);
  const [ackChecked, setAckChecked] = useState<boolean>(false);
  const [enabling, setEnabling] = useState<boolean>(false);
  const [enableError, setEnableError] = useState<string | null>(null);
  const [preparing, setPreparing] = useState<boolean>(false);
  const [prepareResult, setPrepareResult] = useState<PrepareCustomAgentResponse | null>(null);
  const [prepareError, setPrepareError] = useState<string | null>(null);

  if (lastAgentId !== agent.id) {
    setLastAgentId(agent.id);
    setCodeResponse(null);
    setLoadingCode(onLoadCode !== undefined);
    setCodeError(null);
    setAckChecked(false);
    setEnableError(null);
    setPrepareResult(null);
    setPrepareError(null);
  }

  const loadCode = useCallback(async (): Promise<void> => {
    if (onLoadCode === undefined) return;
    setLoadingCode(true);
    setCodeError(null);
    try { setCodeResponse(await onLoadCode(agent.id)); setAckChecked(false); }
    catch (err: unknown) { setCodeResponse(null); setCodeError(errorMsg(err, 'Failed to load custom agent source code.')); }
    finally { setLoadingCode(false); }
  }, [agent.id, onLoadCode]);

  useEffect((): (() => void) | undefined => {
    if (onLoadCode === undefined) return undefined;
    let cancelled = false;
    void onLoadCode(agent.id).then(
      (res) => { if (!cancelled) { setCodeResponse(res); setCodeError(null); setAckChecked(false); setLoadingCode(false); } },
      (err: unknown) => { if (!cancelled) { setCodeResponse(null); setCodeError(errorMsg(err, 'Failed to load custom agent source code.')); setLoadingCode(false); } },
    );
    return (): void => { cancelled = true; };
  }, [agent.id, onLoadCode]);

  if (runtime.runtime_kind !== 'custom_program') return <div data-testid="custom-agent-panel" />;

  async function handleEnableClick(): Promise<void> {
    if (onEnable === undefined || codeResponse === null || !ackChecked || enabling) return;
    setEnabling(true);
    setEnableError(null);
    try {
      const updated = await onEnable(agent.id, { approved_hash: codeResponse.current_hash, enabled: true });
      setCodeResponse((prev) => (prev !== null ? { ...prev, approved_hash: codeResponse.current_hash, hash_matches: true } : null));
      setAckChecked(false);
      onAgentUpdated?.(updated);
    } catch (err: unknown) { setEnableError(errorMsg(err, 'Failed to enable custom agent.')); }
    finally { setEnabling(false); }
  }

  async function handlePrepareClick(): Promise<void> {
    if (onPrepare === undefined || preparing) return;
    setPreparing(true);
    setPrepareError(null);
    try { setPrepareResult(await onPrepare(agent.id)); }
    catch (err: unknown) { setPrepareResult(null); setPrepareError(errorMsg(err, 'Failed to prepare Python environment.')); }
    finally { setPreparing(false); }
  }

  const displayFramework = framework.trim().length > 0 ? framework.trim() : 'Python';
  const envEntries: readonly (readonly [string, boolean | null])[] =
    codeResponse?.env_present !== undefined
      ? Object.entries(codeResponse.env_present)
      : (runtime.declared_env_names ?? []).map((n) => [n, null]);
  const inputs = runtime.declared_inputs ?? [];
  const outputs = runtime.declared_outputs ?? [];
  const timeoutSecs = runtime.declared_timeout_secs ?? agent.budgets.timeout_secs;
  const approvedHash = codeResponse?.approved_hash ?? runtime.approved_hash ?? null;
  const isApproved = runtime.enabled && approvedHash !== null && (codeResponse === null || codeResponse.hash_matches);

  return (
    <section data-testid="custom-agent-panel" className="space-y-4 rounded-lg border border-border bg-card p-4">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex items-center gap-2">
          <h2 className="text-sm font-semibold tracking-tight text-foreground">Python Custom Agent</h2>
          <Badge tone="accent" testId="custom-agent-framework-badge">{displayFramework}</Badge>
          <Badge tone={isApproved ? 'success' : 'warning'} testId="custom-agent-status-badge">{isApproved ? 'Approved' : 'Review required'}</Badge>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          {helperDownloadUrl !== undefined ? (
            <a href={helperDownloadUrl} download="factory_agent.py" data-testid="custom-agent-download-helper-link" className="inline-flex h-8 items-center gap-1.5 rounded-md border border-border bg-secondary px-2.5 text-xs font-medium text-secondary-foreground transition-colors hover:bg-accent hover:text-accent-foreground">
              <Download className="h-3.5 w-3.5" aria-hidden="true" />
              <span>Download factory_agent.py</span>
            </a>
          ) : null}
          {onLoadCode !== undefined ? (
            <Button type="button" variant="secondary" size="sm" disabled={loadingCode || disabled} testId="custom-agent-reload-code-btn" onClick={(): void => { void loadCode(); }}>
              <RefreshCw className="h-3.5 w-3.5" aria-hidden="true" />
              <span>{loadingCode ? 'Loading...' : 'Reload'}</span>
            </Button>
          ) : null}
        </div>
      </div>

      <Alert className="border-status-warning/35 bg-status-warning/10 text-foreground">
        <ShieldAlert className="h-4 w-4 text-status-warning" aria-hidden="true" />
        <AlertTitle>Host Execution Notice</AlertTitle>
        <AlertDescription>Runs directly as your OS user via uv with inherited host environment variables. Zero credentials are stored in Prometheon.</AlertDescription>
      </Alert>

      {codeResponse !== null && !codeResponse.hash_matches ? (
        <ErrorBanner title="File modified on disk" messages={['File hash changed since last approval. Review source and re-approve before running.']} testId="custom-agent-hash-mismatch-banner" />
      ) : null}
      {codeError !== null ? <ErrorBanner title="Could not load Python source" messages={[codeError]} testId="custom-agent-code-error" /> : null}

      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
        <div className="space-y-1 rounded-md border border-border bg-muted/40 p-2.5 text-xs">
          <div className="text-[11px] font-medium text-muted-foreground">Source File</div>
          <div className="truncate font-mono text-foreground" title={codeResponse?.source_path ?? runtime.source_path}>{codeResponse?.source_path ?? runtime.source_path}</div>
          <div className="flex flex-wrap items-center gap-2 pt-1 text-[11px] text-muted-foreground">
            <span>BLAKE3:</span>
            <code data-testid="custom-agent-current-hash" className="font-mono text-foreground tabular-nums">{codeResponse?.current_hash ?? approvedHash ?? 'Unavailable'}</code>
          </div>
        </div>
        <NativeSelect id="custom-agent-framework-select" testId="custom-agent-framework-select" label="Framework badge (display only)" disabled={disabled} value={displayFramework} options={FRAMEWORK_OPTIONS} onChange={(v): void => { onFrameworkChange?.(v); }} />
      </div>

      <div className="space-y-1.5">
        <div className="text-xs font-medium text-foreground">Source Code (read-only)</div>
        {loadingCode && codeResponse === null ? (
          <div className="rounded-md border border-border bg-muted/40 p-3 text-xs text-muted-foreground">Loading source code...</div>
        ) : (
          <pre data-testid="custom-agent-source-code" className="max-h-64 overflow-auto rounded-md border border-border bg-muted/40 p-3 font-mono text-xs leading-relaxed text-foreground">
            {codeResponse?.source_code ?? '# Source code unavailable offline.'}
          </pre>
        )}
      </div>

      <div className="space-y-2 rounded-md border border-border bg-muted/30 p-3 text-xs">
        <div className="flex flex-wrap items-center justify-between gap-2">
          <span className="font-medium text-foreground">AGENT Contract</span>
          <div className="flex flex-wrap items-center gap-3 text-muted-foreground tabular-nums">
            <span>{`Timeout: ${String(timeoutSecs)}s`}</span>
            {runtime.model_hint ? <span className="font-mono">{`Model hint: ${runtime.model_hint}`}</span> : null}
          </div>
        </div>
        <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
          <div>
            <div className="mb-1 text-[11px] font-medium text-muted-foreground">{`Declared Inputs (${String(inputs.length)})`}</div>
            {inputs.length > 0 ? (
              <ul className="space-y-0.5">{inputs.map((i) => <li key={i.name} className="font-mono text-[11px] text-foreground">{`${i.name}: ${i.field_type}${i.required ? ' (required)' : ''}`}</li>)}</ul>
            ) : <span className="text-[11px] text-muted-foreground">None declared</span>}
          </div>
          <div>
            <div className="mb-1 text-[11px] font-medium text-muted-foreground">{`Declared Outputs (${String(outputs.length)})`}</div>
            {outputs.length > 0 ? (
              <ul className="space-y-0.5">{outputs.map((o) => <li key={o.name} className="font-mono text-[11px] text-foreground">{`${o.name}: ${o.field_type}`}</li>)}</ul>
            ) : <span className="text-[11px] text-muted-foreground">None declared</span>}
          </div>
        </div>
      </div>

      <div className="space-y-1.5">
        <div className="text-xs font-medium text-foreground">Declared Environment Variables (presence only)</div>
        {envEntries.length > 0 ? (
          <div data-testid="custom-agent-env-list" className="flex flex-wrap gap-2">
            {envEntries.map(([name, present]) => (
              <Badge key={name} tone={present === true ? 'success' : present === false ? 'warning' : 'neutral'} testId={`custom-agent-env-${name}`}>
                <span className="font-mono">{name}</span>
                <span>{present === true ? 'Present in host env' : present === false ? 'Not set in host env' : 'Declared'}</span>
              </Badge>
            ))}
          </div>
        ) : <p className="text-xs text-muted-foreground">No environment variables declared.</p>}
      </div>

      {enableError !== null ? <ErrorBanner title="Could not update approval" messages={[enableError]} testId="custom-agent-enable-error" /> : null}

      <div className="flex flex-wrap items-center justify-between gap-3 border-t border-border pt-3">
        <label htmlFor="custom-agent-enable-checkbox" className="flex cursor-pointer items-center gap-2 text-xs text-foreground">
          <input id="custom-agent-enable-checkbox" data-testid="custom-agent-enable-checkbox" type="checkbox" disabled={disabled || enabling || codeResponse === null} checked={ackChecked} onChange={(e): void => { setAckChecked(e.currentTarget.checked); }} className="h-3.5 w-3.5 accent-primary" />
          <span>I have read this code, enable</span>
        </label>
        <div className="flex flex-wrap items-center gap-2">
          {onEnable !== undefined ? (
            <Button type="button" variant="primary" size="sm" disabled={disabled || enabling || !ackChecked || codeResponse === null} testId="custom-agent-enable-btn" onClick={(): void => { void handleEnableClick(); }}>
              <span>{enabling ? 'Approving...' : 'Approve & Enable'}</span>
            </Button>
          ) : null}
          {onPrepare !== undefined ? (
            <Button type="button" variant="secondary" size="sm" disabled={disabled || preparing} testId="custom-agent-prepare-btn" onClick={(): void => { void handlePrepareClick(); }}>
              <Play className="h-3.5 w-3.5" aria-hidden="true" />
              <span>{preparing ? 'Preparing...' : 'Prepare (uv)'}</span>
            </Button>
          ) : null}
        </div>
      </div>

      {prepareError !== null ? <ErrorBanner title="Prepare failed" messages={[prepareError]} testId="custom-agent-prepare-error" /> : null}
      {prepareResult !== null ? (
        <div data-testid="custom-agent-prepare-output" className="space-y-2 rounded-md border border-border bg-muted/40 p-3 text-xs">
          <div className="flex flex-wrap items-center justify-between gap-2 tabular-nums">
            <span className="font-medium text-foreground">{prepareResult.uv_version}</span>
            <div className="flex items-center gap-2">
              <Badge tone={prepareResult.exit_code === 0 ? 'success' : 'danger'} className="tabular-nums">{`exit ${String(prepareResult.exit_code)}`}</Badge>
              <span className="text-muted-foreground">{`${String(prepareResult.duration_ms)} ms`}</span>
            </div>
          </div>
          {prepareResult.stdout.trim().length > 0 ? <pre className="max-h-36 overflow-auto rounded-sm bg-card p-2 font-mono text-[11px] text-foreground">{prepareResult.stdout}</pre> : null}
          {prepareResult.stderr.trim().length > 0 ? <pre className="max-h-36 overflow-auto rounded-sm bg-status-error/10 p-2 font-mono text-[11px] text-status-error">{prepareResult.stderr}</pre> : null}
        </div>
      ) : null}
    </section>
  );
}
