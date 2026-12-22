import { useEffect, useState } from 'react';
import type { ReactElement } from 'react';
import type {
  LabProposalId, LabProposalsResponse, LabReview, LabReviewPreflight, LabReviewRequest, LabReviewSource, LabReviewStatus, PluginSurfaceProps, Proposal,
  ProposalAcceptRequest, RunId,
} from '@prometheon/contracts';
import {
  AlertDialog, AlertDialogContent, AlertDialogDescription, AlertDialogFooter, AlertDialogHeader, AlertDialogTitle, Button, Card, CardContent, CardFooter,
  CardHeader, CardTitle, ErrorBanner, SectionHeading,
} from '@prometheon/ui';
import { ProposalDiffCard } from './ProposalDiffCard';

/** The review and proposal routes of the Prompt Lab module, injected with the lab's client. */
export interface ProposalsClient {
  /** Without `confirmed_preflight_hash` the preflight (nothing starts); with the current one, the review it started. */
  readonly requestReview: (req: LabReviewRequest) => Promise<LabReviewPreflight | LabReview>;
  /** The reviews and proposals resting on `source`, or every one of the project (the inbox). */
  readonly listProposals: (source?: LabReviewSource) => Promise<LabProposalsResponse>;
  readonly acceptProposal: (id: LabProposalId, req: ProposalAcceptRequest) => Promise<Proposal>;
  readonly refuseProposal: (id: LabProposalId) => Promise<Proposal>;
  readonly undoProposal: (id: LabProposalId) => Promise<Proposal>;
  /** Stops a running review through its run's cancel route; the review then ends as stopped. */
  readonly stopReview: (runId: RunId) => Promise<unknown>;
}

/** The client's proposal routes, or `null` when it has none. */
export function proposalsOf(c: Partial<ProposalsClient>): ProposalsClient | null {
  const { requestReview, listProposals, acceptProposal, refuseProposal, undoProposal, stopReview } = c;
  return requestReview !== undefined && listProposals !== undefined && acceptProposal !== undefined && refuseProposal !== undefined && undoProposal !== undefined
    && stopReview !== undefined ? { requestReview, listProposals, acceptProposal, refuseProposal, undoProposal, stopReview } : null;
}

export interface ProposalsPanelProps extends PluginSurfaceProps {
  readonly client: ProposalsClient;
}

const message = (e: unknown): string => (e instanceof Error ? e.message : 'The request failed.');
/** The first field of a daemon refusal (`Spec002ApiError.fields`), with its code. */
function refusal(e: unknown): { readonly code: string; readonly message: string } | null {
  const first: unknown = typeof e === 'object' && e !== null && 'fields' in e && Array.isArray(e.fields) ? e.fields[0] : null;
  return typeof first === 'object' && first !== null && 'code' in first && typeof first.code === 'string' && 'message' in first && typeof first.message === 'string'
    ? { code: first.code, message: first.message } : null;
}
const runs = (n: number): string => `${String(n)} ${n === 1 ? 'run' : 'runs'}`;
const ENDED: Readonly<Partial<Record<LabReviewStatus, string>>> = {
  failed: 'The last review failed', discarded: 'The last review was thrown away because something changed while it ran', cancelled: 'The last review was stopped',
};
const POLL_MS = 4000;

type Offer = { readonly preflight: LabReviewPreflight; readonly changed: boolean };

/**
 * Coach proposals: in a session's Summary, the proposals resting on that session and the offer
 * of a review, which starts only on the user's click on its stated run (D-088); on the Prompt
 * Lab page, every proposal of the project.
 */
