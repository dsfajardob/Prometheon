import { useCallback, useEffect, useMemo, useState } from 'react';
import type { ChangeEvent, ReactElement } from 'react';
import {
  KNOWN_AGENT_OVERRIDE_KEYS,
  extractLegacySwitchBooleans,
  isLegacySwitchWritable,
  isPluginSwitchWritable,
  migrateLegacySwitchBooleans,
} from '@prometheon/contracts';
import type {
  AgentOverride,
  BundledFlowImportResponse,
  FlowConfigFile,
  FlowGraph,
  FlowTreeBundle,
  ImportQuarantineReport,
  NodeId,
  PluginListEntry,
} from '@prometheon/contracts';
import {
  FlowApiError,
  Spec002ApiError,
  deriveQuarantineReportFromFlowConfig,
  hasQuarantineItems,
  parseAndValidateFlowConfigJson,
  parseAndValidateFlowTreeBundleJson,
  turnRoundFlowEngine,
  usePluginsStore,
} from '@prometheon/domain';
import type { HarnessConfigApiClient, ImportFlowResult } from '@prometheon/domain';
import { Alert, AlertDescription, AlertTitle, Badge, Button, ErrorBanner, Icon, formatNumber, part, useI18n } from '@prometheon/ui';
import type { MessageKey } from '@prometheon/ui';
import { validationErrorText } from './validationWords';

export interface FlowImportModalProps {
  readonly isOpen: boolean;
  readonly onClose: () => void;
  readonly onImportValidatedFlow?:
    | ((config: FlowConfigFile, graph: FlowGraph, asTemplate: boolean) => void | ImportFlowResult | Promise<void | ImportFlowResult>)
    | undefined;
  readonly harnessClient?: HarnessConfigApiClient | undefined;
  readonly onOpenFlowInEditor?: ((flow: FlowGraph, config?: FlowConfigFile, asTemplate?: boolean) => void) | undefined;
  readonly onApproveWriteSwitches?: ((flow: FlowGraph, nodeId: NodeId, approved: boolean) => void | Promise<void>) | undefined;
  /** Imports a bundle of flows (a flow with the flows it runs); defaults to the harness client. */
  readonly onImportFlowBundle?: ((bundle: FlowTreeBundle) => Promise<BundledFlowImportResponse>) | undefined;
}

interface BundleReviewState {
  readonly result: BundledFlowImportResponse;
  readonly root: FlowConfigFile;
}

/** Whether pasted JSON is a bundle rather than one flow file, as the daemon tells them apart. */
function isFlowBundleJson(rawJson: string): boolean {
  try {
    const value: unknown = JSON.parse(rawJson);
    return typeof value === 'object' && value !== null && ('root_flow_id' in value || 'flows' in value);
  } catch {
    return false;
  }
}

interface QuarantineReviewState {
  readonly result: ImportFlowResult;
  readonly config: FlowConfigFile;
  readonly asTemplate: boolean;
  readonly writeSwitchApprovals: Readonly<Record<string, boolean>>;
}

function forcePluginSwitchesOff(
  ov: AgentOverride | null | undefined,
  installedPlugins: readonly PluginListEntry[],
): AgentOverride | undefined {
  if (ov == null) return undefined;
  const legacy = extractLegacySwitchBooleans(ov, KNOWN_AGENT_OVERRIDE_KEYS);
  const migratedPlugins =
    Object.keys(legacy).length > 0
      ? migrateLegacySwitchBooleans(legacy, ov.plugins, installedPlugins)
      : ov.plugins;
  const plugins =
    migratedPlugins != null
      ? Object.fromEntries(
          Object.entries(migratedPlugins).map(([pid, entry]) => [
            pid,
            entry.switches != null
              ? {
                  ...entry,
                  switches: Object.fromEntries(
                    Object.entries(entry.switches).map(([sid, val]) => [
                      sid,
                      val && isPluginSwitchWritable(installedPlugins, pid, sid) ? false : val,
                    ]),
                  ),
                }
              : entry,
          ]),
        )
      : migratedPlugins;
  const cleanedEntries = Object.entries(ov).filter(([k, v]) => {
    if (KNOWN_AGENT_OVERRIDE_KEYS.has(k)) return true;
    return !(v === true && isLegacySwitchWritable(installedPlugins, k));
  });
  const base: AgentOverride = Object.fromEntries(cleanedEntries);
  return { ...base, ...(plugins != null ? { plugins } : {}) };
}

