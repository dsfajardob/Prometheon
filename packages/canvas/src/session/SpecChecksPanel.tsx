import { useState } from 'react';
import type { ReactElement } from 'react';
import type { OutputFinding, SessionId, SessionTurn, SpecCheckAttempt, TurnId } from '@prometheon/contracts';
import { checkNotRun, specCheckWaits, useSessionStore } from '@prometheon/domain';
import type { SpecCheckAnswer } from '@prometheon/domain';
import { ActionMenu, Button, DropdownMenuItem, FIELD_CLASS, Icon, SectionHeading, getLocale, part, translate, useI18n } from '@prometheon/ui';
import type { MessageKey, MessageParams } from '@prometheon/ui';
import { formatDateTimeStamp } from './sessionFormatters';

const tr = (key: MessageKey, params?: MessageParams): string => translate(getLocale(), key, params);

export interface SpecCheckActionsProps {
  readonly sessionId: SessionId;
  readonly turnId: TurnId;
  /** Prefix of the test ids, so Home's rows and the turn's panel stay apart. */
  readonly testId: string;
  /** Home's rows keep their one action quiet; the turn's panel fills it. */
  readonly variant: 'primary' | 'secondary';
}

/** Retry (the step revises its output for the findings), with a comment, or go on anyway. */
export function SpecCheckActions(props: SpecCheckActionsProps): ReactElement {
  const { sessionId, turnId, testId, variant } = props;
  useI18n();
  const [comment, setComment] = useState<string | null>(null);
  const [busy, setBusy] = useState<boolean>(false);
  const [refusal, setRefusal] = useState<string | null>(null);
  const answer = (next: SpecCheckAnswer): void => {
    setBusy(true);
    setRefusal(null);
    void useSessionStore.getState().answerSpecCheck(sessionId, turnId, next).then((ok) => {
      if (ok) setComment(null);
      else setRefusal(useSessionStore.getState().errorMessage);
    }).finally(() => { setBusy(false); });
  };
  return (
    <div className="space-y-2">
      <div className="flex items-center gap-1.5">
        <Button variant={variant} size="sm" testId={`${testId}-retry`} disabled={busy} onClick={() => { answer({ action: 'revise' }); }}>
          <Icon name="rotate-ccw" />
          {tr('ui.common.retry')}
        </Button>
        <ActionMenu ariaLabel={tr('specCheck.moreWays')} testId={`${testId}-menu`}>
          <DropdownMenuItem testId={`${testId}-comment`} disabled={busy} onSelect={() => { setComment(''); }}>{tr('specCheck.retryComment')}</DropdownMenuItem>
          <DropdownMenuItem testId={`${testId}-go-on`} disabled={busy} onSelect={() => { answer({ action: 'go-on-anyway' }); }}>{tr('specCheck.goOn')}</DropdownMenuItem>
        </ActionMenu>
      </div>
      {comment !== null ? (
        <form
          className="flex gap-2"
          onSubmit={(event) => {
            event.preventDefault();
            if (comment.trim().length > 0) answer({ action: 'retry-with-comment', comment: comment.trim() });
          }}
        >
          <input
            {...part('field')}
            aria-label={tr('board.whatChanges')}
            data-testid={`${testId}-comment-text`}
            value={comment}
            autoFocus
            onChange={(e) => { setComment(e.target.value); }}
            placeholder={tr('board.whatChanges')}
            className={`${FIELD_CLASS} flex-1`}
          />
          <Button type="submit" variant="secondary" size="sm" testId={`${testId}-comment-send`} disabled={busy || comment.trim().length === 0}>{tr('ui.common.retry')}</Button>
        </form>
      ) : null}
      {refusal !== null ? <p role="alert" className="text-xs text-status-error">{refusal}</p> : null}
    </div>
  );
}

function byDocument(findings: readonly OutputFinding[]): [string, OutputFinding[]][] {
  const groups = new Map<string, OutputFinding[]>();
  for (const f of findings) {
    const doc = f.path ?? tr('specCheck.theOutput');
    groups.set(doc, [...(groups.get(doc) ?? []), f]);
  }
  return [...groups.entries()];
}

function FindingGroups(props: { readonly findings: readonly OutputFinding[]; readonly testId: string }): ReactElement {
  return (
    <div data-testid={props.testId} className="space-y-1.5">
      {byDocument(props.findings).map(([doc, items]) => (
        <div key={doc}>
          <p className="font-mono text-2xs text-muted-foreground">{doc}</p>
          <ul className="ml-3 list-disc text-foreground">
            {items.map((f, i) => <li key={i}>{f.message}</li>)}
          </ul>
        </div>
      ))}
    </div>
  );
}

/** One check, numbered by its place in the turn's list: attempt numbers start again after a
 * revise, and a turn keeps its checks across rounds. */
function CheckAttempt(props: { readonly check: SpecCheckAttempt; readonly position: number }): ReactElement {
  const { check } = props;
  const blocking = check.findings.filter((f) => f.severity === 'error');
  const followUps = check.findings.filter((f) => f.severity === 'warning');
  const n = String(props.position);
  return (
    <li data-testid={`spec-check-${n}`} className="space-y-2 px-3.5 py-2.5">
      <p className="flex items-center gap-2">
        <span aria-hidden="true" className={`size-2 rounded-full ${check.passed ? 'bg-status-success' : 'bg-status-error'}`} />
        <span className="font-medium tabular-nums text-foreground">{tr('specCheck.check', { n })}</span>
        <span className={check.passed ? 'text-status-success' : 'text-status-error'}>{check.passed ? tr('specCheck.passed') : tr('status.failed')}</span>
        <span className="ml-auto tabular-nums text-muted-foreground">{formatDateTimeStamp(check.checked_at_utc_ms)}</span>
      </p>
      {blocking.length > 0 ? <FindingGroups findings={blocking} testId={`spec-check-${n}-findings`} /> : null}
      {followUps.length > 0 ? (
        <div className="space-y-1">
          <p className="text-muted-foreground">{tr('specCheck.followUps')}</p>
          <FindingGroups findings={followUps} testId={`spec-check-${n}-follow-ups`} />
        </div>
      ) : null}
    </li>
  );
}

/** Every check of the turn's output against the spec, oldest first, with the way on after a failed one. */
export function SpecChecksPanel(props: { readonly turn: SessionTurn }): ReactElement | null {
  const { turn } = props;
  useI18n();
  const checks = turn.spec_checks ?? [];
  const waiting = specCheckWaits(turn);
  if (checks.length === 0 && !waiting) return null;
  const notRun = checkNotRun(turn);
  return (
    <section data-testid="spec-checks-panel" aria-label={tr('specCheck.title')} className="space-y-2 text-xs">
      <SectionHeading title={tr('specCheck.title')} count={checks.length > 0 ? checks.length : undefined} />
      {checks.length > 0 ? (
        <ul {...part('card')} className="divide-y divide-border rounded-lg border border-border bg-card">
          {checks.map((check, i) => <CheckAttempt key={`${String(i)}:${String(check.checked_at_utc_ms)}`} check={check} position={i + 1} />)}
        </ul>
      ) : null}
      {waiting ? (
        <div className="space-y-1.5">
          <p className="text-muted-foreground">
            {notRun
              ? tr('specCheck.notRun')
              : tr('specCheck.noRetryLeft')}
          </p>
          <SpecCheckActions sessionId={turn.session_id} turnId={turn.id} testId="spec-check" variant="primary" />
        </div>
      ) : null}
    </section>
  );
}
