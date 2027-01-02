import type { DefaultCli, DefaultCliResolution, HarnessId, HarnessOverview } from '@prometheon/contracts';
import { getModelsForProvider } from './agentFormRules';

/** One choice of a default-CLI select; the empty value means "leave it to the CLI" (or Automatic). */
export interface DefaultCliOption {
  readonly value: string;
  /** The CLI's, model's or effort's name; empty for a choice only `mark` names. */
  readonly label: string;
  /** What a screen says of the choice beside or instead of its name. */
  readonly mark?: DefaultCliOptionMark | undefined;
}

export type DefaultCliOptionMark = 'automatic' | 'not_installed' | 'cli_default' | 'no_longer_offered' | 'model_default';

/** What the Defaults section says under the Default CLI row, as codes and names. */
export interface DefaultCliStatusLine {
  readonly status: DefaultCliResolution['status'];
  /** The CLI new agents and templates start from; `null` when none is installed. */
  readonly effective: CliDescription | null;
  /** What is wrong with the chosen CLI, when the daemon falls back from it. */
  readonly problem: ChosenCliProblem | null;
  /** No CLI was chosen: the effective one is the first installed. */
  readonly firstInstalled: boolean;
  readonly tone: 'muted' | 'warning' | 'error';
  /** The chosen CLI may only be missing from the last check: offer to check again. */
  readonly checkAgain: boolean;
  /** One line per CLI that has an install hint; filled only when none is installed. */
  readonly installHints: readonly { readonly name: string; readonly hint: string }[];
  /** The CLI in use cannot use tools, which Builder chat needs. */
  readonly needsTools: boolean;
}

/** The name a descriptor gives its CLI, or the id of one this computer does not know. */
export function cliDisplayName(harnesses: readonly HarnessOverview[], id: HarnessId): string {
  const name = harnesses.find((h) => h.descriptor.harness_id === id)?.descriptor.display_name.trim() ?? '';
  return name.length > 0 ? name : id;
}

/** Automatic first, then every installed CLI; a saved choice that is not installed stays, marked. */
export function defaultCliOptions(harnesses: readonly HarnessOverview[], chosen: HarnessId | null): readonly DefaultCliOption[] {
  const installed = harnesses.filter((h) => h.detection.installed);
  const options: DefaultCliOption[] = [
    { value: '', label: '', mark: 'automatic' },
    ...installed.map((h) => ({ value: h.descriptor.harness_id, label: cliDisplayName(harnesses, h.descriptor.harness_id) })),
  ];
  if (chosen !== null && !installed.some((h) => h.descriptor.harness_id === chosen)) {
    options.push({ value: chosen, label: cliDisplayName(harnesses, chosen), mark: 'not_installed' });
  }
  return options;
}

/** The CLI's own default, then the models of its descriptor; a saved model it no longer offers stays, marked. */
export function defaultCliModelOptions(harnesses: readonly HarnessOverview[], cli: DefaultCli): readonly DefaultCliOption[] {
  const models = getModelsForProvider(harnesses, cli.harness_id);
  const options: DefaultCliOption[] = [{ value: '', label: '', mark: 'cli_default' }, ...models.map((m) => ({ value: m.id, label: m.label }))];
  const model = cli.model ?? null;
  if (model !== null && !models.some((m) => m.id === model)) options.push({ value: model, label: model, mark: 'no_longer_offered' });
  return options;
}

/** The effort levels of the chosen model, else of the CLI's default model; none when it has no effort setting. */
export function defaultCliEffortOptions(harnesses: readonly HarnessOverview[], cli: DefaultCli): readonly DefaultCliOption[] {
  const descriptor = harnesses.find((h) => h.descriptor.harness_id === cli.harness_id)?.descriptor;
  const modelId = cli.model ?? descriptor?.default_model ?? null;
  const efforts = descriptor?.models.find((m) => m.id === modelId)?.efforts ?? [];
  return efforts.length === 0 ? [] : [{ value: '', label: '', mark: 'model_default' }, ...efforts.map((e) => ({ value: e, label: e }))];
}

/** A CLI as a screen names it: its name, its model's label (`null`: its default model) and its effort. */
export interface CliDescription {
  readonly cli: string;
  readonly model: string | null;
  readonly effort: string | null;
}

