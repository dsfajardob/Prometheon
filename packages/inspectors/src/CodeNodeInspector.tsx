import { useEffect, useMemo, useRef, useState } from 'react';
import type { ReactElement } from 'react';
import { CODE_TIMEOUT_MAX_SECS, clearPluginSwitch, getPluginSwitchValue, setPluginSwitch } from '@prometheon/contracts';
import type {
  AgentOverride, CodeNodeTestRunRequest, CodeNodeTestRunResponse, DataFieldDef, FlowGraph,
  FlowId, FlowNodeUiMeta, FlowValue, InspectorPanelProps, NodeRuntimeState, OutputKind, PluginId, PortId, Value,
} from '@prometheon/contracts';
import {
  Badge, Button, DataFieldsEditor, DrawerShell, ErrorBanner, FIELD_CLASS, Icon, Panel, cn, codeLatencyText, codeProgramFile, codeRunnerLabel,
  effectiveCodeRunner, getLocale, part, translate, useI18n, useLiveClock,
} from '@prometheon/ui';
import { CodeArgsField, CodeProgramSection } from './CodeProgramSection';
import type { CodeKindPayload } from './CodeProgramSection';
import { CodeRunOutput, codeRunLines } from './CodeRunOutput';
import { getHighlightTokenClassName, tokenizeCode } from './codeHighlight';
import { dataFieldErrors } from './dataFieldWords';

export interface CodeNodeInspectorProps extends InspectorPanelProps {
  readonly flowId?: FlowId | undefined;
  readonly onTestRunCodeNode?: ((req: CodeNodeTestRunRequest) => Promise<CodeNodeTestRunResponse>) | undefined;
  readonly onMarkCodeNodeReviewed?: (() => Promise<void> | void) | undefined;
  readonly workspaceRoot?: string | undefined;
}

type CodeNodeTestRunErrorCode = 'missing_context' | 'http_error' | 'invalid_payload';

class CodeNodeTestRunError extends Error {
  readonly code: CodeNodeTestRunErrorCode;
  readonly status: number | null;

  constructor(code: CodeNodeTestRunErrorCode, message: string, status: number | null = null) {
    super(message);
    this.name = 'CodeNodeTestRunError';
    this.code = code;
    this.status = status;
  }
}

function isAbortError(err: unknown): boolean {
  return err instanceof Error && err.name === 'AbortError';
}

async function readHttpErrorDetail(res: Response, fallback: string): Promise<string> {
  try {
    const raw = (await res.text()).trim();
    if (raw.length === 0) return fallback;
    try {
      const parsed: unknown = JSON.parse(raw);
      if (isRecord(parsed)) {
        if (typeof parsed['detail'] === 'string' && parsed['detail'].trim().length > 0) return parsed['detail'];
        if (typeof parsed['message'] === 'string' && parsed['message'].trim().length > 0) return parsed['message'];
      }
    } catch {
      return raw;
    }
    return raw;
  } catch {
    return fallback;
  }
}

const CODE_OUTPUT_KINDS: readonly OutputKind[] = ['Verdict', 'Text', 'Cards', 'Code', 'Data', 'Asset', 'Any'];
const POSIX_ENV_NAME_RE: RegExp = /^[A-Za-z_][A-Za-z0-9_]*$/;
const DEFAULT_SAMPLE_STDIN: string = '{\n  "prompt": "sample input"\n}';

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function toJsonValue(raw: unknown): Value {
  if (raw === null || typeof raw === 'boolean' || typeof raw === 'number' || typeof raw === 'string') return raw;
  if (Array.isArray(raw)) return raw.map(toJsonValue);
  if (!isRecord(raw)) return null;
  const out: Record<string, Value> = {};
  for (const [k, v] of Object.entries(raw)) { if (v !== undefined) out[k] = toJsonValue(v); }
  return out;
}

