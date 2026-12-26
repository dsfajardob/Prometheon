import { useEffect } from 'react';
import type { ReactElement, ReactNode } from 'react';
import type {
  EdgeInteraction,
  EdgeKind,
  FlowSummary,
  NodeKindTag,
} from '@prometheon/contracts';
import { useFlowGraphStore, useRunTelemetryStore } from '@prometheon/domain';
import { OfflineGuard } from './ConnectionStatusStrip';
import {
  ActionMenu,
  Badge,
  Button,
  DropdownMenuItem,
  RunStatusBadge,
  TokenChip,
  isDialogOpen,
  isEditableElementFocused,
} from '@prometheon/ui';
import {
  ArrowLeft,
  ArrowLeftRight,
  ArrowRight,
  Eye,
  EyeOff,
  FileCode2,
  FoldVertical,
  History,
  Layers,
  Maximize2,
  MessageSquare,
  Pin,
  Play,
  Plus,
  Redo2,
  RefreshCw,
  Repeat,
  Save,
  Square,
  UnfoldVertical,
  Undo2,
} from 'lucide-react';

export interface WorkbenchToolbarProps {
  readonly edgeMode: EdgeKind;
  readonly edgeInteraction?: EdgeInteraction | undefined;
  readonly showCatalog?: boolean | undefined;
  readonly showBottomRow?: boolean | undefined;
  readonly savedFlows: readonly FlowSummary[];
  readonly isSaving: boolean;
  readonly isStartingRun: boolean;
  readonly isCancellingRun: boolean;
  readonly onBackToFlows?: (() => void) | undefined;
  readonly onOpenConfigModal?: (() => void) | undefined;
  readonly onOpenDefaultPins?: (() => void) | undefined;
  /** Opens what the flow takes and returns, and the flows that run it. */
  readonly onOpenInterface?: (() => void) | undefined;
  readonly onOpenVersionHistory?: (() => void) | undefined;
  readonly onChangeEdgeMode: (mode: EdgeKind) => void;
  readonly onChangeEdgeInteraction?:
    | ((interaction: EdgeInteraction) => void)
    | undefined;
  readonly onToggleCatalog?: (() => void) | undefined;
  readonly onRefreshSavedFlows: () => void;
  readonly onAddNodeKind: (kind: NodeKindTag) => void;
  readonly onSave: () => void;
  readonly onRun: () => void;
  readonly onCancel: () => void;
  readonly canUndo?: boolean | undefined;
  readonly canRedo?: boolean | undefined;
  readonly onUndo?: (() => void) | undefined;
  readonly onRedo?: (() => void) | undefined;
  readonly canGroupAsLoop?: boolean | undefined;
  readonly onGroupAsLoop?: (() => void) | undefined;
  readonly onFitView?: (() => void) | undefined;
  /** Open and fold every flow drawn inside a flow step; left out when the flow has none. */
  readonly onOpenAllFrames?: (() => void) | undefined;
  readonly onFoldAllFrames?: (() => void) | undefined;
  readonly hideTalkLines?: boolean | undefined;
  readonly onToggleHideTalkLines?: (() => void) | undefined;
  readonly runFolderAction?: ReactNode | undefined;
}

