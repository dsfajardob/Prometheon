import { useState } from 'react';
import type { ReactElement } from 'react';
import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { Toaster, clearToasts } from '@prometheon/ui';
import { CardMenu, copyCardText, groupCardActions, menuPointOf, useCardMenuState } from './CardMenu';
import type { CardActionItem } from './types';

const FORBIDDEN_TOKEN_RE = /\b(?:bg|text|border|ring)-(?:zinc|slate|gray|neutral|black|white)-|#[0-9a-fA-F]{3,8}\b|\bdark:|transition-all/;

// Given out of order on purpose: the menu sorts by group and keeps the order inside one.
const ITEMS: readonly CardActionItem[] = [
  { id: 'delete', group: 'danger', label: 'Delete…', testId: 'board-delete-K-1', destructive: true },
  { id: 'edit', group: 'edit', label: 'Edit', keys: ['E'], testId: 'board-edit-K-1' },
  { id: 'copy_key', group: 'edit', label: 'Copy card key', testId: 'board-copy-key-K-1' },
  { id: 'open', group: 'open', label: 'Open card', keys: ['Enter'], testId: 'board-open-K-1' },
  { id: 'view_changes', group: 'open', label: 'View changes', keys: ['D'], testId: 'board-view-changes-K-1', disabled: true },
];

/** A card with its menu, opened by `…` or by right-click, as the Board draws it. */
function Card(props: { readonly onAction: (id: string) => void }): ReactElement {
  const menus = useCardMenuState();
  return (
    <div data-testid="board-card-K-1" tabIndex={0} onContextMenu={(e) => { menus.openAt('crd_1', menuPointOf(e)); }}>
      K-1
      <CardMenu code="K-1" items={ITEMS} onAction={props.onAction} {...menus.propsFor('crd_1')} />
    </div>
  );
}

afterEach(() => { cleanup(); clearToasts(); vi.unstubAllGlobals(); });

describe('the card actions menu (W8-BOARD §5.8)', () => {
  it('groups the items in menu order with a separator between groups, the destructive one last, keys drawn', () => {
    expect(groupCardActions(ITEMS).map((group) => group.map((i) => i.id))).toEqual([['open', 'view_changes'], ['edit', 'copy_key'], ['delete']]);
    render(<Card onAction={vi.fn()} />);
    fireEvent.click(screen.getByTestId('board-card-menu-K-1'));
    const menu = screen.getByTestId('board-card-menu-K-1-list');
    const rows = Array.from(menu.querySelectorAll('[role="menuitem"], [role="separator"]')).map((el) => el.getAttribute('data-testid') ?? 'separator');
    expect(rows).toEqual(['board-open-K-1', 'board-view-changes-K-1', 'separator', 'board-edit-K-1', 'board-copy-key-K-1', 'separator', 'board-delete-K-1']);
    expect(within(screen.getByTestId('board-edit-K-1')).getByText('E').tagName).toBe('KBD');
    expect(within(screen.getByTestId('board-open-K-1')).getByText('Enter').tagName).toBe('KBD');
    expect(screen.getByTestId('board-copy-key-K-1').querySelector('kbd')).toBeNull();
    expect(screen.getByTestId('board-delete-K-1').getAttribute('data-tone')).toBe('danger');
    expect(screen.getByTestId('board-view-changes-K-1').hasAttribute('disabled')).toBe(true);
    expect(FORBIDDEN_TOKEN_RE.test(menu.outerHTML)).toBe(false);
  });

  it('opens at the pointer on right-click with the focus on its first item; the arrows walk it', () => {
    render(<Card onAction={vi.fn()} />);
    fireEvent.contextMenu(screen.getByTestId('board-card-K-1'), { clientX: 320, clientY: 240 });
    const menu = screen.getByTestId('board-card-context-K-1');
    const anchor = document.querySelector<HTMLElement>('[data-card-menu-anchor="K-1"]');
    expect([anchor?.style.left, anchor?.style.top]).toEqual(['320px', '240px']);
    // The `…` button's own menu stays shut.
    expect(screen.queryByTestId('board-card-menu-K-1-list')).toBeNull();
    expect(document.activeElement).toBe(within(menu).getByTestId('board-open-K-1'));
    // The disabled item is passed over.
    fireEvent.keyDown(document.activeElement ?? menu, { key: 'ArrowDown' });
    expect(document.activeElement).toBe(within(menu).getByTestId('board-edit-K-1'));
    fireEvent.keyDown(document.activeElement ?? menu, { key: 'End' });
    expect(document.activeElement).toBe(within(menu).getByTestId('board-delete-K-1'));
  });

  it('Esc closes it and gives the focus back to the card', () => {
    render(<Card onAction={vi.fn()} />);
    fireEvent.contextMenu(screen.getByTestId('board-card-K-1'), { clientX: 10, clientY: 10 });
    fireEvent.keyDown(document.activeElement ?? document.body, { key: 'Escape' });
    expect(screen.queryByTestId('board-card-context-K-1')).toBeNull();
    expect(document.activeElement).toBe(screen.getByTestId('board-card-K-1'));
  });

  it('choosing an item closes the menu and runs it once', () => {
    const onAction = vi.fn();
    render(<Card onAction={onAction} />);
    fireEvent.contextMenu(screen.getByTestId('board-card-K-1'), { clientX: 10, clientY: 10 });
    fireEvent.click(screen.getByTestId('board-edit-K-1'));
    expect(onAction.mock.calls).toEqual([['edit']]);
    expect(screen.queryByTestId('board-card-context-K-1')).toBeNull();
    expect(document.activeElement).toBe(screen.getByTestId('board-card-K-1'));
    // From the `…` button too; the focus goes back to that button.
    fireEvent.click(screen.getByTestId('board-card-menu-K-1'));
    fireEvent.click(screen.getByTestId('board-copy-key-K-1'));
    expect(onAction.mock.calls).toEqual([['edit'], ['copy_key']]);
    expect(screen.queryByTestId('board-card-menu-K-1-list')).toBeNull();
    expect(document.activeElement).toBe(screen.getByTestId('board-card-menu-K-1'));
  });

  it('an arrow key on the closed `…` opens it on its first or last item', () => {
    function Lone(): ReactElement {
      const [open, setOpen] = useState(false);
      return <CardMenu code="K-1" items={ITEMS} onAction={vi.fn()} point={null} open={open} onOpenChange={setOpen} />;
    }
    render(<Lone />);
    fireEvent.keyDown(screen.getByTestId('board-card-menu-K-1'), { key: 'ArrowUp' });
    expect(document.activeElement).toBe(screen.getByTestId('board-delete-K-1'));
  });

  it('copies a card key and says which', async () => {
    const writeText = vi.fn(() => Promise.resolve());
    vi.stubGlobal('navigator', { clipboard: { writeText } });
    render(<Toaster />);
    let copied = false;
    await act(async () => { copied = await copyCardText('K-12'); });
    expect(copied).toBe(true);
    expect(writeText).toHaveBeenCalledWith('K-12');
    expect(await screen.findByText('Copied K-12')).toBeTruthy();
  });
});
