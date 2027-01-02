import type { ReactElement } from 'react';
import { cn } from '@prometheon/ui';

export interface FolderUnavailableNoteProps {
  readonly testId?: string | undefined;
  readonly className?: string | undefined;
}

export function FolderUnavailableNote(
  props: FolderUnavailableNoteProps,
): ReactElement {
  const { testId, className } = props;
  return (
    <span
      {...(testId !== undefined ? { 'data-testid': testId } : {})}
      className={cn('text-xs text-muted-foreground', className)}
    >
      Folder unavailable
    </span>
  );
}
