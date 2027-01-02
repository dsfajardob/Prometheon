import { useContext, useEffect, useMemo, useState } from 'react';
import type { FormEvent, ReactElement } from 'react';
import { ALL_OUTPUT_KINDS, agentFailureState, sessionFailure } from '@prometheon/contracts';
import type {
  CustomAgentKpi,
  AgentProfile,
  FlowTurnDef,
  FlowSubFlowBindingDef,
  LinkedFolder,
  InvocationRecord,
  OpenGate,
  OutputKind,
  ReviseSessionSpecRequest,
  RunId,
  Session,
  SessionCard,
  SessionTreeRow,
  SessionTurn,
  SessionViewProps,
  TestRunReport,
  TurnActivityItem,
  TurnId,
  TurnOutputRecord,
  UpdateSessionTurnRequest,
} from '@prometheon/contracts';
import {
  NOT_REPORTED,
  invocationTotal,
  isQuestionPending,
  shownTotal,
  specCheckWaits,
  parseStructuredCardsPayload,
  runningInvocationOf,
  selectSessionQuestions,
  singleKeyShortcutsEnabled,
  useAgentRosterStore,
  useAppSettingsStore,
  useNavigationStore,
  useProjectStore,
  useQuestionStore,
  useSessionStore,
} from '@prometheon/domain';
import type { RunningInvocation } from '@prometheon/domain';
import { cliThatRan, stepAgentNodeId } from './cliThatRan';
import { useConversations } from './ConversationThreadsPanel';
import { consultAskers, consultRunWords } from './inspectorFacts';
import type { CliThatRan } from './cliThatRan';
import { TestResultsPanel } from '@prometheon/inspectors';
import { Annotation, Button, Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle, FIELD_CLASS, FailureNotice, FailureReasonLine, Icon, SectionHeading, formatRelativeTime, isDialogOpen, isEditableElementFocused, part, turnProgressAnchor, useI18n } from '@prometheon/ui';
import type { UseI18nResult } from '@prometheon/ui';
import { resolveApiBaseUrl } from '../origin';
import { TurnCodeBlock, codeTimeouts } from './SessionCodeNodeParts';
import { useSessionCodeNodes } from './useSessionCodeNodes';
import type { SessionCodeNodes } from './useSessionCodeNodes';
import { ChildFlowsPanel } from './ChildFlowsPanel';
import { PersonalizedTurnDialog } from './PersonalizedTurnDialog';
import { TurnGateBanner } from './TurnGateBanner';
import { ChangeSetReviewPanel } from './ChangeSetReviewPanel';
import { AnswerGatePanel, invocationAsked } from './AnswerGatePanel';
import { SpecChecksPanel } from './SpecChecksPanel';
import { TalkTranscript } from './talk/TalkTranscript';
import { newestFirst, timelineTone, tonePresentation } from './timelineTone';
import { useKeepReadingPlace } from './useKeepReadingPlace';
import { PreviewControlsPanel } from './PreviewControlsPanel';
import { SessionInvocationContext, useRunInvocations } from './sessionInvocationContext';
import { invocationFailure } from './SessionFailureBanner';
import { LiveActivityLine, useRunningInvocations } from './LiveActivityLine';
import { SubagentBadge, SubagentPanel, useSubagentCounts } from './subagents';
import { launchedStep, stepPlace } from './SessionTurnLine';
import { conversationTurnNow } from './conversationTurn';
import type { StepPlace } from './SessionTurnLine';
import { childSessionState, openTreeSession, rememberSession, useSessionTree } from './SessionTreeBreadcrumb';
import {
  formatDateTimeStamp,
  formatDurationCompact,
  formatSessionStatusDotClass,
  formatTokensCompact,
  formatTurnOutputExpectation,
  formatTurnStatusLabel,
} from './sessionFormatters';
import { turnToShow } from './turnToShow';

const NO_FOLDERS: readonly LinkedFolder[] = [];

/** The user's display name when one is set, else You. Recorded in the session only, never passed to Git. */
function recordedName(): string {
  const name = useAppSettingsStore.getState().settings.profile?.display_name?.trim() ?? '';
  return name.length > 0 ? name : 'You';
}

/**
 * How the daemon's one note that the work went past the appetite begins: written by
 * `appetite_warning` in `crates/flow-daemon/src/appetite_overrun.rs`. Both tests read
 * `tests/fixtures/appetite-note.json`, so a reworded sentence fails one of them.
 */
export const APPETITE_NOTE_START = 'The cards have taken ';

/**
 * The daemon's one note that the work went past the appetite, written with its event (which this
 * list does not show, so it reads as one line): its own sentence, from the warning on.
 */
function isAppetiteNote(session: Session, entry: TurnActivityItem): boolean {
  const warnedAt = session.appetite_warned_at_utc_ms ?? null;
  return warnedAt !== null && entry.timestamp_utc_ms >= warnedAt && entry.text.startsWith(APPETITE_NOTE_START);
}

function getTurnBadgeText(turn: SessionTurn): string {
  const roundMatch = /^(R\d+)\b/i.exec(turn.title.trim());
  if (roundMatch !== null && roundMatch[1] !== undefined) {
    return roundMatch[1].toUpperCase();
  }
  const numMatch = /^(\d+)\b/.exec(turn.title.trim());
  if (numMatch !== null && numMatch[1] !== undefined) {
    return numMatch[1];
  }
  return String(turn.order_index + 1);
}

function getStatusPillClass(status: SessionTurn['status']): string {
  switch (status) {
    case 'Done':
      return 'text-status-success';
    case 'Running':
      return 'text-status-running';
    case 'WaitingForYou':
      return 'text-status-warning';
    case 'Failed':
      return 'text-status-error';
    case 'Pending':
    case 'Skipped':
      return 'text-muted-foreground';
    default: {
      const unreachable: never = status;
      return unreachable;
    }
  }
}

/** When a step marked before or after runs, as the turn's metadata says it; `null` for a step of the rounds. */
function placeText(place: StepPlace, round: number, t: UseI18nResult['t']): string | null {
  switch (place) {
    case 'before':
      return t('turn.place.before');
    case 'main':
      return null;
    case 'each_round':
      return t('turn.place.eachRound', { round });
    case 'session_end':
      return t('turn.place.sessionEnd');
    default:
      return place satisfies never;
  }
}

/**
 * The outputs of the steps marked before that hand their work to the turn's step (a handoff edge
 * the step does not turn down), as `name · Kind`.
 */
function beforeOutputsFeeding(session: Session, turn: SessionTurn): string[] {
  const flow = session.launch_snapshot?.flow;
  const step = launchedStep(session, turn);
  if (flow === undefined || step === undefined) return [];
  const stepOf = new Map<string, string>();
  for (const node of [...flow.agents, ...flow.loops, ...(flow.routers ?? []), ...(flow.code_nodes ?? [])]) {
    if (node.turn_id != null) stepOf.set(node.node_id, node.turn_id);
  }
  const feeds = (from: FlowTurnDef): boolean =>
    flow.connections.some((edge) => edge.kind === 'Forward' && edge.interaction !== 'Conversation'
      && stepOf.get(edge.from_node) === from.id && stepOf.get(edge.to_node) === step.id
      && step.inputs?.find((input) => input.source === edge.from_node)?.mode !== 'none');
  return flow.turns
    .filter((from) => from.id !== step.id && stepPlace(from) === 'before' && feeds(from))
    .map((from) => [from.output_name?.trim() ?? '', from.output_kind ?? ''].filter((item) => item.length > 0).join(' · ') || from.title);
}

function canReviseSpecForTurn(session: Session, turn: SessionTurn): boolean {
  if (session.spec_id == null || session.spec_id.trim().length === 0) return false;
  return turn.output_spec.expected_kind === 'Text' || turn.output_spec.requirement === 'Optional' || turn.human_gate;
}

interface CardProducerResolution {
  readonly supportsCards: boolean;
  readonly producerName: string | null;
}

function resolveTurnCardProducer(
  turn: SessionTurn,
  agents: readonly AgentProfile[],
): CardProducerResolution {
  const agentById = new Map<string, AgentProfile>();
  const agentByNameLower = new Map<string, AgentProfile>();
  for (const agent of agents) {
    agentById.set(agent.id, agent);
    const key = agent.name.trim().toLowerCase();
    if (key.length > 0 && !agentByNameLower.has(key)) {
      agentByNameLower.set(key, agent);
    }
  }

  let matchedCardsAgentName: string | null = null;
  for (const exec of turn.agents) {
    let profile: AgentProfile | undefined;
    if (exec.agent_id !== undefined && exec.agent_id !== null) {
      profile = agentById.get(exec.agent_id);
    } else {
      const execKey = exec.agent_name.trim().toLowerCase();
      if (execKey.length > 0) {
        profile = agentByNameLower.get(execKey);
      }
    }
    if (profile !== undefined && profile.output_contract.kind === 'cards') {
      const candidate = exec.agent_name.trim() || profile.name.trim();
      if (candidate.length > 0) {
        matchedCardsAgentName = candidate;
        break;
      }
    }
  }

  const supportsCards =
    turn.output_spec.expected_kind === 'Cards' || matchedCardsAgentName !== null;

  const firstExecName = turn.agents[0]?.agent_name?.trim() ?? '';
  const producerName =
    matchedCardsAgentName ?? (firstExecName.length > 0 ? firstExecName : null);

  return {
    supportsCards,
    producerName,
  };
}

