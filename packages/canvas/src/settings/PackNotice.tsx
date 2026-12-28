import { useState } from 'react';
import type { ReactElement, ReactNode } from 'react';
import type { PluginHostGrant, PluginThirdPartyNotice } from '@prometheon/contracts';
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
  Icon,
  Protected,
  cn,
  part,
  useArmedConfirm,
  useI18n,
} from '@prometheon/ui';
import type { ConfirmOnScreen, MessageKey } from '@prometheon/ui';
import { formatByteSize } from './themeRuntimeHost';

export interface InlinePackNoticeProps {
  /** Notice heading (e.g. `Install the theme "Phosphor"?`). */
  readonly title: string;
  /** Who made the pack and that Prometheon did not make or review it. */
  readonly authorLine: string;
  /** Optional update details (version change, new touches, author change). */
  readonly updateLines?: readonly string[] | undefined;
  /** Plain-language summary of what the pack changes, its limits, and how to recover. */
  readonly summaryLines?: readonly string[] | undefined;
  /** Extra locked blocks (e.g. raw CSS notice, compatibility note, or plugin trust review). */
  readonly children?: ReactNode;
  readonly testId?: string | undefined;
  readonly className?: string | undefined;
}

export interface PackNoticeBodyProps {
  /** As the pack states it; nobody checks it. `null` reads "No stated author." */
  readonly author: string | null;
  /** The line that says Prometheon did not make the pack and has not reviewed it. */
  readonly notReviewed: string;
  /** What the pack holds against this version: counts, compatibility, programs, grants. */
  readonly report?: ReactNode;
  readonly testId?: string | undefined;
}

