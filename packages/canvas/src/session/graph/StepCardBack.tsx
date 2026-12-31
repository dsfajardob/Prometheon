import { useState } from 'react';
import type { KeyboardEvent, MouseEvent, ReactElement } from 'react';
import type { FailureInfo, OutputKind, SessionId, SessionTurn, TurnAgentExecution, TurnStatus } from '@prometheon/contracts';
import { agentFailureState } from '@prometheon/contracts';
import type { RecordedSubAgents } from '@prometheon/domain';
import { FailureReasonLine, Icon, StatusIndicator, part, useI18n } from '@prometheon/ui';
import type { StatusShape } from '@prometheon/ui';
import { AgentFace } from '../talk/AgentFace';
import type { TalkPeer } from '../talk/TalkingLine';
import { SubagentBadge, SubagentPanel, useSubagentCounts } from '../subagents';
import { formatDurationCompact, formatTokensCompact, formatTurnOutputExpectation, formatUsd } from '../sessionFormatters';

// The back of a step card on the session Graph (UIFIX-CARDSB, R25): what this step did. Per
// agent its face, CLI, model and effort, tokens, time, tries and cost (when reported) and its
// sub-agents, which open in place; the outputs; the last two talk lines. A step that has not run
// shows its plan; a failed one opens with why. Plain data and callbacks: the Graph mounts it as the
// back of a `FlipCard`, which builds it only while the card is turned, so it starts no read of
// its own until a sub-agents line is opened.

/**
 * The least height of a step card, on both faces (px, layout units): room on the back of a
 * one-agent step for that agent with its sub-agents and one output with its summary, measured in
 * all 16 looks (WAVE4-REVIEW m6). A taller front sets its own height, and the back scrolls in it.
 */
export const STEP_CARD_MIN_HEIGHT = 192;

/** One agent of the step, as the back draws it. */
export interface StepBackAgent {
  /** Unique in the step (the Graph's agent key). */
  readonly key: string;
  /** The face's seed and picture; the name when unknown. */
  readonly agentId?: string | undefined;
  readonly name: string;
  /** The CLI's name ("Claude Code"), the model and the effort: each left out when unknown. */
  readonly cli?: string | undefined;
  readonly model?: string | undefined;
  readonly effort?: string | undefined;
  readonly status: TurnStatus;
  readonly tokensIn?: number | undefined;
  readonly tokensOut?: number | undefined;
  readonly durationMs?: number | undefined;
  /** How many tries its run took; said from two. */
  readonly tries?: number | undefined;
  /** What its run cost, only when the CLI reported it. */
  readonly costUsd?: number | null | undefined;
  /** Why its own run failed. */
  readonly failure?: FailureInfo | null | undefined;
  /** It never ran: an earlier problem stopped the step. */
  readonly notRun?: boolean | undefined;
  /** Its latest run: the sub-agents line opens that run's lanes. None: no sub-agents line. */
  readonly invocationId?: string | undefined;
  /** That run is at work now: the lanes follow its live frames. */
  readonly running?: boolean | undefined;
  /** The sub-agent counts its record carries, once the run ended. */
  readonly subAgents?: RecordedSubAgents | null | undefined;
}

/** One output the step recorded. */
export interface StepBackOutput {
  readonly id: string;
  readonly name: string;
  readonly kind: OutputKind;
  /** Its state in a word ("Ready", "Merged"), when it has one. */
  readonly state?: string | null | undefined;
  /** Only its first line is shown. */
  readonly summary?: string | undefined;
}

/** One line of the step's talk. */
export interface StepBackTalkLine {
  readonly id: string;
  /** Who said it; none: the person. */
  readonly speaker?: TalkPeer | undefined;
  readonly text: string;
}

/** What `stepCardBackFromTurn` reads from the turn itself. */
export interface StepBackFromTurn {
  readonly sessionId: SessionId;
  readonly turnId: string;
  readonly title: string;
  readonly status: TurnStatus;
  readonly failure?: FailureInfo | null | undefined;
  readonly plannedOutput?: string | undefined;
  readonly agents: readonly StepBackAgent[];
  readonly outputs: readonly StepBackOutput[];
}

