import { createRef, useState } from 'react';
import type { KeyboardEvent, ReactElement } from 'react';
import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import * as lucide from 'lucide-react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import {
  THEME_ANNOTATION_ANCHORS,
  THEME_GUARDED_ANCHORS,
  THEME_GUARDED_SLOTS,
  THEME_ICON_NAMES,
  THEME_PROTECTED_FILES,
  THEME_SLOT_NAMES,
} from '@prometheon/contracts';
import type { ThemePartName, ThemeProtectedLevel } from '@prometheon/contracts';
import * as ui from '../index';
import * as effects from '../effects';
import * as meters from '../meters';
import * as theming from './index';
import {
  AlertDialog,
  AlertDialogContent,
  AlertDialogFooter,
  AlertDialogTitle,
  Button,
} from '../index';
import {
  ARMED_CONFIRM_DELAY_MS,
  Icon,
  Protected,
  anchorFollowsTheme,
  part,
  slotFollowsTheme,
  useArmedConfirm,
  useProtectedLevel,
} from './index';
import { builtinIcon } from './Icon';

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

describe('part()', () => {
  it('names the part and writes only the facets it is given', () => {
    expect(part('card')).toEqual({ 'data-part': 'card' });
    expect(part('button', { variant: 'primary', size: 'md' })).toEqual({
      'data-part': 'button',
      'data-variant': 'primary',
      'data-size': 'md',
    });
    expect(part('badge', { variant: undefined, tone: 'warning' })).toEqual({
      'data-part': 'badge',
      'data-tone': 'warning',
    });
    expect(
      part('node-card', { variant: 'banner', kind: 'agent', status: 'running' }),
    ).toEqual({
      'data-part': 'node-card',
      'data-variant': 'banner',
      'data-kind': 'agent',
      'data-status': 'running',
    });
  });

  it('writes the states that hold as one list separated by spaces', () => {
    expect(part('row', { state: 'selected' })['data-state']).toBe('selected');
    expect(part('row', { state: ['selected', 'current'] })['data-state']).toBe('selected current');
    expect(
      part('row', { state: { selected: true, dragging: false, current: undefined, attention: true } })[
        'data-state'
      ],
    ).toBe('selected attention');
    expect(part('row', { state: { selected: false } })).toEqual({ 'data-part': 'row' });
    expect(part('row', { state: [] })).toEqual({ 'data-part': 'row' });
  });

  it('lands on the element as data attributes a theme rule can match', () => {
    render(
      <button type="button" {...part('button', { variant: 'danger', state: ['busy'] })}>
        Delete
      </button>,
    );
    const button = screen.getByRole('button', { name: 'Delete' });
    expect(button.matches('[data-part="button"][data-variant="danger"][data-state~="busy"]')).toBe(true);
    expect(button.hasAttribute('data-size')).toBe(false);
    expect(button.className).toBe('');
  });

  it('takes a part name held in a variable', () => {
    const name: ThemePartName = 'card';
    expect(part(name)['data-part']).toBe('card');
  });

  it('does not compile a name or facet the contract does not list', () => {
    // Never called: tsc checks every line below (the gate builds test files), and an expected
    // error that does not happen fails the build.
    const neverCalled = (): void => {
      // @ts-expect-error: not a part
      part('nope');
      // @ts-expect-error: the Button prop spelling, not the contract variant
      part('button', { variant: 'destructive' });
      // @ts-expect-error: a card has no variants
      part('card', { variant: 'primary' });
      // @ts-expect-error: not a button size
      part('button', { size: 'lg' });
      // @ts-expect-error: a button has no tones
      part('button', { tone: 'danger' });
      // @ts-expect-error: a badge has no states
      part('badge', { state: 'selected' });
      // @ts-expect-error: a row is never open
      part('row', { state: ['selected', 'open'] });
      // @ts-expect-error: a row is never open
      part('row', { state: { open: true } });
      // @ts-expect-error: waiting is a shape of the idle status, not a status
      part('status', { status: 'waiting' });
      // @ts-expect-error: a port is an input or an output
      part('port', { kind: 'agent' });
    };
    expect(neverCalled).toBeTypeOf('function');
  });

  it('takes, for a name typed as a union, only the facets every member takes', () => {
    const shared = (badgeOrPill: 'badge' | 'pill', rowOrCard: 'row' | 'card'): void => {
      part(badgeOrPill, { tone: 'warning' });
      part(rowOrCard, { state: ['selected', 'dragging'] });
      part(rowOrCard, { state: { dragging: true } });
    };
    const neverCalled = (
      badgeOrPill: 'badge' | 'pill',
      cardOrButton: 'card' | 'button',
      rowOrCard: 'row' | 'card',
      anyPart: ThemePartName,
    ): void => {
      // @ts-expect-error: a pill has no variants
      part(badgeOrPill, { variant: 'outline' });
      // @ts-expect-error: a card has no variants and is never busy
      part(cardOrButton, { variant: 'primary', state: 'busy' });
      // @ts-expect-error: a card is never current
      part(rowOrCard, { state: 'current' });
      // @ts-expect-error: a card is never current
      part(rowOrCard, { state: { current: true } });
      // @ts-expect-error: not every part has variants
      part(anyPart, { variant: 'primary' });
    };
    expect(shared).toBeTypeOf('function');
    expect(neverCalled).toBeTypeOf('function');
  });
});