function buildDraftCardsJsonFromBrief(
  sessionBrief: string,
  turnTitle: string,
  producerName: string | null,
): string {
  const briefSummary =
    sessionBrief.trim().length > 0
      ? sessionBrief.trim()
      : `Deliverables for ${turnTitle}`;
  const shortFocus = briefSummary.slice(0, 64);
  const draftPayload = {
    cards: [
      {
        code: 'C-1',
        title: `Core contracts & data model (${shortFocus})`,
        brief: `Define strict contracts and core logic for: ${briefSummary}`,
        acceptance_criteria: 'Strict types and unit tests pass',
        tags: ['wave-1', 'core'],
        depends_on_codes: [],
        assigned_agent_name: producerName,
        size: 'M',
      },
      {
        code: 'C-2',
        title: `UI integration & verification (${shortFocus})`,
        brief: `Implement user-facing workflow and tests building on C-1 for: ${briefSummary}`,
        acceptance_criteria: 'Integration tests and end-to-end checks pass',
        tags: ['wave-2', 'ui'],
        depends_on_codes: ['C-1'],
        assigned_agent_name: producerName,
        size: 'M',
      },
    ],
  };
  return JSON.stringify(draftPayload, null, 2);
}

/** The latest session inside each flow step of the turn: how it stands, its attempt, and the way on. */
function FlowStepChildren(props: { readonly session: Session; readonly steps: readonly FlowSubFlowBindingDef[] }): ReactElement | null {
  const { session, steps } = props;
  const client = useSessionStore((state) => state.client);
  const known = useSessionStore((state) => state.sessions);
  const [restarts, setRestarts] = useState<number>(0);
  const [busyNode, setBusyNode] = useState<string | null>(null);
  const [restartError, setRestartError] = useState<string | null>(null);
  const { t } = useI18n();
  const tree = useSessionTree(client, session.id, true, session.updated_at_utc_ms + restarts);
  const latest = (nodeId: string): SessionTreeRow | undefined => {
    let found: SessionTreeRow | undefined;
    for (const row of tree?.rows ?? []) {
      if (row.parent_session_id === session.id && row.parent_node_id === nodeId && (found === undefined || (row.attempt ?? 1) >= (found.attempt ?? 1))) found = row;
    }
    return found;
  };
  const restart = (nodeId: string): void => {
    if (client === null) return;
    setBusyNode(nodeId);
    setRestartError(null);
    client.restartSubFlow(session.id, nodeId).then((child) => { rememberSession(child); setRestarts((n) => n + 1); }, (error: unknown) => {
      setRestartError(error instanceof Error ? error.message : t('turn.restartFailed'));
    }).finally(() => { setBusyNode(null); });
  };
  const started = steps.flatMap((step) => { const row = latest(step.node_id); return row === undefined ? [] : [{ step, row }]; });
  if (started.length === 0) return null;
  return (
    <section data-testid="turn-flow-steps" aria-label={t('usage.sessionsInside')} className="space-y-1.5 text-xs">
      {started.map(({ step, row }) => {
        const state = childSessionState(row, known.find((s) => s.id === row.session_id));
        const open = (): void => { openTreeSession(client, row.session_id); };
        return (
          <div key={step.node_id} data-testid={`turn-flow-step-${step.node_id}`} className="flex min-w-0 flex-wrap items-center gap-2">
            <span className={`size-2 shrink-0 rounded-full ${formatSessionStatusDotClass(row.status)}${row.status === 'Running' ? ' animate-pulse' : ''}`} aria-hidden="true" />
            <span className="truncate font-medium text-foreground">{step.label}</span>
            <span data-testid={`turn-flow-step-state-${step.node_id}`} className={state.tone}>{state.text}</span>
            {row.attempt != null ? <span className="tabular-nums text-muted-foreground">{t('turn.attempt', { n: row.attempt })}</span> : null}
            {state.action === 'open' ? <Button variant="secondary" size="xs" testId={`turn-flow-step-open-${step.node_id}`} onClick={open}>{t('turn.openInside')}</Button> : null}
            {state.action === 'failed' ? (
              <>
                <Button variant="secondary" size="xs" testId={`turn-flow-step-go-on-${step.node_id}`} onClick={open}>{t('turn.goOnInside')}</Button>
                <Button variant="ghost" size="xs" testId={`turn-flow-step-restart-${step.node_id}`} disabled={busyNode !== null} onClick={() => { restart(step.node_id); }}>
                  <Icon name="rotate-ccw" />
                  {t('turn.startAgain')}
                </Button>
              </>
            ) : null}
          </div>
        );
      })}
      {restartError !== null ? <p role="alert" data-testid="turn-flow-step-error" className="text-status-error">{restartError}</p> : null}
    </section>
  );
}

export interface TurnViewProps extends SessionViewProps {
  readonly invocations?: readonly InvocationRecord[] | undefined;
  readonly loadRunInvocations?: ((runId: RunId) => Promise<readonly InvocationRecord[]>) | undefined;
  readonly onInspectInvocation?: ((invocationId: string) => void) | undefined;
}
function filterInvocationsForTurn(session: Session, turn: SessionTurn, invocations: readonly InvocationRecord[]): readonly InvocationRecord[] {
  if (invocations.length === 0) return [];
  if (invocations.some((inv) => inv.turn_id != null)) {
    return invocations.filter((inv) => inv.turn_id === turn.id);
  }
  const nodeIds = new Set((session.launch_snapshot?.flow.agents ?? []).filter((b) => turn.step_id != null && b.turn_id === turn.step_id).map((b) => b.node_id));
  if (nodeIds.size > 0) return invocations.filter((inv) => nodeIds.has(inv.node_id));
  const agentIds = new Set(turn.agents.flatMap((a) => (a.agent_id != null ? [a.agent_id] : [])));
  return agentIds.size > 0 ? invocations.filter((inv) => agentIds.has(inv.agent_id)) : [];
}

/** The agent's newest stored run in this turn; `null`: none stored yet. */
function lastRecordOf(invocations: readonly InvocationRecord[], agentId: string | null | undefined): InvocationRecord | null {
  if (agentId == null) return null;
  let last: InvocationRecord | null = null;
  for (const inv of invocations) {
    if (inv.agent_id === agentId && (last === null || inv.started_at_utc_ms >= last.started_at_utc_ms)) last = inv;
  }
  return last;
}

/**
 * Whether `exec` never ran in its finished step: it spent nothing and the step's stored runs (read,
 * so not empty) hold none of it. The engine marks every agent of a finished step done with the
 * step's time, also one that had no work there (a per-card step whose cards went to others). Pure.
 */
export function agentNeverRan(turn: SessionTurn, exec: SessionTurn['agents'][number], turnInvocations: readonly InvocationRecord[], lastRecord: InvocationRecord | null): boolean {
  if (turn.status !== 'Done' || exec.status !== 'Done' || exec.agent_id == null) return false;
  const spent = exec.tokens.input_tokens + exec.tokens.output_tokens + exec.cached_tokens;
  return spent === 0 && turnInvocations.length > 0 && lastRecord === null;
}

/**
 * One agent of the turn: its name, model, time and tokens; in a failed step why it failed (with
 * its log) or that it never ran; and when it started sub-agents a badge ("3 sub-agents · 1
 * running") that opens their lanes under the row. The badge reads only what the store holds; the
 * lanes read the run's inside while open.
 */
