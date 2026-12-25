import { useCallback, useEffect, useRef, useState } from 'react';
import type { ReactElement } from 'react';
import type { Project, ProjectId, SearchEntityKind, SearchHit, SearchIndexStatus, SearchQuery } from '@prometheon/contracts';
import type { SearchApiClient } from '@prometheon/domain';
import {
  Alert, AlertDescription, Button, Input, NativeSelect, PageContainer, PageHeader, SectionHeading, VirtualList,
} from '@prometheon/ui';
import { formatAge, useMinuteNow } from '../home/NeedsYouSection';
import { SearchSnippet } from './GlobalCommandPalette';

const KIND_OPTIONS: readonly { readonly value: SearchEntityKind | ''; readonly label: string }[] = [
  { value: '', label: 'Everything' }, { value: 'project', label: 'Projects' }, { value: 'session', label: 'Sessions' },
  { value: 'turn', label: 'Turns' }, { value: 'card', label: 'Cards' }, { value: 'document', label: 'Documents' },
  { value: 'chat', label: 'Chats' }, { value: 'summary', label: 'Summaries' }, { value: 'flow', label: 'Flows' },
  { value: 'agent', label: 'Agents' },
];
const DAY_MS = 86_400_000;
const RANGES: readonly { readonly value: string; readonly label: string; readonly days: number | null }[] = [
  { value: 'any', label: 'Any time', days: null }, { value: 'day', label: 'Past day', days: 1 },
  { value: 'week', label: 'Past week', days: 7 }, { value: 'month', label: 'Past 30 days', days: 30 },
  { value: 'year', label: 'Past year', days: 365 },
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
      if (mine === asked.current) setError(err instanceof Error ? err.message : 'Search failed.');
    }
  }, [client, query, key]);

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
      <PageHeader title="Search" description="Every project, session, card, document and chat you have." />
      <div className="flex flex-wrap items-end gap-3">
        <Input
          type="search" value={q} autoFocus ariaLabel="Search words" placeholder="Search…" testId="search-page-input"
          className="min-w-64 flex-1" onChange={(event): void => { setQ(event.currentTarget.value); }}
        />
        <NativeSelect
          id="search-project" label="Project" value={projectId} onChange={setProjectId} testId="search-filter-project"
          options={[{ value: '', label: 'All projects' }, ...projects.map((p) => ({ value: p.id, label: p.name }))]}
        />
        <NativeSelect
          id="search-kind" label="Kind" value={kind} testId="search-filter-kind" options={KIND_OPTIONS}
          onChange={(value): void => { setKind(KIND_OPTIONS.find((o) => o.value === value)?.value ?? ''); }}
        />
        <NativeSelect id="search-range" label="When" value={range} onChange={setRange} testId="search-filter-range" options={RANGES} />
      </div>
      {shown?.index.stale === true ? (
        <Alert variant="warning" testId="search-stale-banner">
          <AlertDescription className="flex items-center justify-between gap-3">
            <span className="tabular-nums">
              {`Search is behind by ${String(shown.index.behind_count)} ${shown.index.behind_count === 1 ? 'change' : 'changes'}; some results may be missing.`}
            </span>
            <Button variant="secondary" size="sm" testId="search-rebuild" disabled={busy === 'rebuild'} onClick={(): void => { void rebuild(); }}>
              {busy === 'rebuild' ? 'Rebuilding…' : 'Rebuild index'}
            </Button>
          </AlertDescription>
        </Alert>
      ) : null}
      {error !== null ? <p role="alert" className="text-[13px] text-status-error">{error}</p> : null}
      <section aria-label="Results" className="flex min-h-0 flex-1 flex-col gap-2">
        <SectionHeading title="Results" count={shown === null ? undefined : shown.hits.length} />
        {shown === null ? (
          <p className="text-[13px] text-muted-foreground">{q.trim().length > 0 && error === null ? 'Searching…' : 'Type a word to search.'}</p>
        ) : shown.hits.length === 0 ? (
          <p className="text-[13px] text-muted-foreground" data-testid="search-no-results">Nothing matches these words.</p>
        ) : (
          <VirtualList
            items={shown.hits} rowHeight={ROW_PX} ariaLabel="Search results" testId="search-results" className="h-[560px]"
            rowKey={(hit, i): string => `${hit.kind}-${String(i)}`}
            hasMore={shown.next !== null} loadingMore={busy === 'more'}
            onLoadMore={(): void => {
              if (shown.next === null) return;
              setBusy('more');
              void run(shown.next).finally(() => { setBusy(null); });
            }}
            renderRow={(hit, i): ReactElement => (
              <button
                type="button" data-testid={`search-hit-${String(i)}`} onClick={(): void => { onOpenHit(hit); }}
                className="flex h-full w-full cursor-pointer flex-col justify-center gap-0.5 px-4 text-left text-[13px] transition-colors hover:bg-muted/50 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50"
              >
                <span className="flex items-baseline gap-2">
                  <span className="truncate font-medium text-foreground">{hit.title}</span>
                  <span className="ml-auto shrink-0 text-xs tabular-nums text-muted-foreground">{formatAge(hit.updated_at_utc_ms, now)}</span>
                </span>
                <span className="text-xs"><SearchSnippet hit={hit} /></span>
                <span className="truncate text-[11px] text-muted-foreground">{hit.location_label}</span>
              </button>
            )}
          />
        )}
      </section>
    </PageContainer>
  );
}
