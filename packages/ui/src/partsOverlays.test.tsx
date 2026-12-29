import { useLayoutEffect, useState } from 'react';
import type { ReactElement } from 'react';
import { act, cleanup, fireEvent, render, screen, within } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { BrowseDirectoryResponse } from '@prometheon/contracts';
import { Button } from './Button';
import { DrawerShell } from './DrawerShell';
import { ErrorBanner } from './ErrorBanner';
import { ErrorBoundary, ErrorState } from './ErrorBoundary';
import { FieldErrorText } from './FieldErrorText';
import { FolderPickerModal } from './FolderPickerModal';
import {
  ActionMenu,
  AlertDialog,
  AlertDialogContent,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
  Command,
  CommandDialog,
  CommandGroup,
  CommandInput,
  CommandItem,
  CommandList,
  CommandSeparator,
  CommandShortcut,
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
  Popover,
  PopoverContent,
  PopoverTrigger,
  Tabs,
  TabsContent,
  TabsList,
  TabsTrigger,
  Toaster,
  Tooltip,
  TooltipContent,
  TooltipTrigger,
  clearToasts,
  toast,
} from './ShadcnOverlays';
import { ARMED_CONFIRM_DELAY_MS, Protected, useArmedConfirm } from './theming';

afterEach(() => {
  cleanup();
  act(() => {
    clearToasts();
  });
  vi.useRealTimers();
});

const noop = (): void => undefined;

/** The part attributes of an element, for one readable assertion. */
function partOf(element: Element | null | undefined): Record<string, string | null> {
  return {
    part: element?.getAttribute('data-part') ?? null,
    variant: element?.getAttribute('data-variant') ?? null,
    size: element?.getAttribute('data-size') ?? null,
    tone: element?.getAttribute('data-tone') ?? null,
    state: element?.getAttribute('data-state') ?? null,
  };
}

const PART = { part: null, variant: null, size: null, tone: null, state: null };

describe('tabs', () => {
  it('names the list `tabs` and each trigger `tab`; selection stays on aria-selected and the arrows still move it', () => {
    render(
      <Tabs defaultValue="logs">
        <TabsList ariaLabel="Inspector">
          <TabsTrigger value="logs">Logs</TabsTrigger>
          <TabsTrigger value="telemetry">Telemetry</TabsTrigger>
          <TabsTrigger value="config" disabled>
            Config
          </TabsTrigger>
        </TabsList>
        <TabsContent value="logs">Run started</TabsContent>
        <TabsContent value="telemetry">Tokens</TabsContent>
      </Tabs>,
    );
    expect(partOf(screen.getByRole('tablist'))).toEqual({ ...PART, part: 'tabs' });
    const [logs, telemetry, config] = screen.getAllByRole('tab');
    if (logs === undefined || telemetry === undefined || config === undefined) throw new Error('three tabs');
    for (const tab of [logs, telemetry, config]) expect(partOf(tab)).toEqual({ ...PART, part: 'tab' });
    expect(logs.getAttribute('aria-selected')).toBe('true');

    logs.focus();
    fireEvent.keyDown(logs, { key: 'ArrowRight' });
    expect(document.activeElement).toBe(telemetry);
    expect(telemetry.getAttribute('aria-selected')).toBe('true');
    expect(screen.getByRole('tabpanel').textContent).toBe('Tokens');
    fireEvent.keyDown(telemetry, { key: 'ArrowRight' }); // the disabled tab is skipped
    expect(document.activeElement).toBe(logs);
  });
});

