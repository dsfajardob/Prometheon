import type { ReactElement } from 'react';
import type {
  EdgeKind,
  FlowId,
  FlowSummary,
  NodeKindTag,
} from '@prometheon/contracts';
import { useFlowGraphStore, useRunTelemetryStore } from '@prometheon/domain';
import { Badge, Button, RunStatusBadge, TokenChip } from '@prometheon/ui';
import {
  ArrowRight,
  Flame,
  Play,
  Plus,
  RefreshCw,
  Repeat,
  Save,
  Square,
} from 'lucide-react';

export interface WorkbenchToolbarProps {
  readonly edgeMode: EdgeKind;
  readonly savedFlows: readonly FlowSummary[];
  readonly isSaving: boolean;
  readonly isStartingRun: boolean;
  readonly isCancellingRun: boolean;
  readonly isLoadingFlow: boolean;
  readonly onChangeEdgeMode: (mode: EdgeKind) => void;
  readonly onLoadTemplate: (template: 'parallel-fanout' | 'bounded-loop') => void;
  readonly onSelectSavedFlow: (flowId: FlowId) => void;
  readonly onRefreshSavedFlows: () => void;
  readonly onAddNodeKind: (kind: NodeKindTag) => void;
  readonly onSave: () => void;
  readonly onRun: () => void;
  readonly onCancel: () => void;
}

interface RunControlsTelemetryProps {
  readonly hasValidationErrors: boolean;
  readonly isStartingRun: boolean;
  readonly isCancellingRun: boolean;
  readonly onRun: () => void;
  readonly onCancel: () => void;
}

// Isolated telemetry subscriber so live 30 Hz run token/status updates never
// force the rest of WorkbenchToolbar to re-render.
function RunControlsTelemetry(props: RunControlsTelemetryProps): ReactElement {
  const {
    hasValidationErrors,
    isStartingRun,
    isCancellingRun,
    onRun,
    onCancel,
  } = props;

  const activeRunId = useRunTelemetryStore((state) => state.activeRunId);
  const runStatus = useRunTelemetryStore((state) => state.runStatus);
  const totalTokens = useRunTelemetryStore((state) => state.totalTokens);
  const wsState = useRunTelemetryStore((state) => state.wsState);

  const isRunActive = runStatus === 'Queued' || runStatus === 'Running';
  const canRun = !isRunActive && !isStartingRun && !hasValidationErrors;
  const canCancel = activeRunId !== null && isRunActive && !isCancellingRun;

  return (
    <div
      data-testid="run-controls-telemetry"
      data-ws-state={wsState}
      className="flex items-center gap-2"
    >
      <Button
        variant="primary"
        size="sm"
        disabled={!canRun}
        onClick={onRun}
        title={
          hasValidationErrors
            ? 'Fix graph validation issues before running'
            : 'Execute current flow'
        }
        testId="toolbar-run"
      >
        <Play className="h-3.5 w-3.5" aria-hidden="true" />
        <span>{isStartingRun ? 'Starting...' : 'Run'}</span>
      </Button>

      <Button
        variant="danger"
        size="sm"
        disabled={!canCancel}
        onClick={onCancel}
        title="Cancel active run"
        testId="toolbar-cancel"
      >
        <Square className="h-3.5 w-3.5" aria-hidden="true" />
        <span>{isCancellingRun ? 'Cancelling...' : 'Cancel'}</span>
      </Button>

      <div className="h-4 w-px bg-slate-800" aria-hidden="true" />

      {runStatus !== null ? (
        <RunStatusBadge status={runStatus} testId="toolbar-run-status" />
      ) : (
        <Badge tone="neutral" testId="toolbar-run-status">
          Idle
        </Badge>
      )}

      <TokenChip
        inputTokens={totalTokens.input_tokens}
        outputTokens={totalTokens.output_tokens}
        testId="toolbar-run-tokens"
      />
    </div>
  );
}