export interface DialogPackNoticeProps extends PackNoticeBodyProps {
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

export type PackNoticeProps = InlinePackNoticeProps | DialogPackNoticeProps;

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

/**
 * Shared locked third-party pack notice (§6.8, §10.1, D-099). Always wears the built-in look
 * (`<Protected level="locked">`) and renders manifest text strictly as plain text. Supports both
 * the inline locked card form (themes) and the modal dialog form (language packs).
 */
export function PackNotice(props: PackNoticeProps): ReactElement {
  const { t } = useI18n();
  if ('open' in props) {
    const {
      open,
      onCancel,
      kind,
      name,
      version,
      identifier,
      author,
      notReviewed,
      report,
      actions,
      title,
      testId = 'pack-notice',
    } = props;
    return (
      <Dialog open={open} onOpenChange={(next): void => { if (!next) onCancel(); }}>
        <DialogContent testId={testId}>
          <Protected level="locked" as="div" className="flex flex-col">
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
          </Protected>
        </DialogContent>
      </Dialog>
    );
  }

  const {
    title,
    authorLine,
    updateLines = [],
    summaryLines = [],
    children,
    testId = 'pack-notice',
    className,
  } = props;

  return (
    <Protected level="locked">
      <section
        aria-label={title}
        data-testid={testId}
        {...part('well')}
        className={cn(
          'space-y-2.5 rounded-lg border border-border bg-muted/50 p-4 text-xs text-foreground',
          className,
        )}
      >
        <div className="flex items-start gap-2.5">
          <Icon name="shield-alert" aria-hidden="true" className="mt-0.5 size-4 shrink-0 text-status-warning" />
          <div className="min-w-0 flex-1 space-y-1.5">
            <h3 className="text-sm font-semibold tracking-tight text-foreground" data-testid={`${testId}-title`}>
              {title}
            </h3>
            <p className="text-muted-foreground" data-testid={`${testId}-author`}>
              {authorLine}
            </p>
            {updateLines.length > 0 ? (
              <div className="space-y-1 pt-0.5 text-foreground" data-testid={`${testId}-updates`}>
                {updateLines.map((line, idx) => (
                  <p key={`${idx}:${line}`} className="font-medium">
                    {line}
                  </p>
                ))}
              </div>
            ) : null}
            {summaryLines.length > 0 ? (
              <div className="space-y-1 pt-0.5 text-foreground" data-testid={`${testId}-summary`}>
                {summaryLines.map((line, idx) => (
                  <p key={`${idx}:${line}`}>{line}</p>
                ))}
              </div>
            ) : null}
            {children !== undefined && children !== null ? (
              <div className="space-y-2 pt-1">{children}</div>
            ) : null}
          </div>
        </div>
      </section>
    </Protected>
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
    <Protected level="locked">
      <section aria-label={t('pluginNotice.heading')} data-testid={testId} {...part('well')} className="space-y-2 rounded-md border border-border bg-muted/40 p-3">
        <p className="text-xs font-medium text-foreground">
          {t('pluginNotice.heading')} · <span className="font-mono text-muted-foreground">{notice.plugin_id}</span>
        </p>
        <PackNoticeBody author={author} notReviewed={t('pluginNotice.notReviewed')} report={report} testId={testId} />
      </section>
    </Protected>
  );
}

export interface RawCssNoticeBlockProps {
  /** Whether Settings → Appearance → Raw theme CSS (developer) is currently enabled. */
  readonly switchOn: boolean;
  /** Pack display name used to label the plain-text CSS viewer region. */
  readonly packName: string;
  /** Size of the pack's raw CSS file in bytes. */
  readonly bytes: number;
  /** Plain-text CSS content for "Show the CSS". */
  readonly css?: string | null | undefined;
  /** Optional loading state while fetching the CSS text from the daemon. */
  readonly loadingCss?: boolean | undefined;
  /** Optional error message if fetching the CSS text failed. */
  readonly cssError?: string | null | undefined;
  /** Whether the user has ticked the consent checkbox. */
  readonly consented: boolean;
  readonly onConsentChange: (consented: boolean) => void;
  /** Arms the consent checkbox late (800 ms, keyed by `raw_css.notice_hash`) while the block is on screen. */
  readonly armKey?: ConfirmOnScreen | undefined;
  readonly testId?: string | undefined;
}

/**
 * Locked raw CSS notice block (§4.6, D-104).
 * - Switch off: one-line note that raw CSS is present and unused.
 * - Switch on: warning copy, "Show the CSS" plain-text `<pre>` toggle, and late-armed consent checkbox.
 */
export function RawCssNoticeBlock(props: RawCssNoticeBlockProps): ReactElement {
  const {
    switchOn,
    packName,
    bytes,
    css = null,
    loadingCss = false,
    cssError = null,
    consented,
    onConsentChange,
    armKey = null,
    testId = 'raw-css-notice',
  } = props;
  const { t } = useI18n();
  const subjectKey = `${String(armKey ?? '')}\0${css ?? ''}`;
  const [expandedFor, setExpandedFor] = useState<string | null>(null);
  const showCss = expandedFor === subjectKey;
  const { guard } = useArmedConfirm(switchOn ? armKey : null);

  if (!switchOn) {
    return (
      <Protected level="locked">
        <p data-testid={`${testId}-off`} className="text-xs text-muted-foreground">
          {t('themes.rawCss.notice.off')}
        </p>
      </Protected>
    );
  }

  return (
    <Protected level="locked">
      <div
        data-testid={testId}
        {...part('alert', { tone: 'warning' })}
        className="space-y-2.5 rounded-md border border-status-warning/40 bg-status-warning/10 p-3 text-xs text-foreground"
      >
        <p className="font-semibold text-foreground" data-testid={`${testId}-title`}>
          {t('themes.rawCss.notice.title', { size: formatByteSize(bytes, t) })}
        </p>
        <p className="text-foreground" data-testid={`${testId}-body`}>
          {t('themes.rawCss.notice.body')}
        </p>

        <div className="space-y-2">
          <button
            type="button"
            data-testid={`${testId}-show-toggle`}
            aria-expanded={showCss}
            {...part('button', { variant: 'outline', size: 'xs', state: { open: showCss } })}
            onClick={(): void => { setExpandedFor((prev) => (prev === subjectKey ? null : subjectKey)); }}
            className="inline-flex h-7 cursor-pointer items-center justify-center rounded-md border border-border bg-transparent px-2.5 text-xs font-medium text-foreground hover:border-border-strong hover:bg-accent/60 hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
          >
            {t(showCss ? 'themes.rawCss.notice.hide' : 'themes.rawCss.notice.show')}
          </button>
          {showCss ? (
            loadingCss ? (
              <p role="status" data-testid={`${testId}-css-loading`} className="text-muted-foreground">
                {t('themes.install.reading')}
              </p>
            ) : cssError !== null ? (
              <p role="alert" data-testid={`${testId}-css-error`} className="text-status-error">
                {cssError}
              </p>
            ) : (
              <pre
                role="region"
                aria-label={t('themes.rawCss.notice.cssLabel', { name: packName })}
                data-testid={`${testId}-plain-text`}
                {...part('well')}
                className="max-h-56 overflow-auto whitespace-pre-wrap break-all rounded-md border border-border bg-background p-3 font-mono text-xs text-foreground"
              >
                {css ?? ''}
              </pre>
            )
          ) : null}
        </div>

        <label className="flex cursor-pointer items-start gap-2 pt-0.5 text-xs text-foreground">
          <input
            type="checkbox"
            {...part('checkbox', { state: { checked: consented } })}
            data-testid={`${testId}-consent`}
            checked={consented}
            onClick={(event): void => {
              // Block rapid clicks / Enter / Space during the armed-confirm window (§4.3).
              if (armKey !== false && armKey !== null) {
                guard((_e: typeof event): void => undefined)(event);
              }
            }}
            onChange={(event): void => {
              const next = event.currentTarget.checked;
              if (armKey !== false && armKey !== null) {
                guard((_e: typeof event): void => { onConsentChange(next); })(event);
              } else {
                onConsentChange(next);
              }
            }}
            className="mt-0.5 size-4 shrink-0 cursor-pointer accent-primary"
          />
          <span className="min-w-0 flex-1">{t('themes.rawCss.notice.consent')}</span>
        </label>
      </div>
    </Protected>
  );
}