function DialogHarness(props: { readonly alert: boolean }): ReactElement {
  const [open, setOpen] = useState(false);
  const Root = props.alert ? AlertDialog : Dialog;
  return (
    <>
      <Button testId="opener" onClick={(): void => setOpen(true)}>
        Open
      </Button>
      <Root open={open} onOpenChange={setOpen}>
        {props.alert ? (
          <AlertDialogContent testId="surface">
            <AlertDialogHeader>
              <AlertDialogTitle>Delete Deploy check?</AlertDialogTitle>
            </AlertDialogHeader>
            <AlertDialogFooter>
              <Button autoFocus testId="cancel" onClick={(): void => setOpen(false)}>
                Cancel
              </Button>
              <Button variant="danger" testId="confirm">
                Delete
              </Button>
            </AlertDialogFooter>
          </AlertDialogContent>
        ) : (
          <DialogContent testId="surface">
            <DialogHeader>
              <DialogTitle>Rename</DialogTitle>
            </DialogHeader>
            <Button testId="cancel">Cancel</Button>
            <Button testId="confirm">Save</Button>
          </DialogContent>
        )}
      </Root>
    </>
  );
}

describe('dialogs', () => {
  it('a dialog is the part `dialog`, open, on the part `scrim`, and is not protected', () => {
    render(<DialogHarness alert={false} />);
    const opener = screen.getByTestId('opener');
    opener.focus();
    fireEvent.click(opener);
    const panel = screen.getByRole('dialog');
    expect(partOf(panel)).toEqual({ ...PART, part: 'dialog', state: 'open' });
    expect(partOf(screen.getByText('Rename').parentElement)).toEqual({ ...PART, part: 'dialog-header' });
    const scrim = panel.parentElement;
    expect(partOf(scrim)).toEqual({ ...PART, part: 'scrim' });
    expect(document.querySelector('[data-protected]')).toBeNull();
    // The keys as before: focus inside, Escape closes, the focus goes back to the opener.
    expect(panel.contains(document.activeElement)).toBe(true);
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(document.activeElement).toBe(opener);
    // A click on the scrim closes a plain dialog.
    fireEvent.click(opener);
    const again = screen.getByRole('dialog').parentElement;
    if (again === null) throw new Error('no scrim');
    fireEvent.click(again);
    expect(screen.queryByRole('dialog')).toBeNull();
  });

  it('an alert dialog is guarded from its scrim down, and keeps its keys', () => {
    render(<DialogHarness alert />);
    const opener = screen.getByTestId('opener');
    opener.focus();
    fireEvent.click(opener);
    const panel = screen.getByRole('alertdialog');
    expect(partOf(panel)).toEqual({ ...PART, part: 'dialog', state: 'open' });
    expect(partOf(screen.getByText('Delete Deploy check?').parentElement)).toEqual({
      ...PART,
      part: 'dialog-header',
    });
    const scrim = panel.parentElement;
    if (scrim === null) throw new Error('no scrim');
    expect(partOf(scrim)).toEqual({ ...PART, part: 'scrim' });
    expect(scrim.getAttribute('data-protected')).toBe('guarded');
    expect(document.querySelectorAll('[data-protected]')).toHaveLength(1);
    expect(scrim.parentElement).toBe(document.body); // portaled above shell chrome, no extra wrapper element

    // The focus starts on Cancel, Tab goes round inside, the scrim does not close it, Escape does.
    const cancel = screen.getByTestId('cancel');
    const confirm = screen.getByTestId('confirm');
    expect(document.activeElement).toBe(cancel);
    confirm.focus();
    fireEvent.keyDown(confirm, { key: 'Tab' });
    expect(document.activeElement).toBe(cancel);
    fireEvent.keyDown(cancel, { key: 'Tab', shiftKey: true });
    expect(document.activeElement).toBe(confirm);
    fireEvent.click(scrim);
    expect(screen.getByRole('alertdialog')).toBe(panel);
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(screen.queryByRole('alertdialog')).toBeNull();
    expect(document.activeElement).toBe(opener);
  });

  it('an alert dialog inside a locked surface is locked', () => {
    render(
      <Protected level="locked">
        <div data-testid="notice">
          <AlertDialog open onOpenChange={noop}>
            <AlertDialogContent>
              <AlertDialogTitle>Install a plugin</AlertDialogTitle>
            </AlertDialogContent>
          </AlertDialog>
        </div>
      </Protected>,
    );
    expect(screen.getByRole('alertdialog').parentElement?.getAttribute('data-protected')).toBe('locked');
  });

  it('the command dialog tags command, command-input focus state, menu-label, kbd shortcut, and still filters', () => {
    render(
      <CommandDialog open onOpenChange={noop} title="Search" testId="palette">
        <CommandInput placeholder="Search" testId="query" />
        <CommandList>
          <CommandGroup heading="Navigate">
            <CommandItem keywords={['home']} onSelect={noop} testId="home">
              Home
              <CommandShortcut>⌘H</CommandShortcut>
            </CommandItem>
            <CommandSeparator />
            <CommandItem keywords={['flows']} onSelect={noop} testId="flows">
              Flows
            </CommandItem>
          </CommandGroup>
        </CommandList>
      </CommandDialog>,
    );
    const panel = screen.getByTestId('palette');
    expect(partOf(panel)).toEqual({ ...PART, part: 'dialog', state: 'open' });
    expect(partOf(panel.parentElement)).toEqual({ ...PART, part: 'scrim' });
    expect(panel.closest('[data-protected]')).toBeNull();
    expect(panel.querySelector('[data-part="command"]')).not.toBeNull();
    const input = screen.getByTestId('query');
    expect(document.activeElement).toBe(input);
    expect(partOf(input.parentElement)).toEqual({ ...PART, part: 'command-input', state: 'focus' });
    fireEvent.blur(input);
    expect(partOf(input.parentElement)).toEqual({ ...PART, part: 'command-input' });
    fireEvent.focus(input);
    expect(partOf(input.parentElement)).toEqual({ ...PART, part: 'command-input', state: 'focus' });
    expect(partOf(screen.getByText('Navigate'))).toEqual({ ...PART, part: 'menu-label' });
    const shortcut = screen.getByText('⌘H');
    expect(shortcut.tagName).toBe('KBD');
    expect(partOf(shortcut)).toEqual({ ...PART, part: 'kbd' });
    expect(partOf(screen.getByTestId('home'))).toEqual({ ...PART, part: 'menu-item', tone: 'neutral' });
    expect(partOf(screen.getByRole('separator'))).toEqual({ ...PART, part: 'separator', variant: 'horizontal' });
    fireEvent.change(input, { target: { value: 'flo' } });
    expect(screen.queryByTestId('home')).toBeNull();
    expect(screen.getByTestId('flows')).toBeDefined();
  });

  it('a standalone Command carries the command part and its input starts unfocused when autoFocus is false', () => {
    render(
      <Command testId="cmd">
        <CommandInput autoFocus={false} testId="cmd-input" />
      </Command>,
    );
    expect(partOf(screen.getByTestId('cmd'))).toEqual({ ...PART, part: 'command' });
    expect(partOf(screen.getByTestId('cmd-input').parentElement)).toEqual({ ...PART, part: 'command-input' });
  });
});