export function ProposalsPanel(props: ProposalsPanelProps): ReactElement | null {
  const { client, scope, host } = props;
  const sessionId = scope.kind === 'session' ? scope.sessionId : null;
  const [data, setData] = useState<{ readonly of: string | null; readonly generation: number; readonly value: LabProposalsResponse } | null>(null);
  const [tick, setTick] = useState(0);
  const [error, setError] = useState<string | null>(null);
  const [cardError, setCardError] = useState<{ readonly id: LabProposalId; readonly text: string } | null>(null);
  const [offer, setOffer] = useState<Offer | null>(null);
  const [busy, setBusy] = useState(false);
  // Reads that failed in a row: a running review is read again after them too, less often.
  const [failures, setFailures] = useState(0);
  const [stopping, setStopping] = useState<RunId | null>(null);
  const [refusing, setRefusing] = useState<LabProposalId | null>(null);
  const reload = (): void => { setTick((t) => t + 1); };

  const refreshTick = host.refreshTick ?? 0;
  useEffect(() => {
    let live = true;
    // A finished run or an action here is a new read.
    const generation = refreshTick + tick;
    client.listProposals(sessionId === null ? undefined : { kind: 'session', session_id: sessionId }).then(
      (value) => { if (live) { setData({ of: sessionId, generation, value }); setFailures(0); } },
      (e: unknown) => { if (live) { setError(message(e)); setFailures((n) => n + 1); } },
    );
    return (): void => { live = false; };
  }, [client, sessionId, refreshTick, tick]);
  const shown = data?.of === sessionId ? data.value : null;
  // Only a session's own review is followed here; the inbox lists proposals.
  const running = sessionId !== null && shown?.reviews.some((r) => r.status === 'running') === true;
  useEffect(() => {
    // A running review is read again after each read, failed or not, until it ends; reading starts nothing.
    if (sessionId === null || shown?.reviews.some((r) => r.status === 'running') !== true) return undefined;
    const t = setTimeout(() => { setTick((n) => n + 1); }, POLL_MS * Math.min(failures + 1, 4));
    return (): void => { clearTimeout(t); };
  }, [sessionId, shown, failures]);

  const act = (work: () => Promise<unknown>, refused?: (e: unknown) => void): void => {
    setBusy(true);
    setError(null);
    work().then(
      () => { setBusy(false); setCardError(null); reload(); },
      (e: unknown) => { setBusy(false); if (refused === undefined) setError(message(e)); else refused(e); reload(); },
    );
  };
  const review = (hash: string | null): void => {
    if (sessionId === null) return;
    const source: LabReviewSource = { kind: 'session', session_id: sessionId };
    act(async () => {
      try {
        const answer = await client.requestReview(hash === null ? { source } : { source, confirmed_preflight_hash: hash });
        setOffer('preflight_hash' in answer ? { preflight: answer, changed: false } : null);
      } catch (e: unknown) {
        if (hash === null || refusal(e)?.code !== 'preflight_changed') throw e;
        // The record or the agent changed since the figures were shown: show the new ones.
        const fresh = await client.requestReview({ source });
        setOffer('preflight_hash' in fresh ? { preflight: fresh, changed: true } : null);
      }
    });
  };
  const settle = (id: LabProposalId, work: () => Promise<Proposal>, changed: string): void => act(work, (e) => {
    const r = refusal(e);
    setCardError({ id, text: r?.code === 'target_changed' ? changed : r?.message ?? message(e) });
  });

  if (shown === null) return error === null ? null : <ErrorBanner messages={[error]} testId="coach-proposals-error" />;
  const inbox = sessionId === null;
  if (inbox && shown.proposals.length === 0) return null;
  const coachSet = shown.coach.coach_agent_id != null && shown.coach.coach_agent_id !== '';
  const latest = inbox ? undefined : shown.reviews[0];
  // A succeeded review says only what it left out or what changed while it ran.
  const ended = latest === undefined ? undefined
    : latest.status === 'succeeded' ? (latest.detail == null ? undefined : 'Notes from the last review') : ENDED[latest.status];
  const runId = running ? latest?.run_id ?? null : null;
  const stop = (id: RunId): void => {
    setStopping(id);
    setError(null);
    client.stopReview(id).then(reload, (e: unknown) => { setStopping(null); setError(message(e)); });
  };
  const pending = shown.proposals.filter((v) => v.proposal.status === 'pending').length;
  const canReview = !inbox && coachSet && offer === null && !running;
  return (
    <section className="space-y-3" data-testid="coach-proposals">
      <SectionHeading title={inbox ? 'Proposals' : 'Coach proposals'} count={pending > 0 ? pending : undefined} actions={canReview ? (
        <>
          <span className="text-xs tabular-nums text-muted-foreground">{runs(1)}</span>
          <Button variant="secondary" size="sm" disabled={busy} testId="coach-review" onClick={(): void => { review(null); }}>Review this session</Button>
        </>
      ) : undefined} />
      <ErrorBanner messages={error === null ? [] : [error]} onDismiss={(): void => { setError(null); }} testId="coach-proposals-error" />
      {!inbox && !coachSet ? (
        <p className="text-sm text-muted-foreground" data-testid="coach-unset">Choose a coach agent in this project&apos;s Prompt Lab settings to review a session.</p>
      ) : null}
      {canReview && shown.coach.trigger === 'offer_after_session' && shown.reviews.length === 0 ? (
        <p className="text-sm" data-testid="coach-offer">The coach can review this session and propose changes for you to accept or refuse. It starts only when you click.</p>
      ) : null}
      {offer === null ? null : (
        <ReviewPreflight offer={offer} busy={busy} onBack={(): void => { setOffer(null); }} onConfirm={(): void => { review(offer.preflight.preflight_hash); }} />
      )}
      {running ? (
        <div className="flex items-center gap-2">
          <p role="status" className="text-sm text-muted-foreground" data-testid="coach-running">The coach is reviewing this session. Its proposals appear here when it ends.</p>
          {runId === null ? null : (
            <Button variant="ghost" size="sm" disabled={stopping === runId} testId="coach-stop" onClick={(): void => { stop(runId); }}>Stop</Button>
          )}
        </div>
      ) : null}
      {ended === undefined || latest === undefined ? null : (
        <p className="text-sm text-status-warning" data-testid="coach-ended">{latest.detail == null ? `${ended}.` : `${ended}: ${latest.detail}`}</p>
      )}
      {shown.proposals.map((v) => {
        const id = v.proposal.proposal_id;
        return (
          <ProposalDiffCard key={id} view={v} busy={busy} error={cardError?.id === id ? cardError.text : null}
            onAccept={(edited): void => { settle(id, () => client.acceptProposal(id, edited === null ? {} : { edited_value: edited }), 'This changed since the proposal was made.'); }}
            onRefuse={(): void => { setRefusing(id); }}
            onUndo={(): void => { settle(id, () => client.undoProposal(id), 'This changed since it was accepted, so it can no longer be undone here.'); }} />
        );
      })}
      {shown.proposals.length === 0 && coachSet && !running ? (
        <p className="text-sm text-muted-foreground" data-testid="coach-none">
          {latest?.status === 'succeeded' && latest.detail == null ? 'The last review found nothing to change.' : 'No proposals yet.'}
        </p>
      ) : null}
      <AlertDialog open={refusing !== null} onOpenChange={(open): void => { if (!open) setRefusing(null); }}>
        <AlertDialogContent testId="proposal-refuse-dialog">
          <AlertDialogHeader>
            <AlertDialogTitle>Refuse this proposal?</AlertDialogTitle>
            <AlertDialogDescription>
              A refused proposal cannot be brought back. To get it again the coach would need a new review, which is another paid run.
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <Button variant="secondary" size="sm" autoFocus testId="proposal-refuse-cancel" onClick={(): void => { setRefusing(null); }}>Cancel</Button>
            <Button variant="danger" size="sm" disabled={busy} testId="proposal-refuse-confirm" onClick={(): void => {
              if (refusing === null) return;
              const id = refusing;
              setRefusing(null);
              settle(id, () => client.refuseProposal(id), 'This changed since the proposal was made.');
            }}>Refuse</Button>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </section>
  );
}

