import type { ReactElement } from 'react';
import { create } from 'zustand';
import type { StoreApi, UseBoundStore } from 'zustand';
import type { Session } from '@prometheon/contracts';
import { selectLiveUnreachable, selectOfflineReason, useConnectionStore, useNavigationStore, useRunTelemetryStore, useSessionStore } from '@prometheon/domain';
import { cn, useI18n } from '@prometheon/ui';
import { SessionDuration } from '../../components/SessionDuration';
import { formatSessionStatusDotClass, formatSessionStatusLabel } from '../../session/sessionFormatters';

interface AsideSessionState {
  /** A session the page read on its own (an archived one, not in the everyday list) while it shows it. */
  readonly session: Session | null;
}

/** The session page's read of a session the list does not hold, so the top bar names it too. */
export const useAsideSessionStore: UseBoundStore<StoreApi<AsideSessionState>> = create<AsideSessionState>(() => ({ session: null }));

/**
 * The session the page shows, while it shows one (a session opens inside Home): from the list, or
 * the one the page read on its own. Only that session is read, so another session's update does
 * not re-render the reader.
 */
export function useOpenSession(): Session | null {
  const sessionId = useNavigationStore((state) => (state.activePage === 'home' ? state.activeSessionId : null));
  const listed = useSessionStore((state) => (sessionId === null ? null : (state.sessions.find((session) => session.id === sessionId) ?? null)));
  const aside = useAsideSessionStore((state) => (sessionId !== null && state.session?.id === sessionId ? state.session : null));
  return listed ?? aside;
}

/**
 * A session's status dot, pulsing only while it runs, with its status as a word for screen
 * readers. While the daemon cannot be reached the status is only the last one known: the dot
 * claims no run.
 */
export function SessionStatusDot(props: { readonly session: Session; readonly testId?: string | undefined }): ReactElement {
  const { id, status } = props.session;
  const { t } = useI18n();
  const unreachable = useRunTelemetryStore(selectLiveUnreachable(id));
  const appOffline = useConnectionStore(selectOfflineReason) !== null;
  const known = !unreachable && !appOffline;
  const word = known ? formatSessionStatusLabel(status) : t('session.lastKnown', { status: formatSessionStatusLabel(status) });
  return (
    <>
      <span
        aria-hidden="true"
        data-testid={props.testId}
        title={word}
        className={cn('size-2 shrink-0 rounded-full', known ? formatSessionStatusDotClass(status) : 'bg-status-idle', known && status === 'Running' && 'animate-pulse')}
      />
      <span className="sr-only">{word}</span>
    </>
  );
}

/** The open session in the top bar: its dot, its name and its live duration. */
export function OpenSessionHeading(props: { readonly session: Session; readonly testIdPrefix: string; readonly className?: string | undefined }): ReactElement {
  const { session, testIdPrefix } = props;
  return (
    <span data-testid={`${testIdPrefix}-session`} className={cn('flex min-w-0 items-center gap-2', props.className)}>
      <SessionStatusDot session={session} testId={`${testIdPrefix}-session-dot`} />
      <span data-testid={`${testIdPrefix}-session-title`} title={session.title} className="min-w-0 truncate">{session.title}</span>
      <SessionDuration session={session} testId={`${testIdPrefix}-session-duration`} className="text-xs font-normal opacity-75" />
    </span>
  );
}

/** The top bar's heading for the open session; nothing while no session shows. Its own component, so a session's refresh re-renders it alone. */
export function TopbarOpenSession(props: { readonly className?: string | undefined }): ReactElement | null {
  const session = useOpenSession();
  return session === null ? null : <OpenSessionHeading session={session} testIdPrefix="topbar" className={props.className} />;
}