describe('popover and menus', () => {
  it('a popover is a part only while open; its trigger is a button of its variant', () => {
    render(
      <>
        <Popover>
          <PopoverTrigger testId="trigger">Talk lines</PopoverTrigger>
          <PopoverContent testId="content">Who may talk</PopoverContent>
        </Popover>
        <Popover>
          <PopoverTrigger variant="ghost" testId="ghost">
            More
          </PopoverTrigger>
        </Popover>
        <span data-testid="outside">outside</span>
      </>,
    );
    const trigger = screen.getByTestId('trigger');
    expect(partOf(trigger)).toEqual({ ...PART, part: 'button', variant: 'secondary', size: 'md' });
    expect(partOf(screen.getByTestId('ghost'))).toEqual({ ...PART, part: 'button', variant: 'ghost', size: 'sm' });
    expect(document.querySelector('[data-part="popover"]')).toBeNull();

    fireEvent.click(trigger);
    expect(trigger.getAttribute('aria-expanded')).toBe('true');
    expect(partOf(screen.getByTestId('content'))).toEqual({ ...PART, part: 'popover', state: 'open' });
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(screen.queryByTestId('content')).toBeNull();
    fireEvent.click(trigger);
    fireEvent.mouseDown(screen.getByTestId('outside'));
    expect(screen.queryByTestId('content')).toBeNull();
  });

  it('a dropdown menu is the part `menu`; its items say their tone; choosing one gives the focus to the trigger', () => {
    const onDelete = vi.fn();
    render(
      <DropdownMenu>
        <DropdownMenuTrigger testId="trigger">Actions</DropdownMenuTrigger>
        <DropdownMenuContent testId="menu">
          <DropdownMenuLabel>Flow</DropdownMenuLabel>
          <DropdownMenuItem testId="rename">Rename</DropdownMenuItem>
          <DropdownMenuItem testId="export" disabled>
            Export
          </DropdownMenuItem>
          <DropdownMenuSeparator />
          <DropdownMenuItem testId="delete" destructive onSelect={onDelete}>
            Delete
          </DropdownMenuItem>
        </DropdownMenuContent>
      </DropdownMenu>,
    );
    const trigger = screen.getByTestId('trigger');
    fireEvent.click(trigger);
    const menu = screen.getByTestId('menu');
    expect(partOf(menu)).toEqual({ ...PART, part: 'menu', state: 'open' });
    expect(partOf(within(menu).getByText('Flow'))).toEqual({ ...PART, part: 'menu-label' });
    expect(partOf(screen.getByTestId('rename'))).toEqual({ ...PART, part: 'menu-item', tone: 'neutral' });
    expect(partOf(screen.getByTestId('delete'))).toEqual({ ...PART, part: 'menu-item', tone: 'danger' });
    expect(screen.getByTestId('export').hasAttribute('disabled')).toBe(true);
    expect(partOf(within(menu).getByRole('separator'))).toEqual({ ...PART, part: 'separator', variant: 'horizontal' });

    fireEvent.click(screen.getByTestId('delete'));
    expect(onDelete).toHaveBeenCalledTimes(1);
    expect(screen.queryByTestId('menu')).toBeNull();
    expect(document.activeElement).toBe(trigger);
  });

  it('an action menu: an icon button that says it is open, and a `menu`', () => {
    render(
      <ActionMenu ariaLabel="More actions for Deploy check" testId="more" contentTestId="more-menu">
        <DropdownMenuItem>Duplicate</DropdownMenuItem>
      </ActionMenu>,
    );
    const trigger = screen.getByTestId('more');
    expect(partOf(trigger)).toEqual({ ...PART, part: 'button', variant: 'ghost', size: 'icon-sm' });
    expect(trigger.getAttribute('aria-expanded')).toBe('false');
    fireEvent.click(trigger);
    expect(trigger.getAttribute('aria-expanded')).toBe('true');
    expect(partOf(screen.getByTestId('more-menu'))).toEqual({ ...PART, part: 'menu', state: 'open' });
    expect(screen.getByRole('menu')).toBeDefined();
  });
});

