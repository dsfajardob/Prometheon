import { useState } from 'react';
import type { ReactElement } from 'react';
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type {
  BrowseDirectoryResponse,
  CompiledThemePack,
  PluginSettingField,
  ThemeSlotValues,
  Value,
} from '@prometheon/contracts';
import { Button } from './Button';
import { DrawerShell } from './DrawerShell';
import { FolderPickerModal } from './FolderPickerModal';
import { PageContainer, PageHeader } from './PageLayout';
import { PluginSettingsForm } from './PluginSettingsForm';
import { Input, Textarea } from './ShadcnInputs';
import { ResizableHandle } from './ShadcnLayout';
import {
  ActionMenu,
  AlertDialog,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogTitle,
  Command,
  CommandInput,
  CommandItem,
  CommandList,
  Dialog,
  DialogContent,
  DialogDescription,
  DialogTitle,
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
  Popover,
  PopoverContent,
  PopoverTrigger,
} from './ShadcnOverlays';
import { Switch } from './Switch';
import { placeFloating } from './floating';
import { Protected, clearActiveThemePack, setActiveThemePack } from './theming';

function makePack(slots: Partial<ThemeSlotValues>): CompiledThemePack {
  return {
    id: 'p13-test-pack',
    version: '1.0.0',
    modes: ['light', 'dark'],
    compiled_hash: 'h_p13',
    stylesheet: '',
    runtime: { slots },
  };
}

const SAMPLE_DIR: BrowseDirectoryResponse = {
  current_path: '/work/app',
  parent_path: '/work',
  is_writable_on_disk: true,
  shortcuts: [{ label: 'Work', path: '/work' }],
  entries: [
    {
      name: 'src',
      path: '/work/app/src',
      is_writable_on_disk: true,
      is_hidden: false,
    },
  ],
};

beforeEach(() => {
  localStorage.clear();
  clearActiveThemePack();
});

afterEach(() => {
  cleanup();
  localStorage.clear();
  clearActiveThemePack();
});

describe('P13 Dialog and AlertDialog portaling, aria-describedby, and placement', () => {
  it('portals Dialog and AlertDialog directly to document.body outside clipped ancestors', () => {
    render(
      <div data-testid="clipped-main" className="relative z-0 isolate overflow-hidden">
        <Dialog open onOpenChange={vi.fn()}>
          <DialogContent testId="portaled-dialog">
            <DialogTitle>Project Settings</DialogTitle>
          </DialogContent>
        </Dialog>
        <AlertDialog open onOpenChange={vi.fn()}>
          <AlertDialogContent testId="portaled-alert">
            <AlertDialogTitle>Delete Project</AlertDialogTitle>
            <AlertDialogDescription>This removes local metadata.</AlertDialogDescription>
          </AlertDialogContent>
        </AlertDialog>
      </div>,
    );

    const clipped = screen.getByTestId('clipped-main');
    const dialog = screen.getByTestId('portaled-dialog');
    const alertDialog = screen.getByTestId('portaled-alert');

    expect(clipped.contains(dialog)).toBe(false);
    expect(clipped.contains(alertDialog)).toBe(false);
    expect(dialog.parentElement?.parentElement).toBe(document.body);
    expect(alertDialog.parentElement?.parentElement).toBe(document.body);
    expect(dialog.className).toContain('overscroll-contain');
    expect(dialog.parentElement?.className).toContain('overscroll-contain');
  });

  it('preserves data-protected="locked" on a portaled Dialog inside <Protected level="locked">', () => {
    render(
      <Protected level="locked" as="div">
        <Dialog open onOpenChange={vi.fn()}>
          <DialogContent testId="locked-dialog">
            <DialogTitle>Install notice</DialogTitle>
          </DialogContent>
        </Dialog>
      </Protected>,
    );

    const dialog = screen.getByTestId('locked-dialog');
    expect(dialog.parentElement?.parentElement).toBe(document.body);
    expect(dialog.closest('[data-protected]')?.getAttribute('data-protected')).toBe('locked');
  });

  it('wires aria-describedby only when DialogDescription is mounted and clears it on unmount', () => {
    function Harness(props: { readonly showDesc: boolean }): ReactElement {
      return (
        <Dialog open onOpenChange={vi.fn()}>
          <DialogContent testId="desc-dialog">
            <DialogTitle>Title</DialogTitle>
            {props.showDesc ? <DialogDescription>Helpful context</DialogDescription> : null}
          </DialogContent>
        </Dialog>
      );
    }

    const { rerender } = render(<Harness showDesc={false} />);
    const dialog = screen.getByTestId('desc-dialog');
    expect(dialog.getAttribute('aria-describedby')).toBeNull();

    rerender(<Harness showDesc={true} />);
    const desc = screen.getByText('Helpful context');
    expect(desc.id.length).toBeGreaterThan(0);
    expect(dialog.getAttribute('aria-describedby')).toBe(desc.id);

    rerender(<Harness showDesc={false} />);
    expect(dialog.getAttribute('aria-describedby')).toBeNull();
  });

  it('applies responsive top-placement padding and viewport-bounded max-height', () => {
    act(() => {
      setActiveThemePack(makePack({ 'dialog.placement': 'top' }));
    });
    render(
      <Dialog open onOpenChange={vi.fn()}>
        <DialogContent testId="top-dialog">
          <DialogTitle>Top</DialogTitle>
        </DialogContent>
      </Dialog>,
    );
    const dialog = screen.getByTestId('top-dialog');
    expect(dialog.parentElement?.className).toContain('pt-4 sm:pt-12 lg:pt-16');
    expect(dialog.className).toContain('max-h-[calc(100dvh-2rem)]');
  });
});

