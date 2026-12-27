import { useEffect, useRef, useState } from 'react';
import type { ReactElement } from 'react';
import type {
  AgentId, LabExperimentId, LabProposalId, LabProposalsResponse, LabReview, LabReviewPreflight, LabReviewRequest, LabReviewSource, LabReviewStatus, PluginSurfaceProps, Proposal,
  ProposalAcceptRequest, RunId,
} from '@prometheon/contracts';
import {
  AlertDialog, AlertDialogContent, AlertDialogDescription, AlertDialogFooter, AlertDialogHeader, AlertDialogTitle, Button, Card, CardContent, CardFooter,
  CardHeader, CardTitle, ErrorBanner, NativeSelect, SectionHeading, formatNumber, getLocale, translate, useI18n,
} from '@prometheon/ui';
import type { Locale, MessageKey } from '@prometheon/ui';
import { labDollars } from './labMoney';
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
  /** Incremented by the host page when an experiment review ends so the inbox re-reads right away. */
  readonly reloadKey?: number | undefined;
  /** Called after an accept or undo writes a definition version so the host page can re-read edited prompts. */
  readonly onSettled?: (() => void) | undefined;
}

const message = (e: unknown): string => (e instanceof Error ? e.message : translate(getLocale(), 'promptLab.requestFailed'));
/** The first field of a daemon refusal (`Spec002ApiError.fields`), with its code. */
function refusal(e: unknown): { readonly code: string; readonly message: string } | null {
  const first: unknown = typeof e === 'object' && e !== null && 'fields' in e && Array.isArray(e.fields) ? e.fields[0] : null;
  return typeof first === 'object' && first !== null && 'code' in first && typeof first.code === 'string' && 'message' in first && typeof first.message === 'string'
    ? { code: first.code, message: first.message } : null;
}
const errorText = (e: unknown): string => refusal(e)?.message ?? message(e);
const runs = (n: number, locale: Locale): string =>
  translate(locale, n === 1 ? 'promptLab.runs.one' : 'promptLab.runs.other', { n: formatNumber(n, locale) });
const ENDED: Readonly<Partial<Record<LabReviewStatus, MessageKey>>> = {
  failed: 'promptLab.ended.failed', discarded: 'promptLab.ended.discarded', cancelled: 'promptLab.ended.cancelled',
};
const endedKey = (r: LabReview | undefined): MessageKey | undefined =>
  r === undefined ? undefined : r.status === 'succeeded' ? (r.detail == null ? undefined : 'promptLab.ended.notes') : ENDED[r.status];
/** The end of the last review in a sentence; its detail is the daemon's, as sent. */
const endedLine = (key: MessageKey, detail: string | null | undefined, locale: Locale): string =>
  (detail == null ? translate(locale, 'promptLab.ended.line', { what: translate(locale, key) }) : translate(locale, 'promptLab.ended.lineDetail', { what: translate(locale, key), detail }));
const POLL_MS = 4000;

type Offer = { readonly preflight: LabReviewPreflight; readonly changed: boolean };

/**
 * Coach proposals: in a session's Summary, the proposals resting on that session and the offer
 * of a review, which starts only on the user's click on its stated run (D-088); on the Prompt
 * Lab page, every proposal of the project.
 */
