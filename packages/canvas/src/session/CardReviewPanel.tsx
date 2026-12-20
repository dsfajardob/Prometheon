import { useCallback, useEffect, useRef, useState } from 'react';
import type { FormEvent, ReactElement } from 'react';
import { gateCanSendBack } from '@prometheon/contracts';
import type { Actor, CardReviewEntry, GateDecision, IdentityOverview, LinkedFolder, Session, SessionCard } from '@prometheon/contracts';
import { useSessionStore } from '@prometheon/domain';
import type { Spec003ApiClient } from '@prometheon/domain';
import { Button, Textarea } from '@prometheon/ui';
import { ChevronDown } from 'lucide-react';
import { CardDiffPage } from './CardDiffPage';
import { formatDateTimeStamp } from './sessionFormatters';

export interface CardReviewPanelProps {
  readonly session: Session;
  readonly card: SessionCard;
  readonly folders: readonly LinkedFolder[];
  readonly client: Spec003ApiClient | null;
  readonly expanded: boolean;
}

function resolveFolderIdentityName(overview: IdentityOverview, folderId: string | null): string | null {
  const entry = folderId === null ? undefined : overview.folders.find((f) => f.folder_id === folderId);
  const reading = entry !== undefined ? entry.reading : overview.global;
  const name = reading?.identity.name.trim() ?? '';
  return name.length > 0 ? name : null;
}

function formatReviewDecision(decision: GateDecision): string {
  switch (decision.decision) {
    case 'approve': return 'Approved';
    case 'send_back': return `Sent back: ${decision.note}`;
    case 'select': return 'Selected';
    case 'stop': return 'Stopped';
    default: { const unreachable: never = decision; return unreachable; }
  }
}

function formatActor(by: Actor): string {
  switch (by.kind) {
    case 'user': return 'You';
    case 'system': return 'System';
    case 'agent': return by.agent_id;
    default: { const unreachable: never = by; return unreachable; }
  }
}