function LevelProbe(): ReactElement {
  return <span data-testid="probe">{useProtectedLevel() ?? 'none'}</span>;
}

/** What Tailwind writes for `space-y-4`: a margin on each direct child but the last. */
function spaceRule(): () => void {
  const style = document.createElement('style');
  style.textContent = '.space-y-4 > :not(:last-child) { margin-bottom: 16px; }';
  document.head.append(style);
  return (): void => {
    style.remove();
  };
}

describe('<Protected>', () => {
  it('marks its one child and adds no element, so a space-y parent keeps its margins', () => {
    const removeRule = spaceRule();
    try {
      const levels = new Set<ThemeProtectedLevel>(Object.values(THEME_PROTECTED_FILES));
      expect([...levels].sort()).toEqual(['guarded', 'locked']);
      for (const level of levels) {
        const { getByRole, unmount } = render(
          <section className="space-y-4">
            <Protected level={level}>
              <div role="alert" className="rounded-lg border border-border">
                Refused
              </div>
            </Protected>
            <p>Next</p>
          </section>,
        );
        const surface = getByRole('alert');
        expect(surface.getAttribute('data-protected')).toBe(level);
        expect(surface.className).toBe('rounded-lg border border-border');
        expect(surface.parentElement?.className).toBe('space-y-4');
        expect(getComputedStyle(surface).marginBottom).toBe('16px');
        unmount();
      }
    } finally {
      removeRule();
    }
  });

  it("keeps the child's own ref, key and attributes", () => {
    const ref = createRef<HTMLParagraphElement>();
    render(
      <Protected level="guarded">
        <p ref={ref} id="field-error" data-testid="field-error">
          Remove the key from the field
        </p>
      </Protected>,
    );
    expect(ref.current).toBe(screen.getByTestId('field-error'));
    expect(ref.current?.id).toBe('field-error');
    expect(ref.current?.getAttribute('data-protected')).toBe('guarded');
  });

  it('draws a wrapper only when asked, a real box with a class or a box-less one without', () => {
    const { container } = render(
      <div className="flex gap-2">
        <Protected level="locked" as="div" className="space-y-3">
          <p>Name</p>
          <p>Version</p>
        </Protected>
        <Protected level="guarded" as="span">
          refused
        </Protected>
      </div>,
    );
    const box = container.querySelector('.flex > div[data-protected="locked"]');
    expect(box?.className).toBe('space-y-3');
    expect(box?.childElementCount).toBe(2);
    expect(container.querySelector('.flex > span[data-protected="guarded"]')?.className).toBe('contents');
  });

  it('refuses a child that may not pass the attribute on: a component or a fragment', () => {
    const quiet = vi.spyOn(console, 'error').mockImplementation(() => undefined);
    try {
      expect(() =>
        render(
          <Protected level="locked">
            <Button>Install</Button>
          </Protected>,
        ),
      ).toThrow(/DOM element/);
      expect(() =>
        render(
          <Protected level="locked">
            <>
              <p>One</p>
              <p>Two</p>
            </>
          </Protected>,
        ),
      ).toThrow(/DOM element/);
    } finally {
      quiet.mockRestore();
    }
  });

  it('tells its subtree the level, and a nested surface keeps the stricter one', () => {
    render(
      <>
        <LevelProbe />
        <Protected level="guarded">
          <div>
            <LevelProbe />
            <Protected level="locked">
              <div>
                <LevelProbe />
              </div>
            </Protected>
          </div>
        </Protected>
        <Protected level="locked">
          <Protected level="guarded">
            <div data-testid="direct">
              <LevelProbe />
            </div>
          </Protected>
        </Protected>
      </>,
    );
    expect(screen.getAllByTestId('probe').map((probe) => probe.textContent)).toEqual([
      'none',
      'guarded',
      'locked',
      'locked',
    ]);
    const nested = document.querySelectorAll('[data-protected="guarded"] [data-protected]');
    expect([...nested].map((element) => element.getAttribute('data-protected'))).toEqual(['locked']);
    expect(screen.getByTestId('direct').getAttribute('data-protected')).toBe('locked');
  });

  it('lets a theme reach a guarded surface only through what the guarded block lists', () => {
    for (const slot of THEME_SLOT_NAMES) {
      expect(slotFollowsTheme(null, slot)).toBe(true);
      expect(slotFollowsTheme('locked', slot)).toBe(false);
      expect(slotFollowsTheme('guarded', slot)).toBe(THEME_GUARDED_SLOTS.includes(slot));
    }
    for (const anchor of THEME_ANNOTATION_ANCHORS) {
      expect(anchorFollowsTheme(null, anchor)).toBe(true);
      expect(anchorFollowsTheme('locked', anchor)).toBe(false);
      expect(anchorFollowsTheme('guarded', anchor)).toBe(THEME_GUARDED_ANCHORS.includes(anchor));
    }
  });
});