export interface StepCardBackProps extends StepBackFromTurn {
  /** The step's talk, oldest first: the last two lines are shown. */
  readonly talk?: readonly StepBackTalkLine[] | undefined;
  /** Opens the step's whole talk (the Turn view). */
  readonly onOpenTalk?: (() => void) | undefined;
  readonly testId?: string | undefined;
}

/**
 * What the Graph knows of an agent beyond its row of the turn: from its runs and its definition.
 * Its time and tokens, when given, are its own runs' (the turn's row carries the step's time).
 */
export type StepBackAgentFacts = Partial<Pick<StepBackAgent, 'cli' | 'model' | 'effort' | 'tries' | 'costUsd' | 'invocationId' | 'running' | 'subAgents' | 'tokensIn' | 'tokensOut' | 'durationMs'>>;

/**
 * The back's props from a session turn, with what the Graph knows of each agent (`factsOf`, by
 * the Graph's agent key: `agent_id`, else `agent_name`). The talk and its callback are added by
 * the caller.
 */
export function stepCardBackFromTurn(
  turn: SessionTurn,
  factsOf?: (exec: TurnAgentExecution, key: string) => StepBackAgentFacts | undefined,
): StepBackFromTurn {
  const agents = turn.agents.map((exec): StepBackAgent => {
    const key = exec.agent_id ?? exec.agent_name;
    const facts = factsOf?.(exec, key) ?? {};
    const failedAs = agentFailureState(turn, exec);
    const model = facts.model ?? (exec.model_label.trim().length > 0 ? exec.model_label : undefined);
    return {
      ...facts,
      key,
      agentId: exec.agent_id ?? undefined,
      name: exec.agent_name,
      model,
      status: failedAs === 'not_run' ? 'Pending' : exec.status,
      tokensIn: facts.tokensIn ?? exec.tokens.input_tokens,
      tokensOut: facts.tokensOut ?? exec.tokens.output_tokens,
      durationMs: facts.durationMs ?? exec.duration_ms,
      failure: failedAs === 'failed' ? (exec.failure ?? null) : null,
      notRun: failedAs === 'not_run',
    };
  });
  return {
    sessionId: turn.session_id,
    turnId: turn.id,
    title: turn.title,
    status: turn.status,
    failure: turn.status === 'Failed' ? (turn.failure ?? null) : null,
    plannedOutput: formatTurnOutputExpectation(turn.output_spec),
    agents,
    outputs: turn.outputs.map((output) => ({
      id: output.id, name: output.label, kind: output.kind, state: output.status_badge ?? null, summary: output.summary,
    })),
  };
}

/** A step's status as a glyph shape (as on the card's front). */
function statusShape(status: TurnStatus): StatusShape {
  switch (status) {
    case 'Done': return 'done';
    case 'Running': return 'running';
    case 'WaitingForYou': return 'blocked';
    case 'Failed': return 'failed';
    case 'Pending': return 'idle';
    case 'Skipped': return 'skipped';
    default: return status satisfies never;
  }
}

/** The agent has run (or runs now): it has more to say than its plan. */
function hasRun(agent: StepBackAgent): boolean {
  if (agent.notRun === true) return false;
  return agent.status !== 'Pending' && agent.status !== 'Skipped'
    || (agent.tokensIn ?? 0) + (agent.tokensOut ?? 0) > 0 || (agent.durationMs ?? 0) > 0;
}

const firstLine = (text: string): string => text.trim().split('\n', 1)[0]?.trim() ?? '';

/** The back keeps its clicks and its Enter and Space: the card around it does not open. */
const stopClick = (event: MouseEvent): void => { event.stopPropagation(); };
const stopKeys = (event: KeyboardEvent): void => {
  if (event.key === 'Enter' || event.key === ' ') event.stopPropagation();
};

const LABEL = 'text-4xs font-medium text-muted-foreground';

