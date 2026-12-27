import { useEffect, useRef, useState } from 'react';
import type { ReactElement } from 'react';
import type { SearchEntityKind, SearchHit, SearchResponse, SettingsSectionPlugin } from '@prometheon/contracts';
import { APP_PAGES } from '@prometheon/domain';
import type { AppPage, AttentionRow } from '@prometheon/domain';
import {
  Command, CommandDialog, CommandEmpty, CommandGroup, CommandInput, CommandItem, CommandList, CommandShortcut,
  isEditableElementFocused,
} from '@prometheon/ui';
import { searchSettings } from '../settings/settingsSearch';

/** The words of the sidebar's entries: the palette's "Go to" mirrors them. */
const PAGE_LABELS: Readonly<Record<AppPage, string>> = {
  home: 'Home', search: 'Search', dashboard: 'Dashboard', watch: 'Watch', agents: 'Agents', library: 'Library', flows: 'Flows',
  builder: 'Builder', settings: 'Settings', compare: 'Compare sessions', plans: 'Plans', diagnostics: 'Diagnostics',
};

/** The heading of each kind of hit, in the order the groups are shown. */
const KIND_GROUPS: readonly (readonly [SearchEntityKind, string])[] = [
  ['project', 'Projects'], ['session', 'Sessions'], ['turn', 'Turns'], ['card', 'Cards'], ['document', 'Documents'],
  ['chat', 'Chats'], ['summary', 'Summaries'], ['flow', 'Flows'], ['agent', 'Agents'], ['setting', 'Settings'],
];

/** How long typing rests before the daemon is asked. */
const SEARCH_DELAY_MS = 150;
/** A search starts at this many letters. */
const MIN_QUERY = 2;
/** How many waiting items the palette lists before any word is typed. */
const NEEDS_YOU_SHOWN = 5;

export interface GlobalCommandPaletteProps {
  readonly open: boolean;
  readonly onOpenChange: (open: boolean) => void;
  /** `GET /api/search`; without it only pages, settings and what waits are listed. */
  readonly search?: ((q: string) => Promise<SearchResponse>) | undefined;
  readonly settingsSections: readonly SettingsSectionPlugin[];
  readonly needsYou: readonly AttentionRow[];
  readonly onGoTo: (page: AppPage) => void;
  readonly onStartSession: () => void;
  readonly onOpenSettings: (sectionId: string) => void;
  /** Opens where the item is settled: its session, or Home for one that has none. */
  readonly onOpenNeedsYou: (item: AttentionRow) => void;
  readonly onOpenHit: (hit: SearchHit) => void;
}

/** A snippet with its matched words in the foreground. */
export function SearchSnippet(props: { readonly hit: SearchHit }): ReactElement {
  const { snippet, matches } = props.hit;
  // The marks are in UTF-16 units, which is what string slices count.
  const parts: ReactElement[] = [];
  let at = 0;
  for (const [i, m] of matches.entries()) {
    if (m.start < at || m.end > snippet.length) continue;
    parts.push(<span key={`t${String(i)}`}>{snippet.slice(at, m.start)}</span>);
    parts.push(<mark key={`m${String(i)}`} className="bg-transparent font-semibold text-foreground">{snippet.slice(m.start, m.end)}</mark>);
    at = m.end;
  }
  parts.push(<span key="rest">{snippet.slice(at)}</span>);
  return <span className="block truncate text-muted-foreground">{parts}</span>;
}

/** The daemon's hits of the query, asked once typing rests; an older answer never replaces a newer one. */
function useSearchHits(search: GlobalCommandPaletteProps['search'], query: string): { readonly hits: readonly SearchHit[]; readonly stale: boolean } {
  const [answer, setAnswer] = useState<{ readonly q: string; readonly response: SearchResponse } | null>(null);
  const asked = useRef(0);
  useEffect(() => {
    const q = query.trim();
    if (search === undefined || q.length < MIN_QUERY) return undefined;
    asked.current += 1;
    const mine = asked.current;
    const timer = setTimeout(() => {
      search(q).then(
        (response) => { if (mine === asked.current) setAnswer({ q, response }); },
        (): void => { /* The pages and settings stay listed. */ },
      );
    }, SEARCH_DELAY_MS);
    return (): void => { clearTimeout(timer); };
  }, [search, query]);
  if (answer === null || answer.q !== query.trim()) return { hits: [], stale: false };
  return { hits: answer.response.hits, stale: answer.response.index.stale };
}

/**
 * Cmd-K: one place to jump to anything (projects, sessions, flows, agents, turns, cards,
 * documents, chats and settings), start a session and reach what waits. Every row does what a
 * control on a screen does.
 */
