import type { ReactElement } from 'react';
import type { Session, SessionId, SessionViewTab } from '@prometheon/contracts';
import { Button, Icon, SectionHeading, VirtualList, formatNumber, part, useI18n } from '@prometheon/ui';
import { formatSessionStand, formatSessionStop, formatTurnStatusLabel } from '../session/sessionFormatters';
import { getSessionStatusLightClass, getTurnDotClass, isCurrentTurn } from './homeFormat';
import { FlowStepSegments, SessionsInsideCount } from './SessionsInside';
import type { SessionsInsideOf } from './SessionsInside';
import type { HomeHistory } from './useHomeOverview';

type OpenSession = (sessionId: SessionId, tab?: SessionViewTab) => void;

export interface ContinueRowProps {
  readonly session: Session;
  /** The sessions inside it, counted beside its title. */
  readonly inside: SessionsInsideOf | undefined;
  readonly onOpenSession: OpenSession;
}

/** One session to go on with: its light, title, where it stands, its turn dots and "Continue". */
export function ContinueRow(props: ContinueRowProps): ReactElement {
  const { session, inside, onOpenSession } = props;
  const { t } = useI18n();
  // A stopped session says where and why in place of where it stands.
  const standSummary = formatSessionStop(session) ?? formatSessionStand(session);

  return (
    <li
      data-testid={`home-continue-card-${session.id}`}
      className="flex items-center gap-3 rounded-md px-2 py-1.5"
    >
      <span
        aria-hidden="true"
        className={`size-2 shrink-0 rounded-full ${getSessionStatusLightClass(session.status)}`}
      />
      <div className="flex min-w-0 flex-1 items-baseline gap-2.5">
        <button
          {...part('link')}
          type="button"
          title={session.title}
          onClick={(): void => {
            onOpenSession(session.id);
          }}
          className="min-w-0 max-w-[60%] shrink-0 cursor-pointer truncate rounded-sm text-left text-mid font-medium text-card-foreground transition-colors hover:text-primary focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
        >
          {session.title}
        </button>
        <span
          title={`${session.project_name} · ${standSummary}`}
          className="min-w-0 truncate text-xs tabular-nums text-muted-foreground"
        >
          {`${session.project_name} · ${standSummary}`}
        </span>
        <SessionsInsideCount inside={inside} testId={`home-continue-inside-${session.id}`} />
      </div>

      {session.turns.length > 0 ? (
        <div
          role="group"
          aria-label={t('home.continue.turns', { title: session.title })}
          className="hidden shrink-0 items-center gap-0.5 sm:flex"
        >
          {session.turns.map((turn) => (
            <button
              {...part('button', { variant: 'ghost', size: 'icon-sm' })}
              key={turn.id}
              type="button"
              title={`${turn.title} (${formatTurnStatusLabel(turn.status)})`}
              aria-label={t('home.continue.openTurn', { title: turn.title })}
              data-testid={`continue-turn-dot-${session.id}-${turn.id}`}
              onClick={(): void => {
                onOpenSession(session.id, 'turn');
              }}
              className="inline-flex size-4 cursor-pointer items-center justify-center rounded-full transition-transform hover:scale-125 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
            >
              <span className={getTurnDotClass(turn, isCurrentTurn(session, turn))} />
            </button>
          ))}
        </div>
      ) : null}
      <FlowStepSegments top={session} inside={inside} />

      <Button
        variant="ghost"
        size="sm"
        testId={`home-continue-session-${session.id}`}
        onClick={(): void => {
          onOpenSession(session.id);
        }}
      >
        <Icon name="play" aria-hidden="true" />
        <span>{t('home.continue')}</span>
      </Button>
    </li>
  );
}

export interface ContinueSectionProps {
  /** The sessions to go on with, at most three (`useHomeOverview().continueSessions`). */
  readonly sessions: readonly Session[];
  readonly sessionsInside: ReadonlyMap<SessionId, SessionsInsideOf>;
  /** Why the sessions could not be read; said in place of the list when there is none. */
  readonly errorMessage: string | null;
  readonly history: HomeHistory;
  readonly onShowHistory: () => void;
  readonly onShowMoreHistory: () => void;
  readonly onOpenSession: OpenSession;
}

/** "Continue", then every session on request; left out when there is nothing to continue and nothing went wrong. */
export function ContinueSection(props: ContinueSectionProps): ReactElement | null {
  const { sessions, sessionsInside, errorMessage, history, onShowHistory, onShowMoreHistory, onOpenSession } = props;
  const { locale, t } = useI18n();
  const failed = errorMessage !== null && errorMessage.trim().length > 0;
  if (sessions.length === 0 && !failed) return null;

  return (
    <section
      data-testid="home-section-continue"
      aria-label={t('home.continue')}
      className="space-y-1"
    >
      <SectionHeading
        title={t('home.continue')}
        count={
          sessions.length > 0 ? sessions.length : undefined
        }
      />

      {sessions.length === 0 ? (
        failed ? (
          <p
            role="alert"
            data-testid="home-continue-error"
            title={errorMessage}
            className="text-mid text-muted-foreground"
          >
            {t('home.continue.offline')}
          </p>
        ) : (
          null
        )
      ) : (
        <ul>
          {sessions.map((session) => (
            <ContinueRow key={session.id} session={session} inside={sessionsInside.get(session.id)} onOpenSession={onOpenSession} />
          ))}
        </ul>
      )}
      {history.total > 0 ? (
        history.shown === 0 ? (
          <Button variant="ghost" size="sm" testId="home-history-show" onClick={onShowHistory}>
            <span className="tabular-nums">{t('home.history.show', { count: formatNumber(history.total, locale) })}</span>
          </Button>
        ) : (
          <VirtualList
            items={history.page} months={history.months} rowHeight={40} ariaLabel={t('home.history')} testId="home-history"
            className="h-[420px]" rowKey={(session): string => session.id}
            hasMore={history.page.length < history.total}
            onLoadMore={onShowMoreHistory}
            renderRow={(session): ReactElement => (
              <button
                {...part('row')}
                type="button" data-testid={`home-history-row-${session.id}`} onClick={(): void => { onOpenSession(session.id); }}
                className="flex h-full w-full cursor-pointer items-center gap-3 px-4 text-left text-mid transition-colors hover:bg-muted/50 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
              >
                <span aria-hidden="true" className={`size-2 shrink-0 rounded-full ${getSessionStatusLightClass(session.status)}`} />
                <span className="min-w-0 truncate font-medium text-card-foreground">{session.title}</span>
                <span className="ml-auto min-w-0 shrink-0 truncate text-xs text-muted-foreground">{session.project_name}</span>
              </button>
            )}
          />
        )
      ) : null}
    </section>
  );
}
