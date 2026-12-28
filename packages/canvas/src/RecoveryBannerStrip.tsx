import { useEffect, useState } from 'react';
import type { ReactElement } from 'react';
import { useDisclaimerStore, useNavigationStore, useSessionStore } from '@prometheon/domain';
import type { RecoveryAction, RecoveryClient } from '@prometheon/domain';
import type { PauseReason, StoppedSessionNotice } from '@prometheon/contracts';
import { Button, Protected, formatNumber, getLocale, part, translate, useI18n } from '@prometheon/ui';
import type { MessageKey } from '@prometheon/ui';

export interface RecoveryBannerStripProps {
  readonly client: RecoveryClient | null | undefined;
}

/** How many sessions the strip links by name before it counts the rest, so it stays one line. */
const MAX_LINKS = 3;

/** Why a listed session waits, in the words the strip uses; empty for any other pause. */
function waitsAfter(reason: PauseReason): string {
  switch (reason.reason) {
    case 'restart': return ` ${translate(getLocale(), 'recoveryBanner.afterRestart')}`;
    case 'emergency_stop': return ` ${translate(getLocale(), 'recoveryBanner.afterStop')}`;
    case 'user': case 'quota': case 'limit': case 'failure': case 'disclaimer_required': return '';
    default: return reason satisfies never;
  }
}

/** The waiting sessions counted by why they wait, in the order the banner lists them. */
function waitGroups(sessions: readonly StoppedSessionNotice[]): readonly { readonly words: string; readonly count: number }[] {
  const counts = new Map<string, number>();
  for (const s of sessions) {
    const words = waitsAfter(s.pause_reason);
    counts.set(words, (counts.get(words) ?? 0) + 1);
  }
  return [...counts].map(([words, count]) => ({ words, count }));
}

const FAILED_VERB: Readonly<Record<RecoveryAction, MessageKey>> = {
  'load': 'recoveryBanner.failed.load', 'resume-all': 'recoveryBanner.failed.resumeAll', 'dismiss': 'recoveryBanner.failed.dismiss',
  'resume-triggers': 'recoveryBanner.failed.resumeTriggers', 'emergency-stop': 'recoveryBanner.failed.emergencyStop',
};

/**
 * One calm line over every page: the sessions a restart or an emergency stop stopped, where they
 * are, what the stop ended, Resume all, Switch triggers on and Dismiss.
 */
