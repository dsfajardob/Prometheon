import { useEffect, useState } from 'react';
import type { ReactElement } from 'react';
import { useNavigationStore, useSessionStore } from '@prometheon/domain';
import type { RecoveryClient } from '@prometheon/domain';
import { Button } from '@prometheon/ui';

export interface RecoveryBannerStripProps {
  readonly client: RecoveryClient | null | undefined;
}

/** One calm line over every page: the sessions a restart stopped, where they are, Resume all and Dismiss. */
export function RecoveryBannerStrip(props: RecoveryBannerStripProps): ReactElement | null {
  const { client } = props;
  const banner = useSessionStore((s) => s.recoveryBanner);
  const openSession = useNavigationStore((s) => s.openSession);
  const [busy, setBusy] = useState<boolean>(false);

  useEffect((): void => {
    if (client !== null && client !== undefined) void useSessionStore.getState().recoveryAction('load', client);
  }, [client]);

  if (banner === null || banner.sessions.length === 0 || client === null || client === undefined) return null;

  const count = banner.sessions.length;
  const projects = [...new Set(banner.sessions.map((s) => s.workspace ?? '').filter((w) => w !== ''))];
  const act = (action: 'resume-all' | 'dismiss'): void => {
    setBusy(true);
    void useSessionStore.getState().recoveryAction(action, client).finally((): void => { setBusy(false); });
  };

  return (
    <div
      data-testid="recovery-banner-strip"
      role="status"
      className="flex flex-wrap items-center gap-x-3 gap-y-1 border-b border-border bg-muted/40 px-4 py-2 text-xs text-foreground"
    >
      <span className="font-medium">
        <span className="tabular-nums">{count}</span>
        {` ${count === 1 ? 'session waits' : 'sessions wait'} after a restart`}
        {projects.length > 0 ? ` in ${projects.join(', ')}` : ''}
      </span>
      <span className="flex min-w-0 flex-wrap items-center gap-x-2">
        {banner.sessions.map((s) => (
          <Button
            key={s.session_id} type="button" variant="link" size="xs" className="h-auto px-0 text-muted-foreground"
            testId={`recovery-banner-link-${s.session_id}`} onClick={(): void => { openSession(s.session_id); }}
          >
            {s.title}
          </Button>
        ))}
      </span>
      {banner.triggers_suspended ? <span className="text-muted-foreground">Triggers wait too.</span> : null}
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
