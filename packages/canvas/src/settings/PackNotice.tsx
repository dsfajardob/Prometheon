import type { ReactElement, ReactNode } from 'react';
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle, useI18n } from '@prometheon/ui';

export interface PackNoticeProps {
  readonly open: boolean;
  /** Closing without confirming: Cancel, Escape or the close button. Nothing is written. */
  readonly onCancel: () => void;
  /** The kind of pack in words, such as "Language pack". */
  readonly kind: string;
  readonly name: string;
  readonly version: string;
  /** As the pack states it; nobody checks it. `null` reads "No stated author". */
  readonly author: string | null;
  /** The line that says Prometheon did not make the pack and has not reviewed it. */
  readonly notReviewed: string;
  /** What the pack holds against this version: counts, compatibility, what it replaces. */
  readonly report?: ReactNode;
  /** The buttons, Cancel first and the confirming one last. */
  readonly actions: ReactNode;
  /** Defaults to "Install {name}?". */
  readonly title?: string | undefined;
  readonly testId?: string | undefined;
}

/**
 * What the user reads before an outside pack is installed: who made it and that Prometheon has
 * not reviewed it, then what it holds. Shared by every pack kind (languages, plugins, themes);
 * it takes its words from the caller and adds only the title and the author line.
 */
export function PackNotice(props: PackNoticeProps): ReactElement {
  const { open, onCancel, kind, name, version, author, notReviewed, report, actions, title, testId = 'pack-notice' } = props;
  const { t } = useI18n();
  return (
    <Dialog open={open} onOpenChange={(next): void => { if (!next) onCancel(); }}>
      <DialogContent testId={testId}>
        <DialogHeader>
          <DialogTitle>{title ?? t('packNotice.title', { name })}</DialogTitle>
          <DialogDescription>
            {kind} · <span className="tabular-nums" data-testid={`${testId}-version`}>{version}</span>
          </DialogDescription>
        </DialogHeader>
        <div className="flex flex-col gap-2 overflow-y-auto px-5 py-4 text-sm text-foreground">
          <p data-testid={`${testId}-author`}>{author === null ? t('packNotice.noAuthor') : t('packNotice.author', { author })}</p>
          <p data-testid={`${testId}-not-reviewed`}>{notReviewed}</p>
          {report !== undefined ? <div className="space-y-1 text-xs text-muted-foreground" data-testid={`${testId}-report`}>{report}</div> : null}
        </div>
        <DialogFooter>{actions}</DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