describe('P13 FolderPickerModal migrated onto Dialog', () => {
  it('portals to document.body, traps focus, returns focus to opener, and lets Escape close inline new-folder first', async () => {
    function Harness(): ReactElement {
      const [open, setOpen] = useState(false);
      return (
        <>
          <Button testId="open-picker" onClick={(): void => setOpen(true)}>
            Browse
          </Button>
          <FolderPickerModal
            isOpen={open}
            title="Choose workspace"
            initialPath="/work/app"
            onBrowse={(): Promise<BrowseDirectoryResponse> => Promise.resolve(SAMPLE_DIR)}
            onCreateFolder={(): Promise<BrowseDirectoryResponse> => Promise.resolve(SAMPLE_DIR)}
            onSelect={vi.fn()}
            onClose={(): void => setOpen(false)}
          />
        </>
      );
    }

    render(<Harness />);
    const opener = screen.getByTestId('open-picker');
    opener.focus();
    fireEvent.click(opener);

    const modal = await screen.findByTestId('folder-picker-modal');
    await screen.findByText('src');
    expect(modal.parentElement?.parentElement).toBe(document.body);
    expect(modal.contains(document.activeElement)).toBe(true);

    // Open inline new-folder input: Escape closes only the inline input, not the modal.
    fireEvent.click(screen.getByTestId('folder-picker-new-folder-toggle'));
    const newFolderInput = screen.getByTestId('folder-picker-new-folder-input');
    newFolderInput.focus();
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(screen.queryByTestId('folder-picker-new-folder-input')).toBeNull();
    expect(screen.getByTestId('folder-picker-modal')).toBeTruthy();

    // Next Escape closes the modal and returns focus to the opener.
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(screen.queryByTestId('folder-picker-modal')).toBeNull();
    expect(document.activeElement).toBe(opener);
  });
});