function describeCli(harnesses: readonly HarnessOverview[], cli: DefaultCli): CliDescription {
  const model = cli.model != null ? getModelsForProvider(harnesses, cli.harness_id).find((m) => m.id === cli.model)?.label ?? cli.model : null;
  return { cli: cliDisplayName(harnesses, cli.harness_id), model, effort: cli.effort ?? null };
}

/** What is wrong with the chosen default CLI when the daemon falls back from it; `cli` / `model` are `null` when unknown. */
export type ChosenCliProblem =
  | { readonly kind: 'not_installed'; readonly cli: string | null }
  | { readonly kind: 'model_unavailable'; readonly cli: string | null; readonly model: string | null };

function chosenProblem(resolution: DefaultCliResolution, harnesses: readonly HarnessOverview[]): ChosenCliProblem | null {
  const chosen = resolution.chosen ?? null;
  const cli = chosen !== null ? cliDisplayName(harnesses, chosen.harness_id) : null;
  switch (resolution.status) {
    case 'not_installed': return { kind: 'not_installed', cli };
    case 'model_unavailable': return { kind: 'model_unavailable', cli, model: chosen?.model ?? null };
    case 'ready':
    case 'not_set':
    case 'none_installed': return null;
    default: return resolution.status satisfies never;
  }
}

/** Why a new agent's form starts from another CLI than the default (D-065), and which one. */
export interface NewAgentFallback {
  readonly problem: ChosenCliProblem;
  readonly effective: CliDescription;
}

/** `null` when the form starts from the default CLI itself. */
export function newAgentFallback(resolution: DefaultCliResolution | null, harnesses: readonly HarnessOverview[]): NewAgentFallback | null {
  if (resolution === null) return null;
  const problem = chosenProblem(resolution, harnesses);
  const effective = resolution.effective ?? null;
  return problem !== null && effective !== null ? { problem, effective: describeCli(harnesses, effective) } : null;
}

/** The line under the Default CLI row, from the daemon's resolution, as codes and names; a screen puts it in words. */
export function defaultCliStatusLine(resolution: DefaultCliResolution, harnesses: readonly HarnessOverview[]): DefaultCliStatusLine {
  const effective = resolution.effective ?? null;
  const fit = resolution.status === 'ready' || resolution.status === 'not_set';
  const base = {
    status: resolution.status, checkAgain: false, installHints: [], needsTools: fit && !resolution.can_run_builder && effective !== null,
    effective: effective === null ? null : describeCli(harnesses, effective),
    problem: chosenProblem(resolution, harnesses), firstInstalled: resolution.status === 'not_set',
  };
  switch (resolution.status) {
    case 'ready':
    case 'not_set':
      return { ...base, tone: effective === null ? 'error' : 'muted' };
    case 'not_installed':
      return { ...base, tone: 'warning', checkAgain: true };
    case 'model_unavailable':
      return { ...base, tone: 'warning' };
    case 'none_installed':
      return {
        ...base,
        tone: 'error',
        checkAgain: true,
        needsTools: false,
        installHints: harnesses.flatMap((h) => {
          const hint = h.descriptor.install_hint?.trim() ?? '';
          return hint.length > 0 ? [{ name: cliDisplayName(harnesses, h.descriptor.harness_id), hint }] : [];
        }),
      };
    default:
      return resolution.status satisfies never;
  }
}

/** Why Builder chat cannot run on the default CLI, as a code and the names it needs; a screen puts it in words. */
export type BuilderBlockedParts =
  | { readonly kind: 'not_installed'; readonly cli: string | null }
  | { readonly kind: 'model_unavailable'; readonly cli: string | null; readonly model: string | null }
  | { readonly kind: 'no_tools'; readonly cli: string | null }
  | { readonly kind: 'none_installed' };

export function builderBlockedParts(resolution: DefaultCliResolution, harnesses: readonly HarnessOverview[]): BuilderBlockedParts {
  const named = resolution.chosen ?? resolution.effective ?? null;
  const cli = named !== null ? cliDisplayName(harnesses, named.harness_id) : null;
  switch (resolution.status) {
    case 'not_installed': return { kind: 'not_installed', cli };
    case 'model_unavailable': return { kind: 'model_unavailable', cli, model: resolution.chosen?.model ?? null };
    case 'none_installed': return { kind: 'none_installed' };
    case 'ready':
    case 'not_set': return { kind: 'no_tools', cli };
    default: return resolution.status satisfies never;
  }
}
