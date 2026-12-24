import { useCallback, useEffect, useState } from 'react';
import type { ChangeEvent, ReactElement } from 'react';
import type { FlowConfigFile, FlowGraph, NodeId } from '@prometheon/contracts';
import {
  FlowApiError,
  Spec002ApiError,
  deriveQuarantineReportFromFlowConfig,
  formatValidationError,
  hasQuarantineItems,
  parseAndValidateFlowConfigJson,
  turnRoundFlowEngine,
} from '@prometheon/domain';
import type { HarnessConfigApiClient, ImportFlowResult } from '@prometheon/domain';
import { Alert, AlertDescription, AlertTitle, Badge, Button, ErrorBanner } from '@prometheon/ui';
import { ArrowUpRight, ShieldAlert, Upload, X } from 'lucide-react';

export interface FlowImportModalProps {
  readonly isOpen: boolean;
  readonly onClose: () => void;
  readonly onImportValidatedFlow?:
    | ((config: FlowConfigFile, graph: FlowGraph, asTemplate: boolean) => void | ImportFlowResult | Promise<void | ImportFlowResult>)
    | undefined;
  readonly harnessClient?: HarnessConfigApiClient | undefined;
  readonly onOpenFlowInEditor?: ((flow: FlowGraph, config?: FlowConfigFile, asTemplate?: boolean) => void) | undefined;
  readonly onGrantBrainWrite?: ((flow: FlowGraph, nodeId: NodeId, granted: boolean) => void | Promise<void>) | undefined;
}

interface QuarantineReviewState {
  readonly result: ImportFlowResult;
  readonly config: FlowConfigFile;
  readonly asTemplate: boolean;
  readonly brainWriteGrants: Readonly<Record<string, boolean>>;
}

function applyBrainWriteGrants(review: QuarantineReviewState): { readonly flow: FlowGraph; readonly config: FlowConfigFile } {
  const grantIds = new Set(review.result.quarantine?.requested_brain_write_node_ids ?? []);
  if (grantIds.size === 0) return { flow: review.result.flow, config: review.config };
  const flow: FlowGraph = {
    ...review.result.flow,
    nodes: review.result.flow.nodes.map((node) =>
      'Agent' in node.kind && grantIds.has(node.id)
        ? { ...node, kind: { Agent: { ...node.kind.Agent, overrides: { ...(node.kind.Agent.overrides ?? {}), brain_write: review.brainWriteGrants[node.id] === true } } } }
        : node,
    ),
  };
  const config: FlowConfigFile = {
    ...review.config,
    agents: review.config.agents.map((agent) =>
      grantIds.has(agent.node_id)
        ? { ...agent, overrides: { ...(agent.overrides ?? {}), brain_write: review.brainWriteGrants[agent.node_id] === true } }
        : agent,
    ),
  };
  return { flow, config };
}

function getNodeLabel(flow: FlowGraph, nodeId: NodeId): string {
  return flow.nodes.find((node) => node.id === nodeId)?.label ?? nodeId;
}

function QuarantineSection(props: {
  readonly testId: string;
  readonly title: string;
  readonly count: number;
  readonly tone?: 'warning' | 'neutral';
  readonly hint?: string;
  readonly children: ReactElement;
}): ReactElement {
  const { testId, title, count, tone = 'warning', hint, children } = props;
  return (
    <section data-testid={testId} className="space-y-2 rounded-lg border border-border bg-card p-3.5">
      <div className="flex items-center justify-between gap-2">
        <h3 className="text-xs font-semibold text-card-foreground">{title}</h3>
        <Badge tone={tone} className="tabular-nums">{count}</Badge>
      </div>
      {hint !== undefined ? <p className="text-xs text-muted-foreground">{hint}</p> : null}
      {children}
    </section>
  );
}