/**
 * The shape of `PluginInstallBody`: Preview first, then Install in the same place once the
 * preview is back (here at once, the hardest case), inside a locked dialog.
 */
function InstallNotice(props: { readonly onInstall: () => void }): ReactElement {
  const [open, setOpen] = useState(true);
  const [preview, setPreview] = useState<string | null>(null);
  // Install is on screen only while the dialog is open: this caller stays mounted when it closes.
  const { armed, guard } = useArmedConfirm(open ? preview : null);
  return (
    <>
      <button type="button" onClick={(): void => setOpen(true)}>
        Open again
      </button>
      <span data-testid="armed">{armed ? 'armed' : 'waiting'}</span>
      <AlertDialog open={open} onOpenChange={setOpen}>
        <Protected level="locked">
          <div>
            <AlertDialogContent testId="notice">
              <AlertDialogTitle>Install a plugin</AlertDialogTitle>
              <AlertDialogFooter>
                <Button autoFocus onClick={(): void => setOpen(false)}>
                  Cancel
                </Button>
                <Button onClick={(): void => setPreview('plugin-b')}>Look at another</Button>
                {preview === null ? (
                  <Button testId="footer-action" onClick={(): void => setPreview('plugin-a')}>
                    Preview
                  </Button>
                ) : (
                  <Button testId="footer-action" variant="primary" onClick={guard(props.onInstall)}>
                    Install
                  </Button>
                )}
              </AlertDialogFooter>
            </AlertDialogContent>
          </div>
        </Protected>
      </AlertDialog>
    </>
  );
}

function wait(ms: number): void {
  act(() => {
    vi.advanceTimersByTime(ms);
  });
}