interface RunControlsTelemetryProps {
  readonly hasValidationErrors: boolean;
  readonly isStartingRun: boolean;
  readonly isCancellingRun: boolean;
  readonly onRun: () => void;
  readonly onCancel: () => void;
  /** Rendered between the run state readout and the Run button (Save, menu). */
  readonly secondaryActions?: ReactNode | undefined;
  readonly runFolderAction?: ReactNode | undefined;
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
    secondaryActions,
    runFolderAction,
  } = props;

  const activeRunId = useRunTelemetryStore((state) => state.activeRunId);
  const runStatus = useRunTelemetryStore((state) => state.runStatus);
  const totalTokens = useRunTelemetryStore((state) => state.totalTokens);
  const wsState = useRunTelemetryStore((state) => state.wsState);

  const isRunActive = runStatus === 'Queued' || runStatus === 'Running';
  const canRun = !isRunActive && !isStartingRun && !hasValidationErrors;
  const canCancel = activeRunId !== null && isRunActive && !isCancellingRun;
  // Cancel only means something while a run is in flight; keep it mounted
  // (disabled) while the cancel request is pending so the click target stays.
  const showCancel = (activeRunId !== null && isRunActive) || isCancellingRun;

  return (
    <div
      data-testid="run-controls-telemetry"
      data-ws-state={wsState}
      className="flex items-center gap-1.5"
    >
      <div className="mr-1 flex items-center gap-2">
        {runStatus !== null ? (
          <RunStatusBadge status={runStatus} testId="toolbar-run-status" />
        ) : (
          <span
            data-testid="toolbar-run-status"
            className="text-xs text-muted-foreground"
          >
            Idle
          </span>
        )}

        {runStatus !== null ? (
          <TokenChip
            inputTokens={totalTokens.input_tokens}
            outputTokens={totalTokens.output_tokens}
            testId="toolbar-run-tokens"
          />
        ) : null}
      </div>

      {secondaryActions}

      {showCancel ? (
        <Button
          variant="secondary"
          size="md"
          disabled={!canCancel}
          onClick={onCancel}
          title="Cancel active run"
          testId="toolbar-cancel"
        >
          <Square aria-hidden="true" />
          <span>{isCancellingRun ? 'Cancelling...' : 'Cancel'}</span>
        </Button>
      ) : null}

      {runFolderAction}

      <OfflineGuard control="run">{(offline) => (
        <Button
          variant="primary"
          size="md"
          disabled={!canRun || offline}
          onClick={onRun}
          title={hasValidationErrors ? 'Fix graph validation issues before running' : 'Execute current flow'}
          testId="toolbar-run"
        >
          <Play aria-hidden="true" />
          <span>{isStartingRun ? 'Starting...' : 'Run'}</span>
        </Button>
      )}</OfflineGuard>
    </div>
  );
}

