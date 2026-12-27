import { translate } from '@prometheon/ui';
import type { Locale } from '@prometheon/ui';

/**
 * A case or variant label as shown. An empty label is saved as the English default ("Case 3",
 * "Variant 2"), so the record stays English; only that default is said in the reader's language.
 */
export function labLabelShown(label: string, locale: Locale): string {
  const found = /^(Case|Variant) (\d+)$/u.exec(label);
  if (found === null) return label;
  return translate(locale, found[1] === 'Case' ? 'promptLab.caseN' : 'promptLab.variantN', { n: found[2] ?? '' });
}