/** Review mode of the card diff drawer and full page: Merge/Send back at an open ApproveCard gate, quiet notices, waiting sentence, and history above CardDiffPage. */
export function CardReviewPanel(props: CardReviewPanelProps): ReactElement {
  const { session, card, folders, client } = props;
  const openGate = useSessionStore((s) =>
    s.gates?.find((g) => g.session_id === session.id && g.kind === 'approve_card' && g.card_id === card.id && (g.closed_note ?? null) === null) ?? null,
  );
  const lastMove = useSessionStore((s) => s.cardMoves[session.id]?.[card.id] ?? null);

  const [identity, setIdentity] = useState<{ readonly key: string; readonly name: string | null } | null>(null);
  const [reviews, setReviews] = useState<readonly CardReviewEntry[]>([]);
  const [historyExpanded, setHistoryExpanded] = useState<boolean | null>(null);
  const [sendBackOpen, setSendBackOpen] = useState<boolean>(false);
  const [note, setNote] = useState<string>('');
  const [busy, setBusy] = useState<boolean>(false);
  const [refusal, setRefusal] = useState<string | null>(null);
  const reviewReq = useRef(0);

  const cardFolderId = card.folder_id ?? folders[0]?.id ?? null;
  const identityKey = openGate === null ? null : `${openGate.gate_id}:${cardFolderId ?? ''}`;
  const identityName = identityKey !== null && identity?.key === identityKey ? identity.name : null;
  const identityLoaded = identityKey !== null && (client?.getGitIdentity === undefined || identity?.key === identityKey);

  useEffect(() => {
    if (useSessionStore.getState().gates === null) void useSessionStore.getState().loadGates(client ?? undefined);
  }, [client]);

  const fetchReviews = useCallback((): void => {
    const get = client?.getCardReviews;
    if (get === undefined) return;
    reviewReq.current += 1;
    const asked = reviewReq.current;
    void get(session.id, card.id).then((list) => {
      if (asked === reviewReq.current) setReviews(list);
    }).catch(() => undefined);
  }, [client, session.id, card.id]);

  useEffect(() => {
    fetchReviews();
    return (): void => { reviewReq.current += 1; };
  }, [fetchReviews]);

  useEffect(() => {
    const getIdentity = client?.getGitIdentity;
    if (identityKey === null || getIdentity === undefined) return undefined;
    let cancelled = false;
    void getIdentity(session.project_id ?? null).then((overview) => {
      if (!cancelled) setIdentity({ key: identityKey, name: resolveFolderIdentityName(overview, cardFolderId) });
    }).catch(() => {
      if (!cancelled) setIdentity({ key: identityKey, name: null });
    });
    return (): void => { cancelled = true; };
  }, [client, identityKey, session.project_id, cardFolderId]);

  const decide = (decision: GateDecision): void => {
    if (openGate === null || busy) return;
    setBusy(true);
    setRefusal(null);
    void useSessionStore.getState().decideGate(openGate, decision, client ?? undefined).then((ok) => {
      if (ok) { setSendBackOpen(false); setNote(''); fetchReviews(); }
      else { const st = useSessionStore.getState(); setRefusal(st.lastGateError ?? st.errorMessage ?? 'The decision could not be saved.'); }
    }).finally(() => { setBusy(false); });
  };

  const notices: { readonly id: string; readonly dotClass: string; readonly text: string }[] = [];
  if (card.qa_not_passed_flag === true || card.qa_passed === false) notices.push({ id: 'qa', dotClass: 'bg-status-error', text: 'QA not passed' });
  if (card.conflict_retry_used === true) notices.push({ id: 'conflict', dotClass: 'bg-status-warning', text: 'A merge conflict was already sent back once' });
  if (card.column === 'Blocked') {
    const comment = lastMove?.to === 'Blocked' && lastMove.comment != null && lastMove.comment.trim().length > 0 ? lastMove.comment.trim() : null;
    notices.push({ id: 'blocked', dotClass: 'bg-status-error', text: comment !== null ? `Blocked: ${comment}` : 'Blocked' });
  }

  const waitingSentence = openGate !== null ? null
    : card.column === 'HumanReview' ? 'Waiting for the review step to finish.'
      : card.column === 'InProgress' && card.conflict_retry_used === true ? 'Being reworked after a merge conflict.'
        : null;

  const hasBar = openGate !== null || waitingSentence !== null || notices.length > 0 || refusal !== null || reviews.length > 0;
  const showHistory = historyExpanded ?? reviews.length <= 3;

  const topBar = hasBar ? (
    <section role="region" aria-label={`Review ${card.code}`} data-testid="card-review-bar" className="space-y-2 rounded-lg border border-border bg-card px-3 py-2.5 text-xs">
      {openGate !== null ? (
        <div className="space-y-2">
          <div className="flex flex-wrap items-center gap-2">
            <Button variant="primary" size="sm" testId="card-review-merge" disabled={busy} onClick={() => { decide({ decision: 'approve' }); }}>
              {identityName !== null ? `Merge as ${identityName}` : 'Merge'}
            </Button>
            {gateCanSendBack(openGate) && !sendBackOpen ? (
              <Button variant="secondary" size="sm" testId="card-review-send-back" disabled={busy} onClick={() => { setSendBackOpen(true); }}>
                Send back
              </Button>
            ) : null}
            {identityLoaded && identityName === null ? (
              <span data-testid="card-review-no-identity" className="text-muted-foreground">The merge will ask for a Git identity.</span>
            ) : null}
          </div>
          {sendBackOpen ? (
            <form onSubmit={(e: FormEvent<HTMLFormElement>) => { e.preventDefault(); const t = note.trim(); if (t.length > 0) decide({ decision: 'send_back', note: t }); }} className="space-y-2">
              <Textarea ariaLabel="What should change" testId="card-review-send-back-note" rows={2} required disabled={busy} value={note} onChange={(e) => { setNote(e.target.value); }} placeholder="What should change?" />
              <div className="flex items-center gap-2">
                <Button type="submit" variant="secondary" size="sm" testId="card-review-send-back-submit" disabled={busy || note.trim().length === 0}>Send back</Button>
                <Button type="button" variant="ghost" size="sm" testId="card-review-send-back-cancel" disabled={busy} onClick={() => { setSendBackOpen(false); setNote(''); }}>Cancel</Button>
              </div>
            </form>
          ) : null}
        </div>
      ) : waitingSentence !== null ? (
        <p data-testid="card-review-waiting" className="text-muted-foreground">{waitingSentence}</p>
      ) : null}

      {refusal !== null ? <p role="alert" data-testid="card-review-refusal" className="text-status-error">{refusal}</p> : null}

      {notices.length > 0 ? (
        <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
          {notices.map((n) => (
            <span key={n.id} data-testid={`card-review-notice-${n.id}`} className="inline-flex items-center gap-1.5 text-muted-foreground">
              <span aria-hidden="true" className={`size-1.5 shrink-0 rounded-full ${n.dotClass}`} />
              <span>{n.text}</span>
            </span>
          ))}
        </div>
      ) : null}

      {reviews.length > 0 ? (
        <div data-testid="card-review-history" className="border-t border-border pt-2">
          <button
            type="button"
            data-testid="card-review-history-toggle"
            aria-expanded={showHistory}
            onClick={() => { setHistoryExpanded(!showHistory); }}
            className="flex w-full cursor-pointer items-center justify-between text-left font-medium text-muted-foreground transition-colors hover:text-foreground"
          >
            <span>Review history (<span className="tabular-nums">{String(reviews.length)}</span>)</span>
            <ChevronDown className={`size-3.5 transition-transform ${showHistory ? 'rotate-180' : ''}`} aria-hidden="true" />
          </button>
          {showHistory ? (
            <ol className="mt-1.5 space-y-1">
              {reviews.map((entry, idx) => (
                <li key={`${entry.gate_id}-${String(entry.decided_at_utc_ms)}-${String(idx)}`} data-testid="card-review-history-entry" className="flex flex-wrap items-baseline gap-x-2 gap-y-0.5 text-muted-foreground">
                  <span className="font-mono text-[11px] tabular-nums">R{String(entry.round)}</span>
                  <span className="text-foreground">{formatReviewDecision(entry.decision)}</span>
                  <span>{formatActor(entry.by)}</span>
                  {entry.merge_commit != null && entry.merge_commit.length > 0 ? (
                    <span className="font-mono text-[11px] tabular-nums">{entry.merge_commit.slice(0, 7)}</span>
                  ) : null}
                  <span className="ml-auto text-[11px] tabular-nums">{formatDateTimeStamp(entry.decided_at_utc_ms)}</span>
                </li>
              ))}
            </ol>
          ) : null}
        </div>
      ) : null}
    </section>
  ) : null;

  return <CardDiffPage {...props} topBar={topBar} />;
}
