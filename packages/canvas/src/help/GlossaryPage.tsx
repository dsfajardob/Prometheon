import { useEffect, useState } from 'react';
import type { ReactElement } from 'react';
import { useNavigationStore } from '@prometheon/domain';
import { GLOSSARY_TERMS, Input, PageContainer, PageHeader } from '@prometheon/ui';
import type { GlossaryTerm } from '@prometheon/ui';

const TERMS: readonly GlossaryTerm[] = Object.values(GLOSSARY_TERMS).sort((a, b) => a.label.localeCompare(b.label));

/** The terms whose label or explanation holds the query, in alphabetical order. */
export function filterGlossaryTerms(query: string): readonly GlossaryTerm[] {
  const q = query.trim().toLowerCase();
  if (q.length === 0) return TERMS;
  return TERMS.filter((term) => term.label.toLowerCase().includes(q) || term.explanation.toLowerCase().includes(q));
}

export const glossaryTermAnchorId = (termId: string): string => `glossary-term-${termId}`;

/**
 * The words the app uses, explained: one plain list with a search. A term opened from a hint
 * or the palette is scrolled to and takes the focus.
 */
export function GlossaryPage(): ReactElement {
  const termId = useNavigationStore((state) => state.glossaryTermId);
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
  const shown = filterGlossaryTerms(query);
  return (
    <div data-testid="page-glossary" className="flex h-full min-h-0 flex-1 flex-col overflow-y-auto bg-canvas text-foreground">
      <PageContainer width="default">
        <PageHeader title="Glossary" description="The words the app uses, each explained in a sentence or two." />
        <Input
          type="search"
          value={query}
          placeholder="Search terms"
          ariaLabel="Search the glossary"
          testId="glossary-search"
          onChange={(event): void => { setQuery(event.currentTarget.value); }}
          className="max-w-sm"
        />
        {shown.length === 0 ? (
          <p data-testid="glossary-empty" className="text-sm text-muted-foreground">No term matches “{query.trim()}”.</p>
        ) : (
          <dl data-testid="glossary-list" className="flex max-w-2xl flex-col gap-1">
            {shown.map((term) => (
              <div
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
