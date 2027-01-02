import type { LiveToolCall, LiveWorkerState, TokenUsage } from '@prometheon/contracts';

/** What the inspector shows of a running invocation: plain values the host folds from its progress frames. */
export interface LiveActivityView {
  /** The state in words; `null`: not known, nothing is shown. */
  readonly stateLabel: string | null;
  /** The state itself, so the inspector can say in one sentence what the agent does now; absent: only the words above. */
  readonly state?: LiveWorkerState | null | undefined;
  /** Its sub-agents work while its own state is quiet: the words above ("Working with 2 helpers") say what it does now. */
  readonly withHelpers?: boolean | undefined;
  /** The elapsed time, counted on by the host's one shared ticker. */
  readonly elapsedLabel: string;
  /** Tokens counted so far; `null`: not reported, said in words and never shown as 0. */
  readonly tokens: TokenUsage | null;
  readonly lastAction: string | null;
  /** The answer so far and the reasoning so far: the host keeps only their tail, so the screen stays bounded. */
  readonly text: string;
  readonly reasoning: string;
  /** The calls seen so far, oldest first, one per `seq`. */
  readonly toolCalls: readonly LiveToolCall[];
  /** The count of calls the CLI reports; `null`: not reported, no count is shown. */
  readonly toolCallsTotal: number | null;
  /** The run was cut: the counts are what was collected until then. */
  readonly incomplete: boolean;
  /** The running agent's name and the code of its card, for the drawer's title while there is no record. */
  readonly agentName?: string | null | undefined;
  readonly cardCode?: string | null | undefined;
}