describe('P13 Popover floating placement and DropdownMenu roving focus', () => {
  it('computes align="end" and side="end" coordinates clamped to viewport in placeFloating', () => {
    const view = { width: 800, height: 600 };
    expect(
      placeFloating({ top: 40, left: 600, width: 100, height: 32 }, { width: 220, height: 140 }, view, 'below', 6, false, 'end'),
    ).toEqual({ top: 78, left: 480 });
    expect(
      placeFloating({ top: 520, left: 600, width: 100, height: 32 }, { width: 220, height: 140 }, view, 'below', 6, false, 'end'),
    ).toEqual({ top: 374, left: 480 });
    expect(
      placeFloating({ top: 100, left: 60, width: 48, height: 48 }, { width: 180, height: 120 }, view, 'end', 6, false),
    ).toEqual({ top: 100, left: 114 });
  });

  it('positions PopoverContent with fixed floating style, viewport scroll caps, and Escape focus-return', () => {
    render(
      <>
        <Popover>
          <PopoverTrigger testId="pop-trigger">Options</PopoverTrigger>
          <PopoverContent align="end" testId="pop-surface">
            <Button testId="pop-inside-btn">Inside</Button>
          </PopoverContent>
        </Popover>
        <button type="button" data-testid="pop-outside">
          Outside
        </button>
      </>,
    );

    const trigger = screen.getByTestId('pop-trigger');
    trigger.focus();
    fireEvent.click(trigger);

    const surface = screen.getByTestId('pop-surface');
    expect(surface.style.position).toBe('fixed');
    expect(surface.className).toContain('overflow-y-auto');
    expect(surface.className).toContain('overscroll-contain');
    expect(surface.className).toContain('max-h-[min(24rem,calc(100dvh-2rem))]');

    // Clicking inside does not dismiss the popover.
    const insideBtn = screen.getByTestId('pop-inside-btn');
    fireEvent.mouseDown(insideBtn);
    expect(screen.getByTestId('pop-surface')).toBeTruthy();

    // Pressing Escape while focused inside closes and returns focus to trigger.
    insideBtn.focus();
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(screen.queryByTestId('pop-surface')).toBeNull();
    expect(document.activeElement).toBe(trigger);
  });

  it('supports ArrowDown, ArrowUp, Home, End roving focus skipping disabled items in DropdownMenu and ActionMenu', () => {
    render(
      <>
        <DropdownMenu>
          <DropdownMenuTrigger testId="dd-trigger">Menu</DropdownMenuTrigger>
          <DropdownMenuContent testId="dd-content">
            <DropdownMenuItem testId="dd-1">One</DropdownMenuItem>
            <DropdownMenuItem testId="dd-2" disabled>
              Two
            </DropdownMenuItem>
            <DropdownMenuItem testId="dd-3">Three</DropdownMenuItem>
            <DropdownMenuItem testId="dd-4">Four</DropdownMenuItem>
          </DropdownMenuContent>
        </DropdownMenu>
        <ActionMenu ariaLabel="Row actions" testId="act-trigger" contentTestId="act-content">
          <DropdownMenuItem testId="act-1">Edit</DropdownMenuItem>
          <DropdownMenuItem testId="act-2" disabled>
            Locked
          </DropdownMenuItem>
          <DropdownMenuItem testId="act-3">Remove</DropdownMenuItem>
        </ActionMenu>
      </>,
    );

    const ddTrigger = screen.getByTestId('dd-trigger');
    fireEvent.click(ddTrigger);
    const ddContent = screen.getByTestId('dd-content');
    const dd1 = screen.getByTestId('dd-1');
    const dd3 = screen.getByTestId('dd-3');
    const dd4 = screen.getByTestId('dd-4');

    fireEvent.keyDown(ddContent, { key: 'ArrowDown' });
    expect(document.activeElement).toBe(dd1);
    // Skips disabled dd-2.
    fireEvent.keyDown(dd1, { key: 'ArrowDown' });
    expect(document.activeElement).toBe(dd3);
    fireEvent.keyDown(dd3, { key: 'End' });
    expect(document.activeElement).toBe(dd4);
    // Wraps from last -> first.
    fireEvent.keyDown(dd4, { key: 'ArrowDown' });
    expect(document.activeElement).toBe(dd1);
    // Wraps from first -> last.
    fireEvent.keyDown(dd1, { key: 'ArrowUp' });
    expect(document.activeElement).toBe(dd4);
    fireEvent.keyDown(dd4, { key: 'Home' });
    expect(document.activeElement).toBe(dd1);

    fireEvent.keyDown(window, { key: 'Escape' });
    expect(screen.queryByTestId('dd-content')).toBeNull();
    expect(document.activeElement).toBe(ddTrigger);

    // ActionMenu opens via ArrowDown on trigger and supports roving focus.
    const actTrigger = screen.getByTestId('act-trigger');
    actTrigger.focus();
    fireEvent.keyDown(actTrigger, { key: 'ArrowDown' });
    const actContent = screen.getByTestId('act-content');
    fireEvent.keyDown(actContent, { key: 'ArrowUp' });
    expect(document.activeElement).toBe(screen.getByTestId('act-3'));
    fireEvent.keyDown(screen.getByTestId('act-3'), { key: 'ArrowUp' });
    expect(document.activeElement).toBe(screen.getByTestId('act-1'));
  });
});

