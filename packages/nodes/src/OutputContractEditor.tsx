import { useState } from 'react';
import type { ReactElement } from 'react';
import {
  ALL_OUTPUT_KINDS,
  isSafeRelativePath,
  parseDelimitedList,
  validateDataFields,
} from '@prometheon/contracts';
import type { DataFieldDef, OutputKind } from '@prometheon/contracts';
import { FieldErrorText, NativeSelect } from '@prometheon/ui';
import type { NativeSelectOption } from '@prometheon/ui';
import { joinClassNames } from './classNames';
import { DataFieldsEditor } from './agentForm/DataFieldsEditor';
import { INPUT_BASE_CLASS } from './agentForm/shared';

const KIND_DESCRIPTIONS: Readonly<Record<OutputKind, string>> = {
  Any: 'Unconstrained raw CLI harness output (text, code, files, or JSON).',
  Text: 'Produces markdown or text documents (e.g. specs, reports, summaries).',
  Code: "Commits on the card's branch",
  Data: 'Produces structured JSON data for downstream planning or routing steps.',
  Verdict: 'Emits an Approve / Reject review verdict for loop quality gates.',
  Asset: 'Produces binary or media deliverables (images, 3D models, videos, audio).',
  Cards: 'Emits structured Kanban board task cards.',
};

function parseOutputKind(raw: string): OutputKind {
  return ALL_OUTPUT_KINDS.find((k) => k === raw) ?? 'Text';
}

function getLiveExpectedFilesError(raw: string): string | undefined {
  const invalid = parseDelimitedList(raw).find((entry) => !isSafeRelativePath(entry));
  return invalid !== undefined
    ? `Invalid relative file path "${invalid}". Paths must be relative and cannot traverse parent directories.`
    : undefined;
}

function getLiveOutputSubdirError(raw: string): string | undefined {
  const trimmed = raw.trim();
  if (trimmed.length === 0 || trimmed === '.') return undefined;
  return isSafeRelativePath(trimmed) ? undefined : `Invalid output subdir "${trimmed}". Must be a safe relative path.`;
}

export interface OutputContractEditorProps {
  readonly outputKind: OutputKind;
  readonly expectedFilesText: string;
  readonly checkCommand: string;
  readonly acceptedMimesText: string;
  readonly dataFields: readonly DataFieldDef[];
  readonly assetOutputSubdir?: string | undefined;
  readonly disabled?: boolean | undefined;
  readonly getFieldError: (field: string) => string | undefined;
  readonly clearLocalErrors: (fields: readonly string[]) => void;
  readonly onOutputKindChange: (kind: OutputKind) => void;
  readonly onExpectedFilesTextChange: (nextText: string) => void;
  readonly onAcceptedMimesTextChange: (nextMimes: string) => void;
  readonly onDataFieldsChange: (nextFields: readonly DataFieldDef[]) => void;
  readonly onAssetOutputSubdirChange?: ((nextSubdir: string) => void) | undefined;
}

