import { useState } from 'react';
import type { ReactElement } from 'react';
import type { AdapterErrorClass, BreakReason, NodeRunStatus, QuotaStatus, StuckReason } from '@prometheon/contracts';
import { StatusIndicator, formatRelativeTime, getLocale, translate, useI18n } from '@prometheon/ui';

/** What the inspector already knows about a stopped node; nothing here is guessed. */
export interface RunFailureFacts {
  readonly status: NodeRunStatus;
  readonly error: string | null;
  readonly errorClass?: AdapterErrorClass | null | undefined;
  readonly breakReason: BreakReason | null;
  readonly quotaStatus: QuotaStatus;
  readonly stuckReason?: StuckReason | null | undefined;
}

const EXIT_STATUS = /exited with status (-?\d+)/i;

function limitSentence(facts: RunFailureFacts, then: string, nowUtcMs: number): string {
  const locale = getLocale();
  const quota = facts.quotaStatus;
  const exhausted = quota !== 'Healthy' && 'Exhausted' in quota ? quota.Exhausted : null;
  const who = exhausted !== null && exhausted.provider.length > 0
    ? translate(locale, 'runFailure.limit.provider', { provider: exhausted.provider })
    : translate(locale, 'runFailure.limit.cli');
  const reset = exhausted?.reset_unix_ms;
  const when = reset != null
    ? translate(locale, 'runFailure.limit.after', { when: formatRelativeTime(reset, nowUtcMs) })
    : translate(locale, 'runFailure.limit.once');
  return translate(locale, 'runFailure.limit', { who, then, when });
}

function classSentence(errorClass: AdapterErrorClass, then: string): string {
  return translate(getLocale(), `runFailure.class.${errorClass}`, { then });
}

/** One sentence: what failed, what the app did, what the user can do. Null while nothing failed. */
export function describeRunFailure(facts: RunFailureFacts, nowUtcMs: number): string | null {
  if (facts.status !== 'Failed' && facts.status !== 'RolledBack') return null;
  const locale = getLocale();
  const then = translate(locale, facts.status === 'RolledBack' ? 'runFailure.then.rolledBack' : 'runFailure.then.stopped');
  const reason = facts.breakReason;
  const exhausted = facts.quotaStatus !== 'Healthy' && 'Exhausted' in facts.quotaStatus;
  if (exhausted || facts.errorClass === 'rate_limit' || (reason !== null && typeof reason !== 'string' && 'QuotaTriggered' in reason)) {
    return limitSentence(facts, then, nowUtcMs);
  }
  if (reason === 'TimeoutReached') return classSentence('timeout', then);
  if (reason === 'LoopTokenBudgetReached' || reason === 'RunTokenBudgetReached') return translate(locale, 'runFailure.tokens', { then });
  if (reason === 'MaxIterationsReached') return translate(locale, 'runFailure.rounds', { then });
  if (facts.stuckReason != null) {
    return translate(locale, facts.stuckReason === 'silence' ? 'runFailure.stuck.silence' : 'runFailure.stuck.repeat', { then });
  }
  if (facts.errorClass != null) return classSentence(facts.errorClass, then);
  const exit = facts.error === null ? undefined : EXIT_STATUS.exec(facts.error)?.[1];
  if (exit !== undefined) return translate(locale, 'runFailure.exit', { exit, then });
  return translate(locale, 'runFailure.failed', { then });
}

export interface RunFailureSummaryProps extends RunFailureFacts {
  readonly nowUtcMs?: number | undefined;
}

/** The failure in one sentence, above the raw log. */
export function RunFailureSummary(props: RunFailureSummaryProps): ReactElement | null {
  const [mountedAt] = useState(() => Date.now());
  useI18n();
  const sentence = describeRunFailure(props, props.nowUtcMs ?? mountedAt);
  if (sentence === null) return null;
  return (
    <p data-testid="run-failure-summary" className="flex items-start gap-2 text-sm leading-6 text-foreground">
      <StatusIndicator shape={props.status === 'RolledBack' ? 'blocked' : 'failed'} className="mt-1.5" />
      <span className="tabular-nums">{sentence}</span>
    </p>
  );
}