function ReviewPreflight(props: { readonly offer: Offer; readonly busy: boolean; readonly onBack: () => void; readonly onConfirm: () => void }): ReactElement {
  const { offer: { preflight: p, changed }, busy } = props;
  const t = p.estimated_tokens;
  return (
    <Card testId="review-preflight">
      <CardHeader><CardTitle>Before the review runs</CardTitle></CardHeader>
      <CardContent className="space-y-1.5 text-sm">
        {changed ? <p role="status" className="text-status-warning">The figures changed since you looked: these are the new ones.</p> : null}
        <p className="tabular-nums" data-testid="review-preflight-run">
          {`${runs(p.runs)} of `}<span className="font-mono">{p.agent_id}</span>{' on '}<span className="font-mono">{p.harness_id}</span>
          {` · ${p.model ?? 'its default model'}${p.plan_label == null ? '' : ` · ${p.plan_label}`}`}
        </p>
        <p className="tabular-nums">{`Estimated tokens: ${t.input_tokens.toLocaleString()} in, ${t.output_tokens.toLocaleString()} out (an estimate)`}</p>
        <p className="tabular-nums">{p.estimated_cost_usd == null ? 'Estimated cost: unknown, the model has no catalog price' : `Estimated cost: $${p.estimated_cost_usd.toFixed(4)} (an estimate)`}</p>
        <p className="text-muted-foreground">It reads this session&apos;s record and changes nothing; each proposal waits for you.</p>
      </CardContent>
      <CardFooter className="justify-end gap-2">
        <Button variant="ghost" onClick={props.onBack}>Back</Button>
        <Button variant="secondary" disabled={busy} testId="review-confirm" onClick={props.onConfirm}>{`Start ${runs(p.runs)}`}</Button>
      </CardFooter>
    </Card>
  );
}