function TurnAgentRow(props: {
  readonly sessionId: Session['id'];
  readonly turn: SessionTurn;
  readonly exec: SessionTurn['agents'][number];
  readonly invocations: readonly InvocationRecord[];
  /** Its run going now; `null`: none goes. */
  readonly liveInvocationId: string | null;
  readonly lastRecord: InvocationRecord | null;
  /** It never ran in its finished step (`agentNeverRan`): it reads "Not run", with no time. */
  readonly neverRan?: boolean | undefined;
  /** The CLI the launch sent it to instead of its own; `null`: its own. */
  readonly ranOn?: CliThatRan | null | undefined;
  readonly onInspectInvocation?: ((invocationId: string) => void) | undefined;
}): ReactElement {
  const { sessionId, turn, exec, invocations, liveInvocationId, lastRecord, neverRan = false, ranOn = null, onInspectInvocation } = props;
  const { t } = useI18n();
  const [open, setOpen] = useState(false);
  const invocationId = liveInvocationId ?? lastRecord?.id ?? null;
  const counts = useSubagentCounts(
    invocationId,
    liveInvocationId === null && lastRecord !== null ? { count: lastRecord.sub_agent_count, failed: lastRecord.sub_agents_failed } : null,
  );
  // What the run counted; none counted where the CLI never reported a count reads so.
  const totalTok = shownTotal(exec.tokens.input_tokens + exec.tokens.output_tokens, exec.reported_tokens);
  // In a failed step: the agent whose run failed says why; one that never ran says so.
  const failedAs = agentFailureState(turn, exec);
  const notRun = failedAs === 'not_run' || neverRan;
  const ownFailure = failedAs === 'failed' ? (exec.failure ?? null) : null;
  const logId = ownFailure === null ? undefined : invocations.findLast((inv) => inv.run_id === ownFailure.run_id && inv.node_id === ownFailure.node_id)?.id;
  const testId = `turn-agent-subagents-${exec.agent_id}`;
  return (
    <li
      data-testid={`turn-agent-${exec.agent_name}`}
      data-failure-state={failedAs}
      data-not-run={notRun ? 'true' : undefined}
      className="border-t border-border py-2.5 text-xs first:border-t-0"
    >
      <div className="flex items-center justify-between gap-4">
        <div className="flex min-w-0 flex-col gap-0.5">
          {/* Short of room the badge goes under the name, never into the facts on the right. */}
          <div className="flex min-w-0 flex-wrap items-center gap-x-3 gap-y-1">
            {/* Sent to another CLI: a CLI agent goes by the CLI that ran, any other names it. */}
            <span
              className="font-medium text-foreground"
              data-testid={`turn-agent-name-${exec.agent_name}`}
              title={ranOn === null ? undefined : t('turn.agentRanOn', { agent: exec.agent_name, cli: ranOn.name })}
            >
              {ranOn?.agentIsTheCli === true ? ranOn.name : exec.agent_name}
            </span>
            <span className="whitespace-nowrap font-mono text-2xs text-muted-foreground">
              {/* The step keeps the agent's own model, which is not the other CLI's. */}
              {ranOn === null ? exec.model_label : ranOn.agentIsTheCli ? ranOn.model : [ranOn.name, ranOn.model].filter((v) => v.length > 0).join(' · ')}
            </span>
            {exec.note !== null && exec.note !== undefined ? (
              <span className="truncate text-2xs text-muted-foreground">
                {exec.note}
              </span>
            ) : null}
            {counts !== null ? (
              <SubagentBadge counts={counts} name={exec.agent_name} testId={`${testId}-badge`} expanded={open} onToggle={(): void => { setOpen((was) => !was); }} className="shrink-0" />
            ) : null}
          </div>
          {ownFailure !== null ? (
            <div className="flex min-w-0 items-center gap-2">
              <FailureReasonLine failure={ownFailure} testId={`turn-agent-reason-${exec.agent_name}`} />
              {logId !== undefined && onInspectInvocation !== undefined ? (
                <Button
                  variant="link"
                  size="xs"
                  testId={`turn-agent-open-log-${exec.agent_name}`}
                  className="h-auto shrink-0 px-0 text-2xs"
                  onClick={() => {
                    onInspectInvocation(logId);
                  }}
                >
                  {t('failure.openLog')}
                </Button>
              ) : null}
            </div>
          ) : failedAs === 'not_run' || failedAs === 'ran' ? (
            <span data-testid={`turn-agent-reason-${exec.agent_name}`} className="text-2xs text-muted-foreground">
              {t(failedAs === 'not_run' ? 'failure.agent.notRun' : 'failure.agent.ran')}
            </span>
          ) : null}
        </div>
        <div className="flex min-w-0 items-center gap-4 text-2xs tabular-nums text-muted-foreground">
          <LiveActivityLine sessionId={sessionId} invocationId={liveInvocationId} widthClassName="">
            <span>
              {exec.duration_ms > 0 && !notRun
                ? formatDurationCompact(exec.duration_ms)
                : '—'}
            </span>
            {/* A model run never totals 0: none were reported, which is never shown as 0. */}
            <span>{totalTok === null ? NOT_REPORTED : totalTok > 0 ? `${formatTokensCompact(totalTok)} tok` : '—'}</span>
          </LiveActivityLine>
          {notRun ? (
            <span className="text-muted-foreground">{t('failure.agent.notRunLabel')}</span>
          ) : (
            <span className={getStatusPillClass(exec.status)}>
              {formatTurnStatusLabel(exec.status)}
            </span>
          )}
        </div>
      </div>
      {open && invocationId !== null ? (
        <SubagentPanel sessionId={sessionId} invocationId={invocationId} agentName={exec.agent_name} running={liveInvocationId !== null} heading={false} testId={testId} className="mt-2 pl-1" />
      ) : null}
    </li>
  );
}

interface TurnViewBodyProps {
  readonly session: Session;
  readonly turn: SessionTurn;
  readonly agents: readonly AgentProfile[];
  readonly invocations: readonly InvocationRecord[];
  readonly running: readonly RunningInvocation[];
  readonly onInspectInvocation?: ((invocationId: string) => void) | undefined;
  readonly boardVisible: boolean;
  readonly onOpenBoard: () => void;
  readonly onEditTurn: (turn: SessionTurn) => void;
  readonly onUpdateTurn: (
    turnId: TurnId,
    req: UpdateSessionTurnRequest,
  ) => Promise<void>;
  /** The session's Code nodes (`useSessionCodeNodes`): this turn's get a block each. */
  readonly codeNodes?: SessionCodeNodes | undefined;
}

