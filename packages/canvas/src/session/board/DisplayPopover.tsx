import type { ReactElement, ReactNode } from 'react';
import { ALL_BOARD_COLUMNS } from '@prometheon/contracts';
import {
  Button,
  Icon,
  Kbd,
  NativeSelect,
  Popover,
  PopoverContent,
  PopoverTrigger,
  Switch,
  Tooltip,
  TooltipContent,
  cn,
  part,
  useI18n,
} from '@prometheon/ui';
import type { MessageKey } from '@prometheon/ui';
import { formatBoardColumnLabel } from '../sessionFormatters';
import { displayDiffers, displayFor, withStageHidden } from './boardView';
import { StageGlyph } from './StageGlyph';
import { BOARD_CARD_PROPS, DEFAULT_BOARD_DISPLAY } from './types';
import type { BoardCardProp, BoardDisplay, BoardGroupBy, BoardOrderBy, BoardTone } from './types';

export interface DisplayPopoverProps {
  readonly display: BoardDisplay;
  readonly onDisplayChange: (next: BoardDisplay) => void;
  /** Grouping by folder is offered only when the session works in several folders. */
  readonly severalFolders: boolean;
  readonly open: boolean;
  readonly onOpenChange: (open: boolean) => void;
}

const GROUP_LABEL: Readonly<Record<BoardGroupBy, MessageKey>> = {
  none: 'board.display.group.none',
  agent: 'board.display.group.agent',
  round: 'board.display.group.round',
  folder: 'board.display.group.folder',
};
const ORDER_LABEL: Readonly<Record<BoardOrderBy, MessageKey>> = {
  plan: 'board.display.order.plan',
  age: 'board.display.order.age',
  updated: 'board.display.order.updated',
  key: 'board.display.order.key',
};
const PROP_LABEL: Readonly<Record<BoardCardProp, MessageKey>> = {
  key: 'board.display.prop.key',
  agent: 'board.display.prop.agent',
  age: 'board.display.prop.age',
  criteria: 'board.display.prop.criteria',
  checks: 'board.display.prop.checks',
  loop: 'board.display.prop.loop',
  tags: 'board.display.prop.tags',
  plan: 'board.display.prop.plan',
  delivery: 'board.display.prop.delivery',
  size: 'board.display.prop.size',
};
const GROUPS: readonly BoardGroupBy[] = ['none', 'agent', 'round', 'folder'];
const ORDERS: readonly BoardOrderBy[] = ['plan', 'age', 'updated', 'key'];
const HIDEABLE = ALL_BOARD_COLUMNS.filter((column) => column !== 'Backlog');
/** A hidden stage's glyph goes grey. */
const HIDDEN_TONE: { readonly tone: BoardTone } = { tone: 'idle' };

const isGroupBy = (value: string): value is BoardGroupBy => GROUPS.some((g) => g === value);
const isOrderBy = (value: string): value is BoardOrderBy => ORDERS.some((o) => o === value);

/** A row: the words at the left, the control at the right. */
function Row(props: { readonly label: string; readonly children: ReactNode }): ReactElement {
  return (
    <div className="flex items-center justify-between gap-3">
      <span aria-hidden="true" className="text-xs text-muted-foreground">{props.label}</span>
      {props.children}
    </div>
  );
}

/** A toggle chip: filled while on (`selected`), quiet while off. */
function ToggleChip(props: { readonly on: boolean; readonly onToggle: () => void; readonly testId: string; readonly children: ReactNode }): ReactElement {
  return (
    <button
      type="button"
      aria-pressed={props.on}
      {...part('chip', { tone: 'neutral', state: props.on ? 'selected' : undefined })}
      data-testid={props.testId}
      onClick={props.onToggle}
      className={cn(
        'inline-flex h-6 cursor-pointer items-center gap-1.5 rounded-sm px-2 text-xs transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50',
        props.on ? 'bg-secondary text-foreground hover:bg-accent hover:text-accent-foreground' : 'bg-transparent text-muted-foreground hover:bg-accent hover:text-accent-foreground',
      )}
    >
      {props.children}
    </button>
  );
}

