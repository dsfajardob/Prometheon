import { useCallback, useEffect, useRef, useState } from 'react';
import type { ReactElement } from 'react';
import type { Project, ProjectId, SearchEntityKind, SearchHit, SearchIndexStatus, SearchQuery } from '@prometheon/contracts';
import type { SearchApiClient } from '@prometheon/domain';
import {
  Alert, AlertDescription, Button, Input, NativeSelect, PageContainer, PageHeader, SectionHeading, VirtualList, formatNumber, formatRelative, part, translate, useI18n,
} from '@prometheon/ui';
import type { MessageKey } from '@prometheon/ui';
import { useMinuteNow } from '../home/NeedsYouSection';
import { SearchSnippet } from './GlobalCommandPalette';

const KINDS: readonly SearchEntityKind[] = ['project', 'session', 'turn', 'card', 'document', 'chat', 'summary', 'flow', 'agent'];
const DAY_MS = 86_400_000;
const RANGES: readonly { readonly value: string; readonly label: MessageKey; readonly days: number | null }[] = [
  { value: 'any', label: 'search.range.any', days: null }, { value: 'day', label: 'search.range.day', days: 1 },
  { value: 'week', label: 'search.range.week', days: 7 }, { value: 'month', label: 'search.range.month', days: 30 },
  { value: 'year', label: 'search.range.year', days: 365 },
];
const SEARCH_DELAY_MS = 200;
const ROW_PX = 64;

export interface SearchPageProps {
  readonly client: Pick<SearchApiClient, 'search' | 'rebuild'>;
  readonly projects: readonly Project[];
  readonly onOpenHit: (hit: SearchHit) => void;
}

interface Results {
  readonly key: string;
  readonly hits: readonly SearchHit[];
  readonly next: string | null;
  readonly index: SearchIndexStatus;
}

