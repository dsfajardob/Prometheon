import { useCallback, useState } from 'react';
import type { KeyboardEvent, ReactElement, ReactNode } from 'react';
import type { SessionCard } from '@prometheon/contracts';
import { Button, Icon, part, useI18n } from '@prometheon/ui';
import { filtersActive, readBoardDisplay, readBoardFilters, writeBoardDisplay, writeBoardFilters } from './boardView';
import { DisplayPopover } from './DisplayPopover';
import { FilterChips } from './FilterChips';
import { FilterMenu, NO_BOARD_FACTS } from './FilterMenu';
import { NO_BOARD_FILTERS } from './types';
import type { BoardDisplay, BoardFactsContext, BoardFilters } from './types';

export interface BoardToolbarProps {
  /** Every card, before the filters: the values the menu offers come from them. */
  readonly cards: readonly SessionCard[];
  readonly severalFolders: boolean;
  readonly filters: BoardFilters;
  readonly onFiltersChange: (next: BoardFilters) => void;
  readonly display: BoardDisplay;
  readonly onDisplayChange: (next: BoardDisplay) => void;
  readonly filterOpen: boolean;
  readonly onFilterOpenChange: (open: boolean) => void;
  readonly displayOpen: boolean;
  readonly onDisplayOpenChange: (open: boolean) => void;
  /** The scope toggle, when the session has nested boards. */
  readonly leading?: ReactNode;
  /** What the State values count with (who waits, what runs); without it nothing waits or runs. */
  readonly facts?: BoardFactsContext | undefined;
}

/** The Display choices, read once from this browser and written back on every change. */
export function useBoardDisplay(): readonly [BoardDisplay, (next: BoardDisplay) => void] {
  const [display, setDisplay] = useState<BoardDisplay>(readBoardDisplay);
  const change = useCallback((next: BoardDisplay): void => {
    writeBoardDisplay(next);
    setDisplay(next);
  }, []);
  return [display, change];
}

/** A session's filters, kept for the app's run so leaving the Board tab keeps them. */
export function useBoardFilters(sessionId: string): readonly [BoardFilters, (next: BoardFilters) => void] {
  const [state, setState] = useState<{ readonly sessionId: string; readonly filters: BoardFilters }>(() => ({ sessionId, filters: readBoardFilters(sessionId) }));
  const filters = state.sessionId === sessionId ? state.filters : readBoardFilters(sessionId);
  const change = useCallback((next: BoardFilters): void => {
    writeBoardFilters(sessionId, next);
    setState({ sessionId, filters: next });
  }, [sessionId]);
  return [filters, change];
}

/** The search field: one of the filters; it grows while it has the focus. */
function SearchField(props: { readonly text: string; readonly onText: (text: string) => void }): ReactElement {
  const { t } = useI18n();
  const onKey = (event: KeyboardEvent<HTMLInputElement>): void => {
    if (event.key !== 'Escape') return;
    // Esc empties the field first, then gives the focus back to the Board.
    if (props.text.length > 0) {
      event.preventDefault();
      event.stopPropagation();
      props.onText('');
    } else {
      event.currentTarget.blur();
    }
  };
  return (
    <div className="relative w-44 shrink-0 transition-[width] duration-150 focus-within:w-64">
      <Icon name="search" className="pointer-events-none absolute top-1/2 left-2 size-3.5 -translate-y-1/2 text-muted-foreground" />
      <input
        {...part('field', { size: 'sm' })}
        type="text"
        data-testid="board-search"
        aria-label={t('board.search')}
        placeholder={t('board.search')}
        value={props.text}
        onChange={(e) => { props.onText(e.target.value); }}
        onKeyDown={onKey}
        className="h-7 w-full rounded-md border border-input bg-field pr-2 pl-7 text-xs text-foreground transition-colors placeholder:text-muted-foreground hover:border-border-strong focus:border-ring focus:ring-2 focus:ring-ring/25 focus:outline-none"
      />
    </div>
  );
}

/**
 * The Board's one toolbar row: Filter, the filter chips and Clear at the left; the search and
 * Display at the right. Filters change which cards are shown; Display changes how they are shown.
 */
export function BoardToolbar(props: BoardToolbarProps): ReactElement {
  const { cards, filters, onFiltersChange } = props;
  const { t } = useI18n();
  const facts = props.facts ?? NO_BOARD_FACTS;
  return (
    <div data-testid="board-toolbar" className="flex h-8 min-w-0 shrink-0 items-center gap-2">
      <div className="-my-1 -ml-1 flex min-w-0 flex-1 items-center gap-1.5 overflow-x-auto py-1 pl-1 [scrollbar-width:none]">
        {props.leading}
        <FilterMenu cards={cards} filters={filters} onFiltersChange={onFiltersChange} facts={facts} open={props.filterOpen} onOpenChange={props.onFilterOpenChange} />
        <FilterChips cards={cards} filters={filters} onFiltersChange={onFiltersChange} facts={facts} />
        {filtersActive(filters) ? (
          <Button variant="ghost" size="xs" testId="board-filter-clear" onClick={() => { onFiltersChange({ ...NO_BOARD_FILTERS, text: filters.text }); }}>
            {t('board.filter.clear')}
          </Button>
        ) : null}
      </div>
      <SearchField text={filters.text} onText={(text) => { onFiltersChange({ ...filters, text }); }} />
      <DisplayPopover
        display={props.display}
        onDisplayChange={props.onDisplayChange}
        severalFolders={props.severalFolders}
        open={props.displayOpen}
        onOpenChange={props.onDisplayOpenChange}
      />
    </div>
  );
}

/** The quiet line under the toolbar when the filters match no card, with a way out. */
export function BoardNoMatches(props: { readonly onClear: () => void }): ReactElement {
  const { t } = useI18n();
  return (
    <p data-testid="board-filter-none" role="status" className="flex items-center gap-2 text-xs text-muted-foreground">
      {t('board.filter.none')}
      <Button variant="ghost" size="xs" testId="board-filter-none-clear" onClick={props.onClear}>
        {t('board.filter.clear')}
      </Button>
    </p>
  );
}