function TurnViewBody(props: TurnViewBodyProps): ReactElement {
  const {
    session,
    turn,
    agents,
    invocations,
    running,
    onInspectInvocation,
    boardVisible,
    onOpenBoard,
    onEditTurn,
    onUpdateTurn,
  } = props;
  const [outputLabel, setOutputLabel] = useState<string>('');
  // The step's conversation, while one of its turns runs: "Turn 2 of 3".
  const conversationNow = conversationTurnNow(session, turn, running);
  const harnesses = useAgentRosterStore((s) => s.harnesses);
  // The step's talk, read only when a consultation is listed, to say whose question it answered.
  const consultListing = useConversations(invocations.some((inv) => inv.kind === 'consult') ? { sessionId: session.id, turnId: turn.id } : null, session.status === 'Running');
  const askers = consultAskers(consultListing, session);
  const [outputSummary, setOutputSummary] = useState<string>('');
  const [outputKind, setOutputKind] = useState<OutputKind>(
    turn.output_spec.expected_kind ?? 'Text',
  );
  const [messageText, setMessageText] = useState<string>('');
  const { t } = useI18n();
  const [cardsJsonDraft, setCardsJsonDraft] = useState<string>('');
  const [cardsSyncError, setCardsSyncError] = useState<string | null>(null);
  const [cardsSyncSuccess, setCardsSyncSuccess] = useState<string | null>(null);
  const [syncingCards, setSyncingCards] = useState<boolean>(false);
  const [reviseOpen, setReviseOpen] = useState<boolean>(false);
  const [reviseNote, setReviseNote] = useState<string>('');
  const [reviseMarkdown, setReviseMarkdown] = useState<string>('');
  const [reviseResetCards, setReviseResetCards] = useState<boolean>(false);
  const [reviseSubmitting, setReviseSubmitting] = useState<boolean>(false);
  const [reviseError, setReviseError] = useState<string | null>(null);
  const [reviseNotice, setReviseNotice] = useState<string | null>(null);
  const [renderClockMs] = useState<number>(() => Date.now());
  const [retryError, setRetryError] = useState<string | null>(null);
  const allGates = useSessionStore((state) => state.gates);
  const client = useSessionStore((state) => state.client);
  const projectFolders = useProjectStore((state) =>
    session.project_id == null
      ? NO_FOLDERS
      : (state.projects.find((p) => p.id === session.project_id)?.linked_folders ?? NO_FOLDERS),
  );
  const showPreview = projectFolders.length > 0 && client?.startPreview !== undefined && turn.status !== 'Pending';
  const [sessionTestRunsState, setSessionTestRunsState] = useState<{ readonly updatedAt: number; readonly runs: readonly TestRunReport[] }>({ updatedAt: 0, runs: [] });
  useEffect(() => {
    const getTests = client?.getSessionTestResults;
    if (getTests === undefined) return undefined;
    let cancelled = false;
    void getTests(session.id).then((res) => {
      if (!cancelled) setSessionTestRunsState({ updatedAt: session.updated_at_utc_ms, runs: res.runs });
    }).catch(() => undefined);
    return (): void => { cancelled = true; };
  }, [client, session.id, session.updated_at_utc_ms]);
  const turnTestRuns = useMemo(() => {
    const linkedIntegrationCardIds = new Set(
      session.cards
        .filter((c) => c.kind === 'integration' && turn.outputs.some((o) => o.card_code === c.code))
        .map((c) => c.id),
    );
    return sessionTestRunsState.runs.filter(
      (run) => run.turn_id === turn.id || (run.card_id != null && linkedIntegrationCardIds.has(run.card_id)),
    );
  }, [sessionTestRunsState.runs, turn.id, turn.outputs, session.cards]);
  const gatesRead = allGates !== null;
  const gatesReadFailed = useSessionStore((state) => state.gatesReadFailed);
  const [rereading, setRereading] = useState<boolean>(false);
  // The step's draft comments, counted by its change panel, go with the gate's Send back.
  const [stepDrafts, setStepDrafts] = useState<number>(0);
  const gate = allGates?.find((g) => g.session_id === session.id && g.turn_id === turn.id && (g.card_id ?? null) === null && (g.closed_note ?? null) === null) ?? null;
  const reviewQueue = useMemo(() => {
    const items: { readonly gate: OpenGate; readonly card: SessionCard }[] = [];
    for (const g of allGates ?? []) {
      if (g.session_id !== session.id || g.turn_id !== turn.id || g.kind !== 'approve_card' || g.card_id == null || (g.closed_note ?? null) !== null) continue;
      const found = session.cards.find((c) => c.id === g.card_id);
      if (found !== undefined) items.push({ gate: g, card: found });
    }
    return items;
  }, [allGates, session.id, session.cards, turn.id]);
  const [selectedReviewIndex, setSelectedReviewIndex] = useState<number>(0);
  const activeReviewIndex = reviewQueue.length === 0 ? -1 : Math.min(selectedReviewIndex, reviewQueue.length - 1);
  const gateNotice = useSessionStore((state) => state.gateNotice);
  const sessionQuestions = useQuestionStore(selectSessionQuestions(session.id));
  const turnQuestions = useMemo(() => sessionQuestions.filter((q) => q.turn_id === turn.id), [sessionQuestions, turn.id]);
  // A question of the step (or of one of its cards) waiting for its answer holds the step: nothing
  // here ends it under the agent that asked. Its card's Send answers is the way on.
  const questionWaits = useMemo(() => turnQuestions.some(isQuestionPending), [turnQuestions]);
  // While the session's questions are read the first time one may wait: the step is not approved past it.
  const questionsReading = useQuestionStore((state) => {
    const read = state.sessions[session.id];
    return read !== undefined && !read.loaded && read.error === null;
  });
  useEffect(() => {
    void useSessionStore.getState().loadGates();
    return (): void => { useSessionStore.getState().clearGateNotice(); };
  }, []);
  useEffect(() => {
    if (reviewQueue.length === 0) return undefined;
    const onKey = (event: KeyboardEvent): void => {
      if (event.defaultPrevented || event.metaKey || event.ctrlKey || event.altKey) return;
      if (isEditableElementFocused(event.target)) return;
      if (isDialogOpen()) return;
      if ((event.key === 'j' || event.key === 'k') && !singleKeyShortcutsEnabled()) return;
      if (event.key === 'ArrowDown' || event.key === 'j') {
        event.preventDefault();
        setSelectedReviewIndex((i) => Math.min(Math.max(i, 0) + 1, reviewQueue.length - 1));
      } else if (event.key === 'ArrowUp' || event.key === 'k') {
        event.preventDefault();
        setSelectedReviewIndex((i) => Math.max(Math.min(i, reviewQueue.length - 1) - 1, 0));
      } else if (event.key === 'Enter') {
        // Enter on a focused control stays that control's own key.
        if (event.target instanceof Element && event.target.closest('button, a[href], summary, select, [role="button"], [role="tab"], [role="menuitem"]') !== null) return;
        const chosen = reviewQueue[Math.min(selectedReviewIndex, reviewQueue.length - 1)];
        if (chosen === undefined) return;
        event.preventDefault();
        useSessionStore.getState().openCardDiff(session.id, chosen.card.id);
      }
    };
    window.addEventListener('keydown', onKey);
    return (): void => { window.removeEventListener('keydown', onKey); };
  }, [reviewQueue, selectedReviewIndex, session.id]);

  const canReviseSpec = canReviseSpecForTurn(session, turn);
  const place = stepPlace(launchedStep(session, turn));
  const runsText = placeText(place, Math.max(1, session.current_round), t);
  const fromBefore = beforeOutputsFeeding(session, turn);

  const { supportsCards: turnSupportsCards, producerName: resolvedCardProducerName } =
    useMemo<CardProducerResolution>(
      () => resolveTurnCardProducer(turn, agents),
      [turn, agents],
    );

  const isTerminal = turn.status === 'Done' || turn.status === 'Skipped';
  const shownStatus: SessionTurn['status'] = gate !== null || reviewQueue.length > 0 ? 'WaitingForYou' : turn.status;
  // While a gate or its spec check (failed, or could not run) waits on the turn, only its answer moves the turn on.
  const checkFailed = specCheckWaits(turn);
  const canComplete = !isTerminal && gate === null && !checkFailed && !questionWaits;
  const canCompleteWithoutOutput =
    canComplete && turn.output_spec.requirement !== 'Required';
  const canCompleteWithOutput =
    canComplete && turn.output_spec.requirement !== 'None';

  const handleCompleteTurn = (
    turnId: TurnId,
    optionalOutput?: TurnOutputRecord | null,
  ): void => {
    void useSessionStore
      .getState()
      .executeOrAdvanceTurn(session.id, turnId, optionalOutput);
  };

  const handleSyncCards = async (): Promise<void> => {
    if (syncingCards) {
      return;
    }
    const parsed = parseStructuredCardsPayload(cardsJsonDraft);
    if (!parsed.ok) {
      setCardsSyncError(parsed.error);
      setCardsSyncSuccess(null);
      return;
    }
    setCardsSyncError(null);
    setCardsSyncSuccess(null);
    setSyncingCards(true);
    try {
      const result = await useSessionStore
        .getState()
        .syncTurnCards(session.id, turn.id, {
          cards: [...parsed.cards],
          author_name: resolvedCardProducerName ?? '',
        });
      if (result === null) {
        const storeError = useSessionStore.getState().errorMessage;
        setCardsSyncError(
          storeError ?? t('turn.syncFailed'),
        );
        return;
      }
      setCardsSyncSuccess(
        t('turn.synced', { count: parsed.cards.length }),
      );
    } catch (err: unknown) {
      setCardsSyncError(
        err instanceof Error
          ? err.message
          : t('turn.syncFailed'),
      );
    } finally {
      setSyncingCards(false);
    }
  };

  const handleCompleteWithOutput = (event: FormEvent<HTMLFormElement>): void => {
    event.preventDefault();
    const now = Date.now();
    const label =
      outputLabel.trim().length > 0
        ? outputLabel.trim()
        : `${turn.title} output`;
    const summary =
      outputSummary.trim().length > 0
        ? outputSummary.trim()
        : turn.output_spec.description || `Completed ${turn.title}`;
    const record: TurnOutputRecord = {
      id: `out_${String(now)}`,
      label,
      kind: outputKind,
      summary,
      card_code: null,
      branch_or_path: null,
      status_badge: 'Ready',
      asset_hash: null,
      created_at_utc_ms: now,
    };
    setOutputLabel('');
    setOutputSummary('');
    handleCompleteTurn(turn.id, record);
  };

  const handleSendMessage = (event: FormEvent<HTMLFormElement>): void => {
    event.preventDefault();
    const trimmed = messageText.trim();
    if (trimmed.length === 0) {
      return;
    }
    setMessageText('');
    void onUpdateTurn(turn.id, {
      add_conversation: {
        id: `conv_${String(Date.now())}`,
        speaker: recordedName(),
        role: 'Operator',
        text: trimmed,
        timestamp_utc_ms: Date.now(),
      },
      add_activity: `Operator sent note in ${turn.title}`,
    });
  };

  const handleReviseSpecSubmit = async (event: FormEvent<HTMLFormElement>): Promise<void> => {
    event.preventDefault();
    if (reviseSubmitting) return;
    const trimmedNote = reviseNote.trim();
    const trimmedMd = reviseMarkdown.trim();
    if (trimmedNote.length === 0 && trimmedMd.length === 0) { setReviseError(t('turn.revise.empty')); return; }
    setReviseSubmitting(true);
    setReviseError(null);
    const req: ReviseSessionSpecRequest = {
      spec_id: session.spec_id ?? null, spec_version: session.spec_version ?? null, target_turn_id: turn.id, reset_cards: reviseResetCards,
      ...(trimmedNote.length > 0 ? { note: trimmedNote } : {}),
      ...(trimmedMd.length > 0 ? { markdown_body: trimmedMd, documents: [{ path: 'product-spec.md', content: trimmedMd }] } : {}),
    };
    try {
      const resp = await useSessionStore.getState().reviseSessionSpec(session.id, req);
      if (resp === null) { setReviseError(useSessionStore.getState().errorMessage ?? t('turn.revise.failed')); return; }
      setReviseOpen(false); setReviseNote(''); setReviseMarkdown(''); setReviseResetCards(false);
      setReviseNotice(resp.spec_version != null ? t('turn.revise.done', { version: resp.spec_version }) : t('turn.revise.recorded'));
    } finally { setReviseSubmitting(false); }
  };

  const flowSteps = (session.launch_snapshot?.flow.subflow_nodes ?? []).filter((step) => turn.step_id != null && step.turn_id === turn.step_id && step.enabled !== false);
  // How far the session got, beside a step that is under way; a finished or waiting-to-start step
  // says nothing (its own status says it).
  const progressAnchor = turn.status === 'Running' || turn.status === 'WaitingForYou'
    ? turnProgressAnchor(session.turns.filter((item) => item.status === 'Done' || item.status === 'Skipped').length, session.turns.length)
    : null;

  const hasStateAction =
    turn.status === 'Pending' ||
    turn.status === 'WaitingForYou' ||
    turn.status === 'Failed';
  // A failure the session's banner announces: its Try again is the one filled action on the page.
  const failureStands = sessionFailure(session) !== null;
  // Agents do this step: completing it by hand ends it under them, so it is one quiet disclosure.
  const agentsDoTheWork = turn.agents.length > 0;
  // While they work they come first: who works, what each does now, and its helpers; after the
  // step failed, which agent failed and why.
  const agentsFirst = (turn.status === 'Running' || turn.status === 'Failed') && agentsDoTheWork;
  const ended = turn.status === 'Done' || turn.status === 'Failed' || turn.status === 'Skipped';

  const outputFields = (submitVariant: 'primary' | 'secondary'): ReactElement => (
    <div className="grid grid-cols-1 gap-2 md:grid-cols-12">
      <input
        type="text"
        {...part('field')}
        data-testid="turn-output-label-input"
        aria-label={t('turn.outputLabel')}
        value={outputLabel}
        onChange={(e) => {
          setOutputLabel(e.target.value);
        }}
        placeholder={t('turn.outputLabelPlaceholder')}
        className={`${FIELD_CLASS} md:col-span-4`}
      />
      <select
        {...part('field')}
        aria-label={t('turn.outputKind')}
        value={outputKind}
        onChange={(e) => {
          const found = ALL_OUTPUT_KINDS.find(
            (k) => k === e.target.value,
          );
          if (found !== undefined) {
            setOutputKind(found);
          }
        }}
        className={`${FIELD_CLASS} px-2 md:col-span-2`}
      >
        {ALL_OUTPUT_KINDS.map((kind) => (
          <option key={kind} value={kind}>
            {kind}
          </option>
        ))}
      </select>
      <input
        type="text"
        {...part('field')}
        data-testid="turn-output-summary-input"
        aria-label={t('turn.outputSummary')}
        value={outputSummary}
        onChange={(e) => {
          setOutputSummary(e.target.value);
        }}
        placeholder={t('turn.outputSummaryPlaceholder')}
        className={`${FIELD_CLASS} md:col-span-4`}
      />
      <Button
        type="submit"
        variant={submitVariant}
        testId="turn-complete-with-output"
        className="md:col-span-2"
      >
        {t('turn.completeWithOutput')}
      </Button>
    </div>
  );

  const completeNoOutputButton = (
    <Button
      variant="secondary"
      testId="turn-complete-no-output"
      onClick={() => {
        handleCompleteTurn(turn.id, null);
      }}
    >
      <Icon name="check" />
      {t('turn.completeNoOutput')}
    </Button>
  );

  // Agents, or for a per-card turn how far its selected cards got.
  const agentsSection = turn.card_progress != null ? (
    <section data-testid="turn-agents-section" className="space-y-1">
      <SectionHeading title={t('palette.kind.card')} />
      <p data-testid="turn-card-progress" className="text-mid tabular-nums text-foreground">
        {t(turn.card_progress.selected === 1 ? 'turn.cardProgress.one' : 'turn.cardProgress.other', { moved: turn.card_progress.moved_on, selected: turn.card_progress.selected })}
      </p>
    </section>
  ) : (
    <section data-testid="turn-agents-section" className="space-y-1">
      <SectionHeading title={t('shell.page.agents')} count={turn.agents.length} />
      {turn.agents.length === 0 ? (
        <p className="text-mid text-muted-foreground">
          {shownStatus === 'WaitingForYou'
            ? t('turn.noAgentRunsWaiting')
            : t('turn.noAgentRuns')}
        </p>
      ) : (
        <ul>
          {turn.agents.map((exec) => {
            const lastRecord = lastRecordOf(invocations, exec.agent_id);
            const agentId = exec.agent_id ?? null;
            const ranOn = cliThatRan(session, stepAgentNodeId(session, turn, agentId, lastRecord), agentId, agents, harnesses);
            return (
              <TurnAgentRow
                key={`${exec.agent_name}-${exec.model_label}`}
                sessionId={session.id}
                turn={turn}
                exec={exec}
                invocations={invocations}
                liveInvocationId={exec.status === 'Running' ? runningInvocationOf(running, { turnId: turn.id, agentId: exec.agent_id }) : null}
                lastRecord={lastRecord}
                neverRan={agentNeverRan(turn, exec, invocations, lastRecord)}
                ranOn={ranOn}
                onInspectInvocation={onInspectInvocation}
              />
            );
          })}
        </ul>
      )}
    </section>
  );

  // A block per Code node of this turn: its time line, what it printed and the values it gave.
  const turnCodeViews = (props.codeNodes?.views ?? []).filter((view) => view.turn_id === turn.id);
  const codeTimeoutsByNode = codeTimeouts(session.launch_snapshot);
  const codeSection = turnCodeViews.length > 0 ? (
    <section data-testid="turn-code-section" className="space-y-2">
      <SectionHeading title={t('turnCode.title')} count={turnCodeViews.length} />
      {turnCodeViews.map((view) => (
        <TurnCodeBlock key={view.node_id} view={view} timeoutSecs={codeTimeoutsByNode.get(view.node_id) ?? 300} declared={props.codeNodes?.declared.get(view.node_id) ?? []} />
      ))}
    </section>
  ) : null;

  // Newest on top: a reader further down the activity keeps their place when a line comes.
  const activityRef = useKeepReadingPlace(`${String(turn.activity.length)}|${turn.activity.at(-1)?.id ?? ''}`);

  return (
    <div
      data-testid="session-view-turn"
      className="mx-auto max-w-4xl space-y-8 px-6 pt-4 pb-12 text-foreground"
    >
      {/* Header */}
      <div className="space-y-4">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div className="flex min-w-0 items-center gap-2.5">
            <span {...part('badge', { variant: 'secondary', tone: 'neutral' })} className="flex size-7 shrink-0 items-center justify-center rounded-full bg-secondary text-xs font-semibold tabular-nums text-secondary-foreground">
              {getTurnBadgeText(turn)}
            </span>
            <h2 className="truncate text-base font-semibold tracking-tight text-foreground">
              {turn.title}
            </h2>
            <span
              className={`inline-flex shrink-0 items-center gap-1.5 text-xs font-medium ${getStatusPillClass(shownStatus)}`}
            >
              <span className="size-1.5 rounded-full bg-current" />
              {formatTurnStatusLabel(shownStatus)}
            </span>
            {conversationNow !== null ? (
              <span data-testid={`turn-conversation-now-${turn.id}`} className="shrink-0 text-xs tabular-nums text-muted-foreground">
                {t('session.conversationTurn', { now: conversationNow.now, total: conversationNow.total })}
              </span>
            ) : null}
            {progressAnchor !== null ? (
              <Annotation
                anchor={progressAnchor}
                arrow="left"
                repeatsVisibleText={false}
                testId={`annotation-turn-${progressAnchor}`}
              />
            ) : null}
          </div>

          <div className="flex flex-wrap items-center gap-1.5">
            {canReviseSpec ? (
              <Button variant="secondary" testId="turn-revise-spec-button" onClick={() => { setReviseError(null); setReviseOpen(true); }}>
                <Icon name="file-text" />
                {t('turn.reviseSpec')}
              </Button>
            ) : null}

            <Button
              variant="ghost"
              testId="turn-edit-button"
              onClick={() => {
                onEditTurn(turn);
              }}
            >
              <Icon name="pencil" />
              {t('turn.edit')}
            </Button>

            {canCompleteWithoutOutput && !agentsDoTheWork ? completeNoOutputButton : null}

            {turn.status === 'Pending' ? (
              <Button
                variant={failureStands ? 'secondary' : 'primary'}
                testId="turn-start-button"
                onClick={() => {
                  void onUpdateTurn(turn.id, {
                    status: 'Running',
                    add_activity: `Started ${turn.title}`,
                  });
                }}
              >
                <Icon name="play" />
                {t('turn.start')}
              </Button>
            ) : null}

            {/* Until the open gates are read once, a gate may be open: the turn is never marked done
                past it. After that the last good list decides, even when a later read fails. */}
            {/* Never while a question of the step waits (or may, while they are read): approving
                would end the step under the agent that waits for its answer. */}
            {turn.status === 'WaitingForYou' && gatesRead && gate === null && reviewQueue.length === 0 && !checkFailed && !questionWaits && !questionsReading ? (
              <Button
                variant="primary"
                onClick={() => {
                  handleCompleteTurn(turn.id, null);
                }}
              >
                <Icon name="check" />
                {t('turn.approveContinue')}
              </Button>
            ) : null}

            {/* The failure banner above already offers Try again for the step it names: not twice. */}
            {turn.status === 'Failed' && sessionFailure(session)?.turn.id !== turn.id ? (
              <Button
                variant={failureStands ? 'secondary' : 'primary'}
                testId="turn-retry-button"
                title={turn.failure?.keeps_files === true ? t('turn.retryKeepsFiles') : undefined}
                onClick={() => {
                  setRetryError(null);
                  void useSessionStore.getState().retryTurn(session.id, turn.id).then((ok) => {
                    if (!ok) setRetryError(useSessionStore.getState().errorMessage ?? t('turn.retryFailed'));
                  });
                }}
              >
                <Icon name="rotate-ccw" />
                {t('turn.retry')}
              </Button>
            ) : null}
          </div>
        </div>

        {/* Said where it was pressed: a retry that did not start says so under its button. */}
        {retryError !== null ? (
          <p role="alert" data-testid="turn-retry-error" className="text-xs text-status-error">
            {retryError}
          </p>
        ) : null}
        {/* The session's banner speaks for its first failed step; any other failed step says why here. */}
        {turn.status === 'Failed' && turn.failure != null && sessionFailure(session)?.turn.id !== turn.id ? (
          <FailureNotice failure={turn.failure} testId="turn-failure-notice" />
        ) : null}

        {agentsFirst ? agentsSection : null}
        {agentsFirst ? codeSection : null}

        {gatesReadFailed && gate === null && turn.status === 'WaitingForYou' ? (
          <p role="status" data-testid="turn-gates-read-failed" className="flex items-center gap-2 text-xs text-muted-foreground">
            {t('turn.gatesReadFailed')}
            <Button
              variant="ghost"
              size="sm"
              testId="turn-gates-retry"
              disabled={rereading}
              onClick={() => {
                setRereading(true);
                void useSessionStore.getState().loadGates().finally(() => { setRereading(false); });
              }}
            >
              {t('ui.error.tryAgain')}
            </Button>
          </p>
        ) : null}
        {gate !== null ? <TurnGateBanner key={`${gate.gate_id}:${String(gate.version)}`} gate={gate} onOpenBoard={onOpenBoard} drafts={stepDrafts} /> : null}
        {gate !== null && gateNotice?.gateId === gate.gate_id ? (
          <p role="status" data-testid="gate-notice" className="text-xs text-muted-foreground">{gateNotice.text}</p>
        ) : null}
        <ChangeSetReviewPanel session={session} turn={turn} onDraftsChange={setStepDrafts} />
        <AnswerGatePanel sessionId={session.id} scope={{ kind: 'turn', turnId: turn.id }} />
        {reviewQueue.length > 0 ? (
          <section data-testid="turn-review-queue" aria-label={t('turn.reviewQueue')} className="space-y-2">
            <SectionHeading title={`${t('turn.reviewQueue')} (${String(reviewQueue.length)})`} hint={t('turn.reviewQueueHint')} />
            <ul {...part('card')} className="divide-y divide-border rounded-lg border border-border bg-card">
              {reviewQueue.map(({ card }, index) => {
                const selected = index === activeReviewIndex;
                return (
                  <li key={card.id}>
                    <button
                      type="button"
                      {...part('row', { state: { selected } })}
                      data-testid={`turn-review-queue-item-${card.code}`}
                      data-selected={selected ? 'true' : 'false'}
                      aria-current={selected ? 'true' : undefined}
                      onClick={() => { setSelectedReviewIndex(index); useSessionStore.getState().openCardDiff(session.id, card.id); }}
                      className={`flex w-full cursor-pointer items-center gap-3 px-3.5 py-2.5 text-left text-xs transition-colors ${selected ? 'bg-primary/10 text-foreground' : 'text-card-foreground hover:bg-muted/60'}`}
                    >
                      <span className="font-mono text-2xs tabular-nums text-muted-foreground">{card.code}</span>
                      <span className="min-w-0 flex-1 truncate font-medium">{card.title}</span>
                      <span className="shrink-0 text-2xs text-muted-foreground">{t('turn.review')}</span>
                    </button>
                  </li>
                );
              })}
            </ul>
          </section>
        ) : null}

        <SpecChecksPanel turn={turn} />
        {flowSteps.length > 0 ? <FlowStepChildren session={session} steps={flowSteps} /> : null}

      </div>

      {/* Talk on top, newest first: what the step's agents and the person said, the box to add to it first. */}
      <section data-testid="turn-talk" className="space-y-2">
        <SectionHeading title={t('talk.title')} />
        <form onSubmit={handleSendMessage} className="flex gap-2">
          <input
            type="text"
            {...part('field')}
            aria-label={t('turn.message')}
            value={messageText}
            onChange={(e) => {
              setMessageText(e.target.value);
            }}
            placeholder={t('turn.messagePlaceholder')}
            className={`${FIELD_CLASS} flex-1`}
          />
          <Button
            type="submit"
            variant="secondary"
            disabled={messageText.trim().length === 0}
            title={messageText.trim().length === 0 ? t('turn.messageEmpty') : undefined}
          >
            <Icon name="send" />
            {t('turn.send')}
          </Button>
        </form>
        <TalkTranscript session={session} turn={turn} questions={turnQuestions} agents={agents} running={running} invocations={invocations} />
      </section>

      <div className="space-y-4">
        {/* Metadata */}
        {reviseNotice !== null ? (
          <div role="status" data-testid="turn-revise-spec-notice" className="flex items-center gap-2 rounded-md border border-status-success/30 bg-status-success/10 px-3 py-1.5 text-xs text-status-success">
            <Icon name="check" className="size-3.5 shrink-0" aria-hidden="true" />
            <span>{reviseNotice}</span>
          </div>
        ) : null}

        <dl className="grid grid-cols-2 gap-x-6 gap-y-4 text-xs sm:grid-cols-4">
          <div>
            <dt className="text-xs text-muted-foreground">{runsText === null ? t('glossary.round.label') : t('turn.meta.runs')}</dt>
            <dd data-testid="turn-meta-runs" className="mt-1 font-medium tabular-nums text-foreground">
              {runsText ?? String(turn.round)}
            </dd>
          </div>
          <div>
            <dt className="text-xs text-muted-foreground">{t('turn.meta.started')}</dt>
            <dd className="mt-1 font-medium tabular-nums text-foreground">
              {formatDateTimeStamp(turn.started_at_utc_ms)}
            </dd>
          </div>
          <div>
            <dt className="text-xs text-muted-foreground">{t('turn.meta.ended')}</dt>
            <dd className="mt-1 font-medium tabular-nums text-foreground">
              {formatDateTimeStamp(turn.ended_at_utc_ms)}
            </dd>
          </div>
          <div>
            <dt className="text-xs text-muted-foreground">{t('turn.meta.duration')}</dt>
            <dd className="mt-1 font-medium tabular-nums text-foreground">
              {turn.duration_ms > 0
                ? formatDurationCompact(turn.duration_ms)
                : '—'}
            </dd>
          </div>
          <div className="col-span-2">
            <dt className="text-xs text-muted-foreground">{t('turn.meta.requires')}</dt>
            <dd className="mt-1 flex items-center gap-1.5 text-foreground">
              <Icon name="check" className="size-3.5 text-status-success" />
              <span>{turn.requires || t('turn.workspaceReady')}</span>
            </dd>
          </div>
          <div className="col-span-2">
            <dt className="text-xs text-muted-foreground">{t('turn.meta.expectedOutput')}</dt>
            <dd className="mt-1 text-foreground">
              {formatTurnOutputExpectation(turn.output_spec)}
            </dd>
          </div>
          {fromBefore.length > 0 ? (
            <div className="col-span-2">
              <dt className="text-xs text-muted-foreground">{t('turn.meta.fromBefore')}</dt>
              <dd data-testid="turn-meta-from-before" className="mt-1 text-foreground">{fromBefore.join(', ')}</dd>
            </div>
          ) : null}
          {place === 'each_round' || place === 'session_end' ? (
            <div className="col-span-2">
              <dt className="text-xs text-muted-foreground">{t('turn.meta.receives')}</dt>
              <dd data-testid="turn-meta-receives" className="mt-1 text-foreground">
                {t(place === 'each_round' ? 'turn.receives.round' : 'turn.receives.session')}
              </dd>
            </div>
          ) : null}
        </dl>
      </div>

      {/* The person does the step: the form to record its output and complete it, open. */}
      {canCompleteWithOutput && !agentsDoTheWork ? (
        <form onSubmit={handleCompleteWithOutput} className="space-y-2">
          <SectionHeading
            title={t('turn.recordOutput')}
            hint={t('newSession.outputRequirement', { requirement: t(`newSession.requirement.${turn.output_spec.requirement}`) })}
          />
          {outputFields(hasStateAction || failureStands ? 'secondary' : 'primary')}
        </form>
      ) : null}
      {/* Agents do it: completing it by hand is one quiet, closed disclosure. */}
      {agentsDoTheWork && (canCompleteWithOutput || canCompleteWithoutOutput) ? (
        <details data-testid="turn-complete-by-hand" className="space-y-2 text-xs">
          <summary {...part('button', { variant: 'ghost', size: 'xs' })} data-testid="turn-complete-by-hand-toggle" className="w-fit cursor-pointer select-none text-xs font-medium text-muted-foreground transition-colors hover:text-foreground">
            {t('turn.completeByHand')}
          </summary>
          <div className="mt-2 space-y-2">
            <p className="text-2xs text-muted-foreground">
              {t('turn.completeByHandHint')}{' '}
              {t('newSession.outputRequirement', { requirement: t(`newSession.requirement.${turn.output_spec.requirement}`) })}
            </p>
            {canCompleteWithOutput ? (
              <form onSubmit={handleCompleteWithOutput}>{outputFields('secondary')}</form>
            ) : null}
            {canCompleteWithoutOutput ? completeNoOutputButton : null}
          </div>
        </details>
      ) : null}

      {/* Structured cards (when turn supports Cards) */}
      {turnSupportsCards ? (
        <section data-testid="turn-structured-cards-panel" className="space-y-2">
          <SectionHeading
            title={t('turn.structuredCards')}
            hint={
              resolvedCardProducerName !== null
                ? t('turn.author', { name: resolvedCardProducerName })
                : t('turn.unassigned')
            }
            actions={
              <Button
                variant="ghost"
                size="sm"
                testId="turn-draft-cards-from-brief"
                onClick={() => {
                  setCardsJsonDraft(
                    buildDraftCardsJsonFromBrief(
                      session.brief,
                      turn.title,
                      resolvedCardProducerName,
                    ),
                  );
                  setCardsSyncError(null);
                  setCardsSyncSuccess(null);
                }}
              >
                {t('turn.draftFromBrief')}
              </Button>
            }
          />

          <textarea
            rows={6}
            {...part('field')}
            data-testid="turn-cards-json-input"
            aria-label={t('turn.cardsJson')}
            value={cardsJsonDraft}
            onChange={(e) => {
              setCardsJsonDraft(e.target.value);
            }}
            placeholder='{"cards":[{"code":"C-1","title":"...","brief":"...","acceptance_criteria":"...","tags":["core"],"depends_on_codes":[],"size":"M"}]}'
            className="w-full rounded-md border border-input bg-field px-3 py-2 font-mono text-2xs text-foreground placeholder:text-muted-foreground transition-colors hover:border-border-strong focus:border-ring focus:outline-none focus:ring-2 focus:ring-ring/25"
          />

          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="min-w-0 text-xs">
              {cardsSyncError !== null ? (
                <span
                  data-testid="turn-cards-sync-error"
                  className="inline-flex items-center gap-1.5 text-status-error"
                >
                  <Icon name="alert-triangle" className="size-3.5 shrink-0" />
                  <span>{cardsSyncError}</span>
                </span>
              ) : cardsSyncSuccess !== null ? (
                <span className="inline-flex items-center gap-1.5 text-status-success">
                  <Icon name="check" className="size-3.5 shrink-0" />
                  <span>{cardsSyncSuccess}</span>
                </span>
              ) : null}
            </div>
            <Button
              variant="secondary"
              testId="turn-sync-cards-submit"
              disabled={syncingCards}
              onClick={() => {
                void handleSyncCards();
              }}
            >
              <Icon name="kanban" />
              {t('turn.syncCards')}
            </Button>
          </div>
        </section>
      ) : null}

      {/* Outputs: once there is one, or once the step ended (with none, it says so). */}
      {turn.outputs.length > 0 || ended ? (
      <section data-testid="turn-outputs-section" className="space-y-1">
        <SectionHeading title={t('turn.outputs')} count={turn.outputs.length} />
        {turn.outputs.length === 0 ? (
          <p className="text-mid text-muted-foreground">
            {t('turn.noOutputs')}
          </p>
        ) : (
          <ul>
            {turn.outputs.map((output) => (
              <li
                key={output.id}
                className="flex items-center justify-between gap-4 border-t border-border py-2.5 first:border-t-0"
              >
                <div className="flex min-w-0 items-center gap-3">
                  {output.card_code !== null && output.card_code !== undefined ? (
                    <span className="font-mono text-xs text-muted-foreground">
                      {output.card_code}
                    </span>
                  ) : (
                    <span {...part('badge', { variant: 'secondary', tone: 'neutral' })} className="rounded-sm bg-secondary px-1.5 py-0.5 text-2xs font-medium text-secondary-foreground">
                      {output.kind}
                    </span>
                  )}
                  <div className="min-w-0">
                    <div className="text-xs font-medium text-foreground">
                      {output.label}
                    </div>
                    <div className="mt-0.5 text-2xs text-muted-foreground">
                      {output.summary}
                    </div>
                  </div>
                </div>
                <div className="flex shrink-0 items-center gap-3">
                  {output.kind === 'Cards' && boardVisible ? (
                    <Button
                      variant="ghost"
                      size="sm"
                      testId="turn-output-open-board"
                      onClick={onOpenBoard}
                    >
                      {t('turn.viewOnBoard')}
                    </Button>
                  ) : null}
                  {output.branch_or_path !== null &&
                  output.branch_or_path !== undefined ? (
                    <span
                      className="max-w-56 truncate font-mono text-2xs text-muted-foreground"
                      title={output.branch_or_path}
                    >
                      {output.branch_or_path}
                    </span>
                  ) : null}
                  {output.status_badge !== null &&
                  output.status_badge !== undefined ? (
                    <span {...part('badge', { variant: 'secondary', tone: 'neutral' })} className="rounded-sm bg-secondary px-1.5 py-0.5 text-2xs font-medium text-secondary-foreground">
                      {output.status_badge}
                    </span>
                  ) : null}
                </div>
              </li>
            ))}
          </ul>
        )}
      </section>
      ) : null}

      {/* Test results */}
      {turnTestRuns.length > 0 ? (
        <section data-testid="turn-test-results" className="space-y-2">
          <SectionHeading title={t('turn.testResults')} count={turnTestRuns.length} />
          <TestResultsPanel runs={turnTestRuns} testIdPrefix="turn-tests" />
        </section>
      ) : null}

      {showPreview ? (
        <section data-testid="turn-preview-section" className="space-y-2">
          <SectionHeading title={t('turn.preview')} />
          <PreviewControlsPanel
            folders={projectFolders} sessionId={session.id} client={client} testIdPrefix="turn-preview"
            onSubmitComment={async (body) => {
              await onUpdateTurn(turn.id, {
                add_conversation: { id: `conv_${String(Date.now())}`, speaker: recordedName(), role: 'Reviewer', text: body, timestamp_utc_ms: Date.now() },
                add_activity: `Reviewer posted preview note in ${turn.title}`,
              });
            }}
          />
        </section>
      ) : null}

      {agentsFirst ? null : agentsSection}
      {agentsFirst ? null : codeSection}

      <ChildFlowsPanel session={session} turn={turn} />

      {invocations.length > 0 ? (
        <section data-testid="turn-invocations-section" className="space-y-1">
          <SectionHeading title={t('turn.invocations')} count={invocations.length} />
          <ul>{invocations.map((inv) => {
            const ranOn = cliThatRan(session, inv.node_id, inv.agent_id, agents, harnesses);
            const agentLabel = ranOn?.agentIsTheCli === true
              ? ranOn.name
              : turn.agents.find((a) => a.agent_id === inv.agent_id)?.agent_name ?? agents.find((a) => a.id === inv.agent_id)?.name ?? inv.agent_id;
            // A run that asked ends as a cancelled run: it is never called failed or stopped.
            const asked = !inv.succeeded && invocationAsked(sessionQuestions, inv.id);
            // A run the step's failure names failed, whatever its process said (a used-up plan
            // can end "succeeded"); a run of a failed step that the failure came after says so.
            const runFailure = invocationFailure({ turns: [turn] }, inv);
            const stepFailedAfter = runFailure === null && turn.status === 'Failed' && turn.failure != null && turn.failure.run_id === inv.run_id && (turn.failure.node_id ?? null) === null ? turn.failure : null;
            const succeeded = inv.succeeded && runFailure === null;
            return (
              <li key={inv.id} className="border-t border-border first:border-t-0">
                <button type="button" {...part('row', { state: { disabled: onInspectInvocation === undefined } })} data-testid={`turn-invocation-row-${inv.id}`} disabled={onInspectInvocation === undefined} onClick={(): void => { onInspectInvocation?.(inv.id); }} className="flex w-full cursor-pointer items-center justify-between gap-4 rounded-sm px-1.5 py-2.5 text-left text-xs transition-colors hover:bg-accent/50 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50 disabled:cursor-default disabled:hover:bg-transparent">
                  <span className="flex min-w-0 items-center gap-3">
                    <span className="font-medium text-foreground">{agentLabel}</span>
                    <span className="truncate font-mono text-2xs text-muted-foreground">{inv.id}</span>
                    <span className="shrink-0 text-2xs tabular-nums text-muted-foreground">{consultRunWords(inv, askers.get(inv.id) ?? null, t) ?? t('turn.iteration', { n: inv.iteration })}</span>
                  </span>
                  <span className="flex shrink-0 items-center gap-4 text-2xs tabular-nums text-muted-foreground">
                    <span>{inv.duration_ms > 0 ? formatDurationCompact(inv.duration_ms) : '—'}</span>
                    <InvocationKpis kpis={inv.custom_kpis ?? []} />
                    <span>{invocationTokens(inv)}</span>
                    <span className={succeeded ? 'text-status-success' : asked ? 'text-muted-foreground' : 'text-status-error'}>{succeeded ? t('status.succeeded') : asked ? t('turn.asked') : t('status.failed')}</span>
                  </span>
                </button>
                {runFailure !== null ? (
                  <FailureReasonLine failure={runFailure} testId={`turn-invocation-reason-${inv.id}`} className="px-1.5 pb-2" />
                ) : stepFailedAfter !== null ? (
                  <span data-testid={`turn-invocation-reason-${inv.id}`} className="flex min-w-0 gap-1 px-1.5 pb-2 text-2xs text-muted-foreground">
                    <span className="shrink-0">{t('failure.agent.ran')}:</span>
                    <FailureReasonLine failure={stepFailedAfter} />
                  </span>
                ) : null}
              </li>
            );
          })}</ul>
        </section>
      ) : null}

      {/* Activity */}
      <section className="space-y-2">
        <SectionHeading title={t('turn.activity')} />
        {turn.activity.length === 0 ? (
          <p className="text-mid text-muted-foreground">
            {t('turn.noActivity')}
          </p>
        ) : (
          <div ref={activityRef} data-testid="turn-activity" className="space-y-1.5 text-xs">
            {newestFirst(turn.activity, (entry) => entry.timestamp_utc_ms).map((entry) => {
              const appetite = isAppetiteNote(session, entry);
              const tone = appetite ? 'warning' : timelineTone({ kind: 'activity', text: entry.text, level: entry.level });
              const look = tonePresentation(tone);
              return (
                <div key={entry.id} data-testid={`turn-activity-${entry.id}`} data-tone={tone} className="flex items-baseline gap-4">
                  <span className="w-20 shrink-0 text-2xs tabular-nums text-muted-foreground">
                    {formatRelativeTime(
                      entry.timestamp_utc_ms,
                      Math.max(renderClockMs, session.updated_at_utc_ms),
                    )}
                  </span>
                  <span className="flex min-w-0 items-baseline gap-1.5">
                    {look.icon !== null && look.label !== null ? <Icon name={look.icon} aria-label={t(look.label)} className={`size-3 shrink-0 self-center ${look.glyph ?? ''}`} /> : null}
                    <span {...(appetite ? { 'data-testid': 'turn-activity-appetite' } : {})} className={look.text ?? 'text-secondary-foreground'}>{entry.text}</span>
                  </span>
                </div>
              );
            })}
          </div>
        )}
      </section>

      <Dialog open={reviseOpen} onOpenChange={setReviseOpen}>
        <DialogContent testId="revise-spec-dialog">
          <DialogHeader>
            <DialogTitle>{t('turn.revise.title')}</DialogTitle>
            <DialogDescription>{t('turn.revise.description')}</DialogDescription>
          </DialogHeader>
          <form onSubmit={(event) => { void handleReviseSpecSubmit(event); }} className="space-y-3 px-5 py-4">
            <label className="flex flex-col gap-1">
              <span className="text-xs font-medium text-muted-foreground">{t('turn.revise.comment')}</span>
              <textarea rows={2} {...part('field')} data-testid="revise-spec-note-input" aria-label={t('turn.revise.comment')} value={reviseNote} onChange={(e) => setReviseNote(e.target.value)} placeholder={t('turn.revise.commentPlaceholder')} className={`${FIELD_CLASS} h-auto w-full py-2`} />
            </label>
            <label className="flex flex-col gap-1">
              <span className="text-xs font-medium text-muted-foreground">{t('turn.revise.markdown')}</span>
              <textarea rows={5} {...part('field')} data-testid="revise-spec-markdown-input" aria-label={t('turn.revise.markdown')} value={reviseMarkdown} onChange={(e) => setReviseMarkdown(e.target.value)} placeholder="# Updated Product Spec..." className={`${FIELD_CLASS} h-auto w-full py-2 font-mono text-2xs`} />
            </label>
            <label className="inline-flex cursor-pointer items-center gap-2 text-xs text-foreground">
              <input type="checkbox" {...part('checkbox', { state: { checked: reviseResetCards } })} data-testid="revise-spec-reset-cards" checked={reviseResetCards} onChange={(e) => setReviseResetCards(e.target.checked)} className="size-3.5 accent-primary" />
              <span>{t('turn.revise.resetCards')}</span>
            </label>
            {reviseError !== null ? <p data-testid="revise-spec-error" className="text-xs text-status-error">{reviseError}</p> : null}
            <DialogFooter className="border-t-0 px-0 pb-0">
              <Button type="button" variant="ghost" size="sm" testId="revise-spec-cancel" disabled={reviseSubmitting} onClick={() => setReviseOpen(false)}>{t('ui.common.cancel')}</Button>
              <Button type="submit" variant="primary" size="sm" testId="revise-spec-submit" disabled={reviseSubmitting || (reviseNote.trim().length === 0 && reviseMarkdown.trim().length === 0)}>
                {reviseSubmitting ? t('turn.revise.submitting') : t('turn.revise.submit')}
              </Button>
            </DialogFooter>
          </form>
        </DialogContent>
      </Dialog>
    </div>
  );
}

