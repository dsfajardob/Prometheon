import { useState } from 'react';
import type { ReactElement } from 'react';
import type { AdapterErrorClass, BreakReason, NodeRunStatus, QuotaStatus, StuckReason } from '@prometheon/contracts';
import { StatusIndicator, formatRelativeTime } from '@prometheon/ui';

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
  const quota = facts.quotaStatus;
  const exhausted = quota !== 'Healthy' && 'Exhausted' in quota ? quota.Exhausted : null;
  const who = exhausted !== null && exhausted.provider.length > 0 ? `${exhausted.provider} reached its usage limit` : 'The CLI reached its usage limit';
  const reset = exhausted?.reset_unix_ms;
  const when = reset != null ? `after it resets ${formatRelativeTime(reset, nowUtcMs)}` : 'once the limit resets';
  return `${who}, so ${then}; run it again ${when}.`;
}

function classSentence(errorClass: AdapterErrorClass, then: string): string {
  switch (errorClass) {
    case 'timeout':
      return `This step ran past its time limit, so ${then}; give it more time in the step's limits or run it again.`;
    case 'rate_limit':
      return `The provider refused for rate or usage limits, so ${then}; run it again in a while.`;
    case 'model_not_found':
      return `The CLI does not know the chosen model, so ${then}; pick another model for this agent and run it again.`;
    case 'local_server_unreachable':
      return `The local model server did not answer, so ${then}; start it and run the step again.`;
    case 'tool_server_unreachable':
      return `A tool server given to the CLI did not answer, so ${then}; check that it runs and run the step again.`;
    case 'invalid_output':
      return `The output still broke its contract after one repair try, so ${then}; read the log below and adjust the prompt or the contract.`;
    case 'cancelled':
      return `This step was cancelled, so ${then}; run it again when you are ready.`;
    case 'provider_not_supported':
      return `This CLI cannot do what the step asks, so ${then}; choose an agent on another CLI.`;
    case 'stuck':
      return `The CLI stopped producing output while still running, so ${then}; read the log below and run it again.`;
    case 'internal_error':
      return `Prometheon hit an unexpected error, so ${then}; read the log below and run it again.`;
    default:
      return errorClass satisfies never;
  }
}

/** One sentence: what failed, what the app did, what the user can do. Null while nothing failed. */
export function describeRunFailure(facts: RunFailureFacts, nowUtcMs: number): string | null {
  if (facts.status !== 'Failed' && facts.status !== 'RolledBack') return null;
  const then = facts.status === 'RolledBack'
    ? 'Prometheon rolled this step back to its last saved round'
    : 'Prometheon stopped this step';
  const reason = facts.breakReason;
  const exhausted = facts.quotaStatus !== 'Healthy' && 'Exhausted' in facts.quotaStatus;
  if (exhausted || facts.errorClass === 'rate_limit' || (reason !== null && typeof reason !== 'string' && 'QuotaTriggered' in reason)) {
    return limitSentence(facts, then, nowUtcMs);
  }
  if (reason === 'TimeoutReached') return classSentence('timeout', then);
  if (reason === 'LoopTokenBudgetReached' || reason === 'RunTokenBudgetReached') {
    return `This step used up its token budget, so ${then}; raise the budget in the step's limits or run it again.`;
  }
  if (reason === 'MaxIterationsReached') {
    return `This step reached its round limit without finishing, so ${then}; allow more rounds or adjust the step.`;
  }
  if (facts.stuckReason != null) {
    const what = facts.stuckReason === 'silence' ? 'went quiet for too long' : 'repeated the same calls without progress';
    return `The agent ${what}, so ${then}; read the log below and run it again.`;
  }
  if (facts.errorClass != null) return classSentence(facts.errorClass, then);
  const exit = facts.error === null ? undefined : EXIT_STATUS.exec(facts.error)?.[1];
  if (exit !== undefined) {
    return `The CLI exited with status ${exit}, so ${then}; read the log below, fix the cause and run it again.`;
  }
  return `This step failed, so ${then}; the log below shows why.`;
}

export interface RunFailureSummaryProps extends RunFailureFacts {
  readonly nowUtcMs?: number | undefined;
}

/** The failure in one sentence, above the raw log. */
export function RunFailureSummary(props: RunFailureSummaryProps): ReactElement | null {
  const [mountedAt] = useState(() => Date.now());
  const sentence = describeRunFailure(props, props.nowUtcMs ?? mountedAt);
  if (sentence === null) return null;
  return (
    <p data-testid="run-failure-summary" className="flex items-start gap-2 text-sm leading-6 text-foreground">
      <StatusIndicator shape={props.status === 'RolledBack' ? 'blocked' : 'failed'} className="mt-1.5" />
      <span className="tabular-nums">{sentence}</span>
    </p>
  );
}
