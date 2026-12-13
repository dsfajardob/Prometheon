import { useCallback, useEffect, useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import type { FlowConfigFileDocument, FlowGraph } from '@prometheon/contracts';
import { turnRoundFlowEngine } from '@prometheon/domain';
import { Badge, Button } from '@prometheon/ui';
import { Check, Copy, Download, FileCode2, X } from 'lucide-react';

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

  const configDocument = useMemo<FlowConfigFileDocument>(
    () => turnRoundFlowEngine.buildConfigFileDocument(graph),
    [graph],
  );

  const currentExportKey = `${configDocument.flow_id}:${configDocument.raw_json}`;
  const exported = isOpen && exportedFlowKey === currentExportKey;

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
        handleClose();
      }
    };
    window.addEventListener('keydown', handleKeyDown);
    return (): void => {
      window.removeEventListener('keydown', handleKeyDown);
    };
  }, [isOpen, handleClose]);

  if (!isOpen) {
    return null;
  }

  const handleCopyJson = (): void => {
    if (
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
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/75 p-4 backdrop-blur-xs"
    >
      <div className="flex max-h-[85vh] w-full max-w-3xl flex-col rounded-xl border border-zinc-800 bg-[#121215] text-zinc-100 shadow-2xl">
        <div className="flex items-center justify-between gap-3 border-b border-zinc-800/80 px-5 py-3.5">
          <div className="flex min-w-0 items-center gap-2.5">
            <FileCode2
              className="h-4 w-4 shrink-0 text-sky-400"
              aria-hidden="true"
            />
            <div className="min-w-0">
              <h2
                id="flow-config-modal-title"
                className="truncate text-sm font-semibold text-zinc-100"
              >
                Declarative Flow Config JSON
              </h2>
              <p className="truncate font-mono text-[11px] text-zinc-400">
                {`${configDocument.file_path} -> ${configDocument.engine_class}`}
              </p>
            </div>
          </div>

          <div className="flex shrink-0 items-center gap-2">
            <Badge tone="neutral">{configDocument.engine_class}</Badge>
            {exported ? (
              <Badge tone="success" testId="flow-config-exported-badge">
                Exported
              </Badge>
            ) : null}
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
              variant="secondary"
              size="sm"
              onClick={handleCopyJson}
              testId="flow-config-copy-json"
            >
              {copied ? (
                <Check className="h-3.5 w-3.5 text-emerald-400" />
              ) : (
                <Copy className="h-3.5 w-3.5" />
              )}
              <span>{copied ? 'Copied' : 'Copy JSON'}</span>
            </Button>
            <button
              type="button"
              aria-label="Close config JSON modal"
              data-testid="flow-config-close"
              onClick={handleClose}
              className="rounded-md p-1 text-zinc-400 transition-colors hover:bg-zinc-800 hover:text-zinc-100"
            >
              <X className="h-4 w-4" aria-hidden="true" />
            </button>
          </div>
        </div>

        <div className="min-h-0 flex-1 overflow-auto bg-[#0b0b0d] p-4">
          <pre
            data-testid="flow-config-json-content"
            className="font-mono text-[11px] leading-relaxed text-zinc-200 whitespace-pre-wrap break-words"
          >
            {configDocument.raw_json}
          </pre>
        </div>
      </div>
    </div>
  );
}