export function GlobalCommandPalette(props: GlobalCommandPaletteProps): ReactElement | null {
  const { open, onOpenChange, search, settingsSections, needsYou } = props;
  const [query, setQuery] = useState('');
  const { hits, stale } = useSearchHits(search, query);
  const typed = query.trim().length > 0;
  const settingHits = searchSettings(settingsSections, query);
  const done = (act: () => void) => (): void => {
    onOpenChange(false);
    setQuery('');
    act();
  };
  const waiting = typed ? needsYou : needsYou.slice(0, NEEDS_YOU_SHOWN);
  return (
    <CommandDialog open={open} onOpenChange={(next): void => { if (!next) setQuery(''); onOpenChange(next); }} title="Search" testId="global-command-palette">
      <Command query={query} onQueryChange={setQuery}>
        <CommandInput placeholder="Search projects, sessions, cards, flows, settings…" testId="global-command-input" />
        <CommandList>
          <CommandGroup heading="Go to">
            {APP_PAGES.map((page) => (
              <CommandItem key={page} keywords={[PAGE_LABELS[page], page]} testId={`palette-page-${page}`} onSelect={done(() => { props.onGoTo(page); })}>
                {PAGE_LABELS[page]}
              </CommandItem>
            ))}
            <CommandItem keywords={[PAGE_LABELS.diagnostics, 'doctor', 'git', 'prerequisites']} testId="palette-page-diagnostics" onSelect={done(() => { props.onGoTo('diagnostics'); })}>{PAGE_LABELS.diagnostics}</CommandItem>
            <CommandItem keywords={['New session', 'start session']} testId="palette-new-session" onSelect={done(props.onStartSession)}>
              New session
            </CommandItem>
          </CommandGroup>
          {waiting.length > 0 ? (
            <CommandGroup heading="Needs you">
              {waiting.map((item) => (
                <CommandItem key={item.id} keywords={[item.sentence, item.session_title, item.project_name]} testId={`palette-needs-you-${item.id}`} onSelect={done(() => { props.onOpenNeedsYou(item); })}>
                  <span className="min-w-0 truncate">{item.sentence}</span>
                  <CommandShortcut>{item.session_id.length > 0 ? 'Open session' : 'Open Home'}</CommandShortcut>
                </CommandItem>
              ))}
            </CommandGroup>
          ) : null}
          {settingHits.length > 0 ? (
            <CommandGroup heading="Settings">
              {settingHits.slice(0, 8).map((hit) => (
                <CommandItem key={`${hit.sectionId}:${hit.entryId ?? ''}`} testId={`palette-setting-${hit.sectionId}-${hit.entryId ?? 'section'}`} onSelect={done(() => { props.onOpenSettings(hit.sectionId); })}>
                  <span className="min-w-0 truncate">{hit.label}</span>
                  <CommandShortcut>{hit.sectionLabel}</CommandShortcut>
                </CommandItem>
              ))}
            </CommandGroup>
          ) : null}
          {KIND_GROUPS.map(([kind, heading]) => {
            const ofKind = hits.filter((h) => h.kind === kind);
            if (ofKind.length === 0) return null;
            return (
              <CommandGroup key={kind} heading={heading}>
                {ofKind.map((hit, i) => (
                  <CommandItem key={`${kind}-${String(i)}`} testId={`palette-hit-${kind}-${String(i)}`} onSelect={done(() => { props.onOpenHit(hit); })}>
                    <span className="flex min-w-0 flex-col">
                      <span className="truncate">{hit.title}</span>
                      {hit.snippet !== hit.title ? <SearchSnippet hit={hit} /> : null}
                    </span>
                    <CommandShortcut>{hit.location_label}</CommandShortcut>
                  </CommandItem>
                ))}
              </CommandGroup>
            );
          })}
          {typed && hits.length === 0 && settingHits.length === 0 ? <CommandEmpty>Nothing found yet.</CommandEmpty> : null}
          {stale ? <p className="px-2 py-1 text-[11px] text-muted-foreground" data-testid="palette-index-stale">Search is catching up with recent changes.</p> : null}
        </CommandList>
      </Command>
    </CommandDialog>
  );
}

/** Whether a key press names the palette: Cmd-K on a Mac, Ctrl-K elsewhere. */
export function isPaletteKey(event: KeyboardEvent): boolean {
  return (event.metaKey || event.ctrlKey) && !event.altKey && event.key.toLowerCase() === 'k';
}

/**
 * The app's two global keys: Cmd/Ctrl-K opens or closes the palette from anywhere, and `?`
 * opens the shortcuts while no text field is focused and no dialog is open.
 */
export function useGlobalShortcuts(onPalette: () => void, onShortcuts: () => void): void {
  const handlers = useRef({ onPalette, onShortcuts });
  useEffect(() => { handlers.current = { onPalette, onShortcuts }; });
  useEffect(() => {
    const onKey = (event: KeyboardEvent): void => {
      if (isPaletteKey(event)) {
        event.preventDefault();
        handlers.current.onPalette();
        return;
      }
      if (event.key !== '?' || event.metaKey || event.ctrlKey || event.altKey || event.defaultPrevented) return;
      if (isEditableElementFocused(event.target)) return;
      if (document.querySelector('[role="dialog"], [role="alertdialog"]') !== null) return;
      event.preventDefault();
      handlers.current.onShortcuts();
    };
    window.addEventListener('keydown', onKey);
    return (): void => { window.removeEventListener('keydown', onKey); };
  }, []);
}