export function WorkbenchToolbar(props: WorkbenchToolbarProps): ReactElement {
  const {
    edgeMode,
    savedFlows,
    isSaving,
    isStartingRun,
    isCancellingRun,
    isLoadingFlow,
    onChangeEdgeMode,
    onLoadTemplate,
    onSelectSavedFlow,
    onRefreshSavedFlows,
    onAddNodeKind,
    onSave,
    onRun,
    onCancel,
  } = props;

  const flowId = useFlowGraphStore((state) => state.flowId);
  const name = useFlowGraphStore((state) => state.name);
  const description = useFlowGraphStore((state) => state.description);
  const nodeCount = useFlowGraphStore((state) => state.nodes.length);
  const edgeCount = useFlowGraphStore((state) => state.edges.length);
  const validationErrorCount = useFlowGraphStore(
    (state) => state.validationErrors.length,
  );
  const isDirty = useFlowGraphStore((state) => state.isDirty);
  const setMetadata = useFlowGraphStore((state) => state.setMetadata);

  const hasValidationErrors = validationErrorCount > 0;
  const savedFlowSelectValue = savedFlows.some((flow) => flow.id === flowId)
    ? flowId
    : '';

  const validationLabel =
    validationErrorCount === 0
      ? 'Valid'
      : validationErrorCount === 1
        ? '1 issue'
        : `${String(validationErrorCount)} issues`;

  return (
    <header
      data-testid="workbench-toolbar"
      className="shrink-0 border-b border-slate-800 bg-slate-900/95 text-slate-100"
    >
      <div className="flex h-12 items-center justify-between gap-3 border-b border-slate-800/80 px-3">
        <div className="flex min-w-0 items-center gap-2.5">
          <div className="flex shrink-0 items-center gap-1.5">
            <span
              aria-hidden="true"
              className="flex h-7 w-7 items-center justify-center rounded-lg border border-cyan-500/40 bg-cyan-500/15 text-cyan-300"
            >
              <Flame className="h-4 w-4" />
            </span>
            <span className="text-sm font-semibold tracking-tight text-slate-100">
              Prometheon
            </span>
          </div>

          <div className="h-4 w-px bg-slate-800" aria-hidden="true" />

          <input
            type="text"
            aria-label="Flow name"
            data-testid="toolbar-flow-name"
            value={name}
            onChange={(event): void => {
              setMetadata(event.target.value, description);
            }}
            placeholder="Untitled flow"
            className="h-7 w-48 rounded-md border border-slate-700 bg-slate-950 px-2.5 text-xs font-medium text-slate-100 placeholder:text-slate-500 focus:border-cyan-400 focus:outline-none"
          />

          {isDirty ? (
            <Badge tone="warning" testId="toolbar-dirty-badge">
              Unsaved
            </Badge>
          ) : null}

          <div className="h-4 w-px bg-slate-800" aria-hidden="true" />

          <div
            role="group"
            aria-label="Flow templates"
            className="flex items-center gap-1.5"
          >
            <Button
              variant="secondary"
              size="sm"
              onClick={(): void => {
                onLoadTemplate('parallel-fanout');
              }}
              testId="template-parallel-fanout"
            >
              Parallel Fan-Out
            </Button>
            <Button
              variant="secondary"
              size="sm"
              onClick={(): void => {
                onLoadTemplate('bounded-loop');
              }}
              testId="template-bounded-loop"
            >
              Bounded Loop
            </Button>
          </div>

          <div className="flex items-center gap-1">
            <select
              aria-label="Saved flows"
              data-testid="toolbar-saved-flows"
              disabled={isLoadingFlow}
              value={savedFlowSelectValue}
              onChange={(event): void => {
                const selectedId = event.target.value;
                if (selectedId.length > 0) {
                  onSelectSavedFlow(selectedId);
                }
              }}
              className="h-7 max-w-[180px] rounded-md border border-slate-700 bg-slate-950 px-2 text-xs text-slate-200 focus:border-cyan-400 focus:outline-none disabled:opacity-50"
            >
              <option value="">
                {savedFlows.length === 0
                  ? 'Saved flows (0)'
                  : `Saved flows (${String(savedFlows.length)})`}
              </option>
              {savedFlows.map((summary) => (
                <option key={summary.id} value={summary.id}>
                  {summary.name}
                </option>
              ))}
            </select>
            <Button
              variant="ghost"
              size="sm"
              onClick={onRefreshSavedFlows}
              ariaLabel="Refresh saved flows"
              title="Refresh saved flows"
              testId="toolbar-refresh-flows"
              className="px-1.5"
            >
              <RefreshCw className="h-3.5 w-3.5" aria-hidden="true" />
            </Button>
          </div>
        </div>

        <div className="flex shrink-0 items-center gap-2">
          <Button
            variant="secondary"
            size="sm"
            disabled={isSaving}
            onClick={onSave}
            testId="toolbar-save"
          >
            <Save className="h-3.5 w-3.5" aria-hidden="true" />
            <span>{isSaving ? 'Saving...' : 'Save'}</span>
          </Button>

          <RunControlsTelemetry
            hasValidationErrors={hasValidationErrors}
            isStartingRun={isStartingRun}
            isCancellingRun={isCancellingRun}
            onRun={onRun}
            onCancel={onCancel}
          />
        </div>
      </div>

      <div className="flex h-10 items-center justify-between gap-3 bg-slate-950/70 px-3">
        <div className="flex items-center gap-2">
          <span className="text-[11px] font-semibold uppercase tracking-wider text-slate-400">
            Nodes
          </span>
          <div
            role="group"
            aria-label="Node palette"
            className="flex items-center gap-1.5"
          >
            <Button
              variant="secondary"
              size="sm"
              onClick={(): void => {
                onAddNodeKind('Input');
              }}
              testId="palette-add-input"
            >
              <Plus className="h-3.5 w-3.5 text-sky-400" aria-hidden="true" />
              <span>Input</span>
            </Button>
            <Button
              variant="secondary"
              size="sm"
              onClick={(): void => {
                onAddNodeKind('Harness');
              }}
              testId="palette-add-harness"
            >
              <Plus className="h-3.5 w-3.5 text-cyan-400" aria-hidden="true" />
              <span>Harness</span>
            </Button>
            <Button
              variant="secondary"
              size="sm"
              onClick={(): void => {
                onAddNodeKind('LoopController');
              }}
              testId="palette-add-loop"
            >
              <Plus className="h-3.5 w-3.5 text-amber-400" aria-hidden="true" />
              <span>Loop Guard</span>
            </Button>
          </div>

          <div className="h-4 w-px bg-slate-800" aria-hidden="true" />

          <span className="text-[11px] font-semibold uppercase tracking-wider text-slate-400">
            Edge Mode
          </span>
          <div
            role="group"
            aria-label="Edge mode"
            className="inline-flex items-center gap-1 rounded-md border border-slate-800 bg-slate-900/90 p-0.5"
          >
            <button
              type="button"
              aria-pressed={edgeMode === 'Forward'}
              data-testid="edge-mode-forward"
              onClick={(): void => {
                onChangeEdgeMode('Forward');
              }}
              className={
                edgeMode === 'Forward'
                  ? 'inline-flex items-center gap-1 rounded bg-sky-500/20 px-2 py-0.5 text-xs font-semibold text-sky-200 transition-colors'
                  : 'inline-flex items-center gap-1 rounded px-2 py-0.5 text-xs font-medium text-slate-400 transition-colors hover:text-slate-200'
              }
            >
              <ArrowRight className="h-3 w-3" aria-hidden="true" />
              <span>Forward</span>
            </button>
            <button
              type="button"
              aria-pressed={edgeMode === 'LoopBack'}
              data-testid="edge-mode-loopback"
              onClick={(): void => {
                onChangeEdgeMode('LoopBack');
              }}
              className={
                edgeMode === 'LoopBack'
                  ? 'inline-flex items-center gap-1 rounded bg-amber-500/20 px-2 py-0.5 text-xs font-semibold text-amber-200 transition-colors'
                  : 'inline-flex items-center gap-1 rounded px-2 py-0.5 text-xs font-medium text-slate-400 transition-colors hover:text-slate-200'
              }
            >
              <Repeat className="h-3 w-3" aria-hidden="true" />
              <span>LoopBack</span>
            </button>
          </div>
        </div>

        <div className="flex items-center gap-2.5">
          <span
            data-testid="toolbar-graph-counts"
            className="font-mono text-[11px] text-slate-400"
          >
            {`${String(nodeCount)} ${nodeCount === 1 ? 'node' : 'nodes'} · ${String(edgeCount)} ${edgeCount === 1 ? 'edge' : 'edges'}`}
          </span>
          <Badge
            tone={hasValidationErrors ? 'danger' : 'success'}
            testId="toolbar-validation-status"
          >
            {validationLabel}
          </Badge>
        </div>
      </div>
    </header>
  );
}