function applyWriteSwitchApprovals(
  review: QuarantineReviewState,
  installedPlugins: readonly PluginListEntry[],
): { readonly flow: FlowGraph; readonly config: FlowConfigFile } {
  const grantIds = new Set(review.result.quarantine?.requested_write_switch_node_ids ?? []);
  if (grantIds.size === 0) return { flow: review.result.flow, config: review.config };
  const originalById = new Map(review.config.agents.map((a) => [a.node_id, a.overrides]));
  const remainingUnapproved = [...grantIds].filter((id) => review.writeSwitchApprovals[id] !== true);
  const flow: FlowGraph = {
    ...review.result.flow,
    ...(review.result.flow.ui_meta != null
      ? {
          ui_meta: {
            ...review.result.flow.ui_meta,
            unapproved_write_switch_node_ids: remainingUnapproved.length > 0 ? remainingUnapproved : null,
          },
        }
      : {}),
    nodes: review.result.flow.nodes.map((node) => {
      if (!('Agent' in node.kind) || !grantIds.has(node.id)) return node;
      const approved = review.writeSwitchApprovals[node.id] === true;
      const nextOv = approved
        ? (originalById.get(node.id) ?? node.kind.Agent.overrides)
        : forcePluginSwitchesOff(node.kind.Agent.overrides, installedPlugins);
      return { ...node, kind: { Agent: { ...node.kind.Agent, ...(nextOv !== undefined ? { overrides: nextOv } : {}) } } };
    }),
  };
  const config: FlowConfigFile = {
    ...review.config,
    agents: review.config.agents.map((agent) => {
      if (!grantIds.has(agent.node_id)) return agent;
      const approved = review.writeSwitchApprovals[agent.node_id] === true;
      const nextOv = approved ? agent.overrides : forcePluginSwitchesOff(agent.overrides, installedPlugins);
      return { ...agent, ...(nextOv !== undefined ? { overrides: nextOv } : {}) };
    }),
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
    <section {...part('card')} data-testid={testId} className="space-y-2 rounded-lg border border-border bg-card p-3.5">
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
  readonly onToggleWriteSwitches: (nodeId: NodeId, approved: boolean) => void;
}): ReactElement | null {
  const { review, onJumpToEditor, onToggleWriteSwitches } = props;
  const { t } = useI18n();
  const quarantine = review.result.quarantine;
  if (quarantine === undefined) return null;
  const unresolvedAgents = quarantine.unresolved_agent_names ?? [];

  return (
    <div data-testid="flow-import-quarantine-checklist" className="space-y-4">
      <Alert variant="warning">
        <AlertTitle className="flex items-center gap-2">
          <Icon name="shield-alert" className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
          <span>{review.result.flow.name}</span>
          <Badge tone="warning">{t('flows.import.checklist')}</Badge>
        </AlertTitle>
        <AlertDescription className="text-foreground">{t('flows.import.checklistHint')}</AlertDescription>
      </Alert>
      {quarantine.unreviewed_code_node_ids.length > 0 ? (
        <QuarantineSection testId="quarantine-unreviewed-code-section" title={t('flows.import.codeNodes')} count={quarantine.unreviewed_code_node_ids.length}>
          <ul className="space-y-1.5">
            {quarantine.unreviewed_code_node_ids.map((nodeId) => (
              <li {...part('well')} key={nodeId} data-testid={`quarantine-code-node-${nodeId}`} className="flex items-center justify-between gap-2 rounded-md border border-border bg-muted/40 px-3 py-2 text-xs">
                <div className="flex min-w-0 items-center gap-2">
                  <span className="truncate font-medium text-foreground">{getNodeLabel(review.result.flow, nodeId)}</span>
                  <code className="truncate font-mono text-2xs text-muted-foreground">{nodeId}</code>
                  <Badge tone="neutral">{t('flows.import.disabled')}</Badge>
                </div>
                <Button variant="secondary" size="xs" onClick={onJumpToEditor} testId={`quarantine-jump-to-editor-${nodeId}`}>
                  <span>{t('flows.import.jump')}</span><Icon name="arrow-up-right" className="h-3 w-3" aria-hidden="true" />
                </Button>
              </li>
            ))}
          </ul>
        </QuarantineSection>
      ) : null}
      {quarantine.requested_write_switch_node_ids.length > 0 ? (
        <QuarantineSection testId="quarantine-write-switches-section" title={t('flows.import.writeSwitches')} count={quarantine.requested_write_switch_node_ids.length} hint={t('flows.import.writeSwitchesHint')}>
          <ul className="space-y-1.5">
            {quarantine.requested_write_switch_node_ids.map((nodeId) => {
              const approved = review.writeSwitchApprovals[nodeId] === true;
              return (
                <li {...part('well')} key={nodeId} className="rounded-md border border-border bg-muted/40 px-3 py-2">
                  <label className="flex cursor-pointer items-center gap-2.5 text-xs text-foreground">
                    <input {...part('checkbox', { state: { checked: approved } })} type="checkbox" data-testid={`quarantine-write-switch-checkbox-${nodeId}`} checked={approved} onChange={(e): void => { onToggleWriteSwitches(nodeId, e.currentTarget.checked); }} className="h-3.5 w-3.5 rounded-sm border-input bg-background accent-primary focus:ring-ring" />
                    <span className="font-medium">{getNodeLabel(review.result.flow, nodeId)}</span>
                    <code className="font-mono text-2xs text-muted-foreground">{nodeId}</code>
                    <Badge tone={approved ? 'success' : 'neutral'}>{t(approved ? 'flows.import.writeSwitchesOn' : 'flows.import.writeSwitchesOff')}</Badge>
                  </label>
                </li>
              );
            })}
          </ul>
        </QuarantineSection>
      ) : null}
      <NameSections envNames={quarantine.required_env_names} agentNames={unresolvedAgents} />
    </div>
  );
}

