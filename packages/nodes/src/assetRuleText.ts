import { assetFolderProblem, outputPathProblem } from '@prometheon/contracts';
import type { AssetWay, OutputPathProblem } from '@prometheon/contracts';
import { getLocale, translate } from '@prometheon/ui';

/** `assetFolderProblem` in the language in force. */
export function assetFolderProblemText(raw: string): string | null {
  return assetFolderProblem(raw) === null ? null : translate(getLocale(), 'assetRules.folder');
}

/** An `outputPathProblem` in the language in force, from its code. */
export function outputPathProblemText(problem: OutputPathProblem): string {
  const locale = getLocale();
  switch (problem.code) {
    case 'output_path_braces':
      return translate(locale, 'assetRules.braces');
    case 'unknown_output_path_name':
      return translate(locale, 'assetRules.unknownName', { bad: /\{([^}]*)\}\./u.exec(problem.message)?.[1] ?? '' });
    case 'output_path_needs_fixed_start':
      return translate(locale, 'assetRules.fixedStart');
    default:
      return problem.code satisfies never;
  }
}

/** What the path check says about an output path, or null when it can be used. */
export function outputPathSentence(value: string): string | null {
  const problem = outputPathProblem(value);
  return assetFolderProblemText(value) ?? (problem === null ? null : outputPathProblemText(problem));
}

/** Why an asset way cannot be chosen (`assetWayBlockers`), in the language in force. */
export function assetWayBlockerText(way: AssetWay, reason: string): string {
  if (way === 'picture') return translate(getLocale(), 'assetRules.noPicture');
  if (way === 'tool') return translate(getLocale(), 'assetRules.noTool');
  return reason;
}