/** What this step did: the back of its card on the Graph. */
export function StepCardBack(props: StepCardBackProps): ReactElement {
  const { title, status, failure, plannedOutput, agents, outputs, talk = [], onOpenTalk, turnId } = props;
  const { t } = useI18n();
  const testId = props.testId ?? `graph-back-${turnId}`;
  const plan = !agents.some(hasRun) && outputs.length === 0;
  const lastTalk = talk.slice(-2);
  return (
    <section
      data-testid={testId}
      data-plan={plan ? 'true' : undefined}
      aria-label={t('graph.back.label', { name: title })}
      onClick={stopClick}
      onDoubleClick={stopClick}
      onKeyDown={stopKeys}
      className="min-w-0 cursor-auto select-text text-left text-card-foreground"
    >
      <div className="flex min-w-0 items-baseline gap-1.5">
        <span className="min-w-0 truncate text-xs font-semibold">{title}</span>
        <span className="shrink-0 text-3xs text-muted-foreground">{t(plan ? 'graph.back.plan' : status === 'Running' || status === 'WaitingForYou' ? 'graph.back.soFar' : 'graph.back.did')}</span>
      </div>
      {status === 'Failed' && failure != null ? (
        <FailureReasonLine failure={failure} testId={`${testId}-failure`} className="mt-0.5 text-3xs" />
      ) : null}

      {agents.length > 0 ? (
        <ul className="mt-1.5 space-y-1.5">
          {agents.map((agent) => (
            <AgentFacts key={agent.key} agent={agent} plan={plan} sessionId={props.sessionId} testId={`${testId}-agent-${agent.key}`} />
          ))}
        </ul>
      ) : null}

      {plan || outputs.length === 0 ? (
        // One line: what it should hand on (a plan), or that it handed on nothing yet.
        <p className="mt-2 flex min-w-0 items-baseline gap-1.5 text-3xs">
          <span className={`shrink-0 ${LABEL}`}>{t('graph.back.outputs')}</span>
          {plan ? (
            <span data-testid={`${testId}-expected`} title={plannedOutput} className="min-w-0 truncate text-muted-foreground">{plannedOutput}</span>
          ) : (
            <span data-testid={`${testId}-no-outputs`} className="min-w-0 truncate text-muted-foreground">{t('graph.noOutputs')}</span>
          )}
        </p>
      ) : (
        <div className="mt-2">
          <h4 className={LABEL}>{t('graph.back.outputs')}</h4>
          <ul className="space-y-1">
            {outputs.map((output) => {
              const line = firstLine(output.summary ?? '');
              return (
                <li key={output.id} data-testid={`${testId}-output-${output.id}`} className="min-w-0 text-3xs">
                  <div className="flex min-w-0 items-baseline justify-between gap-2">
                    <span className="min-w-0 truncate font-medium">{`${output.name} · ${output.kind}`}</span>
                    {output.state != null && output.state.length > 0 ? (
                      <span className="shrink-0 text-4xs text-muted-foreground">{output.state}</span>
                    ) : null}
                  </div>
                  {line.length > 0 ? <p title={output.summary} className="truncate text-4xs text-muted-foreground">{line}</p> : null}
                </li>
              );
            })}
          </ul>
        </div>
      )}

      {lastTalk.length > 0 ? (
        <div className="mt-2">
          <div className="flex items-baseline justify-between gap-2">
            <h4 className={LABEL}>{t('graph.back.talk')}</h4>
            {onOpenTalk !== undefined ? (
              <button
                type="button"
                {...part('button', { variant: 'link', size: 'xs' })}
                data-testid={`${testId}-open-talk`}
                onClick={(event): void => { event.stopPropagation(); onOpenTalk(); }}
                className="nodrag cursor-pointer rounded-sm text-4xs font-medium text-primary underline-offset-2 hover:underline focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
              >
                {t('graph.back.openTalk')}
              </button>
            ) : null}
          </div>
          <ul className="space-y-0.5">
            {lastTalk.map((line) => (
              <li key={line.id} data-testid={`${testId}-talk-${line.id}`} title={line.text} className="flex min-w-0 items-center gap-1.5 text-3xs">
                {line.speaker !== undefined ? (
                  <AgentFace agentId={line.speaker.agentId} name={line.speaker.name} size={12} />
                ) : (
                  <Icon name="user" aria-hidden="true" className="size-3 shrink-0 text-muted-foreground" />
                )}
                <span className="shrink-0 font-medium">{line.speaker?.name ?? t('graph.back.you')}</span>
                <span className="min-w-0 truncate text-muted-foreground">{firstLine(line.text)}</span>
              </li>
            ))}
          </ul>
        </div>
      ) : null}
    </section>
  );
}