/** Search across every project: filters, ranked hits with their words marked, 50 at a time. */
export function SearchPage(props: SearchPageProps): ReactElement {
  const { client, projects, onOpenHit } = props;
  const now = useMinuteNow();
  const { locale, t } = useI18n();
  const kindOptions = [{ value: '', label: t('search.everything') }, ...KINDS.map((value) => ({ value, label: t(`palette.kind.${value}`) }))];
  const [q, setQ] = useState('');
  const [projectId, setProjectId] = useState('');
  const [kind, setKind] = useState<SearchEntityKind | ''>('');
  const [range, setRange] = useState('any');
  const [results, setResults] = useState<Results | null>(null);
  const [busy, setBusy] = useState<'more' | 'rebuild' | null>(null);
  const [error, setError] = useState<string | null>(null);
  const asked = useRef(0);

  const query = useCallback((cursor: string | null): SearchQuery => {
    const days = RANGES.find((r) => r.value === range)?.days ?? null;
    return {
      q: q.trim(),
      ...(projectId === '' ? {} : { project_id: projectId satisfies ProjectId }),
      ...(kind === '' ? {} : { kind }),
      ...(days === null ? {} : { from_utc_ms: Date.now() - days * DAY_MS }),
      ...(cursor === null ? {} : { cursor }),
    };
  }, [q, projectId, kind, range]);
  const key = `${q.trim()}|${projectId}|${kind}|${range}`;

  const run = useCallback(async (cursor: string | null): Promise<void> => {
    asked.current += 1;
    const mine = asked.current;
    try {
      const answer = await client.search(query(cursor));
      if (mine !== asked.current) return;
      setError(null);
      setResults((was) => ({
        key,
        hits: cursor === null || was === null ? answer.hits : [...was.hits, ...answer.hits],
        next: answer.next_cursor ?? null,
        index: answer.index,
      }));
    } catch (err) {
      if (mine === asked.current) setError(err instanceof Error ? err.message : translate(locale, 'search.failed'));
    }
  }, [client, query, key, locale]);

  useEffect(() => {
    if (q.trim().length === 0) return undefined;
    const timer = setTimeout(() => { void run(null); }, SEARCH_DELAY_MS);
    return (): void => { clearTimeout(timer); };
  }, [q, run]);

  const shown = results !== null && results.key === key && q.trim().length > 0 ? results : null;
  const rebuild = async (): Promise<void> => {
    setBusy('rebuild');
    try { await client.rebuild(); await run(null); } finally { setBusy(null); }
  };

  return (
    <PageContainer testId="page-search">
      <PageHeader title={t('shell.page.search')} description={t('search.description')} />
      <div className="flex flex-wrap items-end gap-3">
        <Input
          type="search" value={q} autoFocus ariaLabel={t('search.inputLabel')} placeholder={t('search.placeholder')} testId="search-page-input"
          className="min-w-64 flex-1" onChange={(event): void => { setQ(event.currentTarget.value); }}
        />
        <NativeSelect
          id="search-project" label={t('search.project')} value={projectId} onChange={setProjectId} testId="search-filter-project"
          options={[{ value: '', label: t('search.allProjects') }, ...projects.map((p) => ({ value: p.id, label: p.name }))]}
        />
        <NativeSelect
          id="search-kind" label={t('search.kind')} value={kind} testId="search-filter-kind" options={kindOptions}
          onChange={(value): void => { setKind(KINDS.find((k) => k === value) ?? ''); }}
        />
        <NativeSelect id="search-range" label={t('search.when')} value={range} onChange={setRange} testId="search-filter-range"
          options={RANGES.map((r) => ({ value: r.value, label: t(r.label) }))}
        />
      </div>
      {shown?.index.stale === true ? (
        <Alert variant="warning" testId="search-stale-banner">
          <AlertDescription className="flex items-center justify-between gap-3">
            <span className="tabular-nums">
              {t(shown.index.behind_count === 1 ? 'search.stale.one' : 'search.stale.other', { n: formatNumber(shown.index.behind_count, locale) })}
            </span>
            <Button variant="secondary" size="sm" testId="search-rebuild" disabled={busy === 'rebuild'} onClick={(): void => { void rebuild(); }}>
              {busy === 'rebuild' ? t('search.rebuilding') : t('search.rebuild')}
            </Button>
          </AlertDescription>
        </Alert>
      ) : null}
      {error !== null ? <p role="alert" className="text-mid text-status-error">{error}</p> : null}
      <section aria-label={t('search.results')} className="flex min-h-0 flex-1 flex-col gap-2">
        <SectionHeading title={t('search.results')} count={shown === null ? undefined : shown.hits.length} />
        {shown === null ? (
          <p className="text-mid text-muted-foreground">{q.trim().length > 0 && error === null ? t('search.searching') : t('search.prompt')}</p>
        ) : shown.hits.length === 0 ? (
          <p className="text-mid text-muted-foreground" data-testid="search-no-results">{t('search.noResults')}</p>
        ) : (
          <VirtualList
            items={shown.hits} rowHeight={ROW_PX} ariaLabel={t('search.resultsList')} testId="search-results" className="h-[560px]"
            rowKey={(hit, i): string => `${hit.kind}-${String(i)}`}
            hasMore={shown.next !== null} loadingMore={busy === 'more'}
            onLoadMore={(): void => {
              if (shown.next === null) return;
              setBusy('more');
              void run(shown.next).finally(() => { setBusy(null); });
            }}
            renderRow={(hit, i): ReactElement => (
              <button
                {...part('row')}
                type="button" data-testid={`search-hit-${String(i)}`} onClick={(): void => { onOpenHit(hit); }}
                className="flex h-full w-full cursor-pointer flex-col justify-center gap-0.5 px-4 text-left text-mid transition-colors hover:bg-muted/50 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
              >
                <span className="flex items-baseline gap-2">
                  <span className="truncate font-medium text-foreground">{hit.title}</span>
                  <span className="ml-auto shrink-0 text-xs tabular-nums text-muted-foreground">{formatRelative(Math.min(hit.updated_at_utc_ms, now), now, locale)}</span>
                </span>
                <span className="text-xs"><SearchSnippet hit={hit} /></span>
                <span className="truncate text-2xs text-muted-foreground">{hit.location_label}</span>
              </button>
            )}
          />
        )}
      </section>
    </PageContainer>
  );
}
