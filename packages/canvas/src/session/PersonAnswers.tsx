import type { ReactElement } from 'react';
import type { UserQuestion } from '@prometheon/contracts';
import { TextWithPictures, part, useAttachmentHost } from '@prometheon/ui';

/** The questions the person answered themself, among `questions`. */
export function personAnswered(questions: readonly UserQuestion[]): readonly UserQuestion[] {
  return questions.filter((q) => q.answered_by === 'human' && (q.answer ?? '').trim().length > 0);
}

/**
 * The person's own answers, each under its question, with a stored picture line drawn as the
 * picture. Nothing when there is none.
 */
export function PersonAnswers(props: { readonly questions: readonly UserQuestion[]; readonly testId: string }): ReactElement | null {
  const pictureUrl = useAttachmentHost()?.url ?? null;
  const answered = personAnswered(props.questions);
  if (answered.length === 0) return null;
  return (
    <ul data-testid={props.testId} className="space-y-1.5">
      {answered.map((question) => (
        <li {...part('panel')} key={question.id} className="rounded-md bg-muted/50 px-3.5 py-2.5 text-xs">
          <p className="whitespace-pre-wrap break-words text-2xs text-muted-foreground">{question.prompt_text}</p>
          <TextWithPictures text={question.answer ?? ''} pictureUrl={pictureUrl} className="mt-1 text-foreground" testId={`${props.testId}-${question.id}`} />
        </li>
      ))}
    </ul>
  );
}
