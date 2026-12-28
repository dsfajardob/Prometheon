import type { ReactElement, ReactNode } from 'react';
import type { PluginHostGrant, PluginThirdPartyNotice } from '@prometheon/contracts';
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle, useI18n } from '@prometheon/ui';
import type { MessageKey } from '@prometheon/ui';

export interface PackNoticeBodyProps {
  /** As the pack states it; nobody checks it. `null` reads "No stated author." */
  readonly author: string | null;
  /** The line that says Prometheon did not make the pack and has not reviewed it. */
  readonly notReviewed: string;
  /** What the pack holds against this version: counts, compatibility, programs, grants. */
  readonly report?: ReactNode;
  readonly testId?: string | undefined;
}

/** Shared body of every third-party pack notice: author line, not-reviewed line, and report. */
export function PackNoticeBody(props: PackNoticeBodyProps): ReactElement {
  const { author, notReviewed, report, testId = 'pack-notice' } = props;
  const { t } = useI18n();
  return (
    <div className="flex flex-col gap-2 text-sm text-foreground">
      <p data-testid={`${testId}-author`}>{author === null ? t('packNotice.noAuthor') : t('packNotice.author', { author })}</p>
      <p data-testid={`${testId}-not-reviewed`}>{notReviewed}</p>
      {report !== undefined ? <div className="space-y-1.5 text-xs text-muted-foreground" data-testid={`${testId}-report`}>{report}</div> : null}
    </div>
  );
}

export interface PackNoticeProps extends PackNoticeBodyProps {
  readonly open: boolean;
  /** Closing without confirming: Cancel, Escape or the close button. Nothing is written. */
  readonly onCancel: () => void;
  /** The kind of pack in words, such as "Language pack". */
  readonly kind: string;
  readonly name: string;
  readonly version: string;
  /** Optional pack tag or id shown beside the version (such as the language tag). */
  readonly identifier?: string | undefined;
  /** The buttons, Cancel first and the confirming one last. */
  readonly actions: ReactNode;
  /** Defaults to "Install {name}?". */
  readonly title?: string | undefined;
}

/**
 * What the user reads before an outside pack is installed: who made it and that Prometheon has
 * not reviewed it, then what it holds. Shared by every pack kind (languages, plugins, themes);
 * it takes its words from the caller and adds only the title and the author line.
 */
export function PackNotice(props: PackNoticeProps): ReactElement {
  const { open, onCancel, kind, name, version, identifier, author, notReviewed, report, actions, title, testId = 'pack-notice' } = props;
  const { t } = useI18n();
  return (
    <Dialog open={open} onOpenChange={(next): void => { if (!next) onCancel(); }}>
      <DialogContent testId={testId}>
        <DialogHeader>
          <DialogTitle>{title ?? t('packNotice.title', { name })}</DialogTitle>
          <DialogDescription>
            {kind} · <span className="tabular-nums" data-testid={`${testId}-version`}>{version}</span>
            {identifier != null && identifier.length > 0 ? <> · <span className="font-mono" data-testid={`${testId}-identifier`}>{identifier}</span></> : null}
          </DialogDescription>
        </DialogHeader>
        <div className="overflow-y-auto px-5 py-4">
          <PackNoticeBody author={author} notReviewed={notReviewed} report={report} testId={testId} />
        </div>
        <DialogFooter>{actions}</DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

/** Facts of a previously confirmed notice, used on update to highlight what changed. */
export interface PreviousPluginNoticeFacts {
  readonly author: string | null;
  readonly runsPrograms: readonly string[];
  readonly requestedGrants: readonly PluginHostGrant[];
}

export interface PluginNoticeSummaryProps {
  readonly notice: PluginThirdPartyNotice;
  readonly previous?: PreviousPluginNoticeFacts | null | undefined;
  readonly isUpdate?: boolean | undefined;
  readonly testId?: string | undefined;
}

const NOTICE_GRANT_KEY: Readonly<Record<PluginHostGrant, MessageKey>> = {
  'runs.start': 'pluginNotice.grant.runs.start',
  'records.read': 'pluginNotice.grant.records.read',
  'definitions.propose': 'pluginNotice.grant.definitions.propose',
};

/**
 * Third-party notice shown before a plugin's trust review on install and update: author (or no
 * stated author), that it runs programs on this computer as the user, each requested host grant
 * in plain words, and that Prometheon has not reviewed it.
 */
export function PluginNoticeSummary(props: PluginNoticeSummaryProps): ReactElement {
  const { notice, previous = null, isUpdate = false, testId = 'plugin-notice' } = props;
  const { t } = useI18n();
  const author = notice.author != null && notice.author.trim().length > 0 ? notice.author : null;
  const authorChanged = previous !== null && previous.author !== author;
  const report = (
    <>
      {authorChanged ? (
        <p data-testid={`${testId}-author-changed`}>{t('pluginNotice.authorChanged', { previous: previous.author ?? t('pluginNotice.none') })}</p>
      ) : null}
      <p className="text-foreground" data-testid={`${testId}-runs-as-user`}>{t('pluginNotice.runsAsUser')}</p>
      {notice.runs_programs.length > 0 ? (
        <div data-testid={`${testId}-programs`}>
          <p>{t('pluginNotice.programsHeading')}</p>
          <ul className="mt-0.5 space-y-0.5 font-mono text-foreground">
            {notice.runs_programs.map((cmd) => {
              const isNew = previous !== null && !previous.runsPrograms.includes(cmd);
              return (
                <li key={cmd}>
                  {cmd}
                  {isNew ? <span className="ml-1.5 font-sans text-muted-foreground">({t('pluginNotice.newItem')})</span> : null}
                </li>
              );
            })}
          </ul>
        </div>
      ) : null}
      {notice.requested_grants.length > 0 ? (
        <div data-testid={`${testId}-grants`}>
          <p>{t('pluginNotice.grantsHeading')}</p>
          <ul className="mt-0.5 space-y-1 text-foreground">
            {notice.requested_grants.map((grant) => {
              const isNew = previous !== null && !previous.requestedGrants.includes(grant);
              return (
                <li key={grant} data-testid={`${testId}-grant-${grant}`}>
                  {t(NOTICE_GRANT_KEY[grant])} <span className="font-mono text-muted-foreground">({grant})</span>
                  {isNew ? <span className="ml-1.5 text-muted-foreground">({t('pluginNotice.newItem')})</span> : null}
                </li>
              );
            })}
          </ul>
          <p className="mt-1">{t(isUpdate ? 'pluginNotice.grantsUpdateNote' : 'pluginNotice.grantsInstallNote')}</p>
        </div>
      ) : notice.spends_quota ? (
        <p>{t('pluginNotice.spendsQuota')}</p>
      ) : null}
    </>
  );
  return (
    <section aria-label={t('pluginNotice.heading')} data-testid={testId} className="space-y-2 rounded-md border border-border bg-muted/40 p-3">
      <p className="text-xs font-medium text-foreground">
        {t('pluginNotice.heading')} · <span className="font-mono text-muted-foreground">{notice.plugin_id}</span>
      </p>
      <PackNoticeBody author={author} notReviewed={t('pluginNotice.notReviewed')} report={report} testId={testId} />
    </section>
  );
}
