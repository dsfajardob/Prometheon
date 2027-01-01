import { useContext, useEffect, useMemo, useState } from 'react';
import type { ReactElement } from 'react';
import { REPORT_INLINE_ASSET_MAX_BYTES, isPassiveRasterImageMime } from '@prometheon/contracts';
import type {
  AgentDecisionRecord,
  ReportAssetEntry,
  Session,
  SessionCard,
  SessionReportAssetManifest,
  SessionSummaryReport,
  SessionSummaryResponse,
  SessionViewProps,
  TestRunReport,
  UserQuestion,
} from '@prometheon/contracts';
import {
  Spec002ApiError,
  cardDeletable,
  createAssetCatalogApiClient,
  createDeliveryToolsClient,
  createMediaReviewApiClient,
  createPlatformApiClient,
  selectQuestionSession,
  selectSessionQuestions,
  useAgentRosterStore,
  useQuestionStore,
  useSessionStore,
} from '@prometheon/domain';
import type { AssetCatalogApiClient, DeliveryToolsClient, MediaReviewApiClient, PlatformApiClient, QuestionApiClient } from '@prometheon/domain';
import type { SummaryRunInside } from '@prometheon/contracts';
import { TestResultsPanel } from '@prometheon/inspectors';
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
  Icon,
  SectionHeading,
  TextWithPictures,
  part,
  useAttachmentHost,
  useI18n,
} from '@prometheon/ui';
import { AnswerContext } from './AnswerGatePanel';
import {
  buildSessionSummaryMarkdown,
  buildSessionSummaryText,
  formatAssetKindLabel,
  formatAssetMeasures,
  formatByteSize,
  formatCardDeleteRefusal,
  formatDateTimeStamp,
  formatDecidedByLabel,
  formatFirstVersionMilestone,
  formatProcessKind,
  formatQuestionAnswerText,
  formatSummaryAgentUsage,
  formatSubRunState,
  formatSummaryFallback,
  isDecidedForYouQuestion,
  isSessionEnded,
  sessionRepeat,
} from './sessionFormatters';
import type { SessionSummaryExtra } from './sessionFormatters';
import { resolveApiBaseUrl } from '../origin';
import { OverrideBadges } from './OverrideBadges';
import { ScreenshotGallery } from './ScreenshotGallery';
import { CardEstimateLine, SessionEstimateCompare, cardNumbers, useSessionActuals } from './EstimateRanges';
import { RoundDashboardView } from './RoundDashboardView';
import { LatestRoundOutputs, RoundsList, useSessionRounds } from './RoundsList';
import { ChildFlowsPanel, useNestedSummaryFold } from './ChildFlowsPanel';
import { ShareableReportModal } from './ShareableReportModal';
import { SummaryOutcome } from './SummaryOutcome';

/** What deleting a card would lose, which the user must agree to first. */
type DeleteLoss = 'commits' | 'uncommitted';

/**
 * Keep or delete the cards an ended session left unfinished; both go through the daemon, which
 * changes only a Backlog card (and deletes only one that no card waits for). Any other card says
 * that it goes back to the Backlog first.
 */
/** Whether the card ever ran: a branch, a commit, tokens spent, a send-back, a column past the Backlog, or a step's output for it. */
function cardHasRun(session: Session, card: SessionCard): boolean {
  return card.branch_name != null || card.commits_count > 0 || card.total_tokens > 0 || card.sent_back_count > 0
    || card.column !== 'Backlog' || session.turns.some((t) => t.outputs.some((o) => o.card_code === card.code));
}