interface AgentFactsProps {
  readonly agent: StepBackAgent;
  readonly plan: boolean;
  readonly sessionId: SessionId;
  readonly testId: string;
}

/** One agent: its face and name, what runs it, and (once it ran) what it spent and its sub-agents. */
function AgentFacts(props: AgentFactsProps): ReactElement {
  const { agent, plan, sessionId, testId } = props;
  const { t } = useI18n();
  const [lanesOpen, setLanesOpen] = useState(false);
  const counts = useSubagentCounts(agent.invocationId ?? null, agent.subAgents);
  const runsIt = [agent.cli, agent.model, agent.effort].filter((word): word is string => word !== undefined && word.trim().length > 0);
  const spent: string[] = [];
  if (!plan && agent.notRun !== true) {
    const tokensIn = agent.tokensIn ?? 0, tokensOut = agent.tokensOut ?? 0;
    if (tokensIn + tokensOut > 0) {
      spent.push(t('ui.tokens.in', { count: formatTokensCompact(tokensIn) }), t('ui.tokens.out', { count: formatTokensCompact(tokensOut) }));
    }
    if ((agent.durationMs ?? 0) > 0) spent.push(formatDurationCompact(agent.durationMs ?? 0));
    if ((agent.tries ?? 0) >= 2) spent.push(t('graph.back.tries', { n: agent.tries ?? 0 }));
    if (agent.costUsd != null && agent.costUsd > 0) spent.push(formatUsd(agent.costUsd));
  }
  return (
    <li data-testid={testId} className="flex min-w-0 gap-2">
      <AgentFace agentId={agent.agentId} name={agent.name} size={16} className="mt-px" />
      <div className="min-w-0 flex-1 text-3xs">
        <div className="flex min-w-0 items-center justify-between gap-2">
          <span className="min-w-0 truncate font-medium">{agent.name}</span>
          <StatusIndicator shape={statusShape(agent.status)} />
        </div>
        {runsIt.length > 0 ? (
          <p data-testid={`${testId}-runs`} className="truncate font-mono text-4xs text-muted-foreground">{runsIt.join(' · ')}</p>
        ) : null}
        {spent.length > 0 ? (
          <p data-testid={`${testId}-spent`} className="truncate text-4xs tabular-nums text-muted-foreground">{spent.join(' · ')}</p>
        ) : null}
        {agent.failure != null ? (
          <FailureReasonLine failure={agent.failure} testId={`${testId}-reason`} className="text-4xs" />
        ) : agent.notRun === true && !plan ? (
          <p data-testid={`${testId}-reason`} title={t('failure.agent.notRun')} className="truncate text-4xs text-muted-foreground">{t('failure.agent.notRunLabel')}</p>
        ) : null}
        {counts !== null && agent.invocationId !== undefined ? (
          <div className="mt-1 min-w-0">
            <SubagentBadge
              counts={counts}
              size="xs"
              name={agent.name}
              testId={`${testId}-subagents`}
              expanded={lanesOpen}
              onToggle={(): void => { setLanesOpen((open) => !open); }}
            />
            {lanesOpen ? (
              <SubagentPanel
                sessionId={sessionId}
                invocationId={agent.invocationId}
                agentName={agent.name}
                running={agent.running === true}
                heading={false}
                testId={`${testId}-lanes`}
                className="mt-1"
              />
            ) : null}
          </div>
        ) : null}
      </div>
    </li>
  );
}
