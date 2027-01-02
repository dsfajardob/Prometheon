import { createContext, useContext } from 'react';
import type { Context, ReactElement } from 'react';
import type { SessionId, UserQuestion } from '@prometheon/contracts';
import type { QuestionApiClient } from '@prometheon/domain';
import { Protected } from '@prometheon/ui';
import { useQuestionAnswerForm } from './QuestionAnswerForm';
import type { AnswerScope } from './QuestionAnswerForm';

export type { AnswerScope } from './QuestionAnswerForm';

export interface AnswerContextValue {
  readonly client: QuestionApiClient;
  /** The question whose panel takes the focus once it shows it. */
  readonly focusQuestionId: string | null;
  /** Asks for the focus on the panel of a question; null once a panel took it. */
  readonly focusQuestion: (questionId: string | null) => void;
}

/** Given by the session screen; without it no panel shows. */
export const AnswerContext: Context<AnswerContextValue | null> = createContext<AnswerContextValue | null>(null);

/** Whether the CLI run `invocationId` asked the person something: such a run ends as a cancelled run, and is never called so. */
export function invocationAsked(questions: readonly UserQuestion[], invocationId: string): boolean {
  return questions.some((question) => question.invocation_id === invocationId);
}

export interface AnswerGatePanelProps {
  readonly sessionId: SessionId;
  readonly scope: AnswerScope;
}

/** The pending questions of a turn or of a card, each with its reason, and the person's answers to them. */
export function AnswerGatePanel(props: AnswerGatePanelProps): ReactElement | null {
  const context = useContext(AnswerContext);
  return context === null ? null : <AnswerGateForm {...props} context={context} />;
}

/** The session's form: a decision surface, guarded so no theme restyles it (D-099). */
function AnswerGateForm(props: AnswerGatePanelProps & { readonly context: AnswerContextValue }): ReactElement | null {
  const { sessionId, scope, context } = props;
  const form = useQuestionAnswerForm({
    sessionId,
    scope,
    client: context.client,
    focusQuestionId: context.focusQuestionId,
    onFocusTaken: () => { context.focusQuestion(null); },
  });
  if (form === null) return null;
  return (
    <Protected level="guarded">
      <section
        {...form.sectionProps}
        data-testid="answer-panel"
        className="space-y-3 rounded-lg border border-status-warning/30 bg-status-warning/10 px-3.5 py-2.5 text-xs"
      >
        {form.body}
      </section>
    </Protected>
  );
}
