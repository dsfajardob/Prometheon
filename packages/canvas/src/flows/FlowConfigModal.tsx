import { useCallback, useEffect, useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import type { FlowConfigFileDocument, FlowGraph } from '@prometheon/contracts';
import { turnRoundFlowEngine } from '@prometheon/domain';
import { Badge, Button } from '@prometheon/ui';
import { Check, Copy, Download, X } from 'lucide-react';

export interface FlowConfigModalProps {
  readonly isOpen: boolean;
  readonly graph: FlowGraph;
  readonly onClose: () => void;
}

export function FlowConfigModal(
  props: FlowConfigModalProps,
): ReactElement | null {
  const { isOpen, graph, onClose } = props;
  const [copied, setCopied] = useState<boolean>(false);
  const [exportedFlowKey, setExportedFlowKey] = useState<string | null>(null);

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
  const currentExportKey =
    configDocument !== null
      ? `${configDocument.flow_id}:${configDocument.raw_json}`
      : null;
  const exported =
    isOpen && currentExportKey !== null && exportedFlowKey === currentExportKey;

  const handleClose = useCallback((): void => {
    setCopied(false);
    setExportedFlowKey(null);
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
    if (
      configDocument !== null &&
      typeof navigator !== 'undefined' &&
      navigator.clipboard !== undefined &&
      typeof navigator.clipboard.writeText === 'function'
    ) {
      void navigator.clipboard.writeText(configDocument.raw_json).then(() => {
        setCopied(true);
        setTimeout(() => {
          setCopied(false);
        }, 1500);
      });
    }
  };

  const handleExportJson = (): void => {
    if (configDocument === null) {
      return;
    }
    if (
      typeof URL !== 'undefined' &&
      typeof URL.createObjectURL === 'function'
    ) {
      const blob = new Blob([configDocument.raw_json], {
        type: 'application/json',
      });
      const objectUrl = URL.createObjectURL(blob);
      const anchor = document.createElement('a');
      anchor.href = objectUrl;
      anchor.download = `${configDocument.flow_id}.json`;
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
      <div className="flex max-h-[85vh] w-full max-w-3xl flex-col overflow-hidden rounded-xl border border-border bg-popover text-popover-foreground shadow-pop">
        <div className="flex items-center justify-between gap-3 border-b border-border px-5 py-3.5">
          <div className="min-w-0">
            <h2
              id="flow-config-modal-title"
              className="truncate text-sm font-semibold tracking-tight text-popover-foreground"
            >
              Flow config JSON
            </h2>
            {configDocument !== null ? (
              <p
                title={`${configDocument.file_path} → ${configDocument.engine_class}`}
                className="truncate font-mono text-[11px] text-muted-foreground"
              >
                {`${configDocument.file_path} → ${configDocument.engine_class}`}
              </p>
            ) : null}
          </div>

          <div className="flex shrink-0 items-center gap-1.5">
            {exported ? (
              <Badge tone="success" testId="flow-config-exported-badge">
                Exported
              </Badge>
            ) : null}
            {configDocument !== null ? (
              <>
                <Button
                  variant="secondary"
                  size="sm"
                  onClick={handleExportJson}
                  testId="flow-config-export-json"
                >
                  <Download className="h-3.5 w-3.5" aria-hidden="true" />
                  <span>Export .json</span>
                </Button>
                <Button
                  variant="ghost"
                  size="sm"
                  onClick={handleCopyJson}
                  testId="flow-config-copy-json"
                >
                  {copied ? (
                    <Check className="h-3.5 w-3.5 text-status-success" />
                  ) : (
                    <Copy className="h-3.5 w-3.5" />
                  )}
                  <span>{copied ? 'Copied' : 'Copy JSON'}</span>
                </Button>
              </>
            ) : null}
            <button
              type="button"
              aria-label="Close config JSON modal"
              data-testid="flow-config-close"
              onClick={handleClose}
              className="inline-flex size-7 cursor-pointer items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
            >
              <X className="h-4 w-4" aria-hidden="true" />
            </button>
          </div>
        </div>

        <div className="min-h-0 flex-1 overflow-auto bg-muted/60 px-5 py-4">
          {configDocument !== null ? (
            <pre
              data-testid="flow-config-json-content"
              className="font-mono text-[11px] leading-relaxed whitespace-pre-wrap break-words text-foreground"
            >
              {configDocument.raw_json}
            </pre>
          ) : (
            <p
              data-testid="flow-config-json-error"
              role="alert"
              className="rounded-md border border-status-error/30 bg-status-error/10 px-3.5 py-2.5 text-xs text-status-error"
            >
              {buildResult.error}
            </p>
          )}
        </div>
      </div>
    </div>
  );
}