describe('tooltip, toast and drawer', () => {
  it('a tooltip is the part `tooltip` while it shows', () => {
    render(
      <Tooltip>
        <TooltipTrigger>
          <Button testId="anchor">Repeat</Button>
        </TooltipTrigger>
        <TooltipContent>Runs every step again</TooltipContent>
      </Tooltip>,
    );
    expect(screen.queryByRole('tooltip')).toBeNull();
    fireEvent.focus(screen.getByTestId('anchor'));
    expect(partOf(screen.getByRole('tooltip'))).toEqual({ ...PART, part: 'tooltip' });
    fireEvent.blur(screen.getByTestId('anchor'));
    expect(screen.queryByRole('tooltip')).toBeNull();
  });

  it('a toast is the part `toast` with its tone; an error toast is the tone danger', () => {
    render(<Toaster />);
    act(() => {
      toast('Template available', { durationMs: 0 });
      toast.success('Saved', { durationMs: 0 });
      toast.warning('Waiting', { durationMs: 0 });
      toast.error('Stopped', { durationMs: 0 });
    });
    const toasts = [...document.querySelectorAll('[role="status"]')];
    expect(toasts.map((element) => partOf(element))).toEqual([
      { ...PART, part: 'toast', tone: 'info' },
      { ...PART, part: 'toast', tone: 'success' },
      { ...PART, part: 'toast', tone: 'warning' },
      { ...PART, part: 'toast', tone: 'danger' },
    ]);
  });

  it('a drawer is the part `drawer`, open, docked or over the page', () => {
    render(
      <>
        <DrawerShell title="Docked" testId="docked" onClose={noop}>
          x
        </DrawerShell>
        <DrawerShell title="Over" testId="over" onClose={noop} overlay>
          y
        </DrawerShell>
      </>,
    );
    expect(partOf(screen.getByTestId('docked'))).toEqual({ ...PART, part: 'drawer', variant: 'inline', state: 'open' });
    expect(partOf(screen.getByTestId('over'))).toEqual({ ...PART, part: 'drawer', variant: 'overlay', state: 'open' });
    expect(document.querySelector('[data-protected]')).toBeNull();
  });
});