function NameSections(props: { readonly envNames: readonly string[]; readonly agentNames: readonly string[] }): ReactElement {
  const { envNames, agentNames } = props;
  const { t } = useI18n();
  return (
    <>
      {envNames.length > 0 ? (
        <QuarantineSection testId="quarantine-env-names-section" title={t('flows.import.envNames')} count={envNames.length} tone="neutral" hint={t('flows.import.envNamesHint')}>
          <ul className="flex flex-wrap gap-1.5">
            {envNames.map((envName) => (
              <li key={envName} data-testid={`quarantine-env-name-${envName}`}><Badge variant="outline" className="font-mono">{envName}</Badge></li>
            ))}
          </ul>
        </QuarantineSection>
      ) : null}
      {agentNames.length > 0 ? (
        <QuarantineSection testId="quarantine-unresolved-agents-section" title={t('flows.import.unresolvedAgents')} count={agentNames.length}>
          <ul className="flex flex-wrap gap-1.5">
            {agentNames.map((name) => (<li key={name}><Badge variant="outline" className="font-mono">{name}</Badge></li>))}
          </ul>
        </QuarantineSection>
      ) : null}
    </>
  );
}

/** One checklist for every flow of an imported bundle, each item naming its flow, and the flows renamed because their id or name was taken. */
function BundleReviewContent(props: { readonly result: BundledFlowImportResponse }): ReactElement {
  const { flows } = props.result;
  const { locale, t } = useI18n();
  const renamed = flows.flatMap((entry) => (entry.remap != null ? [entry.remap] : []));
  const itemsOf = (pick: (q: ImportQuarantineReport) => readonly string[]): readonly { readonly key: string; readonly flow: string; readonly nodeId: string }[] =>
    flows.flatMap((entry) => pick(entry.quarantine).map((nodeId) => ({ key: `${entry.flow_id}/${nodeId}`, flow: entry.name, nodeId })));
  const nodeList = (items: ReturnType<typeof itemsOf>, badge: string): ReactElement => (
    <ul className="space-y-1.5">
      {items.map((item) => (
        <li {...part('well')} key={item.key} data-testid={`bundle-quarantine-item-${item.key}`} className="flex items-center gap-2 rounded-md bg-muted/40 px-3 py-2 text-xs">
          <span className="truncate font-medium text-foreground">{item.flow}</span>
          <code className="truncate font-mono text-2xs text-muted-foreground">{item.nodeId}</code>
          <Badge tone="neutral">{badge}</Badge>
        </li>
      ))}
    </ul>
  );
  const code = itemsOf((q) => q.unreviewed_code_node_ids);
  const writeSwitches = itemsOf((q) => q.requested_write_switch_node_ids);
  const unique = (pick: (q: ImportQuarantineReport) => readonly string[]): readonly string[] => [...new Set(flows.flatMap((entry) => pick(entry.quarantine)))];
  return (
    <div data-testid="flow-import-bundle-review" className="space-y-4">
      <p className="text-xs tabular-nums text-muted-foreground">{t('flows.import.bundleDone', { count: formatNumber(flows.length, locale) })}</p>
      {renamed.length > 0 ? (
        <QuarantineSection testId="bundle-renamed-section" title={t('flows.import.renamed')} count={renamed.length} tone="neutral">
          <ul className="space-y-1">
            {renamed.map((remap) => (
              <li key={remap.from_flow_id} data-testid={`bundle-renamed-${remap.from_flow_id}`} className="text-xs text-foreground">
                {remap.from_name} <span className="text-muted-foreground">→</span> {remap.to_name}
              </li>
            ))}
          </ul>
        </QuarantineSection>
      ) : null}
      {code.length > 0 ? (
        <QuarantineSection testId="quarantine-unreviewed-code-section" title={t('flows.import.codeNodes')} count={code.length}>{nodeList(code, t('flows.import.disabled'))}</QuarantineSection>
      ) : null}
      {writeSwitches.length > 0 ? (
        <QuarantineSection testId="quarantine-write-switches-section" title={t('flows.import.writeSwitches')} count={writeSwitches.length} hint={t('flows.import.writeSwitchesBundleHint')}>{nodeList(writeSwitches, t('flows.import.writeSwitchesOff'))}</QuarantineSection>
      ) : null}
      <NameSections envNames={unique((q) => q.required_env_names)} agentNames={unique((q) => q.unresolved_agent_names ?? [])} />
    </div>
  );
}