describe('P13 DrawerShell and ResizableHandle keyboard resize', () => {
  it('supports keyboard ArrowLeft/ArrowRight/Home/End resizing and persists width in DrawerShell', () => {
    const key = 'test.p13.drawer.width';
    render(
      <DrawerShell
        title="Inspector"
        testId="kb-drawer"
        defaultWidth={400}
        minWidth={320}
        maxWidth={520}
        storageKey={key}
        onClose={vi.fn()}
      >
        Body
      </DrawerShell>,
    );

    const drawer = screen.getByTestId('kb-drawer');
    const handle = screen.getByTestId('drawer-resize-handle');
    expect(handle.getAttribute('tabindex')).toBe('0');
    expect(handle.getAttribute('aria-valuemin')).toBe('320');
    expect(handle.getAttribute('aria-valuemax')).toBe('520');
    expect(handle.getAttribute('aria-valuenow')).toBe('400');

    // Right-docked drawer: ArrowLeft widens (+16px), ArrowRight narrows (-16px).
    fireEvent.keyDown(handle, { key: 'ArrowLeft' });
    expect(drawer.style.width).toBe('416px');
    expect(handle.getAttribute('aria-valuenow')).toBe('416');
    expect(localStorage.getItem(key)).toBe('416');

    fireEvent.keyDown(handle, { key: 'ArrowRight' });
    expect(drawer.style.width).toBe('400px');

    fireEvent.keyDown(handle, { key: 'End' });
    expect(drawer.style.width).toBe('520px');

    fireEvent.keyDown(handle, { key: 'Home' });
    expect(drawer.style.width).toBe('320px');
    expect(drawer.querySelector('.overscroll-contain')).not.toBeNull();
  });

  it('supports keyboard Arrow deltas on ResizableHandle in both orientations', () => {
    const onDelta = vi.fn<(deltaPx: number) => void>();
    const { rerender } = render(
      <ResizableHandle
        orientation="vertical"
        onDelta={onDelta}
        ariaLabel="Resize pane"
        valueMin={200}
        valueMax={600}
        valueNow={350}
      />,
    );

    const handle = screen.getByRole('separator', { name: 'Resize pane' });
    expect(handle.getAttribute('tabindex')).toBe('0');
    expect(handle.getAttribute('aria-valuenow')).toBe('350');
    fireEvent.keyDown(handle, { key: 'ArrowLeft' });
    fireEvent.keyDown(handle, { key: 'ArrowRight', shiftKey: true });
    expect(onDelta.mock.calls).toEqual([[-16], [48]]);

    onDelta.mockClear();
    rerender(<ResizableHandle orientation="horizontal" onDelta={onDelta} />);
    const horizontal = screen.getByRole('separator');
    fireEvent.keyDown(horizontal, { key: 'ArrowUp' });
    fireEvent.keyDown(horizontal, { key: 'ArrowDown' });
    expect(onDelta.mock.calls).toEqual([[-16], [16]]);
  });
});