function QuarantineChecklistContent(props: {
  readonly review: QuarantineReviewState;
  readonly onJumpToEditor: () => void;
  readonly onToggleBrainWrite: (nodeId: NodeId, granted: boolean) => void;
}): ReactElement | null {
  const { review, onJumpToEditor, onToggleBrainWrite } = props;
  const quarantine = review.result.quarantine;
  if (quarantine === undefined) return null;
  const unresolvedAgents = quarantine.unresolved_agent_names ?? [];

  return (
    <div data-testid="flow-import-quarantine-checklist" className="space-y-4">
      <Alert variant="warning">
        <AlertTitle className="flex items-center gap-2">
          <ShieldAlert className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
          <span>{review.result.flow.name}</span>
          <Badge tone="warning">Quarantine checklist</Badge>
        </AlertTitle>
        <AlertDescription className="text-foreground">Review unreviewed code nodes, optional brain write grants, and required host environment variable names before running this flow.</AlertDescription>
      </Alert>
      {quarantine.unreviewed_code_node_ids.length > 0 ? (
        <QuarantineSection testId="quarantine-unreviewed-code-section" title="Disabled unreviewed code nodes" count={quarantine.unreviewed_code_node_ids.length}>
          <ul className="space-y-1.5">
            {quarantine.unreviewed_code_node_ids.map((nodeId) => (
              <li key={nodeId} data-testid={`quarantine-code-node-${nodeId}`} className="flex items-center justify-between gap-2 rounded-md border border-border bg-muted/40 px-3 py-2 text-xs">
                <div className="flex min-w-0 items-center gap-2">
                  <span className="truncate font-medium text-foreground">{getNodeLabel(review.result.flow, nodeId)}</span>
                  <code className="truncate font-mono text-[11px] text-muted-foreground">{nodeId}</code>
                  <Badge tone="neutral">Disabled</Badge>
                </div>
                <Button variant="secondary" size="xs" onClick={onJumpToEditor} testId={`quarantine-jump-to-editor-${nodeId}`}>
                  <span>Jump to editor</span><ArrowUpRight className="h-3 w-3" aria-hidden="true" />
                </Button>
              </li>
            ))}
          </ul>
        </QuarantineSection>
      ) : null}
      {quarantine.requested_brain_write_node_ids.length > 0 ? (
        <QuarantineSection testId="quarantine-brain-write-section" title="Requested brain write grants" count={quarantine.requested_brain_write_node_ids.length} hint="Unticked by default. Enable only for nodes you trust to update project notes.">
          <ul className="space-y-1.5">
            {quarantine.requested_brain_write_node_ids.map((nodeId) => {
              const granted = review.brainWriteGrants[nodeId] === true;
              return (
                <li key={nodeId} className="rounded-md border border-border bg-muted/40 px-3 py-2">
                  <label className="flex cursor-pointer items-center gap-2.5 text-xs text-foreground">
                    <input type="checkbox" data-testid={`quarantine-brain-write-checkbox-${nodeId}`} checked={granted} onChange={(e): void => { onToggleBrainWrite(nodeId, e.currentTarget.checked); }} className="h-3.5 w-3.5 rounded border-input bg-background accent-primary focus:ring-ring" />
                    <span className="font-medium">{getNodeLabel(review.result.flow, nodeId)}</span>
                    <code className="font-mono text-[11px] text-muted-foreground">{nodeId}</code>
                    <Badge tone={granted ? 'success' : 'neutral'}>{granted ? 'brain_write enabled' : 'brain_write off'}</Badge>
                  </label>
                </li>
              );
            })}
          </ul>
        </QuarantineSection>
      ) : null}
      {quarantine.required_env_names.length > 0 ? (
        <QuarantineSection testId="quarantine-env-names-section" title="Required host environment variables" count={quarantine.required_env_names.length} tone="neutral" hint="Read-only names only. Set these in your host shell before running; Prometheon never stores secret values.">
          <ul className="flex flex-wrap gap-1.5">
            {quarantine.required_env_names.map((envName) => (
              <li key={envName} data-testid={`quarantine-env-name-${envName}`}><Badge variant="outline" className="font-mono">{envName}</Badge></li>
            ))}
          </ul>
        </QuarantineSection>
      ) : null}
      {unresolvedAgents.length > 0 ? (
        <QuarantineSection testId="quarantine-unresolved-agents-section" title="Unresolved agent references" count={unresolvedAgents.length}>
          <ul className="flex flex-wrap gap-1.5">
            {unresolvedAgents.map((name) => (<li key={name}><Badge variant="outline" className="font-mono">{name}</Badge></li>))}
          </ul>
        </QuarantineSection>
      ) : null}
    </div>
  );
}

