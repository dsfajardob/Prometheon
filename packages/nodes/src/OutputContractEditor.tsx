import { useState } from 'react';
import type { ReactElement } from 'react';
import {
  ALL_OUTPUT_KINDS,
  isSafeRelativePath,
  parseDelimitedList,
} from '@prometheon/contracts';
import type { DataFieldDef, OutputKind } from '@prometheon/contracts';
import { DataFieldsEditor, FieldErrorText, NativeSelect, TermHint, getLocale, part, translate, useI18n } from '@prometheon/ui';
import type { NativeSelectOption } from '@prometheon/ui';
import { joinClassNames } from './classNames';
import { dataFieldErrors } from './dataFieldWords';
import { INPUT_BASE_CLASS } from './agentForm/shared';

function parseOutputKind(raw: string): OutputKind {
  return ALL_OUTPUT_KINDS.find((k) => k === raw) ?? 'Text';
}

function getLiveExpectedFilesError(raw: string): string | undefined {
  const invalid = parseDelimitedList(raw).find((entry) => !isSafeRelativePath(entry));
  return invalid !== undefined
    ? translate(getLocale(), 'outputEditor.badPath', { path: invalid })
    : undefined;
}

function getLiveOutputSubdirError(raw: string): string | undefined {
  const trimmed = raw.trim();
  if (trimmed.length === 0 || trimmed === '.') return undefined;
  return isSafeRelativePath(trimmed) ? undefined : translate(getLocale(), 'outputEditor.badSubdir', { path: trimmed });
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
  const { t } = useI18n();
  const [dirtyDataRows, setDirtyDataRows] = useState<ReadonlySet<number>>(() => new Set());

  const outputKindOptions: readonly NativeSelectOption[] = ALL_OUTPUT_KINDS.map((kind) => ({ value: kind, label: kind }));
  const expectedFilesErr = getFieldError('output_contract.expected_files') ?? getLiveExpectedFilesError(expectedFilesText);
  const checkCommandErr = getFieldError('output_contract.check_command');
  const acceptedMimesErr = getFieldError('output_contract.accepted_mimes');
  const subdirErr = getFieldError('output_contract.output_subdir') ?? getLiveOutputSubdirError(assetOutputSubdir);
  const liveDataErrors = outputKind === 'Data' && dataFields.length > 0 ? dataFieldErrors(dataFields) : {};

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
      <h2 className="text-sm font-semibold tracking-tight text-foreground"><TermHint term="contract">{t('outputEditor.title')}</TermHint></h2>
      <NativeSelect
        id="agent-output-kind" name="output_contract.kind" label={t('outputEditor.kind')} disabled={disabled}
        value={outputKind} options={outputKindOptions} hint={t(`outputEditor.kind.${outputKind}`)}
        onChange={(raw): void => {
          onOutputKindChange(parseOutputKind(raw));
          clearLocalErrors(['output_contract.expected_files', 'output_contract.check_command', 'output_contract.accepted_mimes', 'output_contract.output_subdir', 'output_contract.fields']);
        }}
      />

      {outputKind === 'Text' ? (
        <div className="flex flex-col gap-1">
          <label htmlFor="agent-expected-files" className="text-xs font-medium text-foreground">{t('outputEditor.expectedFiles')}</label>
          <textarea
            {...part('field', { size: 'md', state: { disabled, invalid: expectedFilesErr !== undefined } })}
            id="agent-expected-files" name="output_contract.expected_files" rows={2} disabled={disabled} value={expectedFilesText}
            placeholder="docs/product-spec.md, notes/summary.md" aria-invalid={expectedFilesErr !== undefined}
            {...(expectedFilesErr !== undefined ? { 'aria-describedby': 'agent-expected-files-error' } : {})}
            onChange={(e): void => { onExpectedFilesTextChange(e.currentTarget.value); clearLocalErrors(['output_contract.expected_files']); }}
            className={joinClassNames('w-full resize-y rounded-md border bg-field px-2.5 py-2 font-mono text-xs text-foreground placeholder:text-muted-foreground transition-colors focus:border-ring focus:outline-none focus:ring-2 focus:ring-ring/25 disabled:cursor-not-allowed disabled:opacity-50', expectedFilesErr !== undefined ? errCls : okCls)}
          />
          <p className="text-2xs leading-4 text-muted-foreground">{t('outputEditor.expectedFilesHint')}</p>
          <FieldErrorText id="agent-expected-files-error" message={expectedFilesErr} />
        </div>
      ) : null}

      {outputKind === 'Code' ? (
        <div className="space-y-1.5">
          <div {...part('alert', { tone: 'neutral' })} role="note" data-testid="code-check-command-pointer" className="rounded-md border border-border bg-muted/40 px-3 py-2 text-xs text-muted-foreground">
            <p>{t('outputEditor.codeCheck')}</p>
            {checkCommand.trim().length > 0 ? (
              <p data-testid="code-check-command-legacy-note" className="mt-1 text-2xs">{t('outputEditor.legacyValue')} <code className="font-mono text-foreground">{checkCommand.trim()}</code></p>
            ) : null}
          </div>
          <FieldErrorText id="agent-check-command-error" message={checkCommandErr} />
        </div>
      ) : null}

      {outputKind === 'Asset' ? (
        <div className="space-y-2.5">
          <div className="flex flex-col gap-1">
            <label htmlFor="agent-accepted-mimes" className="text-xs font-medium text-foreground">{t('outputEditor.mimes')}</label>
            <input
              {...part('field', { size: 'md', state: { disabled, invalid: acceptedMimesErr !== undefined } })}
              id="agent-accepted-mimes" name="output_contract.accepted_mimes" type="text" disabled={disabled} value={acceptedMimesText}
              placeholder="image/png, model/gltf-binary, video/mp4" aria-invalid={acceptedMimesErr !== undefined}
              {...(acceptedMimesErr !== undefined ? { 'aria-describedby': 'agent-accepted-mimes-error' } : {})}
              onChange={(e): void => { onAcceptedMimesTextChange(e.currentTarget.value); clearLocalErrors(['output_contract.accepted_mimes']); }}
              className={joinClassNames(INPUT_BASE_CLASS, 'font-mono text-xs', acceptedMimesErr !== undefined ? errCls : okCls)}
            />
            <p className="text-2xs leading-4 text-muted-foreground">{t('outputEditor.mimesHint')}</p>
            <FieldErrorText id="agent-accepted-mimes-error" message={acceptedMimesErr} />
          </div>
          {onAssetOutputSubdirChange !== undefined ? (
            <div className="flex flex-col gap-1">
              <label htmlFor="agent-asset-output-subdir" className="text-xs font-medium text-foreground">{t('outputEditor.subdir')}</label>
              <input
                {...part('field', { size: 'md', state: { disabled, invalid: subdirErr !== undefined } })}
                id="agent-asset-output-subdir" name="output_contract.output_subdir" type="text" disabled={disabled} value={assetOutputSubdir}
                placeholder="outputs" aria-invalid={subdirErr !== undefined}
                {...(subdirErr !== undefined ? { 'aria-describedby': 'agent-asset-output-subdir-error' } : {})}
                onChange={(e): void => { onAssetOutputSubdirChange(e.currentTarget.value); clearLocalErrors(['output_contract.output_subdir']); }}
                className={joinClassNames(INPUT_BASE_CLASS, 'font-mono text-xs', subdirErr !== undefined ? errCls : okCls)}
              />
              <FieldErrorText id="agent-asset-output-subdir-error" message={subdirErr} />
            </div>
          ) : (
            <p data-testid="asset-output-subdir-pointer" className="text-2xs leading-4 text-muted-foreground">
              {t('outputEditor.subdirPointer')}
            </p>
          )}
        </div>
      ) : null}

      {outputKind === 'Data' ? (
        <DataFieldsEditor fields={dataFields} submitting={disabled} getFieldError={resolveDataFieldError} onChange={handleDataFieldsChange} clearLocalErrors={clearLocalErrors} />
      ) : null}

      {outputKind === 'Verdict' ? (
        <div {...part('alert', { tone: 'neutral' })} role="note" data-testid="verdict-output-notice" className="rounded-md border border-border bg-muted/40 px-3 py-2 text-xs text-muted-foreground">
          {t('outputEditor.verdict')}
        </div>
      ) : null}

      {outputKind === 'Cards' ? (
        <div role="note" data-testid="cards-output-notice" className="rounded-md bg-primary/10 px-3 py-2 text-xs text-foreground">
          {t('outputEditor.cards')}
        </div>
      ) : null}
    </section>
  );
}
