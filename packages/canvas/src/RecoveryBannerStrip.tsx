import { useEffect, useState } from 'react';
import type { ReactElement } from 'react';
import { useDisclaimerStore, useNavigationStore, useSessionStore } from '@prometheon/domain';
import type { RecoveryAction, RecoveryClient } from '@prometheon/domain';
import type { PauseReason, StoppedSessionNotice } from '@prometheon/contracts';
import { Button } from '@prometheon/ui';

export interface RecoveryBannerStripProps {
  readonly client: RecoveryClient | null | undefined;
}

/** How many sessions the strip links by name before it counts the rest, so it stays one line. */
const MAX_LINKS = 3;

function sessionsWord(count: number): string {
  return count === 1 ? 'session' : 'sessions';
}

/** Why a listed session waits, in the words the strip uses; empty for any other pause. */
function waitsAfter(reason: PauseReason): string {
  switch (reason.reason) {
    case 'restart': return ' after a restart';
    case 'emergency_stop': return ' after an emergency stop';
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
        setNote({ text: `Could not ${FAILED_VERB[action]}: ${error}`, failed: true });
      } else if (action === 'resume-all' && left > 0 && !useDisclaimerStore.getState().promptOpen) {
        // A refusal for the disclaimer opened its dialog: nothing else to say here.
        setNote({ text: `${String(left)} ${sessionsWord(left)} did not resume; resume ${left === 1 ? 'it' : 'them'} from ${left === 1 ? 'its' : 'their'} own page.`, failed: false });
      }
    });
  };

  return (
    <div
      data-testid="recovery-banner-strip"
      role="region"
      aria-label={afterStop || report !== null ? 'Sessions waiting after an emergency stop' : 'Sessions waiting after a restart'}
      className="flex flex-wrap items-center gap-x-3 gap-y-1 border-b border-border bg-muted/40 px-4 py-2 text-xs text-foreground"
    >
      {report !== null ? (
        <span data-testid="emergency-stop-counts" className="font-medium text-status-error">
          {'Stopped everything: '}
          {stillPaused > 0 ? (
            <>
              <span className="tabular-nums">{stillPaused}</span>
              {` ${sessionsWord(stillPaused)} paused, `}
            </>
          ) : null}
          <span className="tabular-nums">{report.cut_run_count}</span>
          {` ${report.cut_run_count === 1 ? 'run' : 'runs'} cut in `}
          <span className="tabular-nums">{(report.elapsed_ms / 1000).toFixed(1)}</span>
          {' s'}
          {(report.unfinished_hooks ?? []).length > 0 ? '; some runs are still stopping' : ''}
        </span>
      ) : null}
      {/* Right after a stop its counts line says it: the waiting line is not said twice. */}
      {count > 0 && report !== null ? null : count > 0 ? (
        <span data-testid="recovery-banner-waiting" className="font-medium">
          {groups.map((g, i) => (
            <span key={g.words}>
              {i > 0 ? ' and ' : ''}
              <span className="tabular-nums">{g.count}</span>
              {i === 0 ? ` ${g.count === 1 ? 'session waits' : 'sessions wait'}` : ''}
              {g.words}
            </span>
          ))}
          {projects.length > 0 ? ` in ${projects.join(', ')}` : ''}
        </span>
      ) : report === null ? (
        <span className="text-muted-foreground">Triggers wait until you switch them on.</span>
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
