import { useEffect, useState } from 'react';
import type { ReactElement } from 'react';
import { useNavigationStore } from '@prometheon/domain';
import { Input, PageContainer, PageHeader, getLocale, glossaryTerms, part, useI18n } from '@prometheon/ui';
import type { GlossaryTerm, Locale } from '@prometheon/ui';

/** The terms in `locale` whose label or explanation holds the query, in that language's alphabetical order. */
export function filterGlossaryTerms(query: string, locale: Locale = getLocale()): readonly GlossaryTerm[] {
  const terms = Object.values(glossaryTerms(locale)).sort((a, b) => a.label.localeCompare(b.label, locale));
  const q = query.trim().toLocaleLowerCase(locale);
  if (q.length === 0) return terms;
  return terms.filter((term) => term.label.toLocaleLowerCase(locale).includes(q) || term.explanation.toLocaleLowerCase(locale).includes(q));
}

export const glossaryTermAnchorId = (termId: string): string => `glossary-term-${termId}`;

/**
 * The words the app uses, explained: one plain list with a search. A term opened from a hint
 * or the palette is scrolled to and takes the focus.
 */
export function GlossaryPage(): ReactElement {
  const termId = useNavigationStore((state) => state.glossaryTermId);
  const { locale, t } = useI18n();
  const [query, setQuery] = useState('');
  const [seenTermId, setSeenTermId] = useState<string | null>(null);
  if (termId !== seenTermId) {
    // A term asked for is always listed: the search starts over.
    setSeenTermId(termId);
    if (termId !== null) setQuery('');
  }
  useEffect(() => {
    if (termId !== null) document.getElementById(glossaryTermAnchorId(termId))?.focus();
  }, [termId]);
  const shown = filterGlossaryTerms(query, locale);
  return (
    <div data-testid="page-glossary" className="flex h-full min-h-0 flex-1 flex-col overflow-y-auto bg-canvas text-foreground">
      <PageContainer width="default">
        <PageHeader title={t('shell.page.glossary')} description={t('glossaryPage.description')} />
        <Input
          type="search"
          value={query}
          placeholder={t('glossaryPage.searchPlaceholder')}
          ariaLabel={t('glossaryPage.searchLabel')}
          testId="glossary-search"
          onChange={(event): void => { setQuery(event.currentTarget.value); }}
          className="max-w-sm"
        />
        {shown.length === 0 ? (
          <p data-testid="glossary-empty" className="text-sm text-muted-foreground">{t('glossaryPage.empty', { query: query.trim() })}</p>
        ) : (
          <dl data-testid="glossary-list" className="flex max-w-2xl flex-col gap-1">
            {shown.map((term) => (
              <div
                {...part('row', { state: { current: term.id === termId } })}
                key={term.id}
                id={glossaryTermAnchorId(term.id)}
                tabIndex={-1}
                data-testid={glossaryTermAnchorId(term.id)}
                {...(term.id === termId ? { 'data-current': 'true' } : {})}
                className={`scroll-mt-8 rounded-md px-3 py-2 outline-none ${term.id === termId ? 'bg-muted' : ''}`}
              >
                <dt className="text-sm font-medium text-foreground">{term.label}</dt>
                <dd className="mt-0.5 text-sm leading-relaxed text-muted-foreground">{term.explanation}</dd>
              </div>
            ))}
          </dl>
        )}
      </PageContainer>
    </div>
  );
}