const LISTING: BrowseDirectoryResponse = {
  current_path: '/home/capture/work',
  parent_path: '/home/capture',
  is_writable_on_disk: true,
  shortcuts: [
    { label: 'Home', path: '/home/capture' },
    { label: 'Work', path: '/home/capture/work' },
  ],
  entries: [
    { name: 'site', path: '/home/capture/work/site', is_writable_on_disk: true, git_branch: 'main', is_hidden: false },
    { name: 'archive', path: '/home/capture/work/archive', is_writable_on_disk: false, is_hidden: false },
  ],
};

describe('folder picker', () => {
  it('is a dialog on a scrim, with fields, rows that say selected and current, and pills', async () => {
    render(
      <FolderPickerModal
        isOpen
        initialPath="/home/capture/work"
        onBrowse={(): Promise<BrowseDirectoryResponse> => Promise.resolve(LISTING)}
        onCreateFolder={(): Promise<BrowseDirectoryResponse> => Promise.resolve(LISTING)}
        onSelect={noop}
        onClose={noop}
      />,
    );
    await screen.findByText('site');
    const panel = screen.getByTestId('folder-picker-modal');
    expect(partOf(panel)).toEqual({ ...PART, part: 'dialog', state: 'open' });
    expect(partOf(panel.parentElement)).toEqual({ ...PART, part: 'scrim' });
    expect(partOf(screen.getByTestId('folder-picker-path-input'))).toEqual({ ...PART, part: 'field', size: 'md' });
    expect(partOf(screen.getByTestId('folder-picker-filter'))).toEqual({ ...PART, part: 'field', size: 'sm' });
    expect(partOf(screen.getByTestId('folder-picker-show-hidden'))).toEqual({ ...PART, part: 'checkbox' });
    expect(partOf(screen.getByRole('button', { name: 'Work' }))).toEqual({ ...PART, part: 'row', state: 'current' });
    expect(partOf(screen.getByRole('button', { name: 'Home' }))).toEqual({ ...PART, part: 'row' });
    expect(partOf(screen.getByText('main'))).toEqual({ ...PART, part: 'pill', tone: 'neutral' });

    const site = screen.getByText('site').closest('[aria-pressed]');
    expect(partOf(site)).toEqual({ ...PART, part: 'row' });
    if (site === null) throw new Error('no row');
    fireEvent.click(site);
    expect(partOf(site)).toEqual({ ...PART, part: 'row', state: 'selected' });
    expect(partOf(within(panel).getByTestId('folder-picker-enter-site'))).toEqual({ ...PART, part: 'button', variant: 'ghost' });
    expect(document.querySelector('[data-protected]')).toBeNull();
  });
});

