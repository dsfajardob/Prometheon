import type { CodeLanguage, CodeProgramDef, CodeRunner } from '@prometheon/contracts';
import { getLocale, translate } from './i18n';
import type { Locale } from './i18n';

/** Every way a program can be started, in the order a person picks from. */
export const CODE_RUNNERS: readonly CodeRunner[] = ['Python', 'Uv', 'Node', 'Shell', 'Direct'];

/**
 * How a Code node's program is started (`effective_runner`): its runner, or without one as before
 * by its language: Python through `uv`, Shell through the host's shell.
 */
export function effectiveCodeRunner(runner: CodeRunner | null | undefined, language: CodeLanguage): CodeRunner {
  if (runner != null) return runner;
  return language === 'Shell' ? 'Shell' : 'Uv';
}

/** The short name of a runner, as the card's badge says it (`Python`, `uv`, `Node`, `Shell`, `Runs itself`). */
export function codeRunnerLabel(runner: CodeRunner, locale: Locale = getLocale()): string {
  switch (runner) {
    case 'Python': return translate(locale, 'codeRunner.Python');
    case 'Uv': return translate(locale, 'codeRunner.Uv');
    case 'Node': return translate(locale, 'codeRunner.Node');
    case 'Shell': return translate(locale, 'codeRunner.Shell');
    case 'Direct': return translate(locale, 'codeRunner.Direct');
    default: return runner satisfies never;
  }
}

/** The project file a Code node runs, or `null` when it runs its own text. */
export function codeProgramFile(program: CodeProgramDef | null | undefined): string | null {
  const file = program?.file ?? null;
  return file !== null && file.trim().length > 0 ? file : null;
}
