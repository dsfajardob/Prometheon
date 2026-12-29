import { useCallback, useEffect, useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import type { FlowConfigFileDocument, FlowGraph, FlowTreeBundle } from '@prometheon/contracts';
import {
  scanFlowConfigExportWarnings,
  turnRoundFlowEngine,
} from '@prometheon/domain';
import type {
  ExportSecretWarning,
  HarnessConfigApiClient,
} from '@prometheon/domain';
import { Alert, AlertDescription, AlertTitle, Badge, Button, Icon, formatNumber, part, useI18n } from '@prometheon/ui';

export interface FlowConfigModalProps {
  readonly isOpen: boolean;
  readonly graph: FlowGraph;
  readonly onClose: () => void;
  readonly harnessClient?: HarnessConfigApiClient | undefined;
  readonly secretWarnings?: readonly ExportSecretWarning[] | undefined;
}

function mergeSecretWarnings(
  ...lists: readonly (readonly ExportSecretWarning[] | undefined)[]
): readonly ExportSecretWarning[] {
  const seen = new Set<string>();
  const merged: ExportSecretWarning[] = [];
  for (const list of lists) {
    for (const warning of list ?? []) {
      const key = `${warning.location}:${warning.pattern_id}`;
      if (seen.has(key)) continue;
      seen.add(key);
      merged.push(warning);
    }
  }
  return merged;
}

export function FlowConfigModal(
  props: FlowConfigModalProps,
): ReactElement | null {
  const { isOpen, graph, onClose, harnessClient, secretWarnings } = props;
  const [copied, setCopied] = useState<boolean>(false);
  const { locale, t } = useI18n();
  const [exportedFlowKey, setExportedFlowKey] = useState<string | null>(null);
  const [acknowledgedKey, setAcknowledgedKey] = useState<string | null>(null);
  const [serverWarnings, setServerWarnings] = useState<{
    readonly key: string;
    readonly items: readonly ExportSecretWarning[];
  } | null>(null);

  const buildResult = useMemo<{
    readonly doc: FlowConfigFileDocument | null;
    readonly error: string | null;
  }>(() => {
    if (!isOpen) {
      return { doc: null, error: null };
    }
    try {
      return {
        doc: turnRoundFlowEngine.buildConfigFileDocument(graph),
        error: null,
      };
    } catch (err: unknown) {
      return {
        doc: null,
        error: err instanceof Error ? err.message : String(err),
      };
    }
  }, [isOpen, graph]);

  const configDocument = buildResult.doc;
  // A flow that runs other flows is exported with all of them, as one bundle the import takes back.
  const exportBundle = harnessClient?.exportFlowTreeBundle;
  const bundleFlowId =
    isOpen && configDocument !== null && !configDocument.is_template && exportBundle !== undefined &&
    graph.nodes.some((node) => 'SubFlow' in node.kind)
      ? configDocument.flow_id
      : null;
  const [bundleState, setBundleState] = useState<{
    readonly flowId: string;
    readonly bundle: FlowTreeBundle | null;
    readonly error: string | null;
  } | null>(null);
  const bundle = bundleFlowId !== null && bundleState?.flowId === bundleFlowId ? bundleState : null;
  // A bundle the daemon cannot give (a flow not saved yet) leaves this flow's own file, said so.
  const isBundleExport = bundleFlowId !== null && bundle?.error == null;
  const bundleJson = bundle?.bundle != null ? JSON.stringify(bundle.bundle, null, 2) : null;
  const exportJson = isBundleExport ? bundleJson : (configDocument?.raw_json ?? null);
  const currentExportKey =
    configDocument !== null && exportJson !== null
      ? `${configDocument.flow_id}:${exportJson}`
      : null;
  const exported =
    isOpen && currentExportKey !== null && exportedFlowKey === currentExportKey;
  const isAcknowledged =
    currentExportKey !== null && acknowledgedKey === currentExportKey;

  useEffect(() => {
    if (!isOpen || configDocument === null || currentExportKey === null || harnessClient === undefined) {
      return undefined;
    }
    const fetchDoc = configDocument.is_template
      ? harnessClient.getFlowTemplateConfigFile
      : harnessClient.getFlowConfigFile;
    if (fetchDoc === undefined) {
      return undefined;
    }
    let cancelled = false;
    void fetchDoc(configDocument.flow_id)
      .then((doc) => {
        if (!cancelled && doc.secret_warnings !== undefined && doc.secret_warnings !== null && doc.secret_warnings.length > 0) {
          setServerWarnings({ key: currentExportKey, items: doc.secret_warnings });
        }
      })
      .catch(() => undefined);
    return (): void => {
      cancelled = true;
    };
  }, [isOpen, configDocument, currentExportKey, harnessClient]);

  useEffect(() => {
    if (bundleFlowId === null || exportBundle === undefined) {
      return undefined;
    }
    let cancelled = false;
    void exportBundle(bundleFlowId)
      .then((value) => {
        if (!cancelled) setBundleState({ flowId: bundleFlowId, bundle: value, error: null });
      })
      .catch((err: unknown) => {
        if (!cancelled) setBundleState({ flowId: bundleFlowId, bundle: null, error: err instanceof Error ? err.message : String(err) });
      });
    return (): void => {
      cancelled = true;
    };
  }, [bundleFlowId, exportBundle]);

  const warnings = useMemo<readonly ExportSecretWarning[]>(() => {
    if (!isOpen || configDocument === null) {
      return [];
    }
    if (isBundleExport) {
      return mergeSecretWarnings(secretWarnings, bundle?.bundle?.secret_warnings);
    }
    const localWarnings = scanFlowConfigExportWarnings(configDocument.config);
    const fetchedWarnings =
      serverWarnings !== null && serverWarnings.key === currentExportKey
        ? serverWarnings.items
        : undefined;
    return mergeSecretWarnings(secretWarnings, fetchedWarnings, localWarnings);
  }, [isOpen, configDocument, secretWarnings, serverWarnings, currentExportKey, isBundleExport, bundle]);

  const exportBlocked = exportJson === null || (warnings.length > 0 && !isAcknowledged);

  const handleClose = useCallback((): void => {
    setCopied(false);
    setExportedFlowKey(null);
    setAcknowledgedKey(null);
    setServerWarnings(null);
    setBundleState(null);
    onClose();
  }, [onClose]);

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

  const handleCopyJson = (): void => {
    if (exportBlocked) {
      return;
    }
    if (
      exportJson !== null &&
      typeof navigator !== 'undefined' &&
      navigator.clipboard !== undefined &&
      typeof navigator.clipboard.writeText === 'function'
    ) {
      void navigator.clipboard.writeText(exportJson).then(() => {
        setCopied(true);
        setTimeout(() => {
          setCopied(false);
        }, 1500);
      });
    }
  };

  const handleExportJson = (): void => {
    if (configDocument === null || exportJson === null || exportBlocked) {
      return;
    }
    if (
      typeof URL !== 'undefined' &&
      typeof URL.createObjectURL === 'function'
    ) {
      const blob = new Blob([exportJson], {
        type: 'application/json',
      });
      const objectUrl = URL.createObjectURL(blob);
      const anchor = document.createElement('a');
      anchor.href = objectUrl;
      anchor.download = `${configDocument.flow_id}${isBundleExport ? '.bundle' : ''}.json`;
      document.body.append(anchor);
      anchor.click();
      anchor.remove();
      if (typeof URL.revokeObjectURL === 'function') {
        URL.revokeObjectURL(objectUrl);
      }
    }
    setExportedFlowKey(currentExportKey);
  };

  return (
    <div
      data-testid="flow-config-json-modal"
      role="dialog"
      aria-modal="true"
      aria-labelledby="flow-config-modal-title"
      className="fixed inset-0 z-50 flex items-center justify-center bg-scrim p-4 backdrop-blur-xs"
    >
      <div {...part('dialog', { state: 'open' })} className="flex max-h-[85vh] w-full max-w-3xl flex-col overflow-hidden rounded-xl border border-border bg-popover text-popover-foreground shadow-pop">
        <div className="flex items-center justify-between gap-3 border-b border-border px-5 py-3.5">
          <div className="min-w-0">
            <h2
              id="flow-config-modal-title"
              className="truncate text-sm font-semibold tracking-tight text-popover-foreground"
            >
              {t('flows.config.title')}
            </h2>
            {bundle !== null ? (
              <p data-testid="flow-config-bundle-note" title={bundle.error ?? undefined} className="truncate text-2xs tabular-nums text-muted-foreground">
                {bundle.bundle !== null
                  ? t(bundle.bundle.flows.length === 2 ? 'flows.config.bundle.one' : 'flows.config.bundle.other', { count: formatNumber(bundle.bundle.flows.length - 1, locale) })
                  : t('flows.config.bundleFailed', { error: bundle.error ?? '' })}
              </p>
            ) : configDocument !== null ? (
              <p
                title={`${configDocument.file_path} → ${configDocument.engine_class}`}
                className="truncate font-mono text-2xs text-muted-foreground"
              >
                {`${configDocument.file_path} → ${configDocument.engine_class}`}
              </p>
            ) : null}
          </div>

          <div className="flex shrink-0 items-center gap-1.5">
            {exported ? (
              <Badge tone="success" testId="flow-config-exported-badge">
                {t('flows.config.exported')}
              </Badge>
            ) : null}
            {configDocument !== null ? (
              <>
                <Button
                  variant="secondary"
                  size="sm"
                  disabled={exportBlocked}
                  onClick={handleExportJson}
                  testId="flow-config-export-json"
                >
                  <Icon name="download" className="h-3.5 w-3.5" aria-hidden="true" />
                  <span>{t('flows.config.export')}</span>
                </Button>
                <Button
                  variant="ghost"
                  size="sm"
                  disabled={exportBlocked}
                  onClick={handleCopyJson}
                  testId="flow-config-copy-json"
                >
                  {copied ? (
                    <Icon name="check" className="h-3.5 w-3.5 text-status-success" />
                  ) : (
                    <Icon name="copy" className="h-3.5 w-3.5" />
                  )}
                  <span>{t(copied ? 'flows.config.copied' : 'flows.config.copy')}</span>
                </Button>
              </>
            ) : null}
            <button
              {...part('button', { variant: 'ghost', size: 'icon-sm' })}
              type="button"
              aria-label={t('flows.config.close')}
              data-testid="flow-config-close"
              onClick={handleClose}
              className="inline-flex size-7 cursor-pointer items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
            >
              <Icon name="x" className="h-4 w-4" aria-hidden="true" />
            </button>
          </div>
        </div>

        {warnings.length > 0 ? (
          <div className="border-b border-border px-5 py-3">
            <Alert variant="warning" testId="flow-config-secret-warnings">
              <AlertTitle className="flex items-center gap-2">
                <Icon name="alert-triangle" className="h-3.5 w-3.5 shrink-0" aria-hidden="true" />
                <span>{t('flows.config.secretTitle')}</span>
                <Badge tone="warning" className="tabular-nums">
                  {warnings.length}
                </Badge>
              </AlertTitle>
              <AlertDescription className="space-y-2 text-foreground">
                <p>
                  {t('flows.config.secretBody')}
                </p>
                <ul className="space-y-1">
                  {warnings.map((warning, idx) => (
                    <li
                      key={`${warning.location}:${warning.pattern_id}`}
                      data-testid={`flow-config-secret-warning-${String(idx)}`}
                      className="flex flex-wrap items-center gap-1.5 text-xs"
                    >
                      <code {...part('code')} className="rounded-sm bg-muted px-1.5 py-0.5 font-mono text-2xs text-foreground">
                        {warning.location}
                      </code>
                      <Badge tone="warning">{warning.pattern_id}</Badge>
                      <span className="text-muted-foreground">{warning.message}</span>
                    </li>
                  ))}
                </ul>
                <label className="inline-flex cursor-pointer items-center gap-2 pt-1 text-xs font-medium text-foreground">
                  <input
                    {...part('checkbox', { state: { checked: isAcknowledged } })}
                    type="checkbox"
                    data-testid="flow-config-acknowledge-secrets"
                    checked={isAcknowledged}
                    onChange={(event): void => {
                      setAcknowledgedKey(
                        event.currentTarget.checked ? currentExportKey : null,
                      );
                    }}
                    className="h-3.5 w-3.5 rounded-sm border-input bg-background accent-primary focus:ring-ring"
                  />
                  <span>{t('flows.config.secretAck')}</span>
                </label>
              </AlertDescription>
            </Alert>
          </div>
        ) : null}

        <div className="min-h-0 flex-1 overflow-auto bg-muted/60 px-5 py-4">
          {exportJson !== null ? (
            <pre
              data-testid="flow-config-json-content"
              className="font-mono text-2xs leading-relaxed whitespace-pre-wrap break-words text-foreground"
            >
              {exportJson}
            </pre>
          ) : configDocument !== null ? (
            <p className="text-xs text-muted-foreground">{t('flows.config.gathering')}</p>
          ) : (
            <p
              data-testid="flow-config-json-error"
              role="alert"
              className="rounded-md bg-status-error/10 px-3.5 py-2 text-xs text-status-error"
            >
              {buildResult.error}
            </p>
          )}
        </div>
      </div>
    </div>
  );
}
