import { useEffect, useRef } from 'react';
import type { ReactElement } from 'react';
import {
  selectOfflineReason,
  selectRetrySeconds,
  selectVersionMismatch,
  useConnectionStore,
} from '@prometheon/domain';
import { Button, Tooltip, TooltipContent, TooltipTrigger, formatRelativeTime, toast } from '@prometheon/ui';

/** The version this page was built as (`VITE_PROMETHEON_VERSION`, set by vite.config.ts); `null` in tests and dev. */
export function readBuildVersion(): string | null {
  const env: unknown = import.meta.env;
  if (typeof env !== 'object' || env === null || !('VITE_PROMETHEON_VERSION' in env)) return null;
  const version = env.VITE_PROMETHEON_VERSION;
  return typeof version === 'string' && version.length > 0 ? version : null;
}

const STRIP_CLASS = 'flex shrink-0 items-center gap-2 border-b border-border bg-muted px-4 py-1.5 text-xs text-foreground';

/**
 * One line above the page: offline (when last seen, when it tries again) or a daemon of another
 * version (Reload). The offline line is no live region: the app's announcer says "Offline" once,
 * and coming back is said once, by the toast (which is read out).
 */
export function ConnectionStatusStrip(): ReactElement | null {
  const reach = useConnectionStore((s) => s.reach);
  const lastSeen = useConnectionStore((s) => s.lastSeenUtcMs);
  const now = useConnectionStore((s) => s.nowUtcMs);
  const seconds = useConnectionStore(selectRetrySeconds);
  const mismatch = useConnectionStore(selectVersionMismatch);
  const daemonVersion = useConnectionStore((s) => s.daemonVersion);
  const backOnlineAt = useConnectionStore((s) => s.backOnlineAtUtcMs);
  const caughtUpAt = useConnectionStore((s) => s.caughtUpAtUtcMs);
  const toasted = useRef(backOnlineAt);
  useEffect(() => {
    if (backOnlineAt === null || backOnlineAt === toasted.current) return;
    toasted.current = backOnlineAt;
    toast.success('Back online', caughtUpAt === backOnlineAt ? { description: 'Caught up on what happened while the daemon was away.' } : {});
  }, [backOnlineAt, caughtUpAt]);

  if (reach === 'offline') {
    const retry = seconds === null || seconds === 0 ? 'Trying again now' : `Trying again in ${String(seconds)}s`;
    return (
      <div data-testid="connection-offline-strip" className={STRIP_CLASS}>
        <span aria-hidden="true" className="size-2 shrink-0 rounded-full bg-status-warning" />
        <span className="font-medium">Offline: live views are paused.</span>
        <span aria-hidden="true" className="text-muted-foreground tabular-nums">
          {lastSeen === null ? 'Not reached yet' : `Last seen ${formatRelativeTime(lastSeen, now)}`} · {retry}
        </span>
      </div>
    );
  }
  if (mismatch) {
    return (
      <div role="status" data-testid="connection-version-strip" className={STRIP_CLASS}>
        <span aria-hidden="true" className="size-2 shrink-0 rounded-full bg-status-accent" />
        <span>The daemon was updated to {daemonVersion}. Reload to use the matching screens.</span>
        <Button variant="secondary" size="xs" className="ml-auto" testId="connection-reload" onClick={(): void => { window.location.reload(); }}>
          Reload
        </Button>
      </div>
    );
  }
  return null;
}

/**
 * The controls that change a live run, named once: while the daemon cannot be reached each is off
 * behind `OfflineGuard`. Other controls stay on and fail with their request's error.
 */
export const OFFLINE_GUARDED_CONTROLS = ['chat-send', 'rounds-start-now', 'pause', 'stop', 'answer-submit', 'card-approve', 'run'] as const;
export type OfflineGuardedControl = (typeof OFFLINE_GUARDED_CONTROLS)[number];

/** One of `OFFLINE_GUARDED_CONTROLS`: while offline it is off and its tooltip says why. */
export function OfflineGuard(props: { readonly control: OfflineGuardedControl; readonly children: (offline: boolean) => ReactElement }): ReactElement {
  const reason = useConnectionStore(selectOfflineReason);
  if (reason === null) return props.children(false);
  return (
    <Tooltip>
      <TooltipTrigger>
        <span tabIndex={0} data-testid="offline-guard" data-guarded-control={props.control} data-offline-reason={reason}>{props.children(true)}</span>
      </TooltipTrigger>
      <TooltipContent>{reason}</TooltipContent>
    </Tooltip>
  );
}
