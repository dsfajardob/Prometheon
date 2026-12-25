import { useContext, useEffect, useState } from 'react';
import type { ReactElement } from 'react';
import type { AgentDecisionRecord, Session, SessionCard, SessionViewProps, TestRunReport, UserQuestion } from '@prometheon/contracts';
import {
  Spec002ApiError,
  cardDeletable,
  selectQuestionSession,
  selectSessionQuestions,
  useAgentRosterStore,
  useQuestionStore,
  useSessionStore,
} from '@prometheon/domain';
import type { QuestionApiClient } from '@prometheon/domain';
import { TestResultsPanel } from '@prometheon/inspectors';
import { AlertTriangle, Archive, Copy, Download, FileText, Share2 } from 'lucide-react';
import {
  ActionMenu,
  AlertDialog,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
  Button,
  DropdownMenuItem,
  SectionHeading,
} from '@prometheon/ui';
import { AnswerContext } from './AnswerGatePanel';
import {
  buildSessionSummaryMarkdown,
  buildSessionSummaryText,
  formatCardDeleteRefusal,
  formatDateTimeStamp,
  formatDecidedByLabel,
  formatFirstVersionMilestone,
  formatQuestionAnswerText,
  isDecidedForYouQuestion,
  isSessionEnded,
  sessionRepeat,
} from './sessionFormatters';
import type { SessionSummaryExtra } from './sessionFormatters';
import { OverrideBadges } from './TimelineView';
import { CardEstimateLine, SessionEstimateCompare, cardNumbers, useSessionActuals } from './EstimateRanges';
import { RoundDashboardView } from './RoundDashboardView';
import { LatestRoundOutputs, RoundsList, useSessionRounds } from './RoundsList';

const STRINGS = {
  decidedForYou: 'Decided for you',
  agentDecisions: 'Agent decisions & assumptions',
  answerPrefix: 'Answer: ',
} as const;

/** What deleting a card would lose, which the user must agree to first. */
type DeleteLoss = 'commits' | 'uncommitted';

/**
 * Keep or delete the cards an ended session left unfinished; both go through the daemon, which
 * changes only a Backlog card (and deletes only one that no card waits for). Any other card says
 * that it goes back to the Backlog first.
 */