/**
 * An invocation's tokens: none counted where its usage record says a count was not reported read
 * so; a record kept before usage records were, when it is incomplete.
 */
export function invocationTokens(inv: InvocationRecord): string {
  const total = invocationTotal(inv);
  return total === null ? NOT_REPORTED : `${formatTokensCompact(total)} tok`;
}

/** The figures a custom agent reported for one invocation, as it named them. */
export function InvocationKpis(props: { readonly kpis: readonly CustomAgentKpi[] }): ReactElement | null {
  if (props.kpis.length === 0) return null;
  return (
    <span data-testid="turn-invocation-kpis" className="flex items-center gap-3">
      {props.kpis.map((kpi) => (
        <span key={kpi.label}>
          <span className="text-muted-foreground">{kpi.label}</span>{' '}
          <span className="text-foreground">{`${String(kpi.value)}${kpi.unit == null || kpi.unit === '' ? '' : ` ${kpi.unit}`}`}</span>
        </span>
      ))}
    </span>
  );
}

/** Kept here for the Turn view's callers; the session's own first pick uses the same rule. */
export { turnToShow };

export function TurnView(props: TurnViewProps): ReactElement {
  const { session, agents, selectedTurnId, onSelectTurn, onOpenView, visibleViewIds, invocations: invocationsProp, loadRunInvocations, onInspectInvocation: onInspectInvocationProp } = props;
  const invocationCtx = useContext(SessionInvocationContext);
  const effectiveOnInspectInvocation = onInspectInvocationProp ?? invocationCtx?.onInspectInvocation;
  const sessionClient = useSessionStore((state) => state.client);
  const codeNodes = useSessionCodeNodes(session);
  const allInvocations = useRunInvocations({
    sessionId: session.id,
    runId: session.linked_run_id ?? null,
    propInvocations: invocationsProp ?? invocationCtx?.invocations,
    loadSessionInvocations: sessionClient?.listSessionInvocations,
    loadRunInvocations,
    apiBaseUrl: resolveApiBaseUrl(),
    enabled: sessionClient !== null,
    refreshKey: session.updated_at_utc_ms,
  });
  const [editingTurn, setEditingTurn] = useState<SessionTurn | null>(null);
  const pickedTurnId = useNavigationStore((state) => state.activeTurnId);
  const picked = session.turns.some((t) => t.id === pickedTurnId);
  const turn = turnToShow(session, selectedTurnId, picked);
  // The other views and the turn line follow the step shown.
  const shownTurnId = turn?.id ?? null;
  useEffect(() => {
    if (shownTurnId !== null && shownTurnId !== selectedTurnId) onSelectTurn(shownTurnId);
  }, [shownTurnId, selectedTurnId, onSelectTurn]);
  const turnInvocations = useMemo<readonly InvocationRecord[]>(() => (turn === null ? [] : filterInvocationsForTurn(session, turn, allInvocations)), [session, turn, allInvocations]);
  const running = useRunningInvocations(session.id);
  const { t: translateText } = useI18n();

  const handleUpdateTurn = async (
    turnId: TurnId,
    req: UpdateSessionTurnRequest,
  ): Promise<void> => {
    await useSessionStore.getState().updateTurn(session.id, turnId, req);
  };

  if (turn === null) {
    return (
      <div
        data-testid="session-view-turn"
        className="mx-auto max-w-4xl px-6 py-10 text-center text-mid text-muted-foreground"
      >
        {translateText('turn.empty')}
      </div>
    );
  }

  return (
    <>
      <TurnViewBody
        key={`${session.id}:${turn.id}`}
        session={session}
        turn={turn}
        agents={agents}
        invocations={turnInvocations}
        running={running}
        onInspectInvocation={effectiveOnInspectInvocation}
        boardVisible={visibleViewIds.includes('board')}
        onOpenBoard={() => {
          onOpenView('board');
        }}
        onEditTurn={setEditingTurn}
        onUpdateTurn={handleUpdateTurn}
        codeNodes={codeNodes}
      />
      <PersonalizedTurnDialog
        isOpen={editingTurn !== null}
        mode="edit"
        initialTurn={editingTurn}
        defaultRound={Math.max(1, session.current_round)}
        agents={agents}
        onClose={() => {
          setEditingTurn(null);
        }}
        onCreateTurn={() => {}}
        onUpdateTurn={handleUpdateTurn}
      />
    </>
  );
}

export default TurnView;
