import type { LoopEndConditionSummary } from '@prometheon/contracts';
import { getLocale, translate } from '@prometheon/ui';

/** `describeLoopEndCondition`'s sentence in the language in force, built from its fields. */
export function loopEndConditionText(summary: LoopEndConditionSummary): string {
  const locale = getLocale();
  const parts: string[] = [];
  if (summary.exitWhen !== null) {
    parts.push(summary.isCheckerApproval
      ? translate(locale, 'nodes.loopEnd.checker')
      : translate(locale, 'nodes.loopEnd.holds', { condition: summary.exitWhen }));
  }
  if (summary.dataConditionCount > 0) {
    const key = summary.dataConditionCount === 1 ? 'nodes.loopEnd.data.one' : 'nodes.loopEnd.data.other';
    parts.push(translate(locale, key, { count: summary.dataConditionCount }));
  }
  return parts.length > 0 ? parts.join(', ') : translate(locale, 'nodes.loopEnd.none');
}
