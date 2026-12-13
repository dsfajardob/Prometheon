import type { ReactElement } from 'react';
import { joinClassNames } from './classNames';

export interface FieldErrorTextProps {
  readonly id?: string | undefined;
  readonly message?: string | null | undefined;
  readonly className?: string | undefined;
  readonly testId?: string | undefined;
}

export function FieldErrorText(
  props: FieldErrorTextProps,
): ReactElement | null {
  const { id, message, className, testId } = props;

  if (message === undefined || message === null) {
    return null;
  }

  const trimmed = message.trim();
  if (trimmed.length === 0) {
    return null;
  }

  return (
    <p
      role="alert"
      {...(id !== undefined ? { id } : {})}
      {...(testId !== undefined ? { 'data-testid': testId } : {})}
      className={joinClassNames(
        'mt-1 text-xs leading-4 text-rose-300',
        className,
      )}
    >
      {trimmed}
    </p>
  );
}
