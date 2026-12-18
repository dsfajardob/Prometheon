import { useEffect, useState } from 'react';
import type { ReactElement } from 'react';
import { useNavigationStore, useSessionStore } from '@prometheon/domain';
import type { RecoveryAction, RecoveryClient } from '@prometheon/domain';
import { Button } from '@prometheon/ui';

export interface RecoveryBannerStripProps {
  readonly client: RecoveryClient | null | undefined;
}

/** How many sessions the strip links by name before it counts the rest, so it stays one line. */
const MAX_LINKS = 3;

function sessionsWord(count: number): string {
  return count === 1 ? 'session' : 'sessions';
}

const FAILED_VERB: Readonly<Record<RecoveryAction, string>> = {
  'load': 'read the stopped sessions', 'resume-all': 'resume the sessions', 'dismiss': 'dismiss the sessions',
  'resume-triggers': 'switch triggers on', 'emergency-stop': 'stop everything',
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

  useEffect((): void => {
    if (client !== null && client !== undefined) void useSessionStore.getState().recoveryAction('load', client);
  }, [client]);

  if (banner === null || client === null || client === undefined) return null;
  if (banner.sessions.length === 0 && !banner.triggers_suspended) return null;

  const count = banner.sessions.length;
  const projects = [...new Set(banner.sessions.map((s) => s.workspace ?? '').filter((w) => w !== ''))];
  const more = count - MAX_LINKS;
  const act = (action: RecoveryAction): void => {
    setBusy(true);
    setNote(null);
    void useSessionStore.getState().recoveryAction(action, client).then((error): void => {
      setBusy(false);
      const left = useSessionStore.getState().recoveryBanner?.sessions.length ?? 0;
      if (error !== null) {
        setNote({ text: `Could not ${FAILED_VERB[action]}: ${error}`, failed: true });
      } else if (action === 'resume-all' && left > 0) {
        setNote({ text: `${String(left)} ${sessionsWord(left)} did not resume; resume ${left === 1 ? 'it' : 'them'} from ${left === 1 ? 'its' : 'their'} own page.`, failed: false });
      }
    });
  };

  return (
    <div
      data-testid="recovery-banner-strip"
      role="region"
      aria-label={report !== null ? 'Sessions waiting after an emergency stop' : 'Sessions waiting after a restart'}
      className="flex flex-wrap items-center gap-x-3 gap-y-1 border-b border-border bg-muted/40 px-4 py-2 text-xs text-foreground"
    >
      {report !== null ? (
        <span data-testid="emergency-stop-counts" className="font-medium text-status-error">
          {'Stopped everything: '}
          <span className="tabular-nums">{report.stopped_session_ids.length}</span>
          {` ${sessionsWord(report.stopped_session_ids.length)} paused, `}
          <span className="tabular-nums">{report.cut_run_count}</span>
          {` ${report.cut_run_count === 1 ? 'run' : 'runs'} cut in `}
          <span className="tabular-nums">{(report.elapsed_ms / 1000).toFixed(1)}</span>
          {' s'}
          {(report.unfinished_hooks ?? []).length > 0 ? `; still stopping: ${(report.unfinished_hooks ?? []).join(', ')}` : ''}
        </span>
      ) : null}
      {count > 0 ? (
        <span className="font-medium">
          <span className="tabular-nums">{count}</span>
          {` ${count === 1 ? 'session waits' : 'sessions wait'}${report !== null ? '' : ' after a restart'}`}
          {projects.length > 0 ? ` in ${projects.join(', ')}` : ''}
        </span>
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
            and <span className="tabular-nums">{more}</span> more
          </span>
        ) : null}
      </span>
      {note !== null ? (
        <span role="alert" data-testid="recovery-banner-note" className={`tabular-nums ${note.failed ? 'text-status-error' : 'text-status-warning'}`}>{note.text}</span>
      ) : null}
      <span className="ml-auto flex items-center gap-1.5">
        {count > 0 ? (
          <Button type="button" variant="primary" size="sm" testId="recovery-banner-resume-all" disabled={busy} onClick={(): void => { act('resume-all'); }}>
            Resume all
          </Button>
        ) : null}
        {banner.triggers_suspended ? (
          <Button type="button" variant="outline" size="sm" testId="recovery-banner-resume-triggers" title="Triggers wait until you switch them on" disabled={busy} onClick={(): void => { act('resume-triggers'); }}>
            Switch triggers on
          </Button>
        ) : null}
        {count > 0 ? (
          <Button type="button" variant="ghost" size="sm" testId="recovery-banner-dismiss" disabled={busy} onClick={(): void => { act('dismiss'); }}>
            Dismiss
          </Button>
        ) : null}
      </span>
    </div>
  );
}
