import type { ReactElement } from 'react';
import type { Session } from '@prometheon/contracts';
import { useNavigationStore, useSessionStore } from '@prometheon/domain';
import { cn } from '@prometheon/ui';
import { SessionDuration } from '../../components/SessionDuration';
import { formatSessionStatusDotClass, formatSessionStatusLabel } from '../../session/sessionFormatters';

/**
 * The session the page shows, while it shows one (a session opens inside Home). Only that session
 * is read from the store, so another session's update does not re-render the bar.
 */
export function useOpenSession(): Session | null {
  const sessionId = useNavigationStore((state) => (state.activePage === 'home' ? state.activeSessionId : null));
  return useSessionStore((state) => (sessionId === null ? null : (state.sessions.find((session) => session.id === sessionId) ?? null)));
}

/** A session's status dot, pulsing only while it runs. */
export function SessionStatusDot(props: { readonly session: Session; readonly testId?: string | undefined }): ReactElement {
  const { status } = props.session;
  return (
    <span
      data-testid={props.testId}
      title={formatSessionStatusLabel(status)}
      className={cn('size-2 shrink-0 rounded-full', formatSessionStatusDotClass(status), status === 'Running' && 'animate-pulse')}
    />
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