function extractImportErrorMessages(err: unknown): readonly string[] {
  if (err instanceof FlowApiError) {
    if (err.validationErrors.length > 0) {
      const formatted = err.validationErrors.map((validationErr) =>
        formatValidationError(validationErr),
      );
      return err.message.trim().length > 0
        ? [err.message, ...formatted]
        : formatted;
    }
    return [
      err.message.trim().length > 0
        ? err.message
        : 'Flow definition rejected by daemon.',
    ];
  }
  if (err instanceof Spec002ApiError) {
    const fieldMessages = err.fields.map(
      (fieldErr) => `${fieldErr.field}: ${fieldErr.message}`,
    );
    const detail = err.detail.trim();
    if (detail.length > 0 && fieldMessages.length > 0) {
      return [detail, ...fieldMessages];
    }
    if (fieldMessages.length > 0) {
      return fieldMessages;
    }
    return [
      detail.length > 0 ? detail : 'Flow definition rejected by daemon.',
    ];
  }
  if (err instanceof Error && err.message.trim().length > 0) {
    return [err.message];
  }
  return ['Failed to import flow JSON definition.'];
}

function readUploadedJsonFile(file: File): Promise<string> {
  if (typeof file.text === 'function') {
    return file.text();
  }
  return new Promise<string>((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = (): void => {
      resolve(typeof reader.result === 'string' ? reader.result : '');
    };
    reader.onerror = (): void => {
      reject(new Error('Failed to read selected JSON file.'));
    };
    reader.readAsText(file);
  });
}

