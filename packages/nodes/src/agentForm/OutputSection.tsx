import type { Dispatch, ReactElement, SetStateAction } from 'react';
import { ALL_OUTPUT_KINDS } from '@prometheon/contracts';
import type { OutputKind } from '@prometheon/contracts';
import { FieldErrorText, NativeSelect } from '@prometheon/ui';
import type { NativeSelectOption } from '@prometheon/ui';
import { joinClassNames } from '../classNames';
import { DataFieldsEditor } from './DataFieldsEditor';
import { INPUT_BASE_CLASS } from './shared';
import type { AgentFormValues } from './shared';

function parseOutputKind(raw: string): OutputKind {
  switch (raw) {
    case 'Any':
    case 'Text':
    case 'Code':
    case 'Data':
    case 'Verdict':
    case 'Asset':
    case 'Cards':
      return raw;
    default:
      return 'Text';
  }
}

function getOutputKindDescription(kind: OutputKind): string {
  switch (kind) {
    case 'Any':
      return 'Unconstrained raw CLI harness output (text, code, files, or JSON).';
    case 'Text':
      return 'Produces markdown or text documents (e.g. specs, reports, summaries).';
    case 'Code':
      return "Commits on the card's branch";
    case 'Data':
      return 'Produces structured JSON data for downstream planning or routing steps.';
    case 'Verdict':
      return 'Emits an Approve / Reject review verdict for loop quality gates.';
    case 'Asset':
      return 'Produces binary or media deliverables (images, 3D models, videos, audio).';
    case 'Cards':
      return 'Emits structured Kanban board task cards.';
    default:
      return kind satisfies never;
  }
}

export interface OutputSectionProps {
  readonly values: AgentFormValues;
  readonly submitting: boolean;
  readonly expectedFilesError: string | undefined;
  readonly checkCommandError: string | undefined;
  readonly acceptedMimesError: string | undefined;
  readonly getFieldError: (field: string) => string | undefined;
  readonly setValues: Dispatch<SetStateAction<AgentFormValues>>;
  readonly clearLocalErrors: (fields: readonly string[]) => void;
}

