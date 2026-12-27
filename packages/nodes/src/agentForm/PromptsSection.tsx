import type { Dispatch, ReactElement, SetStateAction } from 'react';
import { PromptTextarea, useI18n } from '@prometheon/ui';
import { AGENT_PROMPT_VARIABLES } from './helpers';
import type { AgentFormValues } from './shared';

export interface PromptsSectionProps {
  readonly values: AgentFormValues;
  readonly submitting: boolean;
  readonly systemPromptError: string | undefined;
  readonly mainPromptError: string | undefined;
  readonly setValues: Dispatch<SetStateAction<AgentFormValues>>;
  readonly clearLocalErrors: (fields: readonly string[]) => void;
}

export function PromptsSection(props: PromptsSectionProps): ReactElement {
  const {
    values,
    submitting,
    systemPromptError,
    mainPromptError,
    setValues,
    clearLocalErrors,
  } = props;
  const { t } = useI18n();

  const promptsAreEmpty =
    values.systemPrompt.trim() === '' && values.mainPrompt.trim() === '';

  return (
    <section className="space-y-4">
      <h2 className="text-sm font-semibold tracking-tight text-foreground">{t('agentDialogs.prompts.title')}</h2>

      {promptsAreEmpty ? (
        <div
          data-testid="agent-empty-prompts-notice"
          className="text-[13px] text-muted-foreground"
        >
          {t('agentDialogs.prompts.empty')}
        </div>
      ) : null}

      <PromptTextarea
        id="agent-system-prompt"
        name="runtime.system_prompt"
        label={t('agentDialogs.prompts.system')}
        rows={4}
        showMetrics
        disabled={submitting}
        value={values.systemPrompt}
        placeholder={t('agentDialogs.prompts.systemPlaceholder')}
        error={systemPromptError}
        onChange={(nextValue): void => {
          setValues((prev) => ({ ...prev, systemPrompt: nextValue }));
          clearLocalErrors(['runtime.system_prompt']);
        }}
      />

      <PromptTextarea
        id="agent-main-prompt"
        name="runtime.main_prompt"
        label={t('agentDialogs.prompts.main')}
        rows={5}
        showMetrics
        disabled={submitting}
        value={values.mainPrompt}
        variables={AGENT_PROMPT_VARIABLES}
        placeholder={t('agentDialogs.prompts.mainPlaceholder')}
        hint={t('agentDialogs.prompts.mainHint')}
        error={mainPromptError}
        onChange={(nextValue): void => {
          setValues((prev) => ({ ...prev, mainPrompt: nextValue }));
          clearLocalErrors(['runtime.main_prompt']);
        }}
      />
    </section>
  );
}
