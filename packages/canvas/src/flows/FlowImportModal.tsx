import { useCallback, useEffect, useState } from 'react';
import type { ChangeEvent, ReactElement } from 'react';
import type { FlowConfigFile, FlowGraph } from '@prometheon/contracts';
import {
  FlowApiError,
  Spec002ApiError,
  defaultDefinitionRegistry,
  formatValidationError,
} from '@prometheon/domain';
import { Button, ErrorBanner } from '@prometheon/ui';
import { FileCode2, Upload, X } from 'lucide-react';

export interface FlowImportModalProps {
  readonly isOpen: boolean;
  readonly onClose: () => void;
  readonly onImportValidatedFlow?:
    | ((
        config: FlowConfigFile,
        graph: FlowGraph,
        asTemplate: boolean,
      ) => void | Promise<void>)
    | undefined;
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
  const { isOpen, onClose, onImportValidatedFlow } = props;

  const [rawJson, setRawJson] = useState<string>('');
  const [selectedFileName, setSelectedFileName] = useState<string | null>(null);
  const [asTemplate, setAsTemplate] = useState<boolean>(false);
  const [errors, setErrors] = useState<readonly string[]>([]);
  const [isSubmitting, setIsSubmitting] = useState<boolean>(false);

  const handleClose = useCallback((): void => {
    if (isSubmitting) {
      return;
    }
    setRawJson('');
    setSelectedFileName(null);
    setAsTemplate(false);
    setErrors([]);
    onClose();
  }, [isSubmitting, onClose]);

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

    const result = defaultDefinitionRegistry.registerFlowJson(rawJson, {
      asTemplate,
    });
    if (!result.ok) {
      setErrors(result.errors);
      return;
    }

    setErrors([]);
    setIsSubmitting(true);
    try {
      await onImportValidatedFlow?.(result.config, result.graph, asTemplate);
      setRawJson('');
      setSelectedFileName(null);
      setAsTemplate(false);
      onClose();
    } catch (err: unknown) {
      setErrors(extractImportErrorMessages(err));
    } finally {
      setIsSubmitting(false);
    }
  };

  return (
    <div
      data-testid="flow-import-json-modal"
      role="dialog"
      aria-modal="true"
      aria-labelledby="flow-import-modal-title"
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/75 p-4 backdrop-blur-xs"
    >
      <div className="flex max-h-[88vh] w-full max-w-2xl flex-col rounded-xl border border-zinc-800 bg-[#121215] text-zinc-100 shadow-2xl">
        <div className="flex items-center justify-between gap-3 border-b border-zinc-800/80 px-5 py-3.5">
          <div className="flex min-w-0 items-center gap-2.5">
            <FileCode2
              className="h-4 w-4 shrink-0 text-sky-400"
              aria-hidden="true"
            />
            <div className="min-w-0">
              <h2
                id="flow-import-modal-title"
                className="truncate text-sm font-semibold text-zinc-100"
              >
                Import Declarative Flow JSON
              </h2>
              <p className="truncate text-xs text-zinc-400">
                Upload or paste a schema-validated FlowConfigFile (.json) with
                turns, rounds, agents, and connections.
              </p>
            </div>
          </div>

          <button
            type="button"
            aria-label="Close import JSON modal"
            data-testid="flow-import-close"
            disabled={isSubmitting}
            onClick={handleClose}
            className="rounded-md p-1 text-zinc-400 transition-colors hover:bg-zinc-800 hover:text-zinc-100 disabled:opacity-50"
          >
            <X className="h-4 w-4" aria-hidden="true" />
          </button>
        </div>

        <div className="min-h-0 flex-1 space-y-4 overflow-y-auto px-5 py-4">
          {errors.length > 0 ? (
            <ErrorBanner
              title="Invalid Flow Definition"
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
              className="block text-xs font-medium text-zinc-200"
            >
              Load .json file
            </label>
            <div className="flex flex-wrap items-center gap-2.5 rounded-lg border border-zinc-800 bg-[#0b0b0d] px-3 py-2">
              <Upload
                className="h-3.5 w-3.5 shrink-0 text-zinc-400"
                aria-hidden="true"
              />
              <input
                id="flow-import-file-input"
                type="file"
                accept=".json,application/json"
                data-testid="flow-import-file-input"
                disabled={isSubmitting}
                onChange={handleFileChange}
                className="min-w-0 flex-1 text-xs text-zinc-300 file:mr-3 file:cursor-pointer file:rounded-md file:border file:border-zinc-700 file:bg-zinc-900 file:px-2.5 file:py-1 file:text-xs file:font-medium file:text-zinc-100 hover:file:bg-zinc-800"
              />
              {selectedFileName !== null ? (
                <span className="truncate font-mono text-[11px] text-sky-300">
                  {selectedFileName}
                </span>
              ) : null}
            </div>
          </div>

          <div className="space-y-1.5">
            <label
              htmlFor="flow-import-json-textarea"
              className="block text-xs font-medium text-zinc-200"
            >
              Raw FlowConfigFile JSON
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
              className="w-full rounded-lg border border-zinc-800 bg-[#0b0b0d] p-3 font-mono text-xs leading-relaxed text-zinc-100 placeholder:text-zinc-600 focus:border-zinc-600 focus:outline-none"
            />
          </div>

          <label className="inline-flex cursor-pointer items-center gap-2 text-xs text-zinc-200">
            <input
              type="checkbox"
              data-testid="flow-import-as-template"
              checked={asTemplate}
              disabled={isSubmitting}
              onChange={(event): void => {
                setAsTemplate(event.currentTarget.checked);
              }}
              className="h-3.5 w-3.5 rounded border-zinc-700 bg-[#0b0b0d] text-sky-400 focus:ring-sky-500"
            />
            <span>Import as reusable template</span>
          </label>
        </div>

        <div className="flex items-center justify-end gap-2 border-t border-zinc-800/80 px-5 py-3">
          <Button
            variant="ghost"
            size="sm"
            onClick={handleClose}
            disabled={isSubmitting}
            testId="flow-import-cancel"
          >
            <span>Cancel</span>
          </Button>
          <Button
            variant="primary"
            size="sm"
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
                  ? 'Import Template'
                  : 'Import Flow'}
            </span>
          </Button>
        </div>
      </div>
    </div>
  );
}
