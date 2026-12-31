import type { HarnessCommandSpec, HarnessOverview } from '@prometheon/contracts';
import type { MessageKey } from '@prometheon/ui';

/** `pi auth check` (the `auth` output parser) answers only for a named provider or model. */
export function namesAuthTarget(args: readonly string[]): boolean {
  return args.some((arg) => ['--provider', '--model'].some((flag) => arg === flag || arg.startsWith(`${flag}=`)));
}

/**
 * The command answers on its CLI's page: its definition gives arguments that run without a
 * terminal, and the daemon will not refuse them. An auth check that names no provider or model is
 * refused (`needs_arguments`), so it is listed with the commands that live inside the CLI.
 */
export function answersHere(spec: HarnessCommandSpec): boolean {
  if (spec.args === undefined || spec.args === null) return false;
  return spec.output_parser !== 'auth' || namesAuthTarget(spec.args);
}

export interface MultiAgentWayView {
  readonly promptLine: string;
  readonly quotaHeavy: boolean;
}

/**
 * What the daemon adds to a task when Multi-agent is on (`multi_agent` on the harness overview).
 * The field is optional and newer than this page, so it is read only when present and well formed.
 */
export function readMultiAgentWay(overview: HarnessOverview): MultiAgentWayView | null {
  const raw: unknown = Reflect.get(overview, 'multi_agent');
  if (typeof raw !== 'object' || raw === null) return null;
  const line: unknown = Reflect.get(raw, 'prompt_line');
  if (typeof line !== 'string' || line.trim().length === 0) return null;
  return { promptLine: line.trim(), quotaHeavy: Reflect.get(raw, 'quota_heavy') === true };
}

/** How each CLI runs several agents at once and what a session can read of them, from its own docs and recordings. */
const SEVERAL_AGENTS: Readonly<Record<string, MessageKey>> = {
  ClaudeCode: 'harnessScreen.severalAgents.claudeCode',
  Codex: 'harnessScreen.severalAgents.codex',
  Antigravity: 'harnessScreen.severalAgents.antigravity',
  Pi: 'harnessScreen.severalAgents.pi',
  OpenCode: 'harnessScreen.severalAgents.openCode',
};

export interface InTerminalNote {
  /** A command line to copy, as the CLI's own docs write it. */
  readonly example: string;
  readonly key: MessageKey;
}

/**
 * Commands a CLI answers in a terminal without an agent turn, to copy. None gets a Run button: a
 * command row has no lowest version, and on an older CLI the same line is a prompt.
 */
const IN_A_TERMINAL: Readonly<Record<string, InTerminalNote>> = {
  Antigravity: { example: 'agy -p "/quota"', key: 'harnessScreen.inTerminal.antigravity' },
};

export function severalAgentsKey(harnessId: string): MessageKey | null {
  return SEVERAL_AGENTS[harnessId] ?? null;
}

export function inTerminalNote(harnessId: string): InTerminalNote | null {
  return IN_A_TERMINAL[harnessId] ?? null;
}
