import { Fragment, useCallback, useEffect, useRef, useState } from 'react';
import type { KeyboardEvent, MouseEvent, ReactElement } from 'react';
import { createPortal } from 'react-dom';
import {
  DropdownMenuContent, DropdownMenuItem, DropdownMenuSeparator, Kbd, Popover, cn, getLocale, part, toast, translate, useI18n,
} from '@prometheon/ui';
import { focusWhenShown } from './focusWhenShown';
import { boardCardElement } from './useBoardKeys';
import type { CardActionGroup, CardActionId, CardActionItem } from './types';

/** Where a menu opened by right-click (or a key) sits: the pointer, in window coordinates. */
export interface CardMenuPoint {
  readonly x: number;
  readonly y: number;
}

export interface CardMenuProps {
  readonly code: string;
  readonly items: readonly CardActionItem[];
  readonly onAction: (id: CardActionId) => void;
  /** Where a right-click opened it; null for the `…` button. */
  readonly point: CardMenuPoint | null;
  readonly open: boolean;
  readonly onOpenChange: (open: boolean) => void;
  /** Draws the `…` button (default). Without it the menu opens only at a point. */
  readonly trigger?: boolean | undefined;
  /** The `…` button's test id: `board-card-menu-<code>` by default (the side panel passes its own). */
  readonly triggerTestId?: string | undefined;
  /** `card`: the 20 px button on a card (default); `panel`: a header-sized icon button. */
  readonly triggerSize?: 'card' | 'panel' | undefined;
  readonly triggerClassName?: string | undefined;
  /** What takes the focus when a menu opened at a point closes: the Board card by default. */
  readonly returnFocus?: (() => HTMLElement | null) | undefined;
}

/** The groups in menu order; a separator stands between two groups that both have items. */
const GROUP_ORDER: readonly CardActionGroup[] = ['open', 'decide', 'edit', 'move', 'danger'];

/** The items by group, in menu order, without the groups that have none. */
export function groupCardActions(items: readonly CardActionItem[]): readonly (readonly CardActionItem[])[] {
  return GROUP_ORDER.map((group) => items.filter((item) => item.group === group)).filter((list) => list.length > 0);
}

