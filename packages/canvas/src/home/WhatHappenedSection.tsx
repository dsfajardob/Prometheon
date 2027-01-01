import { useRef } from 'react';
import type { ReactElement } from 'react';
import { describeFailure } from '@prometheon/contracts';
import type { SessionId } from '@prometheon/contracts';
import { useAttentionStore } from '@prometheon/domain';
import { SectionHeading, part, useI18n } from '@prometheon/ui';
import { newestFirst } from '../session/timelineTone';
import { useKeepReadingPlace } from '../session/useKeepReadingPlace';
import { formatAge, useMinuteNow } from './NeedsYouSection';

export interface WhatHappenedSectionProps {
  readonly onOpenSession: (sessionId: SessionId) => void;
}

/**
 * "What happened": the daemon's feed of the last days as a plain list, newest first as every
 * timeline reads; a reader further down keeps their place when rows arrive. Not shown when empty.
 */
export function WhatHappenedSection(props: WhatHappenedSectionProps): ReactElement | null {
  const { onOpenSession } = props;
  const feed = useAttentionStore((state) => state.activity);
  const now = useMinuteNow();
  const { t } = useI18n();
  const listRef = useRef<HTMLUListElement>(null);
  const activity = newestFirst(feed, (row) => row.at_utc_ms);
  useKeepReadingPlace(listRef, `${String(activity.length)}|${activity[0]?.id ?? ''}`);
  if (activity.length === 0) return null;
  return (
    <section data-testid="home-section-what-happened" aria-label={t('home.last30.whatHappened')} className="space-y-1">
      <SectionHeading title={t('home.last30.whatHappened')} />
      <ul ref={listRef}>
        {activity.map((row) => {
          const sessionId = row.session_id ?? '';
          // A failed session says why, in the words of its first failed step's failure.
          const failure = row.failure ?? null;
          const sentence = failure === null ? row.sentence : t('failure.sessionBecause', { sentence: row.sentence, reason: t(describeFailure(failure).keys.title) });
          const line = (
            <>
              <span className="min-w-0 flex-1 break-words text-foreground" {...(failure !== null ? { 'data-failure-kind': failure.kind } : {})}>{sentence}</span>
              {row.project_name.length > 0 ? <span className="shrink-0 text-muted-foreground">{row.project_name}</span> : null}
              <span className="shrink-0 tabular-nums text-muted-foreground">{formatAge(row.at_utc_ms, now)}</span>
            </>
          );
          const rowClass = 'flex w-full items-baseline gap-3 rounded-md px-2 py-1.5 text-left text-mid';
          return (
            <li key={row.id} data-testid={`activity-item-${row.id}`}>
              {sessionId.length > 0 ? (
                <button
                  {...part('row')}
                  type="button"
                  className={`${rowClass} transition-colors hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring/50 focus-visible:outline-none`}
                  onClick={(): void => { onOpenSession(sessionId); }}
                >
                  {line}
                </button>
              ) : (
                <div className={rowClass}>{line}</div>
              )}
            </li>
          );
        })}
      </ul>
    </section>
  );
}
