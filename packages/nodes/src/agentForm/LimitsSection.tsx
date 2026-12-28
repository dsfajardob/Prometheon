import type { Dispatch, ReactElement, ReactNode, SetStateAction } from 'react';
import { FieldErrorText, part, useI18n } from '@prometheon/ui';
import { joinClassNames } from '../classNames';
import { INPUT_BASE_CLASS } from './shared';
import type { AgentFormValues } from './shared';

export interface LimitsSectionProps {
  readonly values: AgentFormValues;
  readonly submitting: boolean;
  readonly timeoutError: string | undefined;
  readonly maxTurnsError: string | undefined;
  readonly maxConsultsError: string | undefined;
  readonly setValues: Dispatch<SetStateAction<AgentFormValues>>;
  readonly clearLocalErrors: (fields: readonly string[]) => void;
  /** The loop guard fields, owned by the form. */
  readonly children?: ReactNode;
}

export function LimitsSection(props: LimitsSectionProps): ReactElement {
  const {
    values,
    submitting,
    timeoutError,
    maxTurnsError,
    maxConsultsError,
    setValues,
    clearLocalErrors,
    children,
  } = props;
  const { t } = useI18n();

  return (
    <fieldset className="space-y-4">
      <legend className="mb-4 text-sm font-semibold tracking-tight text-foreground">{t('agentDialogs.limits.title')}</legend>

      <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
        <div className="flex flex-col gap-1">
          <label
            htmlFor="agent-timeout-secs"
            className="text-xs font-medium text-foreground"
          >
            {t('agentDialogs.limits.timeout')}
          </label>
          <input
            {...part('field', { size: 'md', state: { disabled: submitting, invalid: timeoutError !== undefined } })}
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
            {t('agentDialogs.limits.maxTurns')}
          </label>
          <input
            {...part('field', { size: 'md', state: { disabled: submitting, invalid: maxTurnsError !== undefined } })}
            id="agent-max-turns"
            name="budgets.max_turns"
            type="number"
            min={1}
            step={1}
            disabled={submitting}
            value={values.maxTurnsText}
            placeholder={t('agentDialogs.limits.unlimited')}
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
            {t('agentDialogs.limits.maxConsults')}
          </label>
          <input
            {...part('field', { size: 'md', state: { disabled: submitting, invalid: maxConsultsError !== undefined } })}
            id="agent-max-consults"
            name="budgets.max_consults"
            type="number"
            min={0}
            step={1}
            disabled={submitting}
            value={values.maxConsultsText}
            placeholder={t('agentDialogs.limits.unlimited')}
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

      {children}
    </fieldset>
  );
}
