import { useEffect, useMemo, useRef, useState } from 'react';
import type { KeyboardEvent, ReactElement } from 'react';
import type { SessionCard } from '@prometheon/contracts';
import {
  DropdownMenu,
  DropdownMenuContent,
  Icon,
  Kbd,
  PopoverTrigger,
  Tooltip,
  TooltipContent,
  cn,
  part,
  useI18n,
} from '@prometheon/ui';
import {
  BOARD_FILTER_PROPERTIES,
  FILTER_PROPERTY_LABEL,
  chosenValues,
  filterOptions,
  propertyOffered,
  toggleFilterValue,
} from './boardView';
import type { BoardFilterOption, BoardFilterProperty } from './boardView';
import { focusWhenShown } from './focusWhenShown';
import type { BoardFactsContext, BoardFilters } from './types';

/** Facts for the State values when the Board gives none: nothing waits, nothing runs. */
export const NO_BOARD_FACTS: BoardFactsContext = { sessionStatus: 'Completed', workedNow: null, pendingQuestions: {}, gateByCardId: new Map() };

const ITEM_SELECTOR = '[role="menuitem"]:not([disabled]),[role="menuitemcheckbox"]:not([disabled])';

const ITEM_CLASS = 'flex w-full items-center gap-2 rounded-sm px-2 py-1.5 text-left text-xs text-popover-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:bg-accent focus-visible:outline-none';

/** The test id of one value of the filter menu; the taken-back value keeps its older id. */
export function filterOptionTestId(option: BoardFilterOption): string {
  if (option.property === 'state' && option.value === 'taken_back') return 'board-filter-taken-back';
  return `board-filter-option-${option.property}-${option.value === '' ? 'none' : option.value.replace(/\s+/g, '_')}`;
}

/** Arrow keys walk the items from the text field and back; Home and End outside the field. */
function walkItems(event: KeyboardEvent<HTMLDivElement>): void {
  if (event.key !== 'ArrowDown' && event.key !== 'ArrowUp' && event.key !== 'Home' && event.key !== 'End') return;
  const inField = event.target instanceof HTMLInputElement;
  if (inField && (event.key === 'Home' || event.key === 'End')) {
    // The caret's own keys: the menu's item walk must not take them.
    event.stopPropagation();
    return;
  }
  const items = Array.from(event.currentTarget.querySelectorAll<HTMLElement>(ITEM_SELECTOR));
  const field = event.currentTarget.querySelector<HTMLInputElement>('input');
  event.preventDefault();
  if (items.length === 0) return;
  const at = document.activeElement instanceof HTMLElement ? items.indexOf(document.activeElement) : -1;
  switch (event.key) {
    case 'Home': items[0]?.focus(); return;
    case 'End': items[items.length - 1]?.focus(); return;
    case 'ArrowDown': items[at < 0 ? 0 : Math.min(at + 1, items.length - 1)]?.focus(); return;
    case 'ArrowUp':
      if (at <= 0) field?.focus();
      else items[at - 1]?.focus();
      return;
    default:
      return;
  }
}

function CheckBox(props: { readonly checked: boolean }): ReactElement {
  return (
    <span
      aria-hidden="true"
      className={cn(
        'inline-flex size-3.5 shrink-0 items-center justify-center rounded-xs',
        props.checked ? 'bg-primary-solid text-primary-solid-foreground' : 'border border-border-strong',
      )}
    >
      {props.checked ? <Icon name="check" className="size-2.5" strokeWidth={3} /> : null}
    </span>
  );
}

function ValueItem(props: { readonly option: BoardFilterOption; readonly checked: boolean; readonly prefix?: string; readonly onToggle: () => void }): ReactElement {
  const { option, checked } = props;
  return (
    <button
      type="button"
      role="menuitemcheckbox"
      aria-checked={checked}
      {...part('menu-item', { tone: 'neutral', state: checked ? 'checked' : undefined })}
      data-testid={filterOptionTestId(option)}
      onClick={props.onToggle}
      className={ITEM_CLASS}
    >
      <CheckBox checked={checked} />
      <span className="min-w-0 flex-1 truncate" title={option.label}>
        {props.prefix !== undefined ? <span className="text-muted-foreground">{props.prefix} · </span> : null}
        {option.label}
      </span>
      <span className="shrink-0 text-2xs tabular-nums text-muted-foreground">{String(option.count)}</span>
    </button>
  );
}

export interface FilterPanelProps {
  readonly cards: readonly SessionCard[];
  readonly filters: BoardFilters;
  readonly onFiltersChange: (next: BoardFilters) => void;
  readonly facts: BoardFactsContext;
  /** Opened on one property (from its chip): no property list and no way back to it. */
  readonly property?: BoardFilterProperty | undefined;
}

/**
 * The inside of the filter menu: a "Filter by…" field over the properties, or over one
 * property's values. Each tick applies at once and the menu stays open for the next one.
 */