function toFlowValue(val: Value): FlowValue {
  if (val === 'Skip') return 'Skip';
  if (isRecord(val) && 'Text' in val && typeof val['Text'] === 'string') return { Text: val['Text'] };
  if (isRecord(val) && 'Json' in val && val['Json'] !== undefined) return { Json: val['Json'] };
  return { Json: val };
}

function parseSampleStdin(raw: string):
  | { readonly ok: true; readonly inputs: Record<PortId, FlowValue>; readonly formatted: string }
  | { readonly ok: false; readonly error: string } {
  const trimmed = raw.trim();
  if (trimmed.length === 0) return { ok: true, inputs: {}, formatted: '{}' };
  let parsed: unknown;
  try { parsed = JSON.parse(trimmed); } catch (err) {
    return { ok: false, error: err instanceof Error ? err.message : translate(getLocale(), 'codeInspector.invalidStdin') };
  }
  const jsonVal = toJsonValue(parsed);
  if (!isRecord(jsonVal)) return { ok: true, inputs: { prompt: { Json: jsonVal } }, formatted: JSON.stringify(jsonVal, null, 2) };
  const inputs: Record<PortId, FlowValue> = {};
  for (const [k, v] of Object.entries(jsonVal)) inputs[k] = toFlowValue(v);
  return { ok: true, inputs, formatted: JSON.stringify(jsonVal, null, 2) };
}

function resolveWorkspaceRoot(explicit: string | undefined, projectRoot: string | undefined, graph: FlowGraph | undefined): string {
  if (explicit !== undefined && explicit.trim().length > 0) return explicit.trim();
  // A test run of a project file needs the real project folder.
  if (projectRoot !== undefined && projectRoot.trim().length > 0) return projectRoot.trim();
  for (const entry of graph?.nodes ?? []) {
    if ('Input' in entry.kind && entry.kind.Input.value !== 'Skip' && 'Workspace' in entry.kind.Input.value) {
      return entry.kind.Input.value.Workspace.repo_root;
    }
  }
  return '.';
}

function parseApiTestRunResponse(raw: unknown): CodeNodeTestRunResponse {
  if (!isRecord(raw)) throw new CodeNodeTestRunError('invalid_payload', 'Invalid test-run response payload.');
  return {
    ok: raw['ok'] === true,
    exit_code: typeof raw['exit_code'] === 'number' ? raw['exit_code'] : null,
    timed_out: raw['timed_out'] === true,
    duration_ms: typeof raw['duration_ms'] === 'number' ? raw['duration_ms'] : 0,
    parsed_output: raw['parsed_output'] !== undefined && raw['parsed_output'] !== null ? toFlowValue(toJsonValue(raw['parsed_output'])) : null,
    brief: typeof raw['brief'] === 'string' ? raw['brief'] : null,
    stdout: typeof raw['stdout'] === 'string' ? raw['stdout'] : '',
    stderr: typeof raw['stderr'] === 'string' ? raw['stderr'] : '',
    error: typeof raw['error'] === 'string' ? raw['error'] : null,
  };
}

/** The node's time line; only this leaf ticks with the live clock while a round runs. */
function CodeInspectorLatency(props: {
  readonly runtime: NodeRuntimeState | undefined;
  readonly maxRounds: number | null;
  readonly timeoutSecs: number;
  readonly testId: string;
  readonly className: string;
}): ReactElement {
  const { runtime, maxRounds, timeoutSecs, testId, className } = props;
  const { locale } = useI18n();
  const nowMs = useLiveClock(runtime?.status === 'Running');
  const text = codeLatencyText({
    status: runtime?.status ?? null,
    startedAtMs: runtime?.startedAtMs ?? null,
    nowMs,
    round: Math.max(1, runtime?.iteration ?? 1),
    maxRounds,
    lastMs: runtime?.lastMs ?? null,
    timeoutSecs,
  }, { locale });
  return <span data-testid={testId} className={className}>{text}</span>;
}

