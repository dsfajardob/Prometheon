import type { HarnessCommandSpec, HarnessDescriptor, MultiAgentWay } from '@prometheon/contracts';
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

/**
 * What the daemon adds to a task when Multi-agent is on, from the CLI's class
 * (`descriptor.multi_agent`). Absent or blank: the page says only what the CLI's docs say.
 */
export function readMultiAgentWay(descriptor: HarnessDescriptor): MultiAgentWay | null {
  const way = descriptor.multi_agent;
  if (way === undefined || way === null || way.prompt_line.trim().length === 0) return null;
  return way;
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