export function WorkbenchToolbar(props: WorkbenchToolbarProps): ReactElement {
  const {
    edgeMode,
    edgeInteraction = 'OutputHandoff',
    showCatalog = true,
    showBottomRow = true,
    isSaving,
    isStartingRun,
    isCancellingRun,
    onBackToFlows,
    onOpenConfigModal,
    onOpenDefaultPins,
    onOpenInterface,
    onOpenVersionHistory,
    onChangeEdgeMode,
    onChangeEdgeInteraction,
    onToggleCatalog,
    onRefreshSavedFlows,
    onAddNodeKind,
    onSave,
    onRun,
    onCancel,
    canUndo,
    canRedo,
    onUndo,
    onRedo,
    canGroupAsLoop = false,
    onGroupAsLoop,
    onFitView,
    onOpenAllFrames,
    onFoldAllFrames,
    hideTalkLines = false,
    onToggleHideTalkLines,
    runFolderAction,
  } = props;

  const name = useFlowGraphStore((state) => state.name);
  const description = useFlowGraphStore((state) => state.description);
  const nodeCount = useFlowGraphStore((state) => state.nodes.length);
  const edgeCount = useFlowGraphStore((state) => state.edges.length);
  const validationErrorCount = useFlowGraphStore(
    (state) => state.validationErrors.length,
  );
  const isDirty = useFlowGraphStore((state) => state.isDirty);
  const setMetadata = useFlowGraphStore((state) => state.setMetadata);
  const storeCanUndo = useFlowGraphStore((state) => state.undoStack.length > 0);
  const storeCanRedo = useFlowGraphStore((state) => state.redoStack.length > 0);
  const storeUndo = useFlowGraphStore((state) => state.undoGraphMutation);
  const storeRedo = useFlowGraphStore((state) => state.redoGraphMutation);

  const resolvedCanUndo = canUndo ?? storeCanUndo;
  const resolvedCanRedo = canRedo ?? storeCanRedo;
  const resolvedOnUndo = onUndo ?? storeUndo;
  const resolvedOnRedo = onRedo ?? storeRedo;

  useEffect(() => {
    function handleRedoKeyDown(event: globalThis.KeyboardEvent): void {
      if (event.defaultPrevented || isEditableElementFocused(event.target)) return;
      if (isDialogOpen()) return;
      const hasMod = (event.metaKey || event.ctrlKey) && !event.altKey;
      const key = event.key.toLowerCase();
      if ((hasMod && event.shiftKey && key === 'z') || (hasMod && !event.shiftKey && key === 'y')) {
        event.preventDefault();
        resolvedOnRedo();
      }
    }
    window.addEventListener('keydown', handleRedoKeyDown);
    return (): void => { window.removeEventListener('keydown', handleRedoKeyDown); };
  }, [resolvedOnRedo]);

  const hasValidationErrors = validationErrorCount > 0;

  const validationLabel =
    validationErrorCount === 0
      ? 'Valid'
      : validationErrorCount === 1
        ? '1 issue'
        : `${String(validationErrorCount)} issues`;

  return (
    <header
      data-testid="workbench-toolbar"
      className="shrink-0 bg-background text-foreground"
    >
      <div className="flex min-h-12 flex-wrap items-center justify-between gap-x-3 gap-y-1.5 px-3 py-2">
        <div className="flex min-w-0 flex-wrap items-center gap-1.5">
          {onBackToFlows !== undefined ? (
            <Button
              variant="ghost"
              size="md"
              onClick={onBackToFlows}
              title="Back to all flows"
              testId="back-to-flows-directory"
              className="px-2"
            >
              <ArrowLeft aria-hidden="true" />
              <span>Flows</span>
            </Button>
          ) : (
            <span className="px-1 text-sm font-semibold tracking-tight text-foreground">
              Prometheon
            </span>
          )}

          <span aria-hidden="true" className="text-muted-foreground/50">
            /
          </span>

          <input
            type="text"
            aria-label="Flow name"
            data-testid="toolbar-flow-name"
            value={name}
            onChange={(event): void => {
              setMetadata(event.target.value, description);
            }}
            placeholder="Untitled flow"
            title="Rename flow"
            className="h-8 w-40 rounded-md border border-transparent bg-transparent px-2 text-sm font-semibold tracking-tight text-foreground placeholder:text-muted-foreground transition-colors hover:border-input focus:border-ring focus:bg-field focus:ring-2 focus:ring-ring/25 focus:outline-none xl:w-56"
          />

          {isDirty ? (
            <Badge tone="warning" testId="toolbar-dirty-badge">
              Unsaved
            </Badge>
          ) : null}

          {onToggleCatalog !== undefined ? (
            <Button
              variant={showCatalog ? 'secondary' : 'ghost'}
              size="md"
              onClick={onToggleCatalog}
              title="Toggle flows catalog & templates"
              testId="toolbar-toggle-catalog"
            >
              <Layers aria-hidden="true" />
              <span>Catalog</span>
            </Button>
          ) : null}

          <div role="group" aria-label="Canvas history and layout actions" className="ml-1 flex items-center gap-1">
            <Button variant="ghost" size="sm" disabled={!resolvedCanUndo} onClick={(): void => { resolvedOnUndo(); }} ariaLabel="Undo" title="Undo (⌘Z)" testId="toolbar-undo-btn">
              <Undo2 aria-hidden="true" />
            </Button>
            <Button variant="ghost" size="sm" disabled={!resolvedCanRedo} onClick={(): void => { resolvedOnRedo(); }} ariaLabel="Redo" title="Redo (⌘⇧Z / Ctrl+Y)" testId="toolbar-redo-btn">
              <Redo2 aria-hidden="true" />
            </Button>
            <Button variant="secondary" size="sm" disabled={!canGroupAsLoop || onGroupAsLoop === undefined} onClick={onGroupAsLoop} title="Group selected nodes in a loop" testId="toolbar-group-as-loop-btn">
              <Repeat aria-hidden="true" />
              <span>Group as loop</span>
            </Button>
            <Button variant="ghost" size="sm" disabled={onFitView === undefined} onClick={onFitView} title="Fit graph in viewport (F)" testId="toolbar-fit-btn">
              <Maximize2 aria-hidden="true" />
              <span>Fit</span>
            </Button>
            {onOpenAllFrames !== undefined && onFoldAllFrames !== undefined ? (
              <>
                <Button variant="ghost" size="sm" onClick={onOpenAllFrames} title="Open every flow inside this one" testId="toolbar-open-all-frames">
                  <UnfoldVertical aria-hidden="true" />
                  <span>Open all</span>
                </Button>
                <Button variant="ghost" size="sm" onClick={onFoldAllFrames} title="Fold every flow inside this one" testId="toolbar-fold-all-frames">
                  <FoldVertical aria-hidden="true" />
                  <span>Fold all</span>
                </Button>
              </>
            ) : null}
            <Button variant={hideTalkLines ? 'ghost' : 'secondary'} size="sm" ariaPressed={hideTalkLines} disabled={onToggleHideTalkLines === undefined} onClick={onToggleHideTalkLines} title={hideTalkLines ? 'Show talk lines' : 'Hide talk lines'} testId="toolbar-toggle-talk-lines">
              {hideTalkLines ? <EyeOff aria-hidden="true" /> : <Eye aria-hidden="true" />}
              <span>Talk lines</span>
            </Button>
          </div>
        </div>

        <RunControlsTelemetry
          hasValidationErrors={hasValidationErrors}
          isStartingRun={isStartingRun}
          isCancellingRun={isCancellingRun}
          onRun={onRun}
          onCancel={onCancel}
          runFolderAction={runFolderAction}
          secondaryActions={
            <>
              <ActionMenu
                ariaLabel="More flow actions"
                testId="toolbar-more-actions"
              >
                {onOpenConfigModal !== undefined ? (
                  <DropdownMenuItem
                    testId="toggle-flow-config-modal"
                    onSelect={onOpenConfigModal}
                  >
                    <span className="inline-flex items-center gap-2">
                      <FileCode2 aria-hidden="true" />
                      <span>Config JSON</span>
                    </span>
                  </DropdownMenuItem>
                ) : null}
                {onOpenDefaultPins !== undefined ? (
                  <DropdownMenuItem
                    testId="toolbar-default-pins"
                    onSelect={onOpenDefaultPins}
                  >
                    <span className="inline-flex items-center gap-2">
                      <Pin aria-hidden="true" />
                      <span>Session defaults</span>
                    </span>
                  </DropdownMenuItem>
                ) : null}
                {onOpenInterface !== undefined ? (
                  <DropdownMenuItem testId="toolbar-flow-interface" onSelect={onOpenInterface}>
                    <span className="inline-flex items-center gap-2">
                      <ArrowLeftRight aria-hidden="true" />
                      <span>Takes & returns</span>
                    </span>
                  </DropdownMenuItem>
                ) : null}
                {onOpenVersionHistory !== undefined ? (
                  <DropdownMenuItem
                    testId="toolbar-version-history"
                    onSelect={onOpenVersionHistory}
                  >
                    <span className="inline-flex items-center gap-2">
                      <History aria-hidden="true" />
                      <span>Version history</span>
                    </span>
                  </DropdownMenuItem>
                ) : null}
                <DropdownMenuItem
                  testId="toolbar-refresh-flows"
                  onSelect={onRefreshSavedFlows}
                >
                  <span className="inline-flex items-center gap-2">
                    <RefreshCw aria-hidden="true" />
                    <span>Refresh saved flows</span>
                  </span>
                </DropdownMenuItem>
              </ActionMenu>

              <Button
                variant="secondary"
                size="md"
                disabled={isSaving}
                onClick={onSave}
                title="Save flow (⌘S)"
                testId="toolbar-save"
              >
                <Save aria-hidden="true" />
                <span>{isSaving ? 'Saving...' : 'Save'}</span>
              </Button>
            </>
          }
        />
      </div>

      {showBottomRow ? (
        <div className="flex h-10 items-center justify-between gap-3 px-3">
          <div className="flex items-center gap-2">
            <span className="text-xs font-medium text-muted-foreground">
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
                <Plus
                  className="h-3.5 w-3.5 text-muted-foreground"
                  aria-hidden="true"
                />
                <span>Input</span>
              </Button>
              <Button
                variant="secondary"
                size="sm"
                onClick={(): void => {
                  onAddNodeKind('Agent');
                }}
                testId="palette-add-harness"
              >
                <Plus
                  className="h-3.5 w-3.5 text-muted-foreground"
                  aria-hidden="true"
                />
                <span>Agent</span>
              </Button>
              <Button
                variant="secondary"
                size="sm"
                onClick={(): void => {
                  onAddNodeKind('LoopController');
                }}
                testId="palette-add-loop"
              >
                <Plus
                  className="h-3.5 w-3.5 text-status-warning"
                  aria-hidden="true"
                />
                <span>Loop</span>
              </Button>
            </div>

            <div className="h-4 w-px bg-border" aria-hidden="true" />

            <span className="text-xs font-medium text-muted-foreground">
              Connect with
            </span>
            <div
              role="group"
              aria-label="Edge mode"
              className="inline-flex items-center gap-0.5 rounded-md bg-muted p-0.5"
            >
              <button
                type="button"
                aria-pressed={
                  edgeMode === 'Forward' && edgeInteraction === 'OutputHandoff'
                }
                data-testid="edge-mode-forward"
                onClick={(): void => {
                  onChangeEdgeMode('Forward');
                  onChangeEdgeInteraction?.('OutputHandoff');
                }}
                className={
                  edgeMode === 'Forward' && edgeInteraction === 'OutputHandoff'
                    ? 'inline-flex items-center gap-1 rounded-sm bg-card px-2 py-0.5 text-xs font-semibold text-card-foreground shadow-2xs transition-colors'
                    : 'inline-flex items-center gap-1 rounded-sm px-2 py-0.5 text-xs font-medium text-muted-foreground transition-colors hover:text-foreground'
                }
              >
                <ArrowRight className="h-3 w-3" aria-hidden="true" />
                <span>Forward</span>
              </button>
              <button
                type="button"
                aria-pressed={
                  edgeMode === 'Forward' && edgeInteraction === 'Conversation'
                }
                data-testid="edge-mode-conversation"
                onClick={(): void => {
                  onChangeEdgeMode('Forward');
                  onChangeEdgeInteraction?.('Conversation');
                }}
                className={
                  edgeMode === 'Forward' && edgeInteraction === 'Conversation'
                    ? 'inline-flex items-center gap-1 rounded-sm bg-status-accent/15 px-2 py-0.5 text-xs font-semibold text-status-accent transition-colors'
                    : 'inline-flex items-center gap-1 rounded-sm px-2 py-0.5 text-xs font-medium text-muted-foreground transition-colors hover:text-foreground'
                }
              >
                <MessageSquare className="h-3 w-3" aria-hidden="true" />
                <span>Conversation</span>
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
                    ? 'inline-flex items-center gap-1 rounded-sm bg-status-warning/15 px-2 py-0.5 text-xs font-semibold text-status-warning transition-colors'
                    : 'inline-flex items-center gap-1 rounded-sm px-2 py-0.5 text-xs font-medium text-muted-foreground transition-colors hover:text-foreground'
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
              className="font-mono text-[11px] tabular-nums text-muted-foreground"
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
      ) : null}
    </header>
  );
}