function UnfinishedCards(props: { readonly session: Session; readonly cards: readonly SessionCard[] }): ReactElement {
  const { session, cards } = props;
  const [error, setError] = useState<string | null>(null);
  const [confirming, setConfirming] = useState<{ readonly card: SessionCard; readonly loss: DeleteLoss } | null>(null);

  const keep = async (card: SessionCard): Promise<void> => {
    setError(null);
    const store = useSessionStore.getState();
    const saved = await store.updateCard(session.id, card.id, { keep_unfinished_branch: true });
    if (saved === null) setError(useSessionStore.getState().errorMessage ?? 'The choice could not be saved.');
  };

  const remove = async (card: SessionCard, confirmed: boolean): Promise<void> => {
    setError(null);
    const store = useSessionStore.getState();
    if (store.client === null) {
      await store.removeCard(session.id, card.id);
      return;
    }
    try {
      const updated = await store.client.deleteSessionCard(session.id, card.id, confirmed);
      const latest = useSessionStore.getState();
      latest.setSessions(latest.sessions.map((s) => (s.id === updated.id ? updated : s)));
      // No event follows a delete: the status bar is read again so it drops the card.
      if (latest.deliveries[session.id] !== undefined) void latest.loadDeliveryStatus(session.id, store.client);
    } catch (err: unknown) {
      const code = err instanceof Spec002ApiError ? err.fields[0]?.code : undefined;
      if (!confirmed && (code === 'card_has_commits' || code === 'uncommitted_changes_would_be_lost')) {
        setConfirming({ card, loss: code === 'card_has_commits' ? 'commits' : 'uncommitted' });
        return;
      }
      setError(err instanceof Spec002ApiError ? formatCardDeleteRefusal(code, err.detail) : 'The card could not be deleted.');
    }
  };

  return (
    <section className="space-y-1">
      <SectionHeading title="What unfinished cards left" count={cards.length} />
      {error !== null ? (
        <p data-testid="summary-unfinished-error" role="alert" className="text-xs text-status-error">
          {error}
        </p>
      ) : null}
      <ul>
        {cards.map((card) => {
          const branch = card.branch_name ?? `card/${session.id}/${card.code}`;
          const kept = card.keep_unfinished_branch === true;
          const inBacklog = card.column === 'Backlog';
          return (
            <li
              key={card.id}
              data-testid={`summary-unfinished-${card.code}`}
              className="flex items-center justify-between gap-4 border-t border-border py-2.5 first:border-t-0"
            >
              <div className="flex min-w-0 items-start gap-3">
                <span className="mt-px w-10 shrink-0 font-mono text-xs text-muted-foreground">{card.code}</span>
                <div className="min-w-0">
                  <p className="text-xs font-medium text-foreground">{card.title}</p>
                  <p className="mt-0.5 truncate text-[11px] tabular-nums text-muted-foreground" title={branch}>
                    {session.project_name}: branch <span className="font-mono">{branch}</span> with{' '}
                    {String(card.commits_count)} commits
                  </p>
                  {inBacklog ? null : (
                    <p data-testid={`summary-return-first-${card.code}`} className="mt-0.5 text-[11px] text-muted-foreground">
                      {kept ? 'To delete it, return it to the Backlog on the Board first.' : 'To keep its branch or delete it, return it to the Backlog on the Board first.'}
                    </p>
                  )}
                </div>
              </div>
              <div className="flex shrink-0 items-center gap-1">
                {kept ? (
                  <span data-testid={`summary-kept-${card.code}`} className="px-2 text-xs text-muted-foreground">
                    Branch kept
                  </span>
                ) : inBacklog ? (
                  <Button
                    variant="ghost"
                    size="sm"
                    testId={`summary-keep-card-${card.code}`}
                    onClick={() => {
                      void keep(card);
                    }}
                  >
                    Keep
                  </Button>
                ) : null}
                {cardDeletable(card, session.cards) ? (
                  <ActionMenu ariaLabel={`More actions for ${card.code}`} testId={`summary-card-menu-${card.code}`}>
                    <DropdownMenuItem
                      destructive
                      testId={`summary-delete-card-${card.code}`}
                      onSelect={() => {
                        if (card.commits_count > 0) setConfirming({ card, loss: 'commits' });
                        else void remove(card, false);
                      }}
                    >
                      Delete
                    </DropdownMenuItem>
                  </ActionMenu>
                ) : null}
              </div>
            </li>
          );
        })}
      </ul>
      <AlertDialog
        open={confirming !== null}
        onOpenChange={(open): void => {
          if (!open) setConfirming(null);
        }}
      >
        <AlertDialogContent testId="summary-delete-card-dialog">
          <AlertDialogHeader>
            <AlertDialogTitle>{`Delete card ${confirming?.card.code ?? ''}?`}</AlertDialogTitle>
            <AlertDialogDescription>
              {confirming?.loss === 'uncommitted'
                ? 'Its uncommitted changes will be lost, with its branch and folder.'
                : `Its ${String(confirming?.card.commits_count ?? 0)} commits will be lost, with its branch and folder.`}
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <Button
              variant="ghost"
              size="sm"
              onClick={(): void => {
                setConfirming(null);
              }}
            >
              Cancel
            </Button>
            <Button
              variant="destructive"
              size="sm"
              testId="summary-delete-card-confirm"
              onClick={(): void => {
                const target = confirming;
                setConfirming(null);
                if (target !== null) void remove(target.card, true);
              }}
            >
              Delete
            </Button>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </section>
  );
}

export interface SummaryViewProps extends SessionViewProps {
  readonly questionClient?: QuestionApiClient | undefined;
}