export function FlowImportModal(
  props: FlowImportModalProps,
): ReactElement | null {
  const {
    isOpen,
    onClose,
    onImportValidatedFlow,
    harnessClient,
    onOpenFlowInEditor,
    onGrantBrainWrite,
  } = props;

  const [rawJson, setRawJson] = useState<string>('');
  const [selectedFileName, setSelectedFileName] = useState<string | null>(null);
  const [asTemplate, setAsTemplate] = useState<boolean>(false);
  const [errors, setErrors] = useState<readonly string[]>([]);
  const [isSubmitting, setIsSubmitting] = useState<boolean>(false);
  const [quarantineReview, setQuarantineReview] =
    useState<QuarantineReviewState | null>(null);
  const [renamed, setRenamed] = useState<{ readonly from: string; readonly to: string } | null>(null);

  const resetFormState = useCallback((): void => {
    setRawJson('');
    setSelectedFileName(null);
    setAsTemplate(false);
    setErrors([]);
    setQuarantineReview(null);
    setRenamed(null);
  }, []);

  const handleClose = useCallback((): void => {
    if (isSubmitting) {
      return;
    }
    resetFormState();
    onClose();
  }, [isSubmitting, onClose, resetFormState]);

  useEffect(() => {
    if (!isOpen) {
      return undefined;
    }
    const handleKeyDown = (event: KeyboardEvent): void => {
      if (event.key === 'Escape') {
        event.preventDefault();
        event.stopPropagation();
        handleClose();
      }
    };
    window.addEventListener('keydown', handleKeyDown, true);
    return (): void => {
      window.removeEventListener('keydown', handleKeyDown, true);
    };
  }, [isOpen, handleClose]);

  if (!isOpen) {
    return null;
  }

  const handleFileChange = (event: ChangeEvent<HTMLInputElement>): void => {
    const file = event.currentTarget.files?.[0];
    if (file === undefined) {
      return;
    }
    setSelectedFileName(file.name);
    setErrors([]);
    void readUploadedJsonFile(file)
      .then((content) => {
        setRawJson(content);
      })
      .catch((err: unknown) => {
        setErrors(extractImportErrorMessages(err));
      });
  };

  const handleSubmit = async (): Promise<void> => {
    if (isSubmitting) {
      return;
    }

    const result = parseAndValidateFlowConfigJson(rawJson);
    if (!result.ok) {
      setErrors(result.errors);
      return;
    }
    const resolvedConfig: FlowConfigFile =
      asTemplate === result.config.is_template
        ? result.config
        : { ...result.config, is_template: asTemplate };
    const resolvedGraph: FlowGraph =
      asTemplate === result.config.is_template
        ? result.graph
        : turnRoundFlowEngine.compileConfigToGraph(resolvedConfig);

    setErrors([]);
    setIsSubmitting(true);
    try {
      let importResult: ImportFlowResult;
      if (onImportValidatedFlow !== undefined) {
        const res = await onImportValidatedFlow(resolvedConfig, resolvedGraph, asTemplate);
        importResult = res ?? { flow: resolvedGraph, quarantine: deriveQuarantineReportFromFlowConfig(resolvedConfig, resolvedGraph) };
      } else if (harnessClient?.importFlowConfigWithReport !== undefined) {
        importResult = await harnessClient.importFlowConfigWithReport(resolvedConfig, asTemplate);
      } else if (harnessClient?.importFlowConfig !== undefined) {
        const flow = await harnessClient.importFlowConfig(resolvedConfig, asTemplate);
        importResult = { flow, quarantine: deriveQuarantineReportFromFlowConfig(resolvedConfig, flow) };
      } else {
        importResult = { flow: resolvedGraph, quarantine: deriveQuarantineReportFromFlowConfig(resolvedConfig, resolvedGraph) };
      }
      const renamedFrom = importResult.renamed_from
        ?? (importResult.flow.name !== resolvedConfig.name ? resolvedConfig.name : undefined);
      const rename = renamedFrom !== undefined ? { from: renamedFrom, to: importResult.flow.name } : null;
      if (hasQuarantineItems(importResult.quarantine)) {
        setQuarantineReview({ result: importResult, config: resolvedConfig, asTemplate, brainWriteGrants: {} });
        setRenamed(rename);
      } else if (rename !== null) {
        setRenamed(rename);
      } else {
        resetFormState();
        onClose();
      }
    } catch (err: unknown) {
      setErrors(extractImportErrorMessages(err));
    } finally {
      setIsSubmitting(false);
    }
  };

  const handleJumpToEditor = (): void => {
    if (quarantineReview === null) {
      return;
    }
    const { flow, config } = applyBrainWriteGrants(quarantineReview);
    const targetAsTemplate = quarantineReview.asTemplate;
    resetFormState();
    if (onOpenFlowInEditor !== undefined) {
      onOpenFlowInEditor(flow, config, targetAsTemplate);
    } else {
      onClose();
    }
  };

  const inQuarantineMode = quarantineReview !== null && quarantineReview.result.quarantine !== undefined;
  const importedRenamed = renamed !== null && !inQuarantineMode;
  const renameNotice = renamed === null ? null : (
    <p data-testid="flow-import-renamed-notice" className="rounded-md border border-border bg-muted px-3 py-2 text-xs text-foreground">
      {`Imported as “${renamed.to}”: a flow named “${renamed.from}” already exists.`}
    </p>
  );

  return (
    <div
      data-testid="flow-import-json-modal"
      role="dialog"
      aria-modal="true"
      aria-labelledby="flow-import-modal-title"
      className="fixed inset-0 z-50 flex items-center justify-center bg-scrim p-4 backdrop-blur-xs"
    >
      <div className="flex max-h-[88vh] w-full max-w-2xl flex-col overflow-hidden rounded-xl border border-border bg-popover text-popover-foreground shadow-pop">
        <div className="flex items-start justify-between gap-3 border-b border-border px-5 py-3.5">
          <div className="min-w-0">
            <h2
              id="flow-import-modal-title"
              className="truncate text-sm font-semibold tracking-tight text-popover-foreground"
            >
              {inQuarantineMode ? 'Review imported flow permissions' : 'Import flow JSON'}
            </h2>
            <p className="truncate text-xs text-muted-foreground">
              {inQuarantineMode ? 'Quarantined items stay disabled or read-only until you confirm.' : 'Upload or paste a flow config file with its steps, agents and connections.'}
            </p>
          </div>

          <button
            type="button"
            aria-label="Close import JSON modal"
            data-testid="flow-import-close"
            disabled={isSubmitting}
            onClick={handleClose}
            className="inline-flex size-7 shrink-0 cursor-pointer items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50 disabled:opacity-50"
          >
            <X className="h-4 w-4" aria-hidden="true" />
          </button>
        </div>

        <div className="min-h-0 flex-1 space-y-5 overflow-y-auto px-5 py-4">
          {renameNotice}
          {importedRenamed ? null : inQuarantineMode ? (
            <QuarantineChecklistContent
              review={quarantineReview}
              onJumpToEditor={handleJumpToEditor}
              onToggleBrainWrite={(nodeId, checked): void => {
                setQuarantineReview((prev) =>
                  prev === null ? null : { ...prev, brainWriteGrants: { ...prev.brainWriteGrants, [nodeId]: checked } },
                );
                void onGrantBrainWrite?.(quarantineReview.result.flow, nodeId, checked);
              }}
            />
          ) : (
            <>
          {errors.length > 0 ? (
            <ErrorBanner
              title="This flow definition isn’t valid"
              messages={errors}
              testId="flow-import-error-banner"
              onDismiss={(): void => {
                setErrors([]);
              }}
            />
          ) : null}

          <div className="space-y-1.5">
            <label
              htmlFor="flow-import-file-input"
              className="block text-xs font-medium text-muted-foreground"
            >
              Load a .json file
            </label>
            <div className="flex flex-wrap items-center gap-2.5">
              <input
                id="flow-import-file-input"
                type="file"
                accept=".json,application/json"
                data-testid="flow-import-file-input"
                disabled={isSubmitting}
                onChange={handleFileChange}
                className="min-w-0 flex-1 text-xs text-muted-foreground file:mr-3 file:h-8 file:cursor-pointer file:rounded-md file:border-0 file:bg-secondary file:px-3 file:text-xs file:font-medium file:text-secondary-foreground hover:file:bg-accent"
              />
              {selectedFileName !== null ? (
                <span className="truncate font-mono text-[11px] text-foreground">
                  {selectedFileName}
                </span>
              ) : null}
            </div>
          </div>

          <div className="space-y-1.5">
            <label
              htmlFor="flow-import-json-textarea"
              className="block text-xs font-medium text-muted-foreground"
            >
              Or paste the JSON
            </label>
            <textarea
              id="flow-import-json-textarea"
              data-testid="flow-import-json-textarea"
              value={rawJson}
              disabled={isSubmitting}
              onChange={(event): void => {
                setRawJson(event.currentTarget.value);
                if (errors.length > 0) {
                  setErrors([]);
                }
              }}
              rows={12}
              spellCheck={false}
              placeholder='{"schema_version": 1, "flow_id": "flw_custom_flow", "engine_class": "TurnRoundFlowEngine", ...}'
              className="w-full rounded-md border border-input bg-field p-3 font-mono text-xs leading-relaxed text-foreground placeholder:text-muted-foreground transition-colors hover:border-border-strong focus:border-ring focus:ring-2 focus:ring-ring/25 focus:outline-none"
            />
          </div>

          <label className="inline-flex cursor-pointer items-center gap-2 text-xs text-popover-foreground">
            <input
              type="checkbox"
              data-testid="flow-import-as-template"
              checked={asTemplate}
              disabled={isSubmitting}
              onChange={(event): void => {
                setAsTemplate(event.currentTarget.checked);
              }}
              className="h-3.5 w-3.5 rounded border-input bg-background accent-primary focus:ring-ring"
            />
            <span>Import as reusable template</span>
          </label>
            </>
          )}
        </div>

        <div className="flex items-center justify-end gap-2 border-t border-border px-5 py-3">
          {importedRenamed ? (
            <Button variant="primary" size="md" onClick={handleClose} testId="flow-import-done"><span>Done</span></Button>
          ) : inQuarantineMode ? (
            <>
              <Button variant="secondary" size="md" onClick={handleClose} testId="quarantine-close"><span>Close</span></Button>
              <Button variant="primary" size="md" onClick={handleJumpToEditor} testId="quarantine-review-in-flow"><span>Review in Flow</span><ArrowUpRight className="h-3.5 w-3.5" aria-hidden="true" /></Button>
            </>
          ) : (
            <>
          <Button
            variant="secondary"
            size="md"
            onClick={handleClose}
            disabled={isSubmitting}
            testId="flow-import-cancel"
          >
            <span>Cancel</span>
          </Button>
          <Button
            variant="primary"
            size="md"
            disabled={isSubmitting}
            onClick={(): void => {
              void handleSubmit();
            }}
            testId="flow-import-submit"
          >
            <Upload className="h-3.5 w-3.5" aria-hidden="true" />
            <span>
              {isSubmitting
                ? 'Importing...'
                : asTemplate
                  ? 'Import template'
                  : 'Import flow'}
            </span>
          </Button>
            </>
          )}
        </div>
      </div>
    </div>
  );
}