export function RecoveryBannerStrip(props: RecoveryBannerStripProps): ReactElement | null {
  const { client } = props;
  const banner = useSessionStore((s) => s.recoveryBanner);
  const report = useSessionStore((s) => s.emergencyStopReport);
  const openSession = useNavigationStore((s) => s.openSession);
  const [busy, setBusy] = useState<boolean>(false);
  const [note, setNote] = useState<{ readonly text: string; readonly failed: boolean } | null>(null);
  const { t, locale } = useI18n();

  useEffect((): void => {
    if (client !== null && client !== undefined) void useSessionStore.getState().recoveryAction('load', client);
  }, [client]);

  if (banner === null || client === null || client === undefined) return null;
  if (banner.sessions.length === 0 && !banner.triggers_suspended) return null;

  const count = banner.sessions.length;
  const projects = [...new Set(banner.sessions.map((s) => s.workspace ?? '').filter((w) => w !== ''))];
  const groups = waitGroups(banner.sessions);
  const afterStop = banner.sessions.some((s) => s.pause_reason.reason === 'emergency_stop');
  // The counts line names only the sessions the stop paused that still wait here.
  const stillPaused = report === null ? 0
    : report.stopped_session_ids.filter((id) => banner.sessions.some((s) => s.session_id === id)).length;
  const more = count - MAX_LINKS;
  const act = (action: RecoveryAction): void => {
    setBusy(true);
    setNote(null);
    void useSessionStore.getState().recoveryAction(action, client).then((error): void => {
      setBusy(false);
      const left = useSessionStore.getState().recoveryBanner?.sessions.length ?? 0;
      if (error !== null) {
        setNote({ text: translate(getLocale(), FAILED_VERB[action], { error }), failed: true });
      } else if (action === 'resume-all' && left > 0 && !useDisclaimerStore.getState().promptOpen) {
        // A refusal for the disclaimer opened its dialog: nothing else to say here.
        setNote({ text: translate(getLocale(), left === 1 ? 'recoveryBanner.notResumed.one' : 'recoveryBanner.notResumed.other', { n: left }), failed: false });
      }
    });
  };

  return (
    <Protected level="guarded">
    <div
      {...part('alert', { tone: afterStop || report !== null ? 'danger' : 'neutral' })}
      data-testid="recovery-banner-strip"
      role="region"
      aria-label={t(afterStop || report !== null ? 'recoveryBanner.ariaStop' : 'recoveryBanner.ariaRestart')}
      className="flex flex-wrap items-center gap-x-3 gap-y-1 border-b border-border bg-muted/40 px-4 py-2 text-xs text-foreground"
    >
      {report !== null ? (
        <span data-testid="emergency-stop-counts" className="font-medium text-status-error">
          {`${t('recoveryBanner.stoppedAll')} `}
          {stillPaused > 0 ? (
            <>
              <span className="tabular-nums">{stillPaused}</span>
              {` ${t(stillPaused === 1 ? 'recoveryBanner.paused.one' : 'recoveryBanner.paused.other')} `}
            </>
          ) : null}
          <span className="tabular-nums">{report.cut_run_count}</span>
          {` ${t(report.cut_run_count === 1 ? 'recoveryBanner.cut.one' : 'recoveryBanner.cut.other')} `}
          <span className="tabular-nums">{formatNumber(report.elapsed_ms / 1000, locale, { minimumFractionDigits: 1, maximumFractionDigits: 1 })}</span>
          {' s'}
          {(report.unfinished_hooks ?? []).length > 0 ? t('recoveryBanner.stillStopping') : ''}
        </span>
      ) : null}
      {/* Right after a stop its counts line says it: the waiting line is not said twice. */}
      {count > 0 && report !== null ? null : count > 0 ? (
        <span data-testid="recovery-banner-waiting" className="font-medium">
          {groups.map((g, i) => (
            <span key={g.words}>
              {i > 0 ? ` ${t('recoveryBanner.and')} ` : ''}
              <span className="tabular-nums">{g.count}</span>
              {i === 0 ? ` ${t(g.count === 1 ? 'recoveryBanner.waits.one' : 'recoveryBanner.waits.other')}` : ''}
              {g.words}
            </span>
          ))}
          {projects.length > 0 ? ` ${t('recoveryBanner.inProjects', { projects: projects.join(', ') })}` : ''}
        </span>
      ) : report === null ? (
        <span className="text-muted-foreground">{t('recoveryBanner.triggersWait')}</span>
      ) : null}
      <span className="flex min-w-0 items-center gap-x-2 overflow-hidden whitespace-nowrap">
        {banner.sessions.slice(0, MAX_LINKS).map((s) => (
          <Button
            key={s.session_id} type="button" variant="link" size="xs" className="h-auto max-w-48 truncate px-0 text-muted-foreground"
            testId={`recovery-banner-link-${s.session_id}`} onClick={(): void => { openSession(s.session_id); }}
          >
            {s.title}
          </Button>
        ))}
        {more > 0 ? (
          <span data-testid="recovery-banner-more" className="text-muted-foreground">
            {t('recoveryBanner.and')} <span className="tabular-nums">{more}</span> {t('recoveryBanner.more')}
          </span>
        ) : null}
      </span>
      {note !== null ? (
        <span role="alert" data-testid="recovery-banner-note" className={`tabular-nums ${note.failed ? 'text-status-error' : 'text-status-warning'}`}>{note.text}</span>
      ) : null}
      <span className="ml-auto flex items-center gap-1.5">
        {count > 0 ? (
          <Button type="button" variant="primary" size="sm" testId="recovery-banner-resume-all" disabled={busy} onClick={(): void => { act('resume-all'); }}>
            {t('recoveryBanner.resumeAll')}
          </Button>
        ) : null}
        {banner.triggers_suspended ? (
          <Button type="button" variant="outline" size="sm" testId="recovery-banner-resume-triggers" title={t('recoveryBanner.triggersWaitTitle')} disabled={busy} onClick={(): void => { act('resume-triggers'); }}>
            {t('recoveryBanner.resumeTriggers')}
          </Button>
        ) : null}
        {count > 0 ? (
          <Button type="button" variant="ghost" size="sm" testId="recovery-banner-dismiss" disabled={busy} onClick={(): void => { act('dismiss'); }}>
            {t('recoveryBanner.dismiss')}
          </Button>
        ) : null}
      </span>
    </div>
    </Protected>
  );
}