function UnfinishedCards(props: { readonly session: Session; readonly cards: readonly SessionCard[] }): ReactElement {
  const { session, cards } = props;
  const [error, setError] = useState<string | null>(null);
  const [confirming, setConfirming] = useState<{ readonly card: SessionCard; readonly loss: DeleteLoss } | null>(null);
  const { t: tr } = useI18n();

  const keep = async (card: SessionCard): Promise<void> => {
    setError(null);
    const store = useSessionStore.getState();
    const saved = await store.updateCard(session.id, card.id, { keep_unfinished_branch: true });
    if (saved === null) setError(useSessionStore.getState().errorMessage ?? tr('summary.saveFailed'));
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
      setError(err instanceof Spec002ApiError ? formatCardDeleteRefusal(code, err.detail) : tr('session.cardDelete.failed'));
    }
  };

  return (
    <section className="space-y-1">
      <SectionHeading title={tr('summary.unfinishedCards')} count={cards.length} />
      {error !== null ? (
        <p data-testid="summary-unfinished-error" role="alert" className="text-xs text-status-error">
          {error}
        </p>
      ) : null}
      <ul>
        {cards.map((card) => {
          // Whether it ran is read from its run, not its branch: a card run in a folder without
          // Git has none. Without a branch there is nothing to keep.
          const branch = card.branch_name ?? null;
          const neverStarted = branch === null && !cardHasRun(session, card);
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
                  {neverStarted ? (
                    <p data-testid={`summary-unstarted-${card.code}`} className="mt-0.5 truncate text-2xs text-muted-foreground">
                      {tr('summary.neverStarted')}
                    </p>
                  ) : branch === null ? null : (
                    <p className="mt-0.5 truncate text-2xs tabular-nums text-muted-foreground" title={branch}>
                      {tr('summary.branchLine', { project: session.project_name, branch, count: card.commits_count })}
                    </p>
                  )}
                  {inBacklog ? null : (
                    <p data-testid={`summary-return-first-${card.code}`} className="mt-0.5 text-2xs text-muted-foreground">
                      {tr(kept ? 'summary.returnFirstToDelete' : 'summary.returnFirst', { backlog: tr('board.column.backlog') })}
                    </p>
                  )}
                </div>
              </div>
              <div className="flex shrink-0 items-center gap-1">
                {kept ? (
                  <span data-testid={`summary-kept-${card.code}`} className="px-2 text-xs text-muted-foreground">
                    {tr('summary.branchKept')}
                  </span>
                ) : inBacklog && branch !== null ? (
                  <Button
                    variant="ghost"
                    size="sm"
                    testId={`summary-keep-card-${card.code}`}
                    onClick={() => {
                      void keep(card);
                    }}
                  >
                    {tr('summary.keep')}
                  </Button>
                ) : null}
                {cardDeletable(card, session.cards) ? (
                  <ActionMenu ariaLabel={tr('board.moreActions', { code: card.code })} testId={`summary-card-menu-${card.code}`}>
                    <DropdownMenuItem
                      destructive
                      testId={`summary-delete-card-${card.code}`}
                      onSelect={() => {
                        if (card.commits_count > 0) setConfirming({ card, loss: 'commits' });
                        else void remove(card, false);
                      }}
                    >
                      {tr('summary.delete')}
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
            <AlertDialogTitle>{tr('summary.deleteCard', { code: confirming?.card.code ?? '' })}</AlertDialogTitle>
            <AlertDialogDescription>
              {confirming?.loss === 'uncommitted'
                ? tr('summary.loseUncommitted')
                : tr('summary.loseCommits', { count: confirming?.card.commits_count ?? 0 })}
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
              {tr('ui.common.cancel')}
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
              {tr('summary.delete')}
            </Button>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </section>
  );
}

const EMPTY_PROMPTS: Readonly<Record<string, string>> = {};
interface SummaryMediaThumb { readonly id: string; readonly src: string; readonly path: string; readonly facts: string; readonly caption: string | null }

const canInlineReportImage = (entry: ReportAssetEntry): boolean =>
  !entry.omitted_large_binary && entry.inline_base64 != null && entry.inline_base64.length > 0 && isPassiveRasterImageMime(entry.mime) && entry.size_bytes <= REPORT_INLINE_ASSET_MAX_BYTES;
const formatManifestFacts = (entry: ReportAssetEntry): string =>
  [formatAssetKindLabel(entry.kind), formatByteSize(entry.size_bytes), formatAssetMeasures(entry.measures)].filter((p): p is string => p !== null).join(' · ');
const joinAssetCaption = (prompt: string | null | undefined, description: string | null | undefined): string | null => {
  const [p, d] = [prompt?.trim() ?? '', description?.trim() ?? ''];
  return p.length > 0 && d.length > 0 && d !== p ? `${p} — ${d}` : p || d || null;
};

export function appendReportManifestMarkdown(markdown: string, manifest: SessionReportAssetManifest | null): string {
  if (manifest === null || manifest.entries.length === 0) return markdown;
  const lines: string[] = [markdown, '', '## Assets', ''];
  for (const e of manifest.entries) {
    const desc = e.description?.trim() ?? '';
    const inline = canInlineReportImage(e);
    lines.push(`- \`${e.relative_path}\` (${formatManifestFacts(e)})${desc ? ` — ${desc}` : ''}${inline ? '' : ' (omitted from inline report)'}`);
    if (inline && e.inline_base64 != null) lines.push(`  ![${e.relative_path}](data:${(e.mime.split(';')[0] ?? e.mime).trim().toLowerCase()};base64,${e.inline_base64})`);
  }
  if (manifest.truncated) lines.push('', '_Additional session assets were omitted beyond the report limit._');
  return lines.join('\n');
}

export function appendReportManifestText(text: string, manifest: SessionReportAssetManifest | null): string {
  if (manifest === null || manifest.entries.length === 0) return text;
  const lines: string[] = [text, '', 'Assets:'];
  for (const e of manifest.entries) {
    const desc = e.description?.trim() ?? '';
    // Plain text holds no pictures, so whether the Markdown inlines one is no fact of the file.
    lines.push(`* ${e.relative_path} (${formatManifestFacts(e)})${desc ? ` — ${desc}` : ''}`);
  }
  if (manifest.truncated) lines.push('* Additional session assets were omitted beyond the report limit.');
  return lines.join('\n');
}

export interface SummaryViewProps extends SessionViewProps {
  readonly questionClient?: QuestionApiClient | undefined;
  readonly mediaReviewClient?: MediaReviewApiClient | undefined;
  readonly assetCatalogClient?: AssetCatalogApiClient | undefined;
  /** Opens a session folder; by default the daemon's, none without a daemon. */
  readonly platformClient?: Pick<PlatformApiClient, 'open'> | undefined;
  /** The person's editor and `gh`; by default the daemon's, none without a daemon. */
  readonly toolsClient?: DeliveryToolsClient | undefined;
  readonly apiBaseUrl?: string | undefined;
}


export { ScreenshotGallery } from './ScreenshotGallery';

/**
 * The server's summary of `session`, read again when the session changes and when its delivery
 * status is read again (a delivery need not change the session); `null` until in.
 */
function useServerSummary(session: Session): SessionSummaryResponse | null {
  const load = useSessionStore((s) => s.client)?.getSessionSummary;
  // What each folder delivered and holds back, in counts: it changes with every delivery.
  const delivered = useSessionStore((s) => (s.deliveries[session.id]?.folders ?? []).map((f) => `${String(f.delivered.length)}/${String(f.undelivered.length + (f.undelivered_change_sets?.length ?? 0))}`).join(','));
  const [answer, setAnswer] = useState<{ readonly key: string; readonly summary: SessionSummaryResponse } | null>(null);
  const key = `${session.id}:${String(session.updated_at_utc_ms)}:${delivered}`;
  useEffect(() => {
    if (load === undefined) return undefined;
    let live = true;
    load(session.id).then(
      (summary) => { if (live) setAnswer({ key, summary }); },
      () => { /* The view keeps the facts it computes itself. */ },
    );
    return (): void => { live = false; };
  }, [load, session.id, key]);
  return answer?.summary.report.session_id === session.id ? answer.summary : null;
}

function FactList(props: { readonly title: string; readonly testId: string; readonly lines: readonly { readonly key: string; readonly text: string }[] }): ReactElement | null {
  if (props.lines.length === 0) return null;
  return (
    <section data-testid={props.testId} className="space-y-2">
      <SectionHeading title={props.title} count={props.lines.length} />
      <ul className="space-y-1 text-xs text-secondary-foreground">
        {props.lines.map((line) => <li key={line.key} className="tabular-nums">{line.text}</li>)}
      </ul>
    </section>
  );
}

/** "Agent > reader > checker: Done" and "Agent > server (vite): Left running", as the report says them. */
function insideLines(runs: readonly SummaryRunInside[], leftRunning: string): { readonly key: string; readonly text: string }[] {
  return runs.flatMap((run) => [
    ...run.sub_agents.map((s, i) => ({ key: `${run.invocation_id}-s${String(i)}`, text: `${run.agent_name} > ${s.path.join(' > ')}: ${formatSubRunState(s.state) ?? s.state}` })),
    ...run.left_running.map((p, i) => {
      const kind = formatProcessKind(p.kind) ?? p.kind;
      const named = p.program.length === 0 || p.program === kind || p.program === p.kind ? kind : `${kind} (${p.program})`;
      return { key: `${run.invocation_id}-p${String(i)}`, text: `${run.agent_name} > ${named}: ${leftRunning}` };
    }),
  ]);
}

const NO_PATHS: ReadonlySet<string> = new Set();

/**
 * The facts the daemon computed from the stored records, in its fixed order. A picture the
 * Media assets list shows (`shownAsAssets`, by path) is not shown again under What it looks like.
 */
function ServerFacts(props: { readonly report: SessionSummaryReport; readonly contentUrl: ((id: string) => string) | null; readonly shownAsAssets?: ReadonlySet<string> | undefined }): ReactElement {
  const { report, contentUrl, shownAsAssets = NO_PATHS } = props;
  const images = report.images.filter((image) => image.relative_path == null || !shownAsAssets.has(image.relative_path));
  const { t: tr } = useI18n();
  return (
    <>
      <FactList title={tr('summary.facts.outputs')} testId="summary-outputs" lines={report.outputs.filter((o) => o.summary.length > 0).map((o, i) => ({ key: String(i), text: `${o.turn_title} · ${o.label}: ${o.summary}` }))} />
      <FactList title={tr('summary.facts.disagreements')} testId="summary-disagreements" lines={report.disagreements.map((d) => ({
        key: d.card_code,
        text: `${d.card_code}: approved by ${d.approved_by.join(', ')}; not by ${d.objections.map((o) => (o.finding != null ? `${o.agent_label} (${o.finding})` : o.agent_label)).join(', ')}`,
      }))} />
      <FactList title={tr('summary.facts.sentBack')} testId="summary-send-backs" lines={report.send_backs.map((s, i) => ({ key: `${s.card_code}-${String(i)}`, text: `${s.card_code} in round ${String(s.round)}: ${s.note}` }))} />
      <FactList title={tr('summary.facts.fallbacks')} testId="summary-fallbacks" lines={report.fallbacks.map((f, i) => ({ key: String(i), text: formatSummaryFallback(f) }))} />
      <FactList title={tr('summary.facts.agents')} testId="summary-agents" lines={report.agents.map((a) => ({ key: a.agent_name, text: formatSummaryAgentUsage(a) }))} />
      <FactList title={tr('summary.facts.deliveries')} testId="summary-deliveries" lines={report.deliveries.map((d, i) => ({ key: String(i), text: `${d.target_branch} at ${d.delivered_head}${d.taken_back ? ' (taken back)' : ''} · ${formatDateTimeStamp(d.delivered_at_utc_ms)}` }))} />
      {images.length > 0 && contentUrl !== null ? (
        <section data-testid="summary-gallery" className="space-y-2">
          <SectionHeading title={tr('summary.facts.gallery')} count={images.length} />
          <ScreenshotGallery images={images} contentUrl={contentUrl} testIdPrefix="summary-shot" />
        </section>
      ) : null}
    </>
  );
}

export function SummaryView(props: SummaryViewProps): ReactElement {
  const pictureUrl = useAttachmentHost()?.url ?? null;
  const {
    session,
    questionClient,
    mediaReviewClient: mediaReviewClientProp,
    assetCatalogClient: assetCatalogClientProp,
    platformClient: platformClientProp,
    toolsClient: toolsClientProp,
    apiBaseUrl,
  } = props;
  const [feedback, setFeedback] = useState<string | null>(null);
  const [showPlainText, setShowPlainText] = useState<boolean>(false);
  const { t: tr } = useI18n();
  const [exportError, setExportError] = useState<string | null>(null);
  const [loadedManifest, setLoadedManifest] = useState<{
    readonly sessionId: string;
    readonly manifest: SessionReportAssetManifest;
  } | null>(null);
  const [assetPrompts, setAssetPrompts] = useState<{
    readonly sessionId: string;
    readonly map: Readonly<Record<string, string>>;
  } | null>(null);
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
  const contentUrl = useSessionStore((state) => state.artifactsClient)?.contentUrl ?? null;
  const server = useServerSummary(session);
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
  const sessionClient = useSessionStore((state) => state.client);
  const updatedAt = session.updated_at_utc_ms;

  const baseUrl = useMemo<string>(
    () => (apiBaseUrl?.trim() ? apiBaseUrl : resolveApiBaseUrl()).replace(/\/+$/, ''),
    [apiBaseUrl],
  );
  const mediaClient = useMemo<MediaReviewApiClient | null>(
    () => mediaReviewClientProp ?? (sessionClient !== null ? createMediaReviewApiClient(baseUrl) : null),
    [mediaReviewClientProp, sessionClient, baseUrl],
  );
  const catalogClient = useMemo<AssetCatalogApiClient | null>(
    () => assetCatalogClientProp ?? (sessionClient !== null ? createAssetCatalogApiClient(baseUrl) : null),
    [assetCatalogClientProp, sessionClient, baseUrl],
  );
  const platformClient = useMemo<Pick<PlatformApiClient, 'open'> | null>(
    () => platformClientProp ?? (sessionClient !== null ? createPlatformApiClient(baseUrl) : null),
    [platformClientProp, sessionClient, baseUrl],
  );
  const toolsClient = useMemo<DeliveryToolsClient | null>(
    () => toolsClientProp ?? (sessionClient !== null ? createDeliveryToolsClient(baseUrl) : null),
    [toolsClientProp, sessionClient, baseUrl],
  );

  useEffect(() => {
    if (mediaClient === null) return undefined;
    let cancelled = false;
    const sid = session.id;
    void mediaClient.getSessionReportAssetManifest(sid).then((manifest) => {
      if (cancelled) return;
      setLoadedManifest({ sessionId: sid, manifest });
      if (catalogClient === null) return;
      const rasterIds = manifest.entries.filter((e) => isPassiveRasterImageMime(e.mime)).slice(0, 8).map((e) => e.asset_id);
      if (rasterIds.length === 0) return;
      void Promise.all(rasterIds.map(async (assetId): Promise<readonly [string, string] | null> => {
        try {
          const detail = await catalogClient.getSessionAsset(sid, assetId);
          return detail.made?.source.from === 'picture' && detail.made.source.prompt.trim().length > 0 ? [assetId, detail.made.source.prompt.trim()] as const : null;
        } catch { return null; }
      })).then((pairs) => {
        if (!cancelled) setAssetPrompts({ sessionId: sid, map: Object.fromEntries(pairs.filter((p): p is readonly [string, string] => p !== null)) });
      });
    }, () => undefined);
    return (): void => { cancelled = true; };
  }, [mediaClient, catalogClient, session.id]);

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
  const reportManifest: SessionReportAssetManifest | null =
    loadedManifest?.sessionId === session.id ? loadedManifest.manifest : null;
  const promptMap: Readonly<Record<string, string>> =
    assetPrompts?.sessionId === session.id ? assetPrompts.map : EMPTY_PROMPTS;

  const mediaThumbs = useMemo<readonly SummaryMediaThumb[]>(() => {
    const contentUrlFor = (assetId: string): string =>
      catalogClient?.assetContentUrl(session.id, assetId) ??
      `${baseUrl}/api/sessions/${encodeURIComponent(session.id)}/assets/${encodeURIComponent(assetId)}/content`;
    if (reportManifest !== null) {
      return reportManifest.entries
        .filter((entry) => isPassiveRasterImageMime(entry.mime))
        .map((entry) => ({
          id: entry.asset_id,
          src: contentUrlFor(entry.asset_id),
          path: entry.relative_path,
          facts: formatManifestFacts(entry),
          caption: joinAssetCaption(promptMap[entry.asset_id], entry.description),
        }));
    }
    return session.assets
      .filter((a) => isPassiveRasterImageMime(a.mime) && a.blake3_hash != null && a.blake3_hash.length > 0)
      .map((a) => ({
        id: a.id,
        src: `${baseUrl}/api/assets/${encodeURIComponent(a.blake3_hash ?? '')}`,
        path: a.filename,
        facts: `${formatAssetKindLabel(a.kind)} · ${formatByteSize(a.size_bytes)}`,
        caption: a.preview_url_or_path?.trim() || null,
      }));
  }, [reportManifest, promptMap, session.assets, session.id, catalogClient, baseUrl]);
  // The paths Media assets shows; only the manifest's are paths (the old list holds file names).
  const mediaPaths = useMemo<ReadonlySet<string>>(
    () => (reportManifest !== null ? new Set(mediaThumbs.map((item) => item.path)) : NO_PATHS),
    [reportManifest, mediaThumbs],
  );

  const buildExportText = (): string =>
    appendReportManifestText(buildSessionSummaryText(session, summaryExtra), reportManifest);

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

  // The daemon's Markdown is sanitized; the local one is only for a view with no daemon. The
  // sessions inside are folded in under their parents.
  const foldInside = useNestedSummaryFold(session);
  // The session's assets follow as path lines (images under the inline cap inlined).
  const summaryMarkdown = (): string => appendReportManifestMarkdown(
    foldInside(server?.markdown ?? buildSessionSummaryMarkdown(session, summaryExtra)),
    reportManifest,
  );

  const handleSaveAsFile = (): void => {
    const markdown = summaryMarkdown();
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
    setFeedback(tr('summary.savedFile', { name: `${session.id}-summary.md` }));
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
        setFeedback(tr('summary.exported', { name: filename }));
      })
      .catch((err: unknown) => {
        setExportError(err instanceof Error ? err.message : tr('summary.exportFailed'));
      });
  };

  const handleWriteAsText = (): void => {
    setShowPlainText((prev) => !prev);
    setFeedback(tr('summary.wroteText'));
  };

  const [reportOpen, setReportOpen] = useState<boolean>(false);
  const previewReport = client?.previewShareableReport;
  const writeReport = client?.writeShareableReport;

  const uncheckedTurns = session.turns.filter((t) => t.spec_unchecked === true).map((t) => t.title);
  return (
    <div
      data-testid="session-view-summary"
      className="mx-auto max-w-4xl space-y-8 px-6 pt-4 pb-12 text-foreground"
    >
      <SummaryOutcome session={session} report={server?.report ?? null} platformClient={platformClient} toolsClient={toolsClient} />

      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="space-y-1 text-xs text-muted-foreground">
          {milestone !== null ? (
            <p data-testid="summary-first-version" className="text-mid font-medium tabular-nums text-foreground">
              {milestone}
            </p>
          ) : null}
          {uncheckedTurns.length > 0 || session.spec_unchecked === true ? (
            <p data-testid="summary-spec-unchecked" className="flex items-center gap-1.5 text-mid text-status-warning">
              <Icon name="alert-triangle" className="size-3.5 shrink-0" aria-hidden="true" />
              {`${tr('summary.specUnchecked')}${uncheckedTurns.length > 0 ? `: ${uncheckedTurns.join(', ')}` : ''}.`}
            </p>
          ) : null}
          <p>{tr('summary.madeByApp')}</p>
          <p className="tabular-nums">
            {`${tr('summary.fromTo', { from: formatDateTimeStamp(session.created_at_utc_ms), to: formatDateTimeStamp(session.updated_at_utc_ms) })}.`}
          </p>
        </div>
        <div className="flex shrink-0 items-center gap-1">
          <Button
            variant="secondary"
            testId="summary-copy-markdown"
            onClick={() => {
              void copyTextSafe(
                summaryMarkdown(),
                tr('summary.copied'),
              );
            }}
          >
            <Icon name="copy" />
            {tr('summary.copyMarkdown')}
          </Button>
          <ActionMenu
            ariaLabel={tr('summary.moreExport')}
            testId="summary-export-menu"
          >
            <DropdownMenuItem
              testId="summary-save-file"
              onSelect={handleSaveAsFile}
            >
              <span className="inline-flex items-center gap-2">
                <Icon name="download" />
                {tr('summary.saveFile')}
              </span>
            </DropdownMenuItem>
            {exportSession !== undefined ? (
              <DropdownMenuItem testId="summary-export-session" onSelect={handleExportSession}>
                <span className="inline-flex items-center gap-2">
                  <Icon name="archive" />
                  {tr('summary.exportZip')}
                </span>
              </DropdownMenuItem>
            ) : null}
            <DropdownMenuItem
              testId="summary-write-text"
              onSelect={handleWriteAsText}
            >
              <span className="inline-flex items-center gap-2">
                <Icon name="file-text" />
                {tr('summary.writeText')}
              </span>
            </DropdownMenuItem>
            {previewReport !== undefined && writeReport !== undefined ? (
              <DropdownMenuItem testId="summary-shareable-report" onSelect={() => { setReportOpen(true); }}>
                <span className="inline-flex items-center gap-2">
                  <Icon name="share-2" />
                  {tr('summary.shareable')}
                </span>
              </DropdownMenuItem>
            ) : null}
          </ActionMenu>
        </div>
      </div>

      {previewReport !== undefined && writeReport !== undefined ? (
        <ShareableReportModal
          open={reportOpen}
          sessionId={session.id}
          preview={previewReport}
          write={writeReport}
          onClose={() => { setReportOpen(false); }}
          onSaved={(filename) => { setReportOpen(false); setFeedback(tr('summary.savedReport', { name: filename })); }}
        />
      ) : null}
      {exportError !== null ? (
        <p data-testid="summary-export-error" role="alert" className="flex items-center gap-1.5 text-xs text-status-error">
          <Icon name="alert-triangle" className="size-3.5 shrink-0" aria-hidden="true" />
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
            {...part('link')}
            onClick={() => {
              setFeedback(null);
            }}
            className="text-2xs text-muted-foreground underline hover:text-foreground"
          >
            {tr('ui.common.dismiss')}
          </button>
        </div>
      ) : null}

      {showPlainText ? (
        <pre
          {...part('code')}
          data-testid="summary-plain-text"
          className="whitespace-pre-wrap rounded-md bg-muted/50 p-4 font-mono text-xs text-foreground"
        >
          {buildExportText()}
        </pre>
      ) : null}

      <section className="space-y-2">
        <SectionHeading title={tr('summary.whatWasAsked')} />
        <p className="text-mid leading-relaxed text-secondary-foreground">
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
          <SectionHeading title={tr('turn.testResults')} count={testRuns.length} />
          <TestResultsPanel runs={testRuns} testIdPrefix="summary-tests" />
        </section>
      ) : null}

      <section data-testid="summary-built" className="space-y-2">
        <SectionHeading title={tr('summary.whatWasBuilt')} />
        {repeating ? (
          <LatestRoundOutputs session={session} answer={rounds} />
        ) : doneCards.length === 0 && doneTurns.length === 0 ? (
          <p className="text-mid text-muted-foreground">
            {tr('summary.nothingRecorded')}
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
                  <span className="text-muted-foreground">{tr('session.done')}</span>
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
                      {tr('summary.completedNoOutput')}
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

      <ChildFlowsPanel session={session} />
      {server !== null ? <ServerFacts report={server.report} contentUrl={contentUrl} shownAsAssets={mediaPaths} /> : null}
      <FactList title={tr('summary.facts.inside')} testId="summary-inside" lines={insideLines(server?.inside ?? [], tr('insideRun.leftRunning'))} />
      {mediaThumbs.length > 0 ? (
        <section data-testid="summary-media-thumbnails" className="space-y-2">
          <SectionHeading title={tr('summary.mediaAssets')} count={mediaThumbs.length} />
          <ul className="grid grid-cols-1 gap-2.5 sm:grid-cols-2">
            {mediaThumbs.map((item) => (
              <li key={item.id} {...part('card')} data-testid={`summary-asset-thumb-${item.id}`} className="flex items-start gap-2.5 rounded-md border border-border bg-card p-2.5 text-xs">
                <img {...part('well')} src={item.src} alt={item.path} loading="lazy" className="h-14 w-14 shrink-0 rounded-sm bg-muted object-cover" />
                <div className="min-w-0 flex-1 space-y-0.5">
                  <p className="truncate font-mono font-medium text-card-foreground" title={item.path}>{item.path}</p>
                  <p className="text-2xs tabular-nums text-muted-foreground">{item.facts}</p>
                  {item.caption !== null ? <p data-testid={`summary-asset-caption-${item.id}`} className="line-clamp-2 text-2xs text-muted-foreground" title={item.caption}>{item.caption}</p> : null}
                </div>
              </li>
            ))}
          </ul>
        </section>
      ) : null}

      {decidedQuestions.length > 0 ? (
        <section data-testid="summary-decided-for-you" className="space-y-1">
          <SectionHeading
            title={tr('summary.decidedForYou')}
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
                  <div className="flex gap-1 text-secondary-foreground">
                    <span className="shrink-0 whitespace-pre text-muted-foreground">{tr('summary.answerPrefix')}</span>
                    <TextWithPictures text={answer} pictureUrl={pictureUrl} className="min-w-0" testId={`summary-decided-answer-${question.id}`} />
                  </div>
                  <p
                    data-testid={`summary-decided-by-${question.id}`}
                    className="text-2xs text-muted-foreground"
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
            title={tr('summary.agentDecisions')}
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

      {/* What was first said and what is left, after everything that happened. */}
      <div className="text-xs text-muted-foreground empty:hidden">
        <SessionEstimateCompare session={session} actuals={actuals} />
      </div>
    </div>
  );
}

export default SummaryView;