function extractImportErrorMessages(err: unknown, t: (key: MessageKey) => string): readonly string[] {
  if (err instanceof FlowApiError) {
    if (err.validationErrors.length > 0) {
      const formatted = err.validationErrors.map((validationErr) =>
        validationErrorText(validationErr),
      );
      return err.message.trim().length > 0
        ? [err.message, ...formatted]
        : formatted;
    }
    return [
      err.message.trim().length > 0
        ? err.message
        : t('flows.import.rejected'),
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
      detail.length > 0 ? detail : t('flows.import.rejected'),
    ];
  }
  if (err instanceof Error && err.message.trim().length > 0) {
    return [err.message];
  }
  return [t('flows.import.failed')];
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
    onApproveWriteSwitches,
    onImportFlowBundle,
  } = props;

  const [rawJson, setRawJson] = useState<string>('');
  const [selectedFileName, setSelectedFileName] = useState<string | null>(null);
  const [asTemplate, setAsTemplate] = useState<boolean>(false);
  const [errors, setErrors] = useState<readonly string[]>([]);
  const { t } = useI18n();
  const installedPlugins = usePluginsStore((s) => s.installed);
  const [isSubmitting, setIsSubmitting] = useState<boolean>(false);
  const [quarantineReview, setQuarantineReview] =
    useState<QuarantineReviewState | null>(null);
  const [bundleReview, setBundleReview] = useState<BundleReviewState | null>(null);
  const isBundle = useMemo(() => isFlowBundleJson(rawJson), [rawJson]);
  const [renamed, setRenamed] = useState<{ readonly from: string; readonly to: string } | null>(null);

  const resetFormState = useCallback((): void => {
    setRawJson('');
    setSelectedFileName(null);
    setAsTemplate(false);
    setErrors([]);
    setQuarantineReview(null);
    setBundleReview(null);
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
        setErrors(extractImportErrorMessages(err, t));
      });
  };

  const openFlow = (flow: FlowGraph, config: FlowConfigFile, targetAsTemplate: boolean): void => {
    resetFormState();
    if (onOpenFlowInEditor !== undefined) {
      onOpenFlowInEditor(flow, config, targetAsTemplate);
    } else {
      onClose();
    }
  };

  const handleSubmitBundle = async (): Promise<void> => {
    const parsed = parseAndValidateFlowTreeBundleJson(rawJson);
    const root = parsed.ok ? parsed.bundle.flows.at(-1) : undefined;
    const importBundle = onImportFlowBundle ?? harnessClient?.importFlowTreeBundle;
    if (!parsed.ok || root === undefined || importBundle === undefined) {
      setErrors(parsed.ok ? [t('flows.import.bundleNeedsDaemon')] : parsed.errors);
      return;
    }
    setErrors([]);
    setIsSubmitting(true);
    try {
      const result = await importBundle(parsed.bundle);
      if (result.flows.some((entry) => entry.remap != null || hasQuarantineItems(entry.quarantine))) {
        setBundleReview({ result, root });
      } else {
        openFlow(result.flow, root, false);
      }
    } catch (err: unknown) {
      setErrors(extractImportErrorMessages(err, t));
    } finally {
      setIsSubmitting(false);
    }
  };

  const handleSubmit = async (): Promise<void> => {
    if (isSubmitting) {
      return;
    }
    if (isBundle) {
      await handleSubmitBundle();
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
        importResult = res ?? { flow: resolvedGraph, quarantine: deriveQuarantineReportFromFlowConfig(resolvedConfig, resolvedGraph, undefined, installedPlugins) };
      } else if (harnessClient?.importFlowConfigWithReport !== undefined) {
        importResult = await harnessClient.importFlowConfigWithReport(resolvedConfig, asTemplate);
      } else if (harnessClient?.importFlowConfig !== undefined) {
        const flow = await harnessClient.importFlowConfig(resolvedConfig, asTemplate);
        importResult = { flow, quarantine: deriveQuarantineReportFromFlowConfig(resolvedConfig, flow, undefined, installedPlugins) };
      } else {
        importResult = { flow: resolvedGraph, quarantine: deriveQuarantineReportFromFlowConfig(resolvedConfig, resolvedGraph, undefined, installedPlugins) };
      }
      const renamedFrom = importResult.renamed_from
        ?? (importResult.flow.name !== resolvedConfig.name ? resolvedConfig.name : undefined);
      const rename = renamedFrom !== undefined ? { from: renamedFrom, to: importResult.flow.name } : null;
      if (hasQuarantineItems(importResult.quarantine)) {
        setQuarantineReview({ result: importResult, config: resolvedConfig, asTemplate, writeSwitchApprovals: {} });
        setRenamed(rename);
      } else if (rename !== null) {
        setRenamed(rename);
      } else {
        resetFormState();
        onClose();
      }
    } catch (err: unknown) {
      setErrors(extractImportErrorMessages(err, t));
    } finally {
      setIsSubmitting(false);
    }
  };

  const handleJumpToEditor = (): void => {
    if (bundleReview !== null) {
      openFlow(bundleReview.result.flow, bundleReview.root, false);
      return;
    }
    if (quarantineReview === null) {
      return;
    }
    const { flow, config } = applyWriteSwitchApprovals(quarantineReview, installedPlugins);
    openFlow(flow, config, quarantineReview.asTemplate);
  };

  const inSingleReview = quarantineReview !== null && quarantineReview.result.quarantine !== undefined;
  const inQuarantineMode = bundleReview !== null || inSingleReview;
  const importedRenamed = renamed !== null && !inQuarantineMode;
  const renameNotice = renamed === null ? null : (
    <p {...part('well')} data-testid="flow-import-renamed-notice" className="rounded-md border border-border bg-muted px-3 py-2 text-xs text-foreground">
      {t('flows.import.renamedNotice', { to: renamed.to, from: renamed.from })}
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
      <div {...part('dialog', { state: 'open' })} className="flex max-h-[88vh] w-full max-w-2xl flex-col overflow-hidden rounded-xl border border-border bg-popover text-popover-foreground shadow-pop">
        <div className="flex items-start justify-between gap-3 border-b border-border px-5 py-3.5">
          <div className="min-w-0">
            <h2
              id="flow-import-modal-title"
              className="truncate text-sm font-semibold tracking-tight text-popover-foreground"
            >
              {t(bundleReview !== null ? 'flows.import.reviewFlows' : inQuarantineMode ? 'flows.import.reviewPermissions' : 'flows.import.title')}
            </h2>
            <p className="truncate text-xs text-muted-foreground">
              {t(inQuarantineMode ? 'flows.import.quarantineHint' : 'flows.import.description')}
            </p>
          </div>

          <button
            {...part('button', { variant: 'ghost', size: 'icon-sm', state: { disabled: isSubmitting } })}
            type="button"
            aria-label={t('flows.import.close')}
            data-testid="flow-import-close"
            disabled={isSubmitting}
            onClick={handleClose}
            className="inline-flex size-7 shrink-0 cursor-pointer items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50 disabled:opacity-50"
          >
            <Icon name="x" className="h-4 w-4" aria-hidden="true" />
          </button>
        </div>

        <div className="min-h-0 flex-1 space-y-5 overflow-y-auto px-5 py-4">
          {renameNotice}
          {bundleReview !== null ? (
            <BundleReviewContent result={bundleReview.result} />
          ) : importedRenamed ? null : inSingleReview ? (
            <QuarantineChecklistContent
              review={quarantineReview}
              onJumpToEditor={handleJumpToEditor}
              onToggleWriteSwitches={(nodeId, checked): void => {
                setQuarantineReview((prev) =>
                  prev === null ? null : { ...prev, writeSwitchApprovals: { ...prev.writeSwitchApprovals, [nodeId]: checked } },
                );
                void onApproveWriteSwitches?.(quarantineReview.result.flow, nodeId, checked);
              }}
            />
          ) : (
            <>
          {errors.length > 0 ? (
            <ErrorBanner
              title={t('flows.import.invalid')}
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
              {t('flows.import.loadFile')}
            </label>
            <div className="flex flex-wrap items-center gap-2.5">
              <input
                {...part('field', { size: 'sm', state: { disabled: isSubmitting } })}
                id="flow-import-file-input"
                type="file"
                accept=".json,application/json"
                data-testid="flow-import-file-input"
                disabled={isSubmitting}
                onChange={handleFileChange}
                className="min-w-0 flex-1 text-xs text-muted-foreground file:mr-3 file:h-8 file:cursor-pointer file:rounded-md file:border-0 file:bg-secondary file:px-3 file:text-xs file:font-medium file:text-secondary-foreground hover:file:bg-accent"
              />
              {selectedFileName !== null ? (
                <span className="truncate font-mono text-2xs text-foreground">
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
              {t('flows.import.paste')}
            </label>
            <textarea
              {...part('field', { state: { disabled: isSubmitting } })}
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

          {isBundle ? null : <label className="inline-flex cursor-pointer items-center gap-2 text-xs text-popover-foreground">
            <input
              {...part('checkbox', { state: { checked: asTemplate, disabled: isSubmitting } })}
              type="checkbox"
              data-testid="flow-import-as-template"
              checked={asTemplate}
              disabled={isSubmitting}
              onChange={(event): void => {
                setAsTemplate(event.currentTarget.checked);
              }}
              className="h-3.5 w-3.5 rounded-sm border-input bg-background accent-primary focus:ring-ring"
            />
            <span>{t('flows.import.asTemplate')}</span>
          </label>}
            </>
          )}
        </div>

        <div className="flex items-center justify-end gap-2 border-t border-border px-5 py-3">
          {importedRenamed ? (
            <Button variant="primary" size="md" onClick={handleClose} testId="flow-import-done"><span>{t('flows.import.done')}</span></Button>
          ) : inQuarantineMode ? (
            <>
              <Button variant="secondary" size="md" onClick={handleClose} testId="quarantine-close"><span>{t('ui.common.close')}</span></Button>
              <Button variant="primary" size="md" onClick={handleJumpToEditor} testId="quarantine-review-in-flow"><span>{t('flows.import.reviewInFlow')}</span><Icon name="arrow-up-right" className="h-3.5 w-3.5" aria-hidden="true" /></Button>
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
            <span>{t('ui.common.cancel')}</span>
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
            <Icon name="upload" className="h-3.5 w-3.5" aria-hidden="true" />
            <span>
              {t(isSubmitting ? 'flows.import.importing' : isBundle ? 'flows.import.flows' : asTemplate ? 'flows.import.template' : 'flows.import.flow')}
            </span>
          </Button>
            </>
          )}
        </div>
      </div>
    </div>
  );
}