export function CodeNodeInspector(props: CodeNodeInspectorProps): ReactElement {
  const {
    node, runtime, logs, apiBaseUrl, onClose, onUpdateNode, graph, flowId, onTestRunCodeNode,
    onMarkCodeNodeReviewed, workspaceRoot, pluginSwitches = [], projectRoot, browseFiles, loopMaxRounds,
  } = props;
  const { t, locale } = useI18n();
  const [envDraft, setEnvDraft] = useState<string>('');
  const [envError, setEnvError] = useState<string | null>(null);
  const [stdinDraft, setStdinDraft] = useState<string>(DEFAULT_SAMPLE_STDIN);
  const [stdinError, setStdinError] = useState<string | null>(null);
  const [isApproving, setIsApproving] = useState<boolean>(false);
  const [isRunning, setIsRunning] = useState<boolean>(false);
  const [runError, setRunError] = useState<string | null>(null);
  const [lastRun, setLastRun] = useState<{ readonly stdinJson: string; readonly response: CodeNodeTestRunResponse } | null>(null);
  const runAbortRef = useRef<{ readonly nodeId: string; readonly controller: AbortController } | null>(null);

  useEffect(() => {
    const activeNodeId = node.id;
    return (): void => {
      if (runAbortRef.current?.nodeId === activeNodeId) {
        runAbortRef.current.controller.abort();
        runAbortRef.current = null;
      }
    };
  }, [node.id]);

  const resolvedFlowId = (flowId ?? graph?.id ?? '').trim();

  const code: CodeKindPayload | null = 'Code' in node.kind ? node.kind.Code : null;
  const highlightedLines = useMemo(() => (code !== null ? tokenizeCode(code.script, code.language) : []), [code]);
  // The stream sends pieces: one line may come in several and one piece may hold several lines.
  const printed = useMemo(() => codeRunLines(logs), [logs]);
  const dataFieldsOfCode = code?.data_fields;
  const declaredFields = useMemo(() => (dataFieldsOfCode ?? []).map((field) => field.name), [dataFieldsOfCode]);

  if (code === null) {
    return (
      <DrawerShell title={node.label || t('inspector.kind.Code')} subtitle={node.id} onClose={onClose} testId="code-node-inspector">
        <p className="text-xs text-status-error">{t('codeInspector.mismatch')}</p>
      </DrawerShell>
    );
  }

  const isUnreviewed = code.reviewed === false;
  const envNames = code.env_names ?? [];
  const timeoutSecs = code.timeout_secs ?? 300;
  const timeoutHigh = timeoutSecs > CODE_TIMEOUT_MAX_SECS;
  const latencyFacts = { runtime, maxRounds: loopMaxRounds ?? null, timeoutSecs: timeoutHigh ? CODE_TIMEOUT_MAX_SECS : timeoutSecs };
  const programFile = codeProgramFile(code.program);
  const runnerName = codeRunnerLabel(effectiveCodeRunner(code.program?.runner, code.language), locale);
  const runResult = runtime?.outputs['result'];
  const lastResult: Value | null = runResult !== undefined && runResult !== 'Skip' && 'Json' in runResult && runResult.Json !== undefined ? runResult.Json : null;
  // A node that has not started yet has no last run to show (its time line sits under Output).
  const hasLastRun = printed.length > 0 || lastResult !== null || (runtime?.error ?? null) !== null || (runtime !== undefined && runtime.status !== 'Pending');
  const writesCode = code.writes_code ?? false;
  const overridePatch = node.ui_meta?.override_patch ?? null;
  const dataFields: readonly DataFieldDef[] = code.data_fields ?? [];
  const liveDataErrors: Record<string, string> =
    code.output_kind === 'Data' && dataFields.length > 0 ? dataFieldErrors(dataFields) : {};
  const updateCode = (patch: Partial<CodeKindPayload>): void => {
    const nextCode: CodeKindPayload = { ...code, ...patch };
    if (nextCode.data_fields === null || nextCode.data_fields === undefined) delete nextCode.data_fields;
    onUpdateNode?.({ ...node, kind: { Code: nextCode } });
  };
  const updateSwitchOverride = (pluginId: PluginId, switchId: string, value: boolean | null): void => {
    const nextPatch: AgentOverride = { ...(node.ui_meta?.override_patch ?? {}) };
    const nextPlugins = value === null
      ? clearPluginSwitch(nextPatch.plugins, pluginId, switchId)
      : setPluginSwitch(nextPatch.plugins, pluginId, switchId, value);
    if (nextPlugins === undefined) delete nextPatch.plugins;
    else nextPatch.plugins = nextPlugins;
    const hasKeys = Object.values(nextPatch).some((v) => v !== undefined && v !== null);
    const nextUiMeta: FlowNodeUiMeta = { ...(node.ui_meta ?? {}), override_patch: hasKeys ? nextPatch : null };
    onUpdateNode?.({ ...node, ui_meta: nextUiMeta });
  };

  const handleApproveReview = async (): Promise<void> => {
    setIsApproving(true);
    try { await onMarkCodeNodeReviewed?.(); updateCode({ reviewed: true }); } finally { setIsApproving(false); }
  };

  const handleAddEnvName = (): void => {
    const trimmed = envDraft.trim();
    if (trimmed.length === 0) { setEnvError(t('codeInspector.env.empty')); return; }
    if (trimmed.includes('=')) { setEnvError(t('codeInspector.env.equals')); return; }
    if (!POSIX_ENV_NAME_RE.test(trimmed)) { setEnvError(t('codeInspector.env.posix')); return; }
    if (envNames.includes(trimmed)) { setEnvError(t('codeInspector.env.duplicate', { name: trimmed })); return; }
    setEnvError(null); setEnvDraft(''); updateCode({ env_names: [...envNames, trimmed] });
  };

  const handleTestRun = async (): Promise<void> => {
    const parsedStdin = parseSampleStdin(stdinDraft);
    if (!parsedStdin.ok) { setStdinError(parsedStdin.error); return; }
    runAbortRef.current?.controller.abort();
    const controller = new AbortController();
    const requestToken = { nodeId: node.id, controller };
    runAbortRef.current = requestToken;
    setStdinError(null); setRunError(null); setIsRunning(true);
    try {
      const req: CodeNodeTestRunRequest = {
        workspace_root: resolveWorkspaceRoot(workspaceRoot, projectRoot, graph), language: code.language, script: code.script,
        output_kind: code.output_kind, writes_code: writesCode, timeout_secs: timeoutSecs, env_names: [...envNames], inputs: parsedStdin.inputs,
        ...(code.program != null ? { program: code.program } : {}),
      };
      let response: CodeNodeTestRunResponse;
      if (onTestRunCodeNode !== undefined) {
        response = await onTestRunCodeNode(req);
      } else {
        const base = apiBaseUrl.replace(/\/+$/, '');
        if (base.length === 0 || resolvedFlowId.length === 0) {
          throw new CodeNodeTestRunError('missing_context', t('codeInspector.noHandler'));
        }
        const url = `${base}/api/flows/${encodeURIComponent(resolvedFlowId)}/nodes/${encodeURIComponent(node.id)}/test-run`;
        const res = await fetch(url, {
          method: 'POST',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify(req),
          signal: controller.signal,
        });
        if (!res.ok) {
          const fallback = t('codeInspector.runFailedStatus', { status: res.status });
          throw new CodeNodeTestRunError('http_error', await readHttpErrorDetail(res, fallback), res.status);
        }
        response = parseApiTestRunResponse(await res.json());
      }
      if (controller.signal.aborted || runAbortRef.current !== requestToken) return;
      setLastRun({ stdinJson: parsedStdin.formatted, response });
    } catch (err: unknown) {
      if (controller.signal.aborted || runAbortRef.current !== requestToken || isAbortError(err)) return;
      setRunError(err instanceof Error ? err.message : t('codeInspector.runFailed'));
    } finally {
      if (runAbortRef.current === requestToken) {
        runAbortRef.current = null;
        setIsRunning(false);
      }
    }
  };

  return (
    <DrawerShell
      title={node.label || t('inspector.kind.Code')} subtitle={`${t('inspector.kind.Code')} · ${programFile ?? runnerName} · ${node.id}`} onClose={onClose} testId="code-node-inspector"
      headerActions={<Badge tone={isUnreviewed ? 'warning' : 'success'} testId="code-node-review-status-badge">{t(isUnreviewed ? 'codeInspector.unreviewed' : 'codeInspector.reviewed')}</Badge>}
    >
      <div className="space-y-4">
        {isUnreviewed ? (
          <div role="alert" data-testid="code-node-review-banner" className="space-y-2.5 rounded-lg border border-status-warning/50 bg-status-warning/10 p-3 text-xs">
            <div className="flex items-start gap-2">
              <Icon name="lock" className="mt-0.5 h-4 w-4 shrink-0 text-status-warning" aria-hidden="true" />
              <div className="space-y-1">
                <p className="font-semibold text-foreground">{t('codeInspector.reviewTitle')}</p>
                <p className="text-muted-foreground">{t('codeInspector.reviewBody')}</p>
              </div>
            </div>
            <Button variant="primary" size="sm" disabled={isApproving} testId="code-node-approve-button" onClick={(): void => { void handleApproveReview(); }}>
              {t(isApproving ? 'codeInspector.enabling' : 'codeInspector.enable')}
            </Button>
          </div>
        ) : null}

        <div {...part('alert', { tone: 'warning' })} data-testid="code-node-safety-notice" className="flex items-start gap-2 rounded-md border border-border bg-muted/50 px-3 py-2 text-2xs text-muted-foreground">
          <Icon name="shield-alert" className="mt-0.5 h-3.5 w-3.5 shrink-0 text-status-warning" aria-hidden="true" />
          <span>{t('codeInspector.safety')}</span>
        </div>

        <CodeProgramSection
          code={code}
          label={node.label.trim() || node.id}
          updateCode={updateCode}
          projectRoot={projectRoot}
          browseFiles={browseFiles}
          scriptEditor={(
            <div className="space-y-2" data-testid="code-node-script-panel">
              <textarea {...part('field')} rows={6} aria-label={t('codeInspector.scriptAria')} data-testid="code-node-script-textarea" value={code.script}
                onChange={(e): void => { updateCode({ script: e.currentTarget.value }); }} className={cn(FIELD_CLASS, 'h-auto w-full py-2 font-mono text-xs leading-5')}
              />
              <pre {...part('code')} data-testid="code-node-highlighted-preview" aria-label={t('codeInspector.preview')} className="max-h-48 overflow-auto rounded-md border border-border bg-muted/60 p-2.5 font-mono text-2xs leading-5">
                <code>{highlightedLines.map((lineTokens, lineIdx) => (
                  <div key={`line-${String(lineIdx)}`}>{lineTokens.length === 0 ? '\n' : lineTokens.map((tok, tokIdx) => (
                    <span key={`tok-${String(lineIdx)}-${String(tokIdx)}`} className={getHighlightTokenClassName(tok.kind)}>{tok.text}</span>
                  ))}</div>
                ))}</code>
              </pre>
            </div>
          )}
        />

        <Panel title={t('codeInspector.output')} testId="code-node-config-panel">
          <div className="grid grid-cols-2 gap-3 text-xs">
            <label className="col-span-2 space-y-1">
              <span className="block font-medium text-muted-foreground">{t('codeInspector.outputKind')}</span>
              <select {...part('field')} aria-label={t('codeInspector.outputKind')} data-testid="code-node-output-kind-select" value={code.output_kind}
                onChange={(e): void => {
                  const next = CODE_OUTPUT_KINDS.find((k) => k === e.currentTarget.value);
                  if (next !== undefined) updateCode(next === 'Data' ? { output_kind: next } : { output_kind: next, data_fields: null });
                }}
                className={cn(FIELD_CLASS, 'w-full')}
              >{CODE_OUTPUT_KINDS.map((kind) => <option key={kind} value={kind}>{kind}</option>)}</select>
            </label>
            {code.output_kind === 'Data' ? (
              <div className="col-span-2">
                <DataFieldsEditor
                  fields={dataFields}
                  submitting={false}
                  emptyHint={t('codeInspector.noFields')}
                  getFieldError={(field): string | undefined => liveDataErrors[field]}
                  clearLocalErrors={(): void => undefined}
                  onChange={(nextFields): void => {
                    updateCode({ data_fields: nextFields.length > 0 ? nextFields.map((item) => ({ ...item })) : null });
                  }}
                />
              </div>
            ) : null}
            <p data-testid="code-node-output-hint" className="col-span-2 text-2xs text-muted-foreground">{t('codeInspector.output.hint')}</p>
            <label className="space-y-1">
              <span className="block font-medium text-muted-foreground">{t('codeInspector.timeout')}</span>
              <input {...part('field')} type="number" min={1} max={CODE_TIMEOUT_MAX_SECS} aria-label={t('codeInspector.timeoutAria')} data-testid="code-node-timeout-input" value={timeoutSecs}
                aria-invalid={timeoutHigh}
                onChange={(e): void => { const n = Number.parseInt(e.currentTarget.value, 10); if (Number.isFinite(n) && n > 0) updateCode({ timeout_secs: n }); }}
                className={cn(FIELD_CLASS, 'w-full font-mono tabular-nums', timeoutHigh ? 'border-status-error' : '')}
              />
            </label>
            <label className="flex cursor-pointer items-center gap-2 self-end pb-2 text-xs text-foreground">
              <input {...part('checkbox')} type="checkbox" data-testid="code-node-writes-code-toggle" checked={writesCode}
                onChange={(e): void => { updateCode({ writes_code: e.currentTarget.checked }); }} className="h-3.5 w-3.5 accent-primary"
              /><span>{t('codeInspector.writesCode')}</span>
            </label>
            <p data-testid="code-node-writes-code-no-git" className="col-span-2 text-2xs text-muted-foreground">{t('codeInspector.writesCode.noGit')}</p>
            {writesCode ? null : (
              <p data-testid="code-node-writes-code-off" className="col-span-2 text-2xs text-muted-foreground">{t('codeInspector.writesCode.off')}</p>
            )}
            {timeoutHigh ? (
              <p role="alert" data-testid="code-node-timeout-error" className="col-span-2 text-2xs text-status-error">{t('validation.code_timeout_high', { max: CODE_TIMEOUT_MAX_SECS })}</p>
            ) : null}
            {hasLastRun ? null : (
              <CodeInspectorLatency {...latencyFacts} testId="code-node-inspector-latency" className="col-span-2 text-2xs tabular-nums text-muted-foreground" />
            )}
          </div>
        </Panel>

        {pluginSwitches.length > 0 ? (
          <Panel title={t('codeInspector.pluginPermissions')} testId="code-node-switches-panel">
            <div className="space-y-2 text-xs">
              {pluginSwitches.map(({ pluginId, switchDef }) => {
                const explicit = getPluginSwitchValue(overridePatch?.plugins, pluginId, switchDef.id);
                const checked = explicit ?? (switchDef.default_on === true);
                const overridden = explicit !== undefined;
                const slug = `${pluginId}-${switchDef.id}`;
                const inputId = `code-node-switch-${slug}-${node.id}`;
                return (
                  <div {...part('well')} key={slug} className="flex items-center justify-between gap-2 rounded-md border border-border bg-muted/30 px-2.5 py-2">
                    <label htmlFor={inputId} className="flex cursor-pointer items-center gap-2 text-foreground">
                      <input {...part('checkbox')} id={inputId} type="checkbox" data-testid={`code-node-switch-toggle-${slug}`} checked={checked}
                        onChange={(e): void => { updateSwitchOverride(pluginId, switchDef.id, e.currentTarget.checked); }} className="h-3.5 w-3.5 accent-primary"
                      />
                      <span className="font-medium">{switchDef.label}</span>
                    </label>
                    <div className="flex items-center gap-1.5">
                      <Badge variant="outline" testId={`code-node-switch-provenance-${slug}`}>{overridden ? t('codeInspector.flowNode') : t('inspector.default')}</Badge>
                      {overridden ? (
                        <Button type="button" variant="link" size="xs" testId={`code-node-switch-reset-${slug}`} onClick={(): void => { updateSwitchOverride(pluginId, switchDef.id, null); }} className="h-auto px-0 py-0 text-2xs">
                          <Icon name="rotate-ccw" className="h-3 w-3 shrink-0" aria-hidden="true" /><span>{t('ui.setting.reset')}</span>
                        </Button>
                      ) : null}
                    </div>
                  </div>
                );
              })}
            </div>
          </Panel>
        ) : null}

        <details data-testid="code-node-more" className="rounded-md border border-border px-3 py-2">
          <summary {...part('button', { variant: 'ghost', size: 'xs' })} className="cursor-pointer select-none text-xs font-medium text-muted-foreground transition-colors hover:text-foreground">{t('codeInspector.more')}</summary>
          {programFile !== null ? <div className="mt-2"><CodeArgsField code={code} label={node.label.trim() || node.id} updateCode={updateCode} /></div> : null}
          <div className="mt-2 space-y-1.5" data-testid="code-node-env-panel">
            <p className="text-2xs font-medium text-muted-foreground">{t('codeInspector.env.title')}</p>
            <div className="space-y-2 text-xs">
              <div className="flex items-center gap-1.5">
                <input {...part('field')} type="text" aria-label={t('codeInspector.env.aria')} data-testid="code-node-env-name-input" value={envDraft}
                  onChange={(e): void => { setEnvDraft(e.currentTarget.value); if (envError !== null) setEnvError(null); }}
                  onKeyDown={(e): void => { if (e.key === 'Enter') { e.preventDefault(); handleAddEnvName(); } }}
                  placeholder={t('codeInspector.env.placeholder')} className={cn(FIELD_CLASS, 'flex-1 font-mono')}
                />
                <Button variant="secondary" size="sm" disabled={envDraft.trim().length === 0} testId="code-node-env-add-button" onClick={handleAddEnvName}><Icon name="plus" className="h-3 w-3" aria-hidden="true" />{t('codeInspector.env.add')}</Button>
              </div>
              {envError !== null ? <p role="alert" data-testid="code-node-env-error" className="text-2xs text-status-error">{envError}</p> : null}
              {envNames.length === 0 ? <p className="text-2xs text-muted-foreground">{t('codeInspector.env.none')}</p> : (
                <div className="flex flex-wrap gap-1.5" data-testid="code-node-env-list">
                  {envNames.map((name) => (
                    <Badge key={name} tone="neutral" className="gap-1 font-mono" testId={`code-node-env-chip-${name}`}>
                      <span>{name}</span>
                      <button {...part('button', { variant: 'ghost', size: 'icon-sm' })} type="button" aria-label={t('codeInspector.env.remove', { name })} data-testid={`code-node-env-remove-${name}`}
                        onClick={(): void => { updateCode({ env_names: envNames.filter((item) => item !== name) }); }}
                        className="inline-flex h-3.5 w-3.5 items-center justify-center rounded-sm hover:text-status-error"
                      ><Icon name="x" className="h-2.5 w-2.5" aria-hidden="true" /></button>
                    </Badge>
                  ))}
                </div>
              )}
            </div>
          </div>
        </details>

        <Panel title={t('codeInspector.testRun')} testId="code-node-test-run-panel"
          headerRight={<Button variant="primary" size="sm" disabled={isRunning} testId="code-node-test-run-button" onClick={(): void => { void handleTestRun(); }}><Icon name="play" className="h-3 w-3" aria-hidden="true" />{t(isRunning ? 'codeInspector.running' : 'codeInspector.testRunButton')}</Button>}
        >
          <div className="space-y-3 text-xs">
            <label className="block space-y-1">
              <span className="block font-medium text-muted-foreground">{t('codeInspector.stdin')}</span>
              <textarea {...part('field')} rows={3} aria-label={t('codeInspector.stdin')} data-testid="code-node-test-stdin-input" value={stdinDraft}
                onChange={(e): void => { setStdinDraft(e.currentTarget.value); if (stdinError !== null) setStdinError(null); }} className={cn(FIELD_CLASS, 'h-auto w-full py-1.5 font-mono text-2xs')}
              />
            </label>
            {stdinError !== null ? <p role="alert" data-testid="code-node-stdin-error" className="text-2xs text-status-error">{stdinError}</p> : null}
            {runError !== null ? <ErrorBanner title={t('codeInspector.runError')} messages={[runError]} testId="code-node-test-run-error" /> : null}
            {lastRun !== null ? (
              <div {...part('well')} className="space-y-2 rounded-md border border-border bg-muted/40 p-2.5" data-testid="code-node-test-results">
                <div className="flex flex-wrap items-center gap-2">
                  <Badge tone={lastRun.response.ok ? 'success' : 'danger'} testId="code-node-test-result-status">{t(lastRun.response.ok ? 'invocation.passed' : 'invocation.checkFailed')}</Badge>
                  <span data-testid="code-node-test-result-exit-code" className="font-mono text-2xs tabular-nums text-foreground">
                    {t('agentDialogs.cmd.exit', { code: lastRun.response.exit_code !== null && lastRun.response.exit_code !== undefined ? String(lastRun.response.exit_code) : '—' })}
                  </span>
                  <span data-testid="code-node-test-result-duration" className="font-mono text-2xs tabular-nums text-muted-foreground">{`${String(lastRun.response.duration_ms)} ms`}</span>
                </div>
                <div>
                  <p className="mb-1 text-2xs font-medium text-muted-foreground">{t('codeInspector.stdin')}</p>
                  <pre {...part('code')} data-testid="code-node-test-result-stdin" className="max-h-28 overflow-auto rounded-sm bg-muted p-2 font-mono text-2xs text-foreground">{lastRun.stdinJson}</pre>
                </div>
                <div>
                  <p className="mb-1 text-2xs font-medium text-muted-foreground">{t('codeInspector.parsed')}</p>
                  <pre {...part('code')} data-testid="code-node-test-result-parsed" className="max-h-36 overflow-auto rounded-sm bg-muted p-2 font-mono text-2xs text-foreground">
                    {lastRun.response.parsed_output !== null && lastRun.response.parsed_output !== undefined ? JSON.stringify(lastRun.response.parsed_output, null, 2) : lastRun.response.stdout || t('inspector.noneParen')}
                  </pre>
                </div>
                <div>
                  <p className="mb-1 text-2xs font-medium text-muted-foreground">{t('codeInspector.stderr')}</p>
                  <pre {...part('code')} data-testid="code-node-test-result-stderr" className="max-h-28 overflow-auto rounded-sm bg-muted p-2 font-mono text-2xs text-muted-foreground">{lastRun.response.stderr.length > 0 ? lastRun.response.stderr : t('codeInspector.emptyParen')}</pre>
                </div>
              </div>
            ) : null}
          </div>
        </Panel>

        {hasLastRun ? (
          <Panel title={t('codeInspector.lastRun')} testId="code-node-last-run"
            headerRight={<CodeInspectorLatency {...latencyFacts} testId="code-node-last-run-latency" className="text-2xs tabular-nums text-muted-foreground" />}
          >
            <CodeRunOutput
              lines={printed}
              result={lastResult}
              error={runtime?.error ?? null}
              declared={declaredFields}
              testId="code-node-last-run-output"
            />
          </Panel>
        ) : null}
      </div>
    </DrawerShell>
  );
}

export default CodeNodeInspector;
