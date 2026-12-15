import type { Dispatch, ReactElement, SetStateAction } from 'react';
import type { ContextMode } from '@prometheon/contracts';
import { FieldErrorText } from '@prometheon/ui';
import { joinClassNames } from '../classNames';
import { EnvNamesField } from './EnvNamesField';
import { INPUT_BASE_CLASS } from './shared';
import type { AgentFormValues } from './shared';

export interface LimitsSectionProps {
  readonly values: AgentFormValues;
  readonly submitting: boolean;
  readonly timeoutError: string | undefined;
  readonly maxTurnsError: string | undefined;
  readonly maxConsultsError: string | undefined;
  readonly getFieldError: (field: string) => string | undefined;
  readonly setValues: Dispatch<SetStateAction<AgentFormValues>>;
  readonly clearLocalErrors: (fields: readonly string[]) => void;
}

export function LimitsSection(props: LimitsSectionProps): ReactElement {
  const {
    values,
    submitting,
    timeoutError,
    maxTurnsError,
    maxConsultsError,
    getFieldError,
    setValues,
    clearLocalErrors,
  } = props;

  const effectiveContextMode: ContextMode = values.contextMode ?? 'fresh';
  const contextModeError =
    getFieldError('context_mode') ?? getFieldError('ui_meta.context_mode');

  return (
    <fieldset className="space-y-4">
      <legend className="mb-4 text-sm font-semibold tracking-tight text-foreground">Limits</legend>

      <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
        <div className="flex flex-col gap-1">
          <label
            htmlFor="agent-timeout-secs"
            className="text-xs font-medium text-foreground"
          >
            Timeout (seconds)
          </label>
          <input
            id="agent-timeout-secs"
            name="budgets.timeout_secs"
            type="number"
            min={1}
            step={1}
            required
            disabled={submitting}
            value={values.timeoutSecsText}
            aria-invalid={timeoutError !== undefined}
            {...(timeoutError !== undefined
              ? { 'aria-describedby': 'agent-timeout-secs-error' }
              : {})}
            onChange={(event): void => {
              const nextTimeout = event.currentTarget.value;
              setValues((prev) => ({
                ...prev,
                timeoutSecsText: nextTimeout,
              }));
              clearLocalErrors(['budgets.timeout_secs']);
            }}
            className={joinClassNames(
              INPUT_BASE_CLASS,
              'tabular-nums',
              timeoutError !== undefined
                ? 'border-status-error/70 focus:border-status-error focus:ring-status-error/25'
                : 'border-input hover:border-border-strong',
            )}
          />
          <FieldErrorText
            id="agent-timeout-secs-error"
            message={timeoutError}
          />
        </div>

        <div className="flex flex-col gap-1">
          <label
            htmlFor="agent-max-turns"
            className="text-xs font-medium text-foreground"
          >
            Max agent turns
          </label>
          <input
            id="agent-max-turns"
            name="budgets.max_turns"
            type="number"
            min={1}
            step={1}
            disabled={submitting}
            value={values.maxTurnsText}
            placeholder="Unlimited"
            aria-invalid={maxTurnsError !== undefined}
            {...(maxTurnsError !== undefined
              ? { 'aria-describedby': 'agent-max-turns-error' }
              : {})}
            onChange={(event): void => {
              const nextMaxTurns = event.currentTarget.value;
              setValues((prev) => ({
                ...prev,
                maxTurnsText: nextMaxTurns,
              }));
              clearLocalErrors(['budgets.max_turns']);
            }}
            className={joinClassNames(
              INPUT_BASE_CLASS,
              'tabular-nums',
              maxTurnsError !== undefined
                ? 'border-status-error/70 focus:border-status-error focus:ring-status-error/25'
                : 'border-input hover:border-border-strong',
            )}
          />
          <FieldErrorText
            id="agent-max-turns-error"
            message={maxTurnsError}
          />
        </div>

        <div className="flex flex-col gap-1">
          <label
            htmlFor="agent-max-consults"
            className="text-xs font-medium text-foreground"
          >
            Max consults per run
          </label>
          <input
            id="agent-max-consults"
            name="budgets.max_consults"
            type="number"
            min={0}
            step={1}
            disabled={submitting}
            value={values.maxConsultsText}
            placeholder="Unlimited"
            aria-invalid={maxConsultsError !== undefined}
            {...(maxConsultsError !== undefined
              ? { 'aria-describedby': 'agent-max-consults-error' }
              : {})}
            onChange={(event): void => {
              const nextMaxConsults = event.currentTarget.value;
              setValues((prev) => ({
                ...prev,
                maxConsultsText: nextMaxConsults,
              }));
              clearLocalErrors(['budgets.max_consults']);
            }}
            className={joinClassNames(
              INPUT_BASE_CLASS,
              'tabular-nums',
              maxConsultsError !== undefined
                ? 'border-status-error/70 focus:border-status-error focus:ring-status-error/25'
                : 'border-input hover:border-border-strong',
            )}
          />
          <FieldErrorText
            id="agent-max-consults-error"
            message={maxConsultsError}
          />
        </div>
      </div>

      {/* Context mode */}
      <div className="space-y-1.5 pt-1">
        <span className="text-xs font-medium text-foreground">
          Context mode
        </span>
        <div
          role="radiogroup"
          aria-label="Context mode"
          data-testid="agent-context-mode"
          className="inline-flex w-fit gap-0.5 rounded-md bg-muted p-0.5"
        >
          {(
            [
              { value: 'fresh', label: 'Fresh' },
              { value: 'resume', label: 'Resume' },
            ] as const
          ).map((option) => {
            const active = effectiveContextMode === option.value;
            return (
              <button
                key={option.value}
                type="button"
                role="radio"
                aria-checked={active}
                disabled={submitting}
                data-testid={`agent-context-mode-${option.value}`}
                onClick={(): void => {
                  setValues((prev) => ({
                    ...prev,
                    contextMode: option.value,
                  }));
                  clearLocalErrors(['context_mode', 'ui_meta.context_mode']);
                }}
                className={joinClassNames(
                  'h-7 cursor-pointer rounded-sm px-3 text-xs font-medium transition-colors',
                  active
                    ? 'bg-card text-foreground shadow-card'
                    : 'text-muted-foreground hover:text-foreground',
                )}
              >
                {option.label}
              </button>
            );
          })}
        </div>
        <p className="text-[11px] leading-4 text-muted-foreground">
          {effectiveContextMode === 'resume'
            ? 'Continues the agent conversation from earlier runs when supported.'
            : 'Starts a clean conversation on each run.'}
        </p>
        <FieldErrorText
          id="agent-context-mode-error"
          message={contextModeError}
        />
      </div>

      {/* Environment variable names (names only, zero values — HC2) */}
      <EnvNamesField
        envNames={values.envNames}
        submitting={submitting}
        getFieldError={getFieldError}
        onChange={(nextNames): void => {
          setValues((prev) => ({ ...prev, envNames: nextNames }));
        }}
        clearLocalErrors={clearLocalErrors}
      />

      {/* Loop guard */}
      <div className="space-y-1.5 pt-1">
        <p className="text-xs font-medium text-foreground">Loop guard</p>
        <label
          htmlFor="agent-stop-on-repeat"
          className="flex cursor-pointer items-start gap-2.5 text-xs"
        >
          <input
            id="agent-stop-on-repeat"
            data-testid="agent-stop-on-repeat"
            type="checkbox"
            disabled={submitting}
            checked={values.stopOnRepeat}
            onChange={(event): void => {
              const checked = event.currentTarget.checked;
              setValues((prev) => ({ ...prev, stopOnRepeat: checked }));
            }}
            className="mt-0.5 h-3.5 w-3.5 accent-primary"
          />
          <span className="leading-relaxed">
            <span className="font-medium text-foreground underline decoration-dotted underline-offset-4">
              Stop it when it repeats itself
            </span>{' '}
            <span className="text-muted-foreground">
              The same calls with the same results, and nothing written,
              answered or delivered between
            </span>
          </span>
        </label>
      </div>
    </fieldset>
  );
}
