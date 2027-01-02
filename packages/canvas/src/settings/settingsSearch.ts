import type { SettingsSectionPlugin } from '@prometheon/contracts';

/** One search result: a whole section (`entryId` null) or one row inside it. */
export interface SettingsSearchHit {
  readonly sectionId: string;
  readonly sectionLabel: string;
  readonly entryId: string | null;
  readonly label: string;
}

/** Every word of the query, case ignored, must appear in the section label or in the row's label and keywords. */
export function searchSettings(
  sections: readonly SettingsSectionPlugin[],
  query: string,
): readonly SettingsSearchHit[] {
  const words = query.toLowerCase().split(/\s+/).filter((word) => word.length > 0);
  if (words.length === 0) return [];
  const matches = (text: string): boolean => {
    const haystack = text.toLowerCase();
    return words.every((word) => haystack.includes(word));
  };
  return sections.flatMap((section): SettingsSearchHit[] => {
    const own: SettingsSearchHit[] = matches(section.label)
      ? [{ sectionId: section.id, sectionLabel: section.label, entryId: null, label: section.label }]
      : [];
    const rows = (section.searchEntries?.() ?? [])
      .filter((entry) => matches([entry.label, ...entry.keywords].join(' ')))
      .map((entry): SettingsSearchHit => ({ sectionId: section.id, sectionLabel: section.label, entryId: entry.id, label: entry.label }));
    return [...own, ...rows];
  });
}
