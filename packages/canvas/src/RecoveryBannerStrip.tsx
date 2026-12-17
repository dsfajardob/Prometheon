import { useEffect, useState } from 'react';
import type { ReactElement } from 'react';
import { useNavigationStore, useSessionStore } from '@prometheon/domain';
import type { RecoveryClient } from '@prometheon/domain';
import { Button } from '@prometheon/ui';

export interface RecoveryBannerStripProps {
  readonly client: RecoveryClient | null | undefined;
}

/** How many sessions the strip links by name before it counts the rest, so it stays one line. */
const MAX_LINKS = 3;

function sessionsWord(count: number): string {
  return count === 1 ? 'session' : 'sessions';
}

/** One calm line over every page: the sessions a restart stopped, where they are, Resume all and Dismiss. */
export function RecoveryBannerStrip(props: RecoveryBannerStripProps): ReactElement | null {
  const { client } = props;
  const banner = useSessionStore((s) => s.recoveryBanner);
  const openSession = useNavigationStore((s) => s.openSession);
  const [busy, setBusy] = useState<boolean>(false);
  const [note, setNote] = useState<{ readonly text: string; readonly failed: boolean } | null>(null);

  useEffect((): void => {
    if (client !== null && client !== undefined) void useSessionStore.getState().recoveryAction('load', client);
  }, [client]);

  if (banner === null || banner.sessions.length === 0 || client === null || client === undefined) return null;

  const count = banner.sessions.length;
  const projects = [...new Set(banner.sessions.map((s) => s.workspace ?? '').filter((w) => w !== ''))];
  const more = count - MAX_LINKS;
  const act = (action: 'resume-all' | 'dismiss'): void => {
    setBusy(true);
    setNote(null);
    void useSessionStore.getState().recoveryAction(action, client).then((error): void => {
      setBusy(false);
      const left = useSessionStore.getState().recoveryBanner?.sessions.length ?? 0;
      if (error !== null) {
        setNote({ text: `Could not ${action === 'resume-all' ? 'resume' : 'dismiss'} the sessions: ${error}`, failed: true });
      } else if (action === 'resume-all' && left > 0) {
        setNote({ text: `${String(left)} ${sessionsWord(left)} did not resume; resume ${left === 1 ? 'it' : 'them'} from ${left === 1 ? 'its' : 'their'} own page.`, failed: false });
      }
    });
  };

  return (
    <div
      data-testid="recovery-banner-strip"
      role="region"
      aria-label="Sessions waiting after a restart"
      className="flex flex-wrap items-center gap-x-3 gap-y-1 border-b border-border bg-muted/40 px-4 py-2 text-xs text-foreground"
    >
      <span className="font-medium">
        <span className="tabular-nums">{count}</span>
        {` ${count === 1 ? 'session waits' : 'sessions wait'} after a restart`}
        {projects.length > 0 ? ` in ${projects.join(', ')}` : ''}
      </span>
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
      {banner.triggers_suspended ? <span className="text-muted-foreground">Triggers wait too.</span> : null}
      {note !== null ? (
        <span role="alert" data-testid="recovery-banner-note" className={`tabular-nums ${note.failed ? 'text-status-error' : 'text-status-warning'}`}>{note.text}</span>
      ) : null}
      <span className="ml-auto flex items-center gap-1.5">
        <Button type="button" variant="primary" size="sm" testId="recovery-banner-resume-all" disabled={busy} onClick={(): void => { act('resume-all'); }}>
          Resume all
        </Button>
        <Button type="button" variant="ghost" size="sm" testId="recovery-banner-dismiss" disabled={busy} onClick={(): void => { act('dismiss'); }}>
          Dismiss
        </Button>
      </span>
    </div>
  );
}
