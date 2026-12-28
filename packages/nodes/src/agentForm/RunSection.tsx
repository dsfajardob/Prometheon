import type { Dispatch, ReactElement, SetStateAction } from 'react';
import type { ContextMode } from '@prometheon/contracts';
import { FieldErrorText, part, useI18n } from '@prometheon/ui';
import { joinClassNames } from '../classNames';
import { EnvNamesField } from './EnvNamesField';
import type { AgentFormValues } from './shared';

export interface RunSectionProps {
  readonly values: AgentFormValues;
  readonly submitting: boolean;
  readonly getFieldError: (field: string) => string | undefined;
  readonly setValues: Dispatch<SetStateAction<AgentFormValues>>;
  readonly clearLocalErrors: (fields: readonly string[]) => void;
  /** False when the selected CLI cannot continue an earlier conversation. */
  readonly resumeSupported?: boolean | undefined;
}

export function RunSection(props: RunSectionProps): ReactElement {
  const { values, submitting, getFieldError, setValues, clearLocalErrors, resumeSupported = true } = props;
  const { t } = useI18n();
  const effectiveContextMode: ContextMode = values.contextMode ?? 'fresh';
  const contextModeError = getFieldError('context_mode') ?? getFieldError('ui_meta.context_mode');

  return (
    <section data-testid="agent-run-section" className="space-y-4">
      <h2 className="text-sm font-semibold tracking-tight text-foreground">{t('agentForm.run')}</h2>

      <div className="flex flex-col gap-1.5">
        <span className="text-xs font-medium text-foreground">{t('agentForm.contextMode')}</span>
        <div {...part('toggle-group', { size: 'sm' })} role="radiogroup" aria-label={t('agentForm.contextMode')} data-testid="agent-context-mode" className="inline-flex w-fit gap-0.5 rounded-md bg-muted p-0.5">
          {(['fresh', 'resume'] as const).map((mode) => {
            const active = effectiveContextMode === mode;
            const unsupported = mode === 'resume' && !resumeSupported;
            return (
              <button
                {...part('toggle-item', { size: 'sm', state: { pressed: active, disabled: submitting || unsupported } })}
                key={mode} type="button" role="radio" aria-checked={active} disabled={submitting || unsupported}
                {...(unsupported ? { title: t('agentForm.noResume') } : {})}
                data-testid={`agent-context-mode-${mode}`}
                onClick={(): void => {
                  setValues((prev) => ({ ...prev, contextMode: mode }));
                  clearLocalErrors(['context_mode', 'ui_meta.context_mode']);
                }}
                className={joinClassNames(
                  'h-7 cursor-pointer rounded-sm px-3 text-xs font-medium transition-colors disabled:cursor-not-allowed disabled:opacity-50',
                  active ? 'bg-card text-foreground shadow-card' : 'text-muted-foreground hover:text-foreground',
                )}
              >
                {t(mode === 'fresh' ? 'agentForm.fresh' : 'agentForm.resume')}
              </button>
            );
          })}
        </div>
        <FieldErrorText id="agent-context-mode-error" message={contextModeError} />
      </div>

      <EnvNamesField
        envNames={values.envNames} submitting={submitting} getFieldError={getFieldError}
        onChange={(nextNames): void => { setValues((prev) => ({ ...prev, envNames: nextNames })); }}
        clearLocalErrors={clearLocalErrors}
      />
    </section>
  );
}