export function OutputSection(props: OutputSectionProps): ReactElement {
  const {
    values,
    submitting,
    expectedFilesError,
    checkCommandError,
    acceptedMimesError,
    getFieldError,
    setValues,
    clearLocalErrors,
  } = props;

  const outputKindOptions: readonly NativeSelectOption[] = ALL_OUTPUT_KINDS.map(
    (kind) => ({
      value: kind,
      label: kind,
    }),
  );

  return (
    <section className="space-y-3">
      <h2 className="text-sm font-semibold tracking-tight text-foreground">Output</h2>

      <NativeSelect
        id="agent-output-kind"
        name="output_contract.kind"
        label="Output type"
        disabled={submitting}
        value={values.outputKind}
        options={outputKindOptions}
        hint={getOutputKindDescription(values.outputKind)}
        onChange={(raw): void => {
          setValues((prev) => ({
            ...prev,
            outputKind: parseOutputKind(raw),
          }));
          clearLocalErrors([
            'output_contract.expected_files',
            'output_contract.check_command',
            'output_contract.accepted_mimes',
            'output_contract.fields',
          ]);
        }}
      />

      {values.outputKind === 'Text' ? (
        <div className="flex flex-col gap-1">
          <label
            htmlFor="agent-expected-files"
            className="text-xs font-medium text-foreground"
          >
            Expected Files (optional)
          </label>
          <textarea
            id="agent-expected-files"
            name="output_contract.expected_files"
            rows={2}
            disabled={submitting}
            value={values.expectedFilesText}
            placeholder="docs/product-spec.md, notes/summary.md"
            aria-invalid={expectedFilesError !== undefined}
            {...(expectedFilesError !== undefined
              ? { 'aria-describedby': 'agent-expected-files-error' }
              : {})}
            onChange={(event): void => {
              const nextText = event.currentTarget.value;
              setValues((prev) => ({
                ...prev,
                expectedFilesText: nextText,
              }));
              clearLocalErrors(['output_contract.expected_files']);
            }}
            className={joinClassNames(
              'w-full resize-y rounded-md border bg-field px-2.5 py-2 font-mono text-xs text-foreground placeholder:text-muted-foreground transition-colors focus:border-ring focus:outline-none focus:ring-2 focus:ring-ring/25 disabled:cursor-not-allowed disabled:opacity-50',
              expectedFilesError !== undefined
                ? 'border-status-error/70 focus:border-status-error focus:ring-status-error/25'
                : 'border-input hover:border-border-strong',
            )}
          />
          <p className="text-[11px] leading-4 text-muted-foreground">
            Comma or newline-separated safe relative paths (no{' '}
            <code className="font-mono text-foreground">..</code> or absolute
            paths).
          </p>
          <FieldErrorText
            id="agent-expected-files-error"
            message={expectedFilesError}
          />
        </div>
      ) : null}

      {values.outputKind === 'Code' ? (
        <div className="flex flex-col gap-1">
          <label
            htmlFor="agent-check-command"
            className="text-xs font-medium text-foreground"
          >
            Check Command (optional)
          </label>
          <input
            id="agent-check-command"
            name="output_contract.check_command"
            type="text"
            disabled={submitting}
            value={values.checkCommand}
            placeholder="e.g. pnpm test && cargo test"
            aria-invalid={checkCommandError !== undefined}
            {...(checkCommandError !== undefined
              ? { 'aria-describedby': 'agent-check-command-error' }
              : {})}
            onChange={(event): void => {
              const nextCommand = event.currentTarget.value;
              setValues((prev) => ({
                ...prev,
                checkCommand: nextCommand,
              }));
              clearLocalErrors(['output_contract.check_command']);
            }}
            className={joinClassNames(
              INPUT_BASE_CLASS,
              'font-mono text-xs',
              checkCommandError !== undefined
                ? 'border-status-error/70 focus:border-status-error focus:ring-status-error/25'
                : 'border-input hover:border-border-strong',
            )}
          />
          <FieldErrorText
            id="agent-check-command-error"
            message={checkCommandError}
          />
        </div>
      ) : null}

      {values.outputKind === 'Asset' ? (
        <div className="flex flex-col gap-1">
          <label
            htmlFor="agent-accepted-mimes"
            className="text-xs font-medium text-foreground"
          >
            Accepted MIME Types (optional)
          </label>
          <input
            id="agent-accepted-mimes"
            name="output_contract.accepted_mimes"
            type="text"
            disabled={submitting}
            value={values.acceptedMimesText}
            placeholder="image/png, model/gltf-binary, video/mp4"
            aria-invalid={acceptedMimesError !== undefined}
            {...(acceptedMimesError !== undefined
              ? { 'aria-describedby': 'agent-accepted-mimes-error' }
              : {})}
            onChange={(event): void => {
              const nextMimes = event.currentTarget.value;
              setValues((prev) => ({
                ...prev,
                acceptedMimesText: nextMimes,
              }));
              clearLocalErrors(['output_contract.accepted_mimes']);
            }}
            className={joinClassNames(
              INPUT_BASE_CLASS,
              'font-mono text-xs',
              acceptedMimesError !== undefined
                ? 'border-status-error/70 focus:border-status-error focus:ring-status-error/25'
                : 'border-input hover:border-border-strong',
            )}
          />
          <p className="text-[11px] leading-4 text-muted-foreground">
            Comma-separated MIME types accepted from this agent.
          </p>
          <FieldErrorText
            id="agent-accepted-mimes-error"
            message={acceptedMimesError}
          />
        </div>
      ) : null}

      {values.outputKind === 'Data' ? (
        <DataFieldsEditor
          fields={values.dataFields}
          submitting={submitting}
          getFieldError={getFieldError}
          onChange={(nextFields): void => {
            setValues((prev) => ({ ...prev, dataFields: nextFields }));
          }}
          clearLocalErrors={clearLocalErrors}
        />
      ) : null}

      {values.outputKind === 'Cards' ? (
        <div
          role="note"
          data-testid="cards-output-notice"
          className="rounded-md bg-primary/10 px-3 py-2 text-xs text-foreground"
        >
          Structured Kanban Cards — this output contract materializes typed
          board cards in the Session Board view.
        </div>
      ) : null}
    </section>
  );
}