export function OutputContractEditor(props: OutputContractEditorProps): ReactElement {
  const {
    outputKind, expectedFilesText, checkCommand, acceptedMimesText, dataFields,
    assetOutputSubdir = '', disabled = false, getFieldError, clearLocalErrors,
    onOutputKindChange, onExpectedFilesTextChange, onAcceptedMimesTextChange,
    onDataFieldsChange, onAssetOutputSubdirChange,
  } = props;
  const [dirtyDataRows, setDirtyDataRows] = useState<ReadonlySet<number>>(() => new Set());

  const outputKindOptions: readonly NativeSelectOption[] = ALL_OUTPUT_KINDS.map((kind) => ({ value: kind, label: kind }));
  const expectedFilesErr = getFieldError('output_contract.expected_files') ?? getLiveExpectedFilesError(expectedFilesText);
  const checkCommandErr = getFieldError('output_contract.check_command');
  const acceptedMimesErr = getFieldError('output_contract.accepted_mimes');
  const subdirErr = getFieldError('output_contract.output_subdir') ?? getLiveOutputSubdirError(assetOutputSubdir);
  const liveDataErrors = outputKind === 'Data' && dataFields.length > 0 ? validateDataFields(dataFields) : {};

  function resolveDataFieldError(field: string): string | undefined {
    const external = getFieldError(field);
    if (external !== undefined) return external;
    const match = /^output_contract\.fields\[(\d+)\]\.(name|description)$/.exec(field);
    if (match === null) return undefined;
    const idx = Number.parseInt(match[1] ?? '', 10);
    const def = dataFields[idx];
    if (def === undefined) return undefined;
    if (match[2] === 'name' && (def.name.length > 0 || dirtyDataRows.has(idx))) return liveDataErrors[field];
    if (match[2] === 'description' && def.description !== undefined && def.description !== null) return liveDataErrors[field];
    return undefined;
  }

  function handleDataFieldsChange(nextFields: readonly DataFieldDef[]): void {
    setDirtyDataRows((prev) => {
      if (nextFields.length < dataFields.length) {
        const removed = dataFields.findIndex((item, i) => nextFields[i] !== item);
        const pivot = removed === -1 ? dataFields.length - 1 : removed;
        const next = new Set<number>();
        for (const idx of prev) {
          if (idx < pivot) next.add(idx);
          else if (idx > pivot) next.add(idx - 1);
        }
        return next;
      }
      const next = new Set(prev);
      for (let i = 0; i < nextFields.length; i += 1) {
        if (nextFields[i]?.name !== dataFields[i]?.name) next.add(i);
      }
      return next;
    });
    onDataFieldsChange(nextFields);
  }

  const errCls = 'border-status-error/70 focus:border-status-error focus:ring-status-error/25';
  const okCls = 'border-input hover:border-border-strong';

  return (
    <section data-testid="output-contract-editor" className="space-y-3">
      <h2 className="text-sm font-semibold tracking-tight text-foreground">Output</h2>
      <NativeSelect
        id="agent-output-kind" name="output_contract.kind" label="Output type" disabled={disabled}
        value={outputKind} options={outputKindOptions} hint={KIND_DESCRIPTIONS[outputKind]}
        onChange={(raw): void => {
          onOutputKindChange(parseOutputKind(raw));
          clearLocalErrors(['output_contract.expected_files', 'output_contract.check_command', 'output_contract.accepted_mimes', 'output_contract.output_subdir', 'output_contract.fields']);
        }}
      />

      {outputKind === 'Text' ? (
        <div className="flex flex-col gap-1">
          <label htmlFor="agent-expected-files" className="text-xs font-medium text-foreground">Expected Files (optional)</label>
          <textarea
            id="agent-expected-files" name="output_contract.expected_files" rows={2} disabled={disabled} value={expectedFilesText}
            placeholder="docs/product-spec.md, notes/summary.md" aria-invalid={expectedFilesErr !== undefined}
            {...(expectedFilesErr !== undefined ? { 'aria-describedby': 'agent-expected-files-error' } : {})}
            onChange={(e): void => { onExpectedFilesTextChange(e.currentTarget.value); clearLocalErrors(['output_contract.expected_files']); }}
            className={joinClassNames('w-full resize-y rounded-md border bg-field px-2.5 py-2 font-mono text-xs text-foreground placeholder:text-muted-foreground transition-colors focus:border-ring focus:outline-none focus:ring-2 focus:ring-ring/25 disabled:cursor-not-allowed disabled:opacity-50', expectedFilesErr !== undefined ? errCls : okCls)}
          />
          <p className="text-[11px] leading-4 text-muted-foreground">Comma or newline-separated safe relative paths (no <code className="font-mono text-foreground">..</code> or absolute paths).</p>
          <FieldErrorText id="agent-expected-files-error" message={expectedFilesErr} />
        </div>
      ) : null}

      {outputKind === 'Code' ? (
        <div className="space-y-1.5">
          <div role="note" data-testid="code-check-command-pointer" className="rounded-md border border-border bg-muted/40 px-3 py-2 text-xs text-muted-foreground">
            <p>Code check commands are configured on <span className="font-medium text-foreground">Project Linked Folders</span> (Workspace → Folders), not per agent.</p>
            {checkCommand.trim().length > 0 ? (
              <p data-testid="code-check-command-legacy-note" className="mt-1 text-[11px]">Preserved legacy value: <code className="font-mono text-foreground">{checkCommand.trim()}</code></p>
            ) : null}
          </div>
          <FieldErrorText id="agent-check-command-error" message={checkCommandErr} />
        </div>
      ) : null}

      {outputKind === 'Asset' ? (
        <div className="space-y-2.5">
          <div className="flex flex-col gap-1">
            <label htmlFor="agent-accepted-mimes" className="text-xs font-medium text-foreground">Accepted MIME Types (optional)</label>
            <input
              id="agent-accepted-mimes" name="output_contract.accepted_mimes" type="text" disabled={disabled} value={acceptedMimesText}
              placeholder="image/png, model/gltf-binary, video/mp4" aria-invalid={acceptedMimesErr !== undefined}
              {...(acceptedMimesErr !== undefined ? { 'aria-describedby': 'agent-accepted-mimes-error' } : {})}
              onChange={(e): void => { onAcceptedMimesTextChange(e.currentTarget.value); clearLocalErrors(['output_contract.accepted_mimes']); }}
              className={joinClassNames(INPUT_BASE_CLASS, 'font-mono text-xs', acceptedMimesErr !== undefined ? errCls : okCls)}
            />
            <p className="text-[11px] leading-4 text-muted-foreground">Comma-separated MIME types accepted from this agent.</p>
            <FieldErrorText id="agent-accepted-mimes-error" message={acceptedMimesErr} />
          </div>
          {onAssetOutputSubdirChange !== undefined ? (
            <div className="flex flex-col gap-1">
              <label htmlFor="agent-asset-output-subdir" className="text-xs font-medium text-foreground">Asset Output Subfolder</label>
              <input
                id="agent-asset-output-subdir" name="output_contract.output_subdir" type="text" disabled={disabled} value={assetOutputSubdir}
                placeholder="outputs" aria-invalid={subdirErr !== undefined}
                {...(subdirErr !== undefined ? { 'aria-describedby': 'agent-asset-output-subdir-error' } : {})}
                onChange={(e): void => { onAssetOutputSubdirChange(e.currentTarget.value); clearLocalErrors(['output_contract.output_subdir']); }}
                className={joinClassNames(INPUT_BASE_CLASS, 'font-mono text-xs', subdirErr !== undefined ? errCls : okCls)}
              />
              <FieldErrorText id="agent-asset-output-subdir-error" message={subdirErr} />
            </div>
          ) : (
            <p data-testid="asset-output-subdir-pointer" className="text-[11px] leading-4 text-muted-foreground">
              Output folder is configured via the Project <code className="font-mono text-foreground">asset_output_subdir</code> in Project Folders.
            </p>
          )}
        </div>
      ) : null}

      {outputKind === 'Data' ? (
        <DataFieldsEditor fields={dataFields} submitting={disabled} getFieldError={resolveDataFieldError} onChange={handleDataFieldsChange} clearLocalErrors={clearLocalErrors} />
      ) : null}

      {outputKind === 'Verdict' ? (
        <div role="note" data-testid="verdict-output-notice" className="rounded-md border border-border bg-muted/40 px-3 py-2 text-xs text-muted-foreground">
          Emits an <span className="font-medium text-foreground">approved</span> / <span className="font-medium text-foreground">rejected</span> review verdict with optional summary and findings.
        </div>
      ) : null}

      {outputKind === 'Cards' ? (
        <div role="note" data-testid="cards-output-notice" className="rounded-md bg-primary/10 px-3 py-2 text-xs text-foreground">
          Structured Kanban Cards — this output contract materializes typed board cards in the Session Board view.
        </div>
      ) : null}
    </section>
  );
}
