import type { Dispatch, ReactElement, SetStateAction } from 'react';
import { FieldErrorText, NativeSelect, part, useI18n } from '@prometheon/ui';
import type { NativeSelectOption } from '@prometheon/ui';
import { joinClassNames } from '../classNames';
import { INPUT_BASE_CLASS } from './shared';
import type { AgentFormValues } from './shared';

const CUSTOM_FRAMEWORK_OPTIONS: readonly NativeSelectOption[] = [
  { value: 'Python', label: 'Python' },
  { value: 'LangGraph', label: 'LangGraph' },
  { value: 'ADK', label: 'ADK' },
  { value: 'CrewAI', label: 'CrewAI' },
];

export interface CustomSourceSectionProps {
  readonly values: AgentFormValues;
  readonly submitting: boolean;
  readonly sourcePathError: string | undefined;
  readonly setValues: Dispatch<SetStateAction<AgentFormValues>>;
  readonly clearLocalErrors: (fields: readonly string[]) => void;
}

export function CustomSourceSection(
  props: CustomSourceSectionProps,
): ReactElement {
  const { values, submitting, sourcePathError, setValues, clearLocalErrors } =
    props;
  const { t } = useI18n();

  return (
    <section className="space-y-4">
      <h2 className="text-sm font-semibold tracking-tight text-foreground">{t('agentDialogs.custom.title')}</h2>

      <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
        <div className="flex flex-col gap-1">
          <label
            htmlFor="agent-custom-source-path"
            className="text-xs font-medium text-foreground"
          >
            {t('agentDialogs.custom.path')}
          </label>
          <input
            {...part('field', { size: 'md', state: { disabled: submitting, invalid: sourcePathError !== undefined } })}
            id="agent-custom-source-path"
            name="runtime.source_path"
            type="text"
            disabled={submitting}
            value={values.customSourcePath}
            placeholder="agents/custom_worker.py"
            aria-invalid={sourcePathError !== undefined}
            onChange={(event): void => {
              const nextPath = event.currentTarget.value;
              setValues((prev) => ({
                ...prev,
                customSourcePath: nextPath,
              }));
              clearLocalErrors(['runtime.source_path']);
            }}
            className={joinClassNames(
              INPUT_BASE_CLASS,
              'font-mono text-xs',
              sourcePathError !== undefined
                ? 'border-status-error/70 focus:border-status-error focus:ring-status-error/25'
                : 'border-input hover:border-border-strong',
            )}
          />
          <FieldErrorText
            id="agent-custom-source-path-error"
            message={sourcePathError}
          />
        </div>

        <NativeSelect
          id="agent-custom-framework"
          name="runtime.recognized_framework"
          label={t('agentDialogs.custom.framework')}
          disabled={submitting}
          value={values.customRecognizedFramework}
          options={CUSTOM_FRAMEWORK_OPTIONS}
          onChange={(nextFramework): void => {
            setValues((prev) => ({
              ...prev,
              customRecognizedFramework: nextFramework,
            }));
          }}
        />
      </div>

      <label
        htmlFor="agent-custom-enabled"
        className="flex cursor-pointer items-center gap-2 text-xs text-foreground"
      >
        <input
          {...part('checkbox', { state: { checked: values.customEnabled, disabled: submitting } })}
          id="agent-custom-enabled"
          type="checkbox"
          disabled={submitting}
          checked={values.customEnabled}
          onChange={(event): void => {
            const checked = event.currentTarget.checked;
            setValues((prev) => ({ ...prev, customEnabled: checked }));
          }}
          className="h-3.5 w-3.5 accent-primary"
        />
        <span>{t('agentDialogs.custom.enable')}</span>
      </label>
    </section>
  );
}
