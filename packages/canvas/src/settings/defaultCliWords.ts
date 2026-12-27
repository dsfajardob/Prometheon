import type { ChosenCliProblem, CliDescription, DefaultCliOption, DefaultCliStatusLine, NewAgentFallback } from '@prometheon/domain';
import { translate } from '@prometheon/ui';
import type { Locale } from '@prometheon/ui';

/** "Alpha CLI · its default model · high", in `locale`. */
export function cliDescriptionIn(cli: CliDescription, locale: Locale): string {
  return [cli.cli, cli.model ?? translate(locale, 'defaultCli.itsDefaultModel'), cli.effort]
    .filter((part): part is string => part !== null)
    .join(' · ');
}

function problemIn(problem: ChosenCliProblem, locale: Locale): string {
  const cli = problem.cli ?? translate(locale, 'defaultCli.theChosenCli');
  return problem.kind === 'not_installed'
    ? translate(locale, 'defaultCli.notInstalled', { cli })
    : translate(locale, 'defaultCli.modelGone', { cli, model: problem.model ?? translate(locale, 'builder.blocked.theChosenModel') });
}

/** The line under the Default CLI row, in `locale`. */
export function defaultCliStatusText(line: DefaultCliStatusLine, locale: Locale): string {
  const effective = line.effective;
  const cannotRun = translate(locale, 'defaultCli.cannotRunUntilInstalled');
  const meanwhile = (key: 'defaultCli.meanwhileInstalled' | 'defaultCli.meanwhileModel'): string =>
    (effective === null ? cannotRun : translate(locale, key, { cli: cliDescriptionIn(effective, locale) }));
  const problem = line.problem === null ? '' : `${problemIn(line.problem, locale)} `;
  switch (line.status) {
    case 'ready':
    case 'not_set':
      if (effective === null) return cannotRun;
      return translate(locale, line.firstInstalled ? 'defaultCli.useFirstInstalled' : 'defaultCli.use', { cli: cliDescriptionIn(effective, locale) });
    case 'not_installed':
      return `${problem}${meanwhile('defaultCli.meanwhileInstalled')}`;
    case 'model_unavailable':
      return `${problem}${meanwhile('defaultCli.meanwhileModel')}`;
    case 'none_installed':
      return translate(locale, 'builder.blocked.noneInstalled');
    default:
      return line.status satisfies never;
  }
}

/** The note under a new agent's CLI select when the form falls back from the default CLI (D-065). */
export function newAgentFallbackNoteIn(fallback: NewAgentFallback | null, locale: Locale): string | null {
  if (fallback === null) return null;
  return `${problemIn(fallback.problem, locale)} ${translate(locale, 'defaultCli.agentStartsFrom', { cli: cliDescriptionIn(fallback.effective, locale) })}`;
}

/** A default-CLI select's choice with its mark said in `locale`. */
export function defaultCliOptionsIn(options: readonly DefaultCliOption[], locale: Locale): readonly { readonly value: string; readonly label: string }[] {
  return options.map((o) => {
    switch (o.mark) {
      case undefined: return { value: o.value, label: o.label };
      case 'automatic': return { value: o.value, label: translate(locale, 'defaultCli.option.automatic') };
      case 'cli_default': return { value: o.value, label: translate(locale, 'defaultCli.option.cliDefault') };
      case 'model_default': return { value: o.value, label: translate(locale, 'defaultCli.option.modelDefault') };
      case 'not_installed': return { value: o.value, label: translate(locale, 'defaultCli.option.notInstalled', { name: o.label }) };
      case 'no_longer_offered': return { value: o.value, label: translate(locale, 'settings.orch.gone', { label: o.label }) };
      default: return o.mark satisfies never;
    }
  });
}