describe('guarded surfaces render guarded on every path that draws', () => {
  it('ErrorBanner: nothing without messages; otherwise its alert, marked in place', () => {
    const empty = render(<ErrorBanner messages={[]} />);
    expect(empty.container.innerHTML).toBe('');
    empty.unmount();

    render(
      <section data-testid="list" className="space-y-4">
        <ErrorBanner messages={['The folder is read-only.']} onDismiss={noop} testId="banner" />
        <p>Next</p>
      </section>,
    );
    const banner = screen.getByTestId('banner');
    expect(banner.getAttribute('role')).toBe('alert');
    expect(banner.getAttribute('data-protected')).toBe('guarded');
    expect(partOf(banner)).toEqual({ ...PART, part: 'alert', tone: 'danger' });
    expect(banner.parentElement).toBe(screen.getByTestId('list'));
  });

  it('FieldErrorText: nothing for no message or a blank one; otherwise its alert, marked in place', () => {
    for (const message of [undefined, null, '', '   ']) {
      const { container, unmount } = render(<FieldErrorText message={message} />);
      expect(container.innerHTML).toBe('');
      unmount();
    }
    render(
      <div data-testid="field">
        <FieldErrorText id="name-error" message="  Remove the key from the field. " testId="error" />
      </div>,
    );
    const error = screen.getByTestId('error');
    expect(error.getAttribute('data-protected')).toBe('guarded');
    expect(error.getAttribute('role')).toBe('alert');
    expect(error.id).toBe('name-error');
    expect(error.textContent).toBe('Remove the key from the field.');
    expect(error.parentElement).toBe(screen.getByTestId('field'));
  });

  it('ErrorState: guarded through a box-less wrapper around its empty state', () => {
    const onRetry = vi.fn();
    render(
      <div data-testid="region" className="flex flex-col">
        <ErrorState onRetry={onRetry} page />
      </div>,
    );
    const state = screen.getByTestId('error-state');
    const wrapper = state.parentElement;
    expect(wrapper?.getAttribute('data-protected')).toBe('guarded');
    expect(wrapper?.className).toBe('contents');
    expect(wrapper?.parentElement).toBe(screen.getByTestId('region'));
    fireEvent.click(screen.getByRole('button', { name: 'Try again' }));
    expect(onRetry).toHaveBeenCalledTimes(1);
  });

  it('ErrorBoundary: its children unmarked; a crash shows the guarded crash screen, not a blank app', () => {
    const quiet = vi.spyOn(console, 'error').mockImplementation(() => undefined);
    let broken = true;
    function Screen(): ReactElement {
      if (broken) throw new Error('stand-in crash');
      return <p data-testid="screen">Back</p>;
    }
    try {
      const fine = render(
        <ErrorBoundary onHome={noop}>
          <p data-testid="child">Fine</p>
        </ErrorBoundary>,
      );
      expect(screen.getByTestId('child').closest('[data-protected]')).toBeNull();
      fine.unmount();

      // With no boundary above it: a fallback that threw would leave the root empty.
      const onHome = vi.fn();
      const { container } = render(
        <ErrorBoundary onHome={onHome} testId="page-boundary">
          <Screen />
        </ErrorBoundary>,
      );
      const fallback = screen.getByTestId('page-boundary');
      expect(container.contains(fallback)).toBe(true);
      expect(fallback.parentElement?.getAttribute('data-protected')).toBe('guarded');
      expect(screen.getByRole('button', { name: 'Try again' })).toBeDefined();

      // Inside another boundary, the inner one keeps the crash to itself.
      cleanup();
      render(
        <ErrorBoundary onHome={noop} testId="outer-boundary">
          <section>
            <ErrorBoundary onHome={onHome} testId="inner-boundary">
              <Screen />
            </ErrorBoundary>
          </section>
        </ErrorBoundary>,
      );
      expect(screen.queryByTestId('outer-boundary')).toBeNull();
      expect(screen.getByTestId('inner-boundary').closest('[data-protected="guarded"]')).not.toBeNull();

      // Try again draws the screen again once it works.
      broken = false;
      fireEvent.click(screen.getByRole('button', { name: 'Try again' }));
      expect(screen.getByTestId('screen').closest('[data-protected]')).toBeNull();
    } finally {
      quiet.mockRestore();
    }
  });
});