export function FilterPanel(props: FilterPanelProps): ReactElement {
  const { cards, filters, onFiltersChange, facts } = props;
  const { t } = useI18n();
  const fixed = props.property;
  const [page, setPage] = useState<BoardFilterProperty | null>(fixed ?? null);
  const [query, setQuery] = useState<string>('');
  const needle = query.trim().toLowerCase();
  // The field takes the focus once the menu is shown (it is drawn hidden while it is placed), and
  // again on each page, whose list replaces the item that was clicked.
  const field = useRef<HTMLInputElement>(null);
  useEffect(() => focusWhenShown(() => field.current), []);

  const optionsByProperty = useMemo(() => {
    const map = new Map<BoardFilterProperty, readonly BoardFilterOption[]>();
    for (const property of BOARD_FILTER_PROPERTIES) map.set(property, filterOptions(cards, property, filters, facts));
    return map;
  }, [cards, filters, facts]);
  const offered = BOARD_FILTER_PROPERTIES.filter((property) => propertyOffered(optionsByProperty.get(property) ?? [], property, filters));
  const isChecked = (option: BoardFilterOption): boolean => chosenValues(filters, option.property).includes(option.value);
  const toggle = (option: BoardFilterOption): void => { onFiltersChange(toggleFilterValue(filters, option.property, option.value)); };
  const matches = (words: string): boolean => needle.length === 0 || words.toLowerCase().includes(needle);

  const open = (property: BoardFilterProperty): void => { setPage(property); setQuery(''); field.current?.focus(); };
  const back = (): void => { setPage(null); setQuery(''); field.current?.focus(); };

  const values = page === null ? [] : (optionsByProperty.get(page) ?? []).filter((o) => matches(o.label));
  const properties = page === null ? offered.filter((p) => matches(t(FILTER_PROPERTY_LABEL[p]))) : [];
  // Typing on the first page also finds values across the properties, as the menu of Linear does.
  const foundValues = page === null && needle.length > 0
    ? offered.flatMap((p) => (optionsByProperty.get(p) ?? []).filter((o) => matches(o.label)))
    : [];
  const nothing = page === null ? needle.length > 0 && properties.length === 0 && foundValues.length === 0 : values.length === 0;

  const onFieldKey = (event: KeyboardEvent<HTMLInputElement>): void => {
    if (event.key === 'Backspace' && query.length === 0 && page !== null && fixed === undefined) {
      event.preventDefault();
      back();
    } else if (event.key === 'Enter') {
      event.preventDefault();
      const first = event.currentTarget.closest('[data-filter-panel]')?.querySelector<HTMLElement>(ITEM_SELECTOR);
      first?.click();
    }
  };

  return (
    <div data-filter-panel="" onKeyDown={walkItems} className="flex flex-col gap-0.5">
      <input
        {...part('field', { size: 'sm' })}
        ref={field}
        type="text"
        autoComplete="off"
        spellCheck={false}
        data-testid="board-filter-query"
        aria-label={t('board.filter.placeholder')}
        placeholder={page === null ? t('board.filter.placeholder') : t(FILTER_PROPERTY_LABEL[page])}
        value={query}
        onChange={(e) => { setQuery(e.target.value); }}
        onKeyDown={onFieldKey}
        className="mb-1 h-8 w-full border-b border-border bg-transparent px-2 text-xs text-foreground placeholder:text-muted-foreground focus:outline-none"
      />
      {page !== null && fixed === undefined ? (
        <button type="button" role="menuitem" {...part('menu-item', { tone: 'neutral' })} data-testid="board-filter-back" onClick={back} className={cn(ITEM_CLASS, 'text-muted-foreground')}>
          <Icon name="chevron-left" className="size-3.5 shrink-0" />
          <span className="truncate">{t(FILTER_PROPERTY_LABEL[page])}</span>
        </button>
      ) : null}
      {properties.map((property) => {
        const chosen = chosenValues(filters, property).length;
        return (
          <button
            key={property}
            type="button"
            role="menuitem"
            {...part('menu-item', { tone: 'neutral' })}
            data-testid={`board-filter-prop-${property}`}
            onClick={() => { open(property); }}
            className={ITEM_CLASS}
          >
            <span className="min-w-0 flex-1 truncate">{t(FILTER_PROPERTY_LABEL[property])}</span>
            {chosen > 0 ? <span className="text-2xs tabular-nums text-muted-foreground">{String(chosen)}</span> : null}
            <Icon name="chevron-right" className="size-3.5 shrink-0 text-muted-foreground" />
          </button>
        );
      })}
      {foundValues.map((option) => (
        <ValueItem key={`${option.property}:${option.value}`} option={option} checked={isChecked(option)} prefix={t(FILTER_PROPERTY_LABEL[option.property])} onToggle={() => { toggle(option); }} />
      ))}
      {values.map((option) => (
        <ValueItem key={option.value} option={option} checked={isChecked(option)} onToggle={() => { toggle(option); }} />
      ))}
      {nothing ? <p className="px-2 py-1.5 text-xs text-muted-foreground">{t('search.noResults')}</p> : null}
    </div>
  );
}

export interface FilterMenuProps extends Omit<FilterPanelProps, 'property'> {
  readonly open: boolean;
  readonly onOpenChange: (open: boolean) => void;
}

/** The toolbar's Filter button and its menu (`F` opens it through the Board's keys). */
export function FilterMenu(props: FilterMenuProps): ReactElement {
  const { open, onOpenChange } = props;
  const { t } = useI18n();
  return (
    <DropdownMenu open={open} onOpenChange={onOpenChange}>
      <Tooltip>
        <PopoverTrigger variant="ghost" testId="board-filter-button">
          <Icon name="plus" className="size-3.5" />
          {t('board.filter')}
        </PopoverTrigger>
        {open ? null : (
          <TooltipContent>
            {t('shortcuts.item.board-filter')} <Kbd>F</Kbd>
          </TooltipContent>
        )}
      </Tooltip>
      <DropdownMenuContent testId="board-filter-menu" className="w-56">
        <FilterPanel cards={props.cards} filters={props.filters} onFiltersChange={props.onFiltersChange} facts={props.facts} />
      </DropdownMenuContent>
    </DropdownMenu>
  );
}
