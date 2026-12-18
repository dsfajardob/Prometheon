import type { DefaultCli, DefaultCliResolution, HarnessId, HarnessOverview } from '@prometheon/contracts';
import { getModelsForProvider } from './agentFormRules';

/** One choice of a default-CLI select; the empty value means "leave it to the CLI" (or Automatic). */
export interface DefaultCliOption {
  readonly value: string;
  readonly label: string;
}

/** What the Defaults section says under the Default CLI row. */
export interface DefaultCliStatusLine {
  readonly text: string;
  readonly tone: 'muted' | 'warning' | 'error';
  /** The chosen CLI may only be missing from the last check: offer to check again. */
  readonly checkAgain: boolean;
  /** One line per CLI that has an install hint; filled only when none is installed. */
  readonly installHints: readonly { readonly name: string; readonly hint: string }[];
  /** The CLI in use cannot use tools, which Builder chat needs. */
  readonly needsTools: boolean;
}

const USERS = 'Builder chat, new agents and templates';

/** The name a descriptor gives its CLI, or the id of one this computer does not know. */
export function cliDisplayName(harnesses: readonly HarnessOverview[], id: HarnessId): string {
  const name = harnesses.find((h) => h.descriptor.harness_id === id)?.descriptor.display_name.trim() ?? '';
  return name.length > 0 ? name : id;
}

/** Automatic first, then every installed CLI; a saved choice that is not installed stays, marked. */
export function defaultCliOptions(harnesses: readonly HarnessOverview[], chosen: HarnessId | null): readonly DefaultCliOption[] {
  const installed = harnesses.filter((h) => h.detection.installed);
  const options: DefaultCliOption[] = [
    { value: '', label: 'Automatic (first installed)' },
    ...installed.map((h) => ({ value: h.descriptor.harness_id, label: cliDisplayName(harnesses, h.descriptor.harness_id) })),
  ];
  if (chosen !== null && !installed.some((h) => h.descriptor.harness_id === chosen)) {
    options.push({ value: chosen, label: `${cliDisplayName(harnesses, chosen)} (not installed)` });
  }
  return options;
}

/** The CLI's own default, then the models of its descriptor; a saved model it no longer offers stays, marked. */
export function defaultCliModelOptions(harnesses: readonly HarnessOverview[], cli: DefaultCli): readonly DefaultCliOption[] {
  const models = getModelsForProvider(harnesses, cli.harness_id);
  const options: DefaultCliOption[] = [{ value: '', label: 'CLI default' }, ...models.map((m) => ({ value: m.id, label: m.label }))];
  const model = cli.model ?? null;
  if (model !== null && !models.some((m) => m.id === model)) options.push({ value: model, label: `${model} (no longer offered)` });
  return options;
}

/** The effort levels of the chosen model, else of the CLI's default model; none when it has no effort setting. */
export function defaultCliEffortOptions(harnesses: readonly HarnessOverview[], cli: DefaultCli): readonly DefaultCliOption[] {
  const descriptor = harnesses.find((h) => h.descriptor.harness_id === cli.harness_id)?.descriptor;
  const modelId = cli.model ?? descriptor?.default_model ?? null;
  const efforts = descriptor?.models.find((m) => m.id === modelId)?.efforts ?? [];
  return efforts.length === 0 ? [] : [{ value: '', label: 'Model default' }, ...efforts.map((e) => ({ value: e, label: e }))];
}

function describeCli(harnesses: readonly HarnessOverview[], cli: DefaultCli): string {
  const label = cli.model != null ? getModelsForProvider(harnesses, cli.harness_id).find((m) => m.id === cli.model)?.label ?? cli.model : null;
  return [cliDisplayName(harnesses, cli.harness_id), label ?? 'its default model', cli.effort ?? null]
    .filter((part): part is string => part !== null)
    .join(' · ');
}

/** The line under the Default CLI row, from the daemon's resolution. */
export function defaultCliStatusLine(resolution: DefaultCliResolution, harnesses: readonly HarnessOverview[]): DefaultCliStatusLine {
  const effective = resolution.effective ?? null;
  const chosen = resolution.chosen ?? null;
  const meanwhile = effective !== null ? `${USERS} use ${describeCli(harnesses, effective)} meanwhile.` : `${USERS} cannot run until a CLI is installed.`;
  const base = { checkAgain: false, installHints: [], needsTools: !resolution.can_run_builder && effective !== null };
  switch (resolution.status) {
    case 'ready':
    case 'not_set':
      return effective === null
        ? { ...base, tone: 'error', text: `${USERS} cannot run until a CLI is installed.` }
        : { ...base, tone: 'muted', text: `${USERS} use ${describeCli(harnesses, effective)}${resolution.status === 'not_set' ? ', the first installed CLI' : ''}.` };
    case 'not_installed':
      return { ...base, tone: 'warning', checkAgain: true, text: `${chosen !== null ? cliDisplayName(harnesses, chosen.harness_id) : 'The chosen CLI'} is not installed. ${meanwhile}` };
    case 'model_unavailable':
      return { ...base, tone: 'warning', text: `${chosen !== null ? cliDisplayName(harnesses, chosen.harness_id) : 'The chosen CLI'} no longer offers ${chosen?.model ?? 'the chosen model'}. ${meanwhile}` };
    case 'none_installed':
      return {
        ...base,
        tone: 'error',
        checkAgain: true,
        needsTools: false,
        text: `No CLI is installed, so ${USERS} cannot run. Install one, then check again.`,
        installHints: harnesses.flatMap((h) => {
          const hint = h.descriptor.install_hint?.trim() ?? '';
          return hint.length > 0 ? [{ name: cliDisplayName(harnesses, h.descriptor.harness_id), hint }] : [];
        }),
      };
    default:
      return resolution.status satisfies never;
  }
}