export function ProposalsPanel(props: ProposalsPanelProps): ReactElement | null {
  const { client, scope, host, reloadKey = 0, onSettled } = props;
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
  const reload = (): void => { setTick((k) => k + 1); };
  const { locale, t } = useI18n();

  const refreshTick = host.refreshTick ?? 0;
  useEffect(() => {
    let live = true;
    // A finished run or an action here is a new read.
    const generation = refreshTick + reloadKey + tick;
    client.listProposals(sessionId === null ? undefined : { kind: 'session', session_id: sessionId }).then(
      (value) => { if (live) { setData({ of: sessionId, generation, value }); setFailures(0); } },
      (e: unknown) => { if (live) { setError(errorText(e)); setFailures((n) => n + 1); } },
    );
    return (): void => { live = false; };
  }, [client, sessionId, refreshTick, reloadKey, tick]);
  const shown = data?.of === sessionId ? data.value : null;
  // Only a session's own review is followed here; the inbox lists proposals.
  const running = sessionId !== null && shown?.reviews.some((r) => r.status === 'running') === true;
  useEffect(() => {
    // A running review is read again after each read, failed or not, until it ends; reading starts nothing.
    if (sessionId === null || shown?.reviews.some((r) => r.status === 'running') !== true) return undefined;
    const timer = setTimeout(() => { setTick((n) => n + 1); }, POLL_MS * Math.min(failures + 1, 4));
    return (): void => { clearTimeout(timer); };
  }, [sessionId, shown, failures]);

  const act = (work: () => Promise<unknown>, refused?: (e: unknown) => void, onDone?: () => void): void => {
    setBusy(true);
    setError(null);
    work().then(
      () => { setBusy(false); setCardError(null); reload(); onDone?.(); },
      (e: unknown) => { setBusy(false); if (refused === undefined) setError(errorText(e)); else refused(e); reload(); },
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
  const settle = (id: LabProposalId, work: () => Promise<Proposal>, changed: string, wroteDefinition = false): void => act(work, (e) => {
    const r = refusal(e);
    setCardError({ id, text: r?.code === 'target_changed' ? changed : r?.message ?? message(e) });
  }, wroteDefinition ? onSettled : undefined);

  if (shown === null) return error === null ? null : <ErrorBanner messages={[error]} testId="coach-proposals-error" />;
  const inbox = sessionId === null;
  if (inbox && shown.proposals.length === 0) return null;
  const coachSet = shown.coach.coach_agent_id != null && shown.coach.coach_agent_id !== '';
  const latest = inbox ? undefined : shown.reviews[0];
  // A succeeded review says only what it left out or what changed while it ran.
  const ended = endedKey(latest);
  const runId = running ? latest?.run_id ?? null : null;
  const stop = (id: RunId): void => {
    setStopping(id);
    setError(null);
    client.stopReview(id).then(reload, (e: unknown) => { setStopping(null); setError(errorText(e)); });
  };
  const pending = shown.proposals.filter((v) => v.proposal.status === 'pending').length;
  const canReview = !inbox && coachSet && offer === null && !running;
  return (
    <section className="space-y-3" data-testid="coach-proposals">
      <SectionHeading title={t(inbox ? 'promptLab.proposals' : 'promptLab.coachProposals')} count={pending > 0 ? pending : undefined} actions={canReview ? (
        <>
          <span className="text-xs tabular-nums text-muted-foreground">{runs(1, locale)}</span>
          <Button variant="secondary" size="sm" disabled={busy} testId="coach-review" onClick={(): void => { review(null); }}>{t('promptLab.reviewSession')}</Button>
        </>
      ) : undefined} />
      <ErrorBanner messages={error === null ? [] : [error]} onDismiss={(): void => { setError(null); }} testId="coach-proposals-error" />
      {!inbox && !coachSet ? (
        <p className="text-sm text-muted-foreground" data-testid="coach-unset">{t('promptLab.coachUnset')}</p>
      ) : null}
      {canReview && shown.coach.trigger === 'offer_after_session' && shown.reviews.length === 0 ? (
        <p className="text-sm" data-testid="coach-offer">{t('promptLab.coachOffer')}</p>
      ) : null}
      {offer === null ? null : (
        <ReviewPreflight offer={offer} busy={busy} onBack={(): void => { setOffer(null); }} onConfirm={(): void => { review(offer.preflight.preflight_hash); }} />
      )}
      {running ? (
        <div className="flex items-center gap-2">
          <p role="status" className="text-sm text-muted-foreground" data-testid="coach-running">{t('promptLab.coachRunning')}</p>
          {runId === null ? null : (
            <Button variant="ghost" size="sm" disabled={stopping === runId} testId="coach-stop" onClick={(): void => { stop(runId); }}>{t('pause.cost.stop')}</Button>
          )}
        </div>
      ) : null}
      {ended === undefined || latest === undefined ? null : (
        <p className="text-sm text-status-warning" data-testid="coach-ended">{endedLine(ended, latest.detail, locale)}</p>
      )}
      {shown.proposals.map((v) => {
        const id = v.proposal.proposal_id;
        return (
          <ProposalDiffCard key={id} view={v} busy={busy} error={cardError?.id === id ? cardError.text : null}
            onAccept={(edited): void => { settle(id, () => client.acceptProposal(id, edited === null ? {} : { edited_value: edited }), t('promptLab.changedSinceProposal'), true); }}
            onRefuse={(): void => { setRefusing(id); }}
            onUndo={(): void => { settle(id, () => client.undoProposal(id), t('promptLab.changedSinceAccepted'), true); }} />
        );
      })}
      {shown.proposals.length === 0 && coachSet && !running ? (
        <p className="text-sm text-muted-foreground" data-testid="coach-none">
          {t(latest?.status === 'succeeded' && latest.detail == null ? 'promptLab.nothingToChange' : 'promptLab.noProposals')}
        </p>
      ) : null}
      <AlertDialog open={refusing !== null} onOpenChange={(open): void => { if (!open) setRefusing(null); }}>
        <AlertDialogContent testId="proposal-refuse-dialog">
          <AlertDialogHeader>
            <AlertDialogTitle>{t('promptLab.refuseTitle')}</AlertDialogTitle>
            <AlertDialogDescription>
              {t('promptLab.refuseBody')}
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <Button variant="secondary" size="sm" autoFocus testId="proposal-refuse-cancel" onClick={(): void => { setRefusing(null); }}>{t('ui.common.cancel')}</Button>
            <Button variant="danger" size="sm" disabled={busy} testId="proposal-refuse-confirm" onClick={(): void => {
              if (refusing === null) return;
              const id = refusing;
              setRefusing(null);
              settle(id, () => client.refuseProposal(id), t('promptLab.changedSinceProposal'));
            }}>{t('promptLab.refuse')}</Button>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </section>
  );
}

function ReviewPreflight(props: {
  readonly offer: Offer;
  readonly busy: boolean;
  readonly agentName?: ((agentId: AgentId) => string) | undefined;
  readonly onBack: () => void;
  readonly onConfirm: () => void;
}): ReactElement {
  const { offer: { preflight: p, changed }, busy, agentName } = props;
  const est = p.estimated_tokens;
  const { locale, t } = useI18n();
  const who = agentName === undefined ? p.agent_id : agentName(p.agent_id);
  const given = t(p.source.kind === 'experiment' ? 'promptLab.given.experiment' : 'promptLab.given.session');
  return (
    <Card testId="review-preflight">
      <CardHeader><CardTitle>{t('promptLab.preflightTitle')}</CardTitle></CardHeader>
      <CardContent className="space-y-1.5 text-sm">
        {changed ? <p role="status" className="text-status-warning">{t('promptLab.figuresChanged')}</p> : null}
        <p className="tabular-nums" data-testid="review-preflight-run">
          {t('promptLab.runsOf', { runs: runs(p.runs, locale) })}{' '}{who === p.agent_id ? <span className="font-mono">{who}</span> : <span>{who}</span>}{` ${t('promptLab.on')} `}<span className="font-mono">{p.harness_id}</span>
          {` · ${p.model ?? t('defaultCli.itsDefaultModel')}${p.plan_label == null ? '' : ` · ${p.plan_label}`}`}
        </p>
        <p className="tabular-nums">{t('promptLab.estTokens', { input: formatNumber(est.input_tokens, locale), output: formatNumber(est.output_tokens, locale) })}</p>
        <p className="tabular-nums">{p.estimated_cost_usd == null ? t('promptLab.estCostUnknownModel') : t('promptLab.estCost', { value: labDollars(p.estimated_cost_usd, locale, 4) })}</p>
        {p.file_access == null
          ? <p className="text-muted-foreground">{t('promptLab.reads', { given })}</p>
          : (
            <>
              <p role="note" className="text-status-warning" data-testid="review-preflight-files">{p.file_access}</p>
              <p className="text-muted-foreground">{t('promptLab.isGiven', { given })}</p>
            </>
          )}
      </CardContent>
      <CardFooter className="justify-end gap-2">
        <Button variant="ghost" onClick={props.onBack}>{t('promptLab.back')}</Button>
        <Button variant="secondary" disabled={busy} testId="review-confirm" onClick={props.onConfirm}>{t('promptLab.start', { runs: runs(p.runs, locale) })}</Button>
      </CardFooter>
    </Card>
  );
}

export interface ExperimentReviewerOption {
  readonly agentId: AgentId;
  readonly agentName: string;
  readonly defaultReviewer?: boolean | undefined;
}

export interface ExperimentReviewSectionProps {
  readonly client: ProposalsClient;
  readonly experimentId: LabExperimentId;
  readonly reviewers: readonly ExperimentReviewerOption[];
  readonly disabled?: boolean | undefined;
  readonly refreshTick?: number | undefined;
  /** Called when a review ends so the lab page's proposals inbox reloads immediately. */
  readonly onReviewFinished?: (() => void) | undefined;
}

/**
 * Asks a chosen project agent (the shipped improver by default) to review a finished experiment's
 * results behind the same two-step preflight as a session review (D-088).
 */
export function ExperimentReviewSection(props: ExperimentReviewSectionProps): ReactElement {
  const { client, experimentId, reviewers, disabled = false, refreshTick = 0, onReviewFinished } = props;
  const defaultId = reviewers.find((r) => r.defaultReviewer === true)?.agentId ?? '';
  const [picked, setPicked] = useState<string | null>(null);
  const [data, setData] = useState<{ readonly of: LabExperimentId; readonly generation: number; readonly value: LabProposalsResponse } | null>(null);
  const [tick, setTick] = useState(0);
  const [failures, setFailures] = useState(0);
  const [error, setError] = useState<string | null>(null);
  const [offer, setOffer] = useState<Offer | null>(null);
  const [busy, setBusy] = useState(false);
  const [stopping, setStopping] = useState<RunId | null>(null);
  const wasRunningRef = useRef<{ readonly of: LabExperimentId; readonly running: boolean } | null>(null);
  const reload = (): void => { setTick((k) => k + 1); };
  const { locale, t } = useI18n();

  const selectedId = picked === '' ? ''
    : picked !== null && reviewers.some((r) => r.agentId === picked) ? picked
    : defaultId;
  const agentLabel = (id: AgentId): string => reviewers.find((r) => r.agentId === id)?.agentName ?? id;

  useEffect(() => {
    let live = true;
    const generation = refreshTick + tick;
    client.listProposals({ kind: 'experiment', experiment_id: experimentId }).then(
      (value) => {
        if (!live) return;
        const nowRunning = value.reviews.some((r) => r.status === 'running');
        if (wasRunningRef.current?.of === experimentId && wasRunningRef.current.running && !nowRunning) {
          onReviewFinished?.();
        }
        wasRunningRef.current = { of: experimentId, running: nowRunning };
        setData({ of: experimentId, generation, value });
        setFailures(0);
      },
      (e: unknown) => { if (live) { setError(errorText(e)); setFailures((n) => n + 1); } },
    );
    return (): void => { live = false; };
  }, [client, experimentId, onReviewFinished, refreshTick, tick]);

  const shown = data?.of === experimentId ? data.value : null;
  const running = shown?.reviews.some((r) => r.status === 'running') === true;
  useEffect(() => {
    if (shown?.reviews.some((r) => r.status === 'running') !== true) return undefined;
    const timer = setTimeout(() => { setTick((n) => n + 1); }, POLL_MS * Math.min(failures + 1, 4));
    return (): void => { clearTimeout(timer); };
  }, [shown, failures]);

  const review = (agentId: AgentId, hash: string | null): void => {
    if (agentId === '') return;
    const source: LabReviewSource = { kind: 'experiment', experiment_id: experimentId };
    setBusy(true);
    setError(null);
    let started = false;
    (async (): Promise<void> => {
      try {
        const answer = await client.requestReview(
          hash === null ? { source, agent_id: agentId } : { source, agent_id: agentId, confirmed_preflight_hash: hash },
        );
        if ('preflight_hash' in answer) {
          setOffer({ preflight: answer, changed: false });
        } else {
          started = true;
          setOffer(null);
          wasRunningRef.current = { of: experimentId, running: answer.status === 'running' };
          if (answer.status !== 'running') onReviewFinished?.();
        }
      } catch (e: unknown) {
        if (hash === null || refusal(e)?.code !== 'preflight_changed') throw e;
        const fresh = await client.requestReview({ source, agent_id: agentId });
        setOffer('preflight_hash' in fresh ? { preflight: fresh, changed: true } : null);
      }
    })().then(
      () => { setBusy(false); if (started) reload(); },
      (e: unknown) => { setBusy(false); setError(errorText(e)); if (hash !== null) reload(); },
    );
  };

  const latest = shown?.reviews[0];
  const ended = running ? undefined : endedKey(latest);
  const runId = running ? latest?.run_id ?? null : null;
  const stop = (id: RunId): void => {
    setStopping(id);
    setError(null);
    client.stopReview(id).then(reload, (e: unknown) => { setStopping(null); setError(errorText(e)); });
  };

  return (
    <section className="space-y-3" data-testid="experiment-review-section">
      <SectionHeading title={t('promptLab.experimentReview')} />
      <ErrorBanner messages={error === null ? [] : [error]} onDismiss={(): void => { setError(null); }} testId="experiment-review-error" />
      {!running && offer === null ? (
        <div className="flex flex-wrap items-end gap-3">
          <NativeSelect
            id="lab-experiment-reviewer"
            label={t('promptLab.reviewer')}
            value={selectedId}
            placeholder={t(reviewers.length === 0 ? 'promptLab.noReviewer' : 'promptLab.chooseReviewer')}
            disabled={busy || disabled || reviewers.length === 0}
            testId="experiment-reviewer"
            options={reviewers.map((r) => ({ value: r.agentId, label: r.agentName }))}
            onChange={(v): void => { setPicked(v); setOffer(null); setError(null); }}
          />
          {selectedId === '' ? (
            <Button variant="secondary" size="sm" disabled testId="experiment-review">
              {t(reviewers.length === 0 ? 'promptLab.noReviewer' : 'promptLab.chooseToReview')}
            </Button>
          ) : (
            <div className="flex items-center gap-2">
              <span className="text-xs tabular-nums text-muted-foreground">{runs(1, locale)}</span>
              <Button variant="secondary" size="sm" disabled={busy || disabled} testId="experiment-review" onClick={(): void => { review(selectedId, null); }}>
                {t('promptLab.reviewExperiment')}
              </Button>
            </div>
          )}
        </div>
      ) : null}
      {offer === null ? null : (
        <ReviewPreflight
          offer={offer}
          busy={busy}
          agentName={agentLabel}
          onBack={(): void => { setOffer(null); }}
          onConfirm={(): void => { review(offer.preflight.agent_id, offer.preflight.preflight_hash); }}
        />
      )}
      {running ? (
        <div className="flex items-center gap-2">
          <p role="status" className="text-sm text-muted-foreground" data-testid="experiment-review-running">
            {t('promptLab.experimentRunning', { who: latest === undefined ? t('promptLab.theReviewer') : agentLabel(latest.agent_id) })}
          </p>
          {runId === null ? null : (
            <Button variant="ghost" size="sm" disabled={stopping === runId} testId="experiment-review-stop" onClick={(): void => { stop(runId); }}>{t('pause.cost.stop')}</Button>
          )}
        </div>
      ) : null}
      {ended === undefined || latest === undefined ? null : (
        <p className="text-sm text-status-warning" data-testid="experiment-review-ended">{endedLine(ended, latest.detail, locale)}</p>
      )}
      {!running && latest?.status === 'succeeded' && latest.proposals === 0 && latest.detail == null ? (
        <p className="text-sm text-muted-foreground" data-testid="experiment-review-none">{t('promptLab.nothingToChange')}</p>
      ) : null}
    </section>
  );
}