describe('useArmedConfirm()', () => {
  it('counts from when Install is on screen, so a double click on Preview installs nothing', () => {
    vi.useFakeTimers();
    const onInstall = vi.fn();
    render(<InstallNotice onInstall={onInstall} />);
    expect(screen.getByTestId('notice').closest('[data-protected="locked"]')).not.toBeNull();
    expect(document.activeElement).toBe(screen.getByRole('button', { name: 'Cancel' }));

    wait(3000); // the dialog has long been open
    const action = screen.getByTestId('footer-action');
    fireEvent.click(action); // Preview
    // React keeps the same button and relabels it: the second click of the double click lands on
    // Install. It confirms nothing, and its default action is cancelled.
    expect(screen.getByTestId('footer-action')).toBe(action);
    expect(action.textContent).toBe('Install');
    expect(fireEvent.click(action)).toBe(false);
    expect(screen.getByTestId('armed').textContent).toBe('waiting');

    wait(ARMED_CONFIRM_DELAY_MS - 1);
    expect(fireEvent.click(action)).toBe(false);
    expect(onInstall).not.toHaveBeenCalled();

    wait(1);
    expect(screen.getByTestId('armed').textContent).toBe('armed');
    expect(fireEvent.click(action)).toBe(true);
    expect(onInstall).toHaveBeenCalledTimes(1);
  });

  it('waits again for a new subject and for each opening', () => {
    vi.useFakeTimers();
    const onInstall = vi.fn();
    render(<InstallNotice onInstall={onInstall} />);
    fireEvent.click(screen.getByTestId('footer-action'));
    wait(ARMED_CONFIRM_DELAY_MS);
    expect(screen.getByTestId('armed').textContent).toBe('armed');

    // Another plugin under the same button: a new count.
    fireEvent.click(screen.getByRole('button', { name: 'Look at another' }));
    expect(screen.getByTestId('armed').textContent).toBe('waiting');
    fireEvent.click(screen.getByTestId('footer-action'));
    expect(onInstall).not.toHaveBeenCalled();

    // Closed and opened again: the caller keeps its preview, the count starts over.
    wait(ARMED_CONFIRM_DELAY_MS);
    expect(screen.getByTestId('armed').textContent).toBe('armed');
    fireEvent.click(screen.getByRole('button', { name: 'Cancel' }));
    fireEvent.click(screen.getByRole('button', { name: 'Open again' }));
    expect(screen.getByTestId('armed').textContent).toBe('waiting');
    fireEvent.click(screen.getByTestId('footer-action'));
    expect(onInstall).not.toHaveBeenCalled();
    wait(ARMED_CONFIRM_DELAY_MS);
    fireEvent.click(screen.getByTestId('footer-action'));
    expect(onInstall).toHaveBeenCalledTimes(1);
  });

  it('blocks only activation while unarmed: Enter and Space, never Tab or typing', () => {
    vi.useFakeTimers();
    const pressed: string[] = [];
    function Shortcut(): ReactElement {
      const { guard } = useArmedConfirm(true);
      const onKeyDown = guard((event: KeyboardEvent<HTMLInputElement>): void => {
        pressed.push(event.key);
      });
      return <input aria-label="Name" onKeyDown={onKeyDown} />;
    }
    render(<Shortcut />);
    const field = screen.getByRole('textbox');
    expect(fireEvent.keyDown(field, { key: 'Enter' })).toBe(false);
    expect(fireEvent.keyDown(field, { key: ' ' })).toBe(false);
    expect(fireEvent.keyDown(field, { key: 'Tab' })).toBe(true);
    expect(fireEvent.keyDown(field, { key: 'a' })).toBe(true);
    expect(fireEvent.keyDown(field, { key: 'Escape' })).toBe(true);
    expect(pressed).toEqual(['Tab', 'a', 'Escape']);

    wait(ARMED_CONFIRM_DELAY_MS);
    expect(fireEvent.keyDown(field, { key: 'Enter' })).toBe(true);
    expect(pressed).toEqual(['Tab', 'a', 'Escape', 'Enter']);
  });
});

/** `trash-2` is `Trash2`, `check-circle-2` is `CheckCircle2`: the spelling the UI imports today. */
function lucideIdentifier(name: string): string {
  return name
    .split('-')
    .map((word) => word.charAt(0).toUpperCase() + word.slice(1))
    .join('');
}

describe('<Icon>', () => {
  it('draws, for every icon name of the contract, the lucide icon the UI imports today', () => {
    const exported = new Map<string, unknown>(Object.entries(lucide));
    for (const name of THEME_ICON_NAMES) {
      const today = exported.get(lucideIdentifier(name));
      expect(today, name).toBeDefined();
      expect(builtinIcon(name), name).toBe(today);
    }
    const { container } = render(
      <>
        {THEME_ICON_NAMES.map((name) => (
          <Icon key={name} name={name} />
        ))}
      </>,
    );
    const drawn = container.querySelectorAll('svg.lucide');
    expect(drawn).toHaveLength(THEME_ICON_NAMES.length);
    for (const svg of drawn) expect(svg.childElementCount).toBeGreaterThan(0);
  });

  it('renders the same markup as the lucide icon with the same props', () => {
    const viaIcon = render(<Icon name="trash-2" className="size-3.5" strokeWidth={1.5} aria-hidden="true" />);
    const direct = render(<lucide.Trash2 className="size-3.5" strokeWidth={1.5} aria-hidden="true" />);
    expect(viaIcon.container.innerHTML).toBe(direct.container.innerHTML);

    const ref = createRef<SVGSVGElement>();
    render(<Icon name="x" ref={ref} />);
    expect(ref.current?.tagName.toLowerCase()).toBe('svg');
  });

  it('does not compile a name the contract does not list', () => {
    const neverCalled = (): ReactElement => (
      <>
        {/* @ts-expect-error: not a contract icon name */}
        <Icon name="trash" />
        {/* @ts-expect-error: an alias spelling is for icon sets, not for the host */}
        <Icon name="house" />
      </>
    );
    expect(neverCalled).toBeTypeOf('function');
  });
});

describe('@prometheon/ui exports', () => {
  it('exports every name of the theming module and of the two barrels that later tasks fill', () => {
    const exported = new Map<string, unknown>(Object.entries(ui));
    for (const [name, value] of [
      ...Object.entries(theming),
      ...Object.entries(meters),
      ...Object.entries(effects),
    ]) {
      expect(exported.get(name), name).toBe(value);
    }
    expect(Object.keys(theming)).toContain('part');
    expect(Object.keys(meters)).toEqual([]);
    expect(Object.keys(effects)).toEqual([]);
  });
});