/**
 * What the Board shows, not which cards: grouping and order inside each stage, empty stages,
 * which stages are drawn and which facts the cards carry. Every change applies at once.
 */
export function DisplayPopover(props: DisplayPopoverProps): ReactElement {
  const { onDisplayChange, severalFolders, open, onOpenChange } = props;
  const { t } = useI18n();
  const display = props.display;
  const shownGroup = displayFor(display, severalFolders).groupBy;
  const groups = GROUPS.filter((g) => g !== 'folder' || severalFolders);
  return (
    <Popover open={open} onOpenChange={onOpenChange}>
      <Tooltip>
        <PopoverTrigger variant="ghost" testId="board-display-button">
          <Icon name="sliders-horizontal" className="size-3.5" />
          {t('board.display')}
        </PopoverTrigger>
        {open ? null : (
          <TooltipContent>
            {t('shortcuts.item.board-display')} <Kbd>⇧</Kbd><Kbd>V</Kbd>
          </TooltipContent>
        )}
      </Tooltip>
      <PopoverContent align="end" testId="board-display-popover" className="w-72 space-y-3 p-3">
        <Row label={t('board.display.groupBy')}>
          <NativeSelect
            id="board-display-group"
            testId="board-display-group"
            label={t('board.display.groupBy')}
            labelHidden
            className="w-40"
            value={shownGroup}
            options={groups.map((g) => ({ value: g, label: t(GROUP_LABEL[g]) }))}
            onChange={(value) => { if (isGroupBy(value)) onDisplayChange({ ...display, groupBy: value }); }}
          />
        </Row>
        <Row label={t('board.display.orderBy')}>
          <NativeSelect
            id="board-display-order"
            testId="board-display-order"
            label={t('board.display.orderBy')}
            labelHidden
            className="w-40"
            value={display.orderBy}
            options={ORDERS.map((o) => ({ value: o, label: t(ORDER_LABEL[o]) }))}
            onChange={(value) => { if (isOrderBy(value)) onDisplayChange({ ...display, orderBy: value }); }}
          />
        </Row>
        <Row label={t('board.display.emptyStages')}>
          <Switch
            testId="board-display-empty-stages"
            ariaLabel={t('board.display.emptyStages')}
            checked={display.showEmptyStages}
            onCheckedChange={(on) => { onDisplayChange({ ...display, showEmptyStages: on }); }}
          />
        </Row>
        <div className="space-y-1.5">
          <p className="text-xs text-muted-foreground">{t('board.display.stages')}</p>
          <div role="group" aria-label={t('board.display.stages')} className="flex flex-wrap gap-1">
            {HIDEABLE.map((column) => {
              const shown = !display.hiddenStages.includes(column);
              return (
                <ToggleChip key={column} on={shown} testId={`board-display-stage-${column}`} onToggle={() => { onDisplayChange(withStageHidden(display, column, shown)); }}>
                  <StageGlyph column={column} size="header" {...(shown ? {} : HIDDEN_TONE)} />
                  {formatBoardColumnLabel(column)}
                </ToggleChip>
              );
            })}
          </div>
        </div>
        <div className="space-y-1.5">
          <p className="text-xs text-muted-foreground">{t('board.display.onCards')}</p>
          <div role="group" aria-label={t('board.display.onCards')} className="flex flex-wrap gap-1">
            {BOARD_CARD_PROPS.map((prop) => (
              <ToggleChip
                key={prop}
                on={display.props[prop]}
                testId={`board-display-prop-${prop}`}
                onToggle={() => { onDisplayChange({ ...display, props: { ...display.props, [prop]: !display.props[prop] } }); }}
              >
                {t(PROP_LABEL[prop])}
              </ToggleChip>
            ))}
          </div>
        </div>
        {displayDiffers(display) ? (
          <div className="flex justify-end">
            <Button variant="ghost" size="xs" testId="board-display-reset" onClick={() => { onDisplayChange(DEFAULT_BOARD_DISPLAY); }}>
              {t('board.display.reset')}
            </Button>
          </div>
        ) : null}
      </PopoverContent>
    </Popover>
  );
}