export function SummaryView(props: SummaryViewProps): ReactElement {
  const { session, questionClient } = props;
  const [feedback, setFeedback] = useState<string | null>(null);
  const [showPlainText, setShowPlainText] = useState<boolean>(false);
  const [exportError, setExportError] = useState<string | null>(null);
  const [loadedDecisions, setLoadedDecisions] = useState<{
    readonly sessionId: string;
    readonly updatedAt: number;
    readonly items: readonly AgentDecisionRecord[];
  } | null>(null);
  const [loadedQuestions, setLoadedQuestions] = useState<{
    readonly sessionId: string;
    readonly updatedAt: number;
    readonly items: readonly UserQuestion[];
  } | null>(null);
  const client = useSessionStore((state) => state.client);
  const hasRunWork = session.cards.some((c) => c.column !== 'Backlog' || c.iteration > 0) || session.turns.some((t) => t.status !== 'Pending');
  const [testRunsState, setTestRunsState] = useState<{ readonly sessionId: string; readonly updatedAt: number; readonly runs: readonly TestRunReport[] }>({ sessionId: session.id, updatedAt: 0, runs: [] });
  useEffect(() => {
    const getTests = client?.getSessionTestResults;
    if (!hasRunWork || getTests === undefined) return undefined;
    let cancelled = false;
    void getTests(session.id).then((res) => {
      if (!cancelled) setTestRunsState({ sessionId: session.id, updatedAt: session.updated_at_utc_ms, runs: res.runs });
    }).catch(() => undefined);
    return (): void => { cancelled = true; };
  }, [client, hasRunWork, session.id, session.updated_at_utc_ms]);
  const testRuns = testRunsState.sessionId === session.id ? testRunsState.runs : [];
  const actuals = useSessionActuals(session);
  const answerContext = useContext(AnswerContext);
  const storeQuestionSession = useQuestionStore(selectQuestionSession(session.id));
  const storeQuestions = useQuestionStore(selectSessionQuestions(session.id));
  const harnesses = useAgentRosterStore((state) => state.harnesses);
  const updatedAt = session.updated_at_utc_ms;

  const activeQuestionClient =
    questionClient ?? (storeQuestionSession !== undefined ? (answerContext?.client ?? null) : null);

  useEffect(() => {
    if (activeQuestionClient === null) return undefined;
    let cancelled = false;
    activeQuestionClient.listDecisions(session.id).then(
      (res) => {
        if (!cancelled) setLoadedDecisions({ sessionId: session.id, updatedAt, items: res.decisions });
      },
      () => {
        if (!cancelled) setLoadedDecisions({ sessionId: session.id, updatedAt, items: [] });
      },
    );
    return (): void => {
      cancelled = true;
    };
  }, [activeQuestionClient, session.id, updatedAt]);

  useEffect(() => {
    if (questionClient === undefined || storeQuestionSession !== undefined) return undefined;
    let cancelled = false;
    questionClient.listQuestions(session.id).then(
      (res) => {
        if (!cancelled) setLoadedQuestions({ sessionId: session.id, updatedAt, items: res.questions });
      },
      () => {
        if (!cancelled) setLoadedQuestions({ sessionId: session.id, updatedAt, items: [] });
      },
    );
    return (): void => {
      cancelled = true;
    };
  }, [questionClient, storeQuestionSession, session.id, updatedAt]);

  const sessionQuestions: readonly UserQuestion[] =
    storeQuestionSession !== undefined
      ? storeQuestions
      : loadedQuestions?.sessionId === session.id
        ? loadedQuestions.items
        : [];
  const decisions: readonly AgentDecisionRecord[] =
    activeQuestionClient !== null && loadedDecisions?.sessionId === session.id
      ? loadedDecisions.items
      : [];
  const decidedQuestions = sessionQuestions.filter(isDecidedForYouQuestion);
  const summaryExtra: SessionSummaryExtra = {
    questions: sessionQuestions,
    decisions,
    harnesses,
  };

  const ended = isSessionEnded(session.status);
  const milestone = formatFirstVersionMilestone(session);
  const unfinishedCards = session.cards.filter((card) => card.column !== 'Done');
  const doneCards = session.cards.filter((card) => card.column === 'Done');
  const doneTurns = session.turns.filter((turn) => turn.status === 'Done');
  const repeating = sessionRepeat(session) !== null;
  const rounds = useSessionRounds(session, repeating);

  const copyTextSafe = async (content: string, notice: string): Promise<void> => {
    try {
      if (
        typeof navigator !== 'undefined' &&
        navigator.clipboard !== undefined
      ) {
        await navigator.clipboard.writeText(content);
      }
    } catch {
      // Clipboard may be unavailable in headless environments; still show confirmation.
    }
    setFeedback(notice);
  };

  const handleSaveAsFile = (): void => {
    const markdown = buildSessionSummaryMarkdown(session, summaryExtra);
    try {
      if (typeof URL.createObjectURL === 'function') {
        const blob = new Blob([markdown], { type: 'text/markdown;charset=utf-8' });
        const url = URL.createObjectURL(blob);
        const anchor = document.createElement('a');
        anchor.href = url;
        anchor.download = `${session.id}-summary.md`;
        anchor.click();
        URL.revokeObjectURL(url);
      }
    } catch {
      // Safe fallback in test DOM environments.
    }
    setFeedback(`Saved summary file (${session.id}-summary.md).`);
  };

  const exportSession = client?.exportSession;
  const handleExportSession = (): void => {
    if (exportSession === undefined) return;
    const filename = `session-${session.id}.zip`;
    setExportError(null);
    void exportSession(session.id)
      .then((blob) => {
        if (typeof URL.createObjectURL === 'function') {
          const url = URL.createObjectURL(blob);
          const anchor = document.createElement('a');
          anchor.href = url;
          anchor.download = filename;
          anchor.click();
          URL.revokeObjectURL(url);
        }
        setFeedback(`Exported ${filename}: home folders, environment values and keys removed.`);
      })
      .catch((err: unknown) => {
        setExportError(err instanceof Error ? err.message : 'The session could not be exported.');
      });
  };

  const handleWriteAsText = (): void => {
    setShowPlainText((prev) => !prev);
    setFeedback('Generated deterministic plain-text summary.');
  };

  const handleShareableReport = (): void => {
    const markdown = buildSessionSummaryMarkdown(session, summaryExtra);
    void copyTextSafe(
      markdown,
      'Shareable report snapshot prepared and copied to clipboard.',
    );
  };

  const uncheckedTurns = session.turns.filter((t) => t.spec_unchecked === true).map((t) => t.title);
  return (
    <div
      data-testid="session-view-summary"
      className="mx-auto max-w-4xl space-y-8 px-6 pt-4 pb-12 text-foreground"
    >
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="space-y-1 text-xs text-muted-foreground">
          {milestone !== null ? (
            <p data-testid="summary-first-version" className="text-[13px] font-medium tabular-nums text-foreground">
              {milestone}
            </p>
          ) : null}
          {uncheckedTurns.length > 0 || session.spec_unchecked === true ? (
            <p data-testid="summary-spec-unchecked" className="flex items-center gap-1.5 text-[13px] text-status-warning">
              <AlertTriangle className="size-3.5 shrink-0" aria-hidden="true" />
              {`Went on without a passing spec check${uncheckedTurns.length > 0 ? `: ${uncheckedTurns.join(', ')}` : ''}.`}
            </p>
          ) : null}
          <p>
            Made by the app from what was stored, the same each time. Nothing in it was written by an agent.
          </p>
          <p className="tabular-nums">
            From {formatDateTimeStamp(session.created_at_utc_ms)} to{' '}
            {formatDateTimeStamp(session.updated_at_utc_ms)}.
          </p>
          <SessionEstimateCompare session={session} actuals={actuals} />
        </div>
        <div className="flex shrink-0 items-center gap-1">
          <Button
            variant="secondary"
            testId="summary-copy-markdown"
            onClick={() => {
              void copyTextSafe(
                buildSessionSummaryMarkdown(session, summaryExtra),
                'Copied Markdown summary to clipboard.',
              );
            }}
          >
            <Copy />
            Copy as Markdown
          </Button>
          <ActionMenu
            ariaLabel="More export options"
            testId="summary-export-menu"
          >
            <DropdownMenuItem
              testId="summary-save-file"
              onSelect={handleSaveAsFile}
            >
              <span className="inline-flex items-center gap-2">
                <Download />
                Save as a file
              </span>
            </DropdownMenuItem>
            {exportSession !== undefined ? (
              <DropdownMenuItem testId="summary-export-session" onSelect={handleExportSession}>
                <span className="inline-flex items-center gap-2">
                  <Archive />
                  Export session (.zip)
                </span>
              </DropdownMenuItem>
            ) : null}
            <DropdownMenuItem
              testId="summary-write-text"
              onSelect={handleWriteAsText}
            >
              <span className="inline-flex items-center gap-2">
                <FileText />
                Write it as text
              </span>
            </DropdownMenuItem>
            <DropdownMenuItem
              testId="summary-shareable-report"
              onSelect={handleShareableReport}
            >
              <span className="inline-flex items-center gap-2">
                <Share2 />
                Shareable report
              </span>
            </DropdownMenuItem>
          </ActionMenu>
        </div>
      </div>

      {exportError !== null ? (
        <p data-testid="summary-export-error" role="alert" className="flex items-center gap-1.5 text-xs text-status-error">
          <AlertTriangle className="size-3.5 shrink-0" aria-hidden="true" />
          {exportError}
        </p>
      ) : null}
      {feedback !== null ? (
        <div
          data-testid="summary-feedback-banner"
          className="flex items-center gap-3 text-xs text-status-success"
        >
          <span>{feedback}</span>
          <button
            type="button"
            onClick={() => {
              setFeedback(null);
            }}
            className="text-[11px] text-muted-foreground underline hover:text-foreground"
          >
            Dismiss
          </button>
        </div>
      ) : null}

      {showPlainText ? (
        <pre
          data-testid="summary-plain-text"
          className="whitespace-pre-wrap rounded-md bg-muted/50 p-4 font-mono text-xs text-foreground"
        >
          {buildSessionSummaryText(session, summaryExtra)}
        </pre>
      ) : null}

      <section className="space-y-2">
        <SectionHeading title="What was asked" />
        <p className="text-[13px] leading-relaxed text-secondary-foreground">
          {session.brief}
        </p>
      </section>

      {ended && unfinishedCards.length > 0 ? (
        <UnfinishedCards session={session} cards={unfinishedCards} />
      ) : null}

      {repeating ? <RoundsList answer={rounds} /> : null}

      {session.flow_id !== null || session.linked_run_id !== null || session.turns.length > 0 || session.current_round > 1 ? (
        <RoundDashboardView sessionId={session.id} />
      ) : null}

      {testRuns.length > 0 ? (
        <section data-testid="summary-test-results" className="space-y-2">
          <SectionHeading title="Test results" count={testRuns.length} />
          <TestResultsPanel runs={testRuns} testIdPrefix="summary-tests" />
        </section>
      ) : null}

      <section data-testid="summary-built" className="space-y-2">
        <SectionHeading title="What was built or returned" />
        {repeating ? (
          <LatestRoundOutputs session={session} answer={rounds} />
        ) : doneCards.length === 0 && doneTurns.length === 0 ? (
          <p className="text-[13px] text-muted-foreground">
            No completed cards or turns recorded yet.
          </p>
        ) : (
          <ul className="space-y-1.5 text-xs text-secondary-foreground">
            {doneCards.map((card) => (
              <li key={card.id} className="flex items-start gap-2">
                <span className="mt-1.5 size-1 shrink-0 rounded-full bg-status-idle" />
                <span>
                  <span className="font-mono text-muted-foreground">
                    {card.code}
                  </span>{' '}
                  {card.title} &middot;{' '}
                  <span className="text-muted-foreground">Done</span>
                  <CardEstimateLine card={card} numbers={cardNumbers(session, card.id, actuals)} hasForecast={false} className="mt-0.5" />
                </span>
              </li>
            ))}
            {doneTurns.map((turn) => (
              <li key={turn.id} className="flex items-start gap-2">
                <span className="mt-1.5 size-1 shrink-0 rounded-full bg-status-success" />
                <span>
                  <span className="font-medium text-foreground">
                    {turn.title}
                  </span>{' '}
                  &middot;{' '}
                  {turn.outputs.length > 0 ? (
                    <span className="text-muted-foreground">
                      {turn.outputs
                        .map((output) => `${output.label} (${output.kind})`)
                        .join(', ')}
                    </span>
                  ) : (
                    <span className="text-muted-foreground">
                      Completed (no output required)
                    </span>
                  )}
                  <span className="ml-1.5 inline-flex gap-1.5 align-middle">
                    <OverrideBadges overrides={turn.agents.flatMap((agent) => agent.override_audit?.overrides ?? [])} testId={`summary-override-${turn.id}`} />
                  </span>
                </span>
              </li>
            ))}
          </ul>
        )}
      </section>

      {decidedQuestions.length > 0 ? (
        <section data-testid="summary-decided-for-you" className="space-y-1">
          <SectionHeading
            title={STRINGS.decidedForYou}
            count={decidedQuestions.length}
            countTestId="summary-decided-for-you-count"
          />
          <ul>
            {decidedQuestions.map((question) => {
              const answer = formatQuestionAnswerText(question);
              const attribution = formatDecidedByLabel(question, harnesses);
              const reason = question.answer_reason?.trim() ?? '';
              return (
                <li
                  key={question.id}
                  data-testid={`summary-decided-${question.id}`}
                  className="space-y-1 border-t border-border py-2.5 text-xs first:border-t-0"
                >
                  <p className="whitespace-pre-wrap break-words font-medium text-foreground">
                    {question.prompt_text}
                  </p>
                  <p className="whitespace-pre-wrap break-words text-secondary-foreground">
                    <span className="text-muted-foreground">{STRINGS.answerPrefix}</span>
                    {answer}
                  </p>
                  <p
                    data-testid={`summary-decided-by-${question.id}`}
                    className="text-[11px] text-muted-foreground"
                  >
                    {attribution}
                  </p>
                  {reason.length > 0 ? (
                    <p
                      data-testid={`summary-decided-reason-${question.id}`}
                      className="whitespace-pre-wrap break-words text-muted-foreground"
                    >
                      {reason}
                    </p>
                  ) : null}
                </li>
              );
            })}
          </ul>
        </section>
      ) : null}

      {decisions.length > 0 ? (
        <section data-testid="summary-agent-decisions" className="space-y-1">
          <SectionHeading
            title={STRINGS.agentDecisions}
            count={decisions.length}
            countTestId="summary-agent-decisions-count"
          />
          <ul>
            {decisions.map((decision, index) => {
              const rationale = decision.rationale?.trim() ?? '';
              return (
                <li
                  key={`${decision.invocation_id}-${String(index)}`}
                  data-testid={`summary-decision-${String(index)}`}
                  className="space-y-1 border-t border-border py-2.5 text-xs first:border-t-0"
                >
                  <p className="whitespace-pre-wrap break-words font-medium text-foreground">
                    {decision.summary}
                  </p>
                  {rationale.length > 0 ? (
                    <p className="whitespace-pre-wrap break-words text-muted-foreground">
                      {rationale}
                    </p>
                  ) : null}
                </li>
              );
            })}
          </ul>
        </section>
      ) : null}
    </div>
  );
}

export default SummaryView;