const attr = (value: string): string => value.replace(/["\\]/gu, '\\$&');

/** The Board card drawn for `code`. */
function boardCardByCode(code: string): HTMLElement | null {
  return typeof document === 'undefined' ? null : document.querySelector<HTMLElement>(`[data-testid="board-card-${attr(code)}"]`);
}

/** Focuses the menu's first (or last) item once the menu is placed and shown; returns the cancel. */
function focusFirstItem(testId: string, last: boolean): () => void {
  return focusWhenShown(() => {
    const items = document.querySelectorAll<HTMLElement>(`[data-testid="${attr(testId)}"] [role="menuitem"]:not([disabled])`);
    return last ? items[items.length - 1] : items[0];
  });
}

function MenuItems(props: { readonly items: readonly CardActionItem[]; readonly onAction: (id: CardActionId) => void; readonly label: string }): ReactElement {
  return (
    <div role="menu" aria-label={props.label} className="flex flex-col gap-0.5">
      {groupCardActions(props.items).map((group, i) => (
        <Fragment key={group[0]?.group ?? String(i)}>
          {i > 0 ? <DropdownMenuSeparator /> : null}
          {group.map((item) => (
            <DropdownMenuItem
              key={item.id}
              testId={item.testId}
              destructive={item.destructive === true}
              disabled={item.disabled === true}
              onSelect={() => { props.onAction(item.id); }}
            >
              <span className="min-w-0 truncate">{item.label}</span>
              {item.keys !== undefined && item.keys.length > 0 ? (
                <span className="flex shrink-0 items-center gap-0.5" aria-hidden="true">
                  {item.keys.map((key) => <Kbd key={key}>{key}</Kbd>)}
                </span>
              ) : null}
            </DropdownMenuItem>
          ))}
        </Fragment>
      ))}
    </div>
  );
}

/**
 * A card's one actions menu (W8-BOARD §5.8), from the `…` button or at the pointer by right-click:
 * the items of `cardActionList` in their groups, a separator between groups, the destructive one
 * last, each with its key drawn at the right. The arrow keys walk it; choosing an item closes it
 * and runs the item once; `Esc` closes it and gives the focus back: to the `…` button, or to the
 * card when it opened at a point.
 */
export function CardMenu(props: CardMenuProps): ReactElement {
  const { code, items, onAction, point, open, onOpenChange } = props;
  const { t } = useI18n();
  const triggerTestId = props.triggerTestId ?? `board-card-menu-${code}`;
  const contextTestId = `board-card-context-${code}`;
  const listTestId = `${triggerTestId}-list`;
  const label = t('board.moreActions', { code });
  const atPoint = open && point !== null;
  const onButton = open && point === null && props.trigger !== false;
  const { returnFocus } = props;

  // An arrow key on the button opens the menu on its first (or last) item.
  const edge = useRef<'first' | 'last' | null>(null);
  useEffect(() => {
    if (!onButton || edge.current === null) return undefined;
    const last = edge.current === 'last';
    edge.current = null;
    return focusFirstItem(listTestId, last);
  }, [onButton, listTestId]);
  // At a point the menu takes the focus at once, so the arrows and Esc work from the keyboard.
  useEffect(() => (atPoint ? focusFirstItem(contextTestId, false) : undefined), [atPoint, contextTestId]);

  const returnFocusRef = useRef(returnFocus);
  useEffect(() => { returnFocusRef.current = returnFocus; });
  const closeAtPoint = useCallback((next: boolean): void => {
    onOpenChange(next);
    if (next) return;
    const target = returnFocusRef.current?.() ?? boardCardByCode(code);
    target?.focus({ preventScroll: true });
  }, [onOpenChange, code]);

  return (
    <>
      {props.trigger === false ? null : (
        <Popover open={onButton} onOpenChange={onOpenChange}>
          <button
            type="button"
            {...part('button', { variant: 'ghost', size: 'icon-sm' })}
            aria-haspopup="menu"
            aria-expanded={onButton}
            aria-label={label}
            title={label}
            data-testid={triggerTestId}
            onClick={(event: MouseEvent<HTMLButtonElement>) => { event.stopPropagation(); onOpenChange(!onButton); }}
            onKeyDown={(event: KeyboardEvent<HTMLButtonElement>) => {
              if (event.key !== 'ArrowDown' && event.key !== 'ArrowUp') return;
              event.preventDefault();
              event.stopPropagation();
              const last = event.key === 'ArrowUp';
              if (onButton) {
                focusFirstItem(listTestId, last);
                return;
              }
              edge.current = last ? 'last' : 'first';
              onOpenChange(true);
            }}
            className={cn(
              'inline-flex shrink-0 cursor-pointer items-center justify-center transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/45',
              // The panel's button matches the header's other icon buttons (the control square, sm).
              props.triggerSize === 'panel' ? 'size-[max(18px,calc(var(--control-height-sm)*var(--control-scale,1)))] rounded-md' : 'size-5 rounded-sm',
              onButton ? 'bg-accent text-accent-foreground' : 'text-muted-foreground hover:bg-accent hover:text-accent-foreground',
              props.triggerClassName,
            )}
          >
            <svg aria-hidden="true" viewBox="0 0 16 16" fill="currentColor" className="size-3.5">
              <circle cx="3" cy="8" r="1.25" />
              <circle cx="8" cy="8" r="1.25" />
              <circle cx="13" cy="8" r="1.25" />
            </svg>
          </button>
          <DropdownMenuContent align="end" testId={listTestId} className="min-w-56">
            <MenuItems items={items} onAction={onAction} label={label} />
          </DropdownMenuContent>
        </Popover>
      )}
      {atPoint && typeof document !== 'undefined'
        ? createPortal(
          // A box of no size at the pointer is the menu's anchor; on the page's body no moving or
          // clipping card can shift it.
          <div data-card-menu-anchor={code} className="fixed size-0" style={{ left: point.x, top: point.y }}>
            <Popover open onOpenChange={closeAtPoint} className="block size-0">
              <DropdownMenuContent testId={contextTestId} className="min-w-56">
                <MenuItems items={items} onAction={onAction} label={label} />
              </DropdownMenuContent>
            </Popover>
          </div>,
          document.body,
        )
        : null}
    </>
  );
}

/** The point a right-click opened the menu at; the browser's own menu stays shut. */
export function menuPointOf(event: MouseEvent): CardMenuPoint {
  event.preventDefault();
  return { x: event.clientX, y: event.clientY };
}

/** Where a menu opened from the keyboard (`M`) sits: under the card's `…` button, else at the card's top. */
export function menuPointForCard(cardId: string): CardMenuPoint | null {
  const card = boardCardElement(cardId);
  if (card === null) return null;
  const button = card.querySelector<HTMLElement>('[aria-haspopup="menu"]');
  const box = (button ?? card).getBoundingClientRect();
  return button === null ? { x: box.left + 12, y: box.top + 24 } : { x: box.left, y: box.bottom };
}

/** Which card's menu is open, and where. */
export interface CardMenuOpen {
  readonly cardId: string;
  readonly point: CardMenuPoint | null;
}

export interface CardMenuState {
  readonly menu: CardMenuOpen | null;
  /** Opens a card's menu at a point (right-click), or on its `…` button with `null`. */
  readonly openAt: (cardId: string, point: CardMenuPoint | null) => void;
  /** Opens a card's menu from the keyboard, under its `…` button. */
  readonly openFromKey: (cardId: string) => void;
  readonly close: () => void;
  /** The `open`, `point` and `onOpenChange` of one card's `CardMenu`. */
  readonly propsFor: (cardId: string) => Pick<CardMenuProps, 'open' | 'point' | 'onOpenChange'>;
}

/** One open card menu for the whole Board: opening another card's menu closes the first. */
export function useCardMenuState(): CardMenuState {
  const [menu, setMenu] = useState<CardMenuOpen | null>(null);
  const openAt = useCallback((cardId: string, point: CardMenuPoint | null): void => { setMenu({ cardId, point }); }, []);
  const close = useCallback((): void => { setMenu(null); }, []);
  const openFromKey = useCallback((cardId: string): void => { setMenu({ cardId, point: menuPointForCard(cardId) }); }, []);
  return {
    menu,
    openAt,
    openFromKey,
    close,
    propsFor: (cardId) => ({
      open: menu?.cardId === cardId,
      point: menu?.cardId === cardId ? menu.point : null,
      onOpenChange: (next) => { setMenu(next ? { cardId, point: null } : null); },
    }),
  };
}

/** Copies a card's key or branch name and says "Copied K-12"; a refused clipboard says how it failed. */
export function copyCardText(text: string): Promise<boolean> {
  const locale = getLocale();
  const refused = (): boolean => {
    toast.error(translate(locale, 'ui.copy.failed'));
    return false;
  };
  if (typeof navigator === 'undefined' || typeof navigator.clipboard?.writeText !== 'function') return Promise.resolve(refused());
  return navigator.clipboard.writeText(text).then(
    (): boolean => {
      toast.success(translate(locale, 'board.copied', { what: text }), { durationMs: 2000 });
      return true;
    },
    refused,
  );
}
