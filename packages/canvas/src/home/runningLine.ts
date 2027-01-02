import type { LiveWorkerState, WatchActiveInvocation } from '@prometheon/contracts';
import type { SessionAtWork } from '@prometheon/domain';
import type { UseI18nResult } from '@prometheon/ui';
import { formatLastAction, formatLiveStateLabel } from '../session/sessionFormatters';

type Translate = UseI18nResult['t'];

/** `live`: what an agent does now; `alert`: an agent is stuck; `kept`: the last line seen, not live. */
export type RunningLineTone = 'live' | 'alert' | 'kept';

/** The one line under a running session on Home: which agent does what now. */
export interface RunningLine {
  readonly text: string;
  /** The hover text: every agent at work on its own line, with its card. */
  readonly title: string;
  readonly tone: RunningLineTone;
}

/** The text classes of each tone; the box around it keeps one height whatever it says. */
export const RUNNING_LINE_TONE_CLASS: Readonly<Record<RunningLineTone, string>> = {
  live: 'text-muted-foreground',
  alert: 'text-status-error',
  kept: 'text-muted-foreground/70',
};

/** How long an agent that has not said what it does yet reads "Starting"; "Working" after. */
export const STARTING_WORD_MS = 10_000;

/**
 * The word for what an agent at work does now, the same on Home's line and on the Watch wall:
 * the word of its state; before its first state, "Starting" for {@link STARTING_WORD_MS}, then
 * "Working" (a CLI that never says its state does not read "Starting" for its whole run).
 */
export function agentStateWord(agent: WatchActiveInvocation, now: number, t: Translate): string {
  if (agent.state != null) return formatLiveStateLabel(agent.state);
  const elapsed = Math.max(agent.elapsed_ms, now - agent.running.started_at_utc_ms);
  return t(elapsed < STARTING_WORD_MS ? 'live.state.starting' : 'watch.working');
}

/** What one agent does: its state word, then its last action ("Writing · Bash ls src"). */
export function agentActivity(agent: WatchActiveInvocation, t: Translate, now: number = Date.now()): string {
  const { state } = agent;
  if (state == null) return agentStateWord(agent, now, t);
  const action = agent.last_action == null ? '' : formatLastAction(agent.last_action);
  // While a tool runs its action names it: "Edit src/hero.css" says it once.
  if (state.kind === 'tool_call' && (action === state.tool_name || action.startsWith(`${state.tool_name} `))) return action;
  const word = agentStateWord(agent, now, t);
  return action.length === 0 ? word : `${word} · ${action}`;
}

/** Which agent a line names among several: one that is stuck, else one that waits, else the longest at work. */
function rank(state: LiveWorkerState | null | undefined): number {
  switch (state?.kind) {
    case 'stuck': return 0;
    case 'waiting_answer': case 'waiting_plan': return 1;
    case 'starting': case 'thinking': case 'writing': case 'tool_call': case 'checking_output': case undefined: return 2;
    default: return state satisfies never;
  }
}

function leadOf(agents: readonly WatchActiveInvocation[]): WatchActiveInvocation | undefined {
  let lead: WatchActiveInvocation | undefined;
  for (const agent of agents) if (lead === undefined || rank(agent.state) < rank(lead.state)) lead = agent;
  return lead;
}

function agentTitle(agent: WatchActiveInvocation, t: Translate, now: number): string {
  const activity = agentActivity(agent, t, now);
  if (agent.active_card_code == null) return t('home.running.line.agent', { agent: agent.agent_name, activity });
  const card = agent.active_card_title == null ? agent.active_card_code : `${agent.active_card_code} ${agent.active_card_title}`;
  return t('home.running.line.agentOnCard', { agent: agent.agent_name, card, activity });
}

/**
 * The line of one running session: "Coder · Writing · Edit src/hero.css", "3 agents · Coder:
 * Thinking". Read nothing yet: the agents its turns name, else "Between steps". The last line
 * seen stays, dimmed, while no agent is known to be at work (between two agents, or offline).
 */
export function runningLine(
  atWork: SessionAtWork | null,
  workingAgentNames: readonly string[],
  t: Translate,
  now: number = Date.now(),
): RunningLine {
  const lead = atWork === null ? undefined : leadOf(atWork.agents);
  if (atWork === null || lead === undefined) {
    const text = workingAgentNames.length > 0 ? workingAgentNames.join(', ') : t('home.running.line.between');
    return { text, title: text, tone: 'live' };
  }
  const activity = agentActivity(lead, t, now);
  const text = atWork.agents.length === 1
    ? t('home.running.line.one', { agent: lead.agent_name, activity })
    : t('home.running.line.many', { n: atWork.agents.length, agent: lead.agent_name, activity });
  const lines = atWork.agents.map((agent) => agentTitle(agent, t, now));
  if (atWork.kept) return { text, title: [t('home.running.line.lastSeen'), ...lines].join('\n'), tone: 'kept' };
  return { text, title: lines.join('\n'), tone: lead.state?.kind === 'stuck' ? 'alert' : 'live' };
}