function wait(ms: number): void {
  act(() => {
    vi.advanceTimersByTime(ms);
  });
}

describe('useArmedConfirm hardening', () => {
  it('an item or an element with a string `key` is no key press: an unarmed guard drops it', () => {
    vi.useFakeTimers();
    const onPick = vi.fn();
    const pressed = vi.fn();
    function Picker(): ReactElement {
      const { guard } = useArmedConfirm('plugin-a');
      const pick = guard(onPick);
      const key = guard(pressed);
      return (
        <>
          <button type="button" onClick={(): void => pick({ key: 'install', label: 'Install' })}>
            Item
          </button>
          <button type="button" onClick={(): void => pick(<span key="install" />)}>
            Element
          </button>
          <input aria-label="Name" onKeyDown={key} />
        </>
      );
    }
    render(<Picker />);
    fireEvent.click(screen.getByRole('button', { name: 'Item' }));
    fireEvent.click(screen.getByRole('button', { name: 'Element' }));
    expect(onPick).not.toHaveBeenCalled();
    // A real key that does not activate still passes untouched.
    expect(fireEvent.keyDown(screen.getByRole('textbox'), { key: 'Tab' })).toBe(true);
    expect(pressed).toHaveBeenCalledTimes(1);

    wait(ARMED_CONFIRM_DELAY_MS);
    fireEvent.click(screen.getByRole('button', { name: 'Item' }));
    expect(onPick).toHaveBeenCalledWith({ key: 'install', label: 'Install' });
  });

  it('a new subject is disarmed in the commit that draws it, before any passive effect', () => {
    vi.useFakeTimers();
    const onConfirm = vi.fn<(subject: string) => void>();
    function Install(props: { readonly subject: string }): ReactElement {
      const { armed, guard } = useArmedConfirm(props.subject);
      const { subject } = props;
      // A click that lands after React commits the new subject and before its passive cleanup:
      // sent from a layout effect of that same commit.
      useLayoutEffect(() => {
        const click = new MouseEvent('click', { cancelable: true });
        guard((event: MouseEvent): void => {
          if (event === click) onConfirm(subject);
        })(click);
      }, [guard, subject]);
      return (
        <button type="button" data-testid="install" data-armed={String(armed)} onClick={guard(() => onConfirm(subject))}>
          Install {subject}
        </button>
      );
    }
    const { rerender } = render(<Install subject="plugin-a" />);
    wait(ARMED_CONFIRM_DELAY_MS);
    expect(screen.getByTestId('install').getAttribute('data-armed')).toBe('true');

    rerender(<Install subject="plugin-b" />);
    expect(onConfirm).not.toHaveBeenCalled();
    expect(screen.getByTestId('install').getAttribute('data-armed')).toBe('false');
    fireEvent.click(screen.getByTestId('install'));
    expect(onConfirm).not.toHaveBeenCalled();

    wait(ARMED_CONFIRM_DELAY_MS);
    fireEvent.click(screen.getByTestId('install'));
    expect(onConfirm).toHaveBeenCalledWith('plugin-b');
    expect(onConfirm).toHaveBeenCalledTimes(1);
  });
});
