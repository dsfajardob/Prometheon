import { useState } from 'react';
import type { ReactElement } from 'react';
import type { SessionCard } from '@prometheon/contracts';
import { DropdownMenuContent, Icon, Popover, part, useI18n } from '@prometheon/ui';
import { BOARD_FILTER_PROPERTIES, FILTER_PROPERTY_LABEL, chosenLabel, chosenValues, clearFilterProperty } from './boardView';
import type { BoardFilterProperty } from './boardView';
import { FilterPanel } from './FilterMenu';
import type { BoardFactsContext, BoardFilters } from './types';

export interface FilterChipsProps {
  readonly cards: readonly SessionCard[];
  readonly filters: BoardFilters;
  readonly onFiltersChange: (next: BoardFilters) => void;
  readonly facts: BoardFactsContext;
}

const SEGMENT = 'flex h-full items-center bg-secondary';
const CONTROL = 'cursor-pointer transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/50';

function FilterChip(props: FilterChipsProps & { readonly property: BoardFilterProperty }): ReactElement {
  const { property, filters, onFiltersChange } = props;
  const { t } = useI18n();
  const [open, setOpen] = useState<boolean>(false);
  const values = chosenValues(filters, property);
  const words = values.map((value) => chosenLabel(property, value)).join(', ');
  const name = t(FILTER_PROPERTY_LABEL[property]);
  return (
    <div data-testid={`board-filter-chip-${property}`} className="inline-flex h-6 shrink-0 items-stretch gap-px overflow-hidden rounded-sm text-xs">
      <span {...part('chip', { tone: 'neutral' })} className={`${SEGMENT} gap-1 px-1.5 text-muted-foreground`}>
        {name}
        <span>{values.length > 1 ? t('board.filter.isAnyOf') : t('board.filter.is')}</span>
      </span>
      <Popover open={open} onOpenChange={setOpen} className="self-stretch">
        <button
          type="button"
          {...part('chip', { tone: 'neutral', state: open ? 'pressed' : undefined })}
          aria-haspopup="menu"
          aria-expanded={open}
          title={words}
          data-testid={`board-filter-chip-${property}-values`}
          onClick={() => { setOpen(!open); }}
          className={`${SEGMENT} ${CONTROL} px-1.5 text-secondary-foreground`}
        >
          <span className="max-w-48 truncate">{words}</span>
        </button>
        <DropdownMenuContent testId={`board-filter-chip-${property}-menu`} className="w-56">
          <FilterPanel cards={props.cards} filters={filters} onFiltersChange={onFiltersChange} facts={props.facts} property={property} />
        </DropdownMenuContent>
      </Popover>
      <button
        type="button"
        {...part('chip', { tone: 'neutral' })}
        aria-label={t('board.filter.remove', { name })}
        title={t('board.filter.remove', { name })}
        data-testid={`board-filter-chip-${property}-remove`}
        onClick={() => { onFiltersChange(clearFilterProperty(filters, property)); }}
        className={`${SEGMENT} ${CONTROL} px-1 text-muted-foreground`}
      >
        <Icon name="x" className="size-3" />
      </button>
    </div>
  );
}

/**
 * One chip per filtered property, read as a sentence: "Agent is Coder", "Tag is any of api, web".
 * The value opens the same value list as the menu; the cross removes the property's filter.
 */
export function FilterChips(props: FilterChipsProps): ReactElement | null {
  const chosen = BOARD_FILTER_PROPERTIES.filter((property) => chosenValues(props.filters, property).length > 0);
  if (chosen.length === 0) return null;
  return (
    <>
      {chosen.map((property) => <FilterChip key={property} {...props} property={property} />)}
    </>
  );
}
