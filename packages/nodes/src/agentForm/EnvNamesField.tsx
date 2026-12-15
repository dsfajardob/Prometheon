import { useState } from 'react';
import type { KeyboardEvent, ReactElement } from 'react';
import { Button, FieldErrorText } from '@prometheon/ui';
import { X } from 'lucide-react';
import { joinClassNames } from '../classNames';
import { INPUT_BASE_CLASS } from './shared';

const MAX_ENV_NAME_LEN = 128;
const ENV_NAME_RE = /^[A-Za-z_][A-Za-z0-9_]*$/;

export interface EnvNamesFieldProps {
  readonly envNames: readonly string[];
  readonly submitting: boolean;
  readonly getFieldError: (field: string) => string | undefined;
  readonly onChange: (nextNames: readonly string[]) => void;
  readonly clearLocalErrors: (fields: readonly string[]) => void;
}

export function EnvNamesField(props: EnvNamesFieldProps): ReactElement {
  const { envNames, submitting, getFieldError, onChange, clearLocalErrors } =
    props;

  const [draftName, setDraftName] = useState<string>('');
  const [inputError, setInputError] = useState<string | null>(null);

  const serverGroupError =
    getFieldError('env_names') ?? getFieldError('ui_meta.env_names');
  const indexedErrors: string[] = [];
  for (let i = 0; i < Math.max(envNames.length, 1); i += 1) {
    const err =
      getFieldError(`env_names[${String(i)}]`) ??
      getFieldError(`ui_meta.env_names[${String(i)}]`);
    if (err !== undefined) {
      indexedErrors.push(err);
    }
  }
  const combinedError = inputError ?? serverGroupError ?? indexedErrors[0];

  function handleAddName(): void {
    const trimmed = draftName.trim();
    if (trimmed.length === 0) {
      return;
    }
    if (trimmed.includes('=')) {
      setInputError("Enter the variable name only (no '=' or value).");
      return;
    }
    if (trimmed.length > MAX_ENV_NAME_LEN || !ENV_NAME_RE.test(trimmed)) {
      setInputError(
        `Variable name '${trimmed}' must be 1..=${String(MAX_ENV_NAME_LEN)} characters, start with a letter or underscore, and use only letters, digits, and underscores.`,
      );
      return;
    }
    const upper = trimmed.toUpperCase();
    if (envNames.some((existing) => existing.toUpperCase() === upper)) {
      setInputError(`Environment variable name '${trimmed}' is already listed.`);
      return;
    }
    setInputError(null);
    setDraftName('');
    onChange([...envNames, trimmed]);
    clearLocalErrors([
      'env_names',
      'ui_meta.env_names',
      `env_names[${String(envNames.length)}]`,
    ]);
  }

  function handleKeyDown(event: KeyboardEvent<HTMLInputElement>): void {
    if (event.key === 'Enter') {
      event.preventDefault();
      handleAddName();
    }
  }

  function handleRemove(index: number): void {
    onChange(envNames.filter((_, idx) => idx !== index));
    clearLocalErrors([
      'env_names',
      'ui_meta.env_names',
      `env_names[${String(index)}]`,
    ]);
  }

  return (
    <div data-testid="agent-env-names-field" className="space-y-2">
      <div className="flex items-center justify-between gap-2">
        <label
          htmlFor="agent-env-name-input"
          className="text-xs font-medium text-foreground"
        >
          Environment variables (names only)
        </label>
        <span className="text-[11px] tabular-nums text-muted-foreground">
          {String(envNames.length)}
        </span>
      </div>

      {envNames.length > 0 ? (
        <div className="flex flex-wrap gap-1.5">
          {envNames.map((name, index) => (
            <span
              key={`${name}-${String(index)}`}
              data-testid={`env-name-chip-${name}`}
              className="inline-flex items-center gap-1 rounded-sm bg-secondary px-2 py-0.5 font-mono text-[11px] text-secondary-foreground"
            >
              <span>{name}</span>
              <button
                type="button"
                disabled={submitting}
                aria-label={`Remove ${name}`}
                data-testid={`env-name-remove-${name}`}
                onClick={(): void => {
                  handleRemove(index);
                }}
                className="cursor-pointer text-muted-foreground transition-colors hover:text-foreground disabled:cursor-not-allowed disabled:opacity-50"
              >
                <X className="h-3 w-3" aria-hidden="true" />
              </button>
            </span>
          ))}
        </div>
      ) : null}

      <div className="flex items-center gap-2">
        <input
          id="agent-env-name-input"
          data-testid="agent-env-name-input"
          name="env_names"
          type="text"
          autoComplete="off"
          disabled={submitting}
          value={draftName}
          placeholder="e.g. NODE_ENV"
          aria-invalid={combinedError !== undefined}
          {...(combinedError !== undefined
            ? { 'aria-describedby': 'agent-env-names-error' }
            : {})}
          onChange={(event): void => {
            setDraftName(event.currentTarget.value);
            if (inputError !== null) {
              setInputError(null);
            }
          }}
          onKeyDown={handleKeyDown}
          className={joinClassNames(
            INPUT_BASE_CLASS,
            'flex-1 font-mono',
            combinedError !== undefined
              ? 'border-status-error/70 focus:border-status-error focus:ring-status-error/25'
              : 'border-input hover:border-border-strong',
          )}
        />
        <Button
          type="button"
          variant="secondary"
          size="sm"
          disabled={submitting || draftName.trim().length === 0}
          testId="agent-env-name-add-btn"
          onClick={handleAddName}
        >
          Add
        </Button>
      </div>

      <p className="text-[11px] leading-4 text-muted-foreground">
        Names passed through from your host environment at run time. Values are
        never stored.
      </p>

      <FieldErrorText id="agent-env-names-error" message={combinedError} />
    </div>
  );
}