describe('P13 PageLayout width slot, PageHeader narrow wrap, Switch, and input/button tokens', () => {
  it('wires PageContainer to the page.width theme slot while letting explicit width override it', () => {
    const { rerender } = render(
      <PageContainer testId="page-col">
        <PageHeader
          title="Home"
          titleTestId="home-title"
          actions={<Button testId="home-action">New Session</Button>}
        />
      </PageContainer>,
    );

    expect(screen.getByTestId('page-col').className).toContain('max-w-5xl');
    const titleBlock = screen.getByTestId('home-title').parentElement?.parentElement;
    expect(titleBlock?.className).toContain('min-w-[min(10rem,100%)]');

    act(() => {
      setActiveThemePack(makePack({ 'page.width': 'wide' }));
    });
    expect(screen.getByTestId('page-col').className).toContain('max-w-7xl');

    act(() => {
      setActiveThemePack(makePack({ 'page.width': 'full' }));
    });
    expect(screen.getByTestId('page-col').className).toContain('max-w-none');

    rerender(
      <PageContainer width="default" testId="page-col">
        Content
      </PageContainer>,
    );
    expect(screen.getByTestId('page-col').className).toContain('max-w-5xl');
  });

  it('renders Switch and PluginSettingsForm booleans with switch and switch-thumb contract parts', () => {
    const onChecked = vi.fn<(next: boolean) => void>();
    render(<Switch checked={false} onCheckedChange={onChecked} ariaLabel="Enable sync" testId="sw" />);

    const sw = screen.getByTestId('sw');
    expect(sw.getAttribute('role')).toBe('switch');
    expect(sw.getAttribute('aria-checked')).toBe('false');
    expect(sw.getAttribute('data-part')).toBe('switch');
    const thumb = sw.querySelector('[data-part="switch-thumb"]');
    expect(thumb).not.toBeNull();
    fireEvent.click(sw);
    expect(onChecked).toHaveBeenCalledWith(true);

    const onSettingChange = vi.fn<(key: string, value: Value) => void>();
    const schema: readonly PluginSettingField[] = [
      { key: 'auto_index', label: 'Auto index', field_type: 'boolean', default_value: true },
    ];
    render(
      <PluginSettingsForm
        schema={schema}
        values={{ auto_index: true }}
        onChange={onSettingChange}
      />,
    );
    const formSwitch = screen.getByTestId('plugin-setting-auto_index');
    expect(formSwitch.getAttribute('data-part')).toBe('switch');
    expect(formSwitch.getAttribute('data-state')).toBe('checked');
    const formThumb = formSwitch.querySelector('[data-part="switch-thumb"]');
    expect(formThumb?.getAttribute('data-state')).toBe('checked');
    fireEvent.click(formSwitch);
    expect(onSettingChange).toHaveBeenCalledWith('auto_index', false);
  });

  it('removes hardcoded Button duration-150, forwards Input autocomplete/spellcheck, and hardens CommandInput', () => {
    render(
      <>
        <Button testId="semantic-btn">Run</Button>
        <Input testId="semantic-input" autoComplete="off" spellCheck={false} />
        <Textarea testId="semantic-textarea" spellCheck={false} />
        <Command>
          <CommandInput testId="cmd-search" placeholder="Find action" />
          <CommandList>
            <CommandItem onSelect={vi.fn()} testId="cmd-item">
              Open
            </CommandItem>
          </CommandList>
        </Command>
      </>,
    );

    expect(screen.getByTestId('semantic-btn').className).not.toContain('duration-150');
    expect(screen.getByTestId('semantic-input').getAttribute('autocomplete')).toBe('off');
    expect(screen.getByTestId('semantic-input').getAttribute('spellcheck')).toBe('false');
    expect(screen.getByTestId('semantic-textarea').getAttribute('spellcheck')).toBe('false');

    const cmdSearch = screen.getByTestId('cmd-search');
    expect(cmdSearch.getAttribute('aria-label')).toBe('Find action');
    expect(cmdSearch.getAttribute('autocomplete')).toBe('off');
    expect(cmdSearch.getAttribute('spellcheck')).toBe('false');
    expect(screen.getByRole('listbox').className).toContain('overscroll-contain');
    expect(screen.getByTestId('cmd-item').className).toContain('focus-visible:ring-2');
  });
});
