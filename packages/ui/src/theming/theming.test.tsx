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
});

function LevelProbe(): ReactElement {
  return <span data-testid="probe">{useProtectedLevel() ?? 'none'}</span>;
}

describe('<Protected>', () => {
  it('writes data-protected with its level on an element that draws no box', () => {
    const levels = new Set<ThemeProtectedLevel>(Object.values(THEME_PROTECTED_FILES));
    expect([...levels].sort()).toEqual(['guarded', 'locked']);
    for (const level of levels) {
      const { container, unmount } = render(
        <Protected level={level}>
          <p>Surface</p>
        </Protected>,
      );
      const wrapper = container.firstElementChild;
      expect(wrapper?.tagName).toBe('DIV');
      expect(wrapper?.getAttribute('data-protected')).toBe(level);
      expect(wrapper?.className).toBe('contents');
      unmount();
    }
    const { container } = render(
      <p>
        <Protected level="guarded" as="span">
          refused
        </Protected>
      </p>,
    );
    expect(container.querySelector('p > span[data-protected="guarded"]')).not.toBeNull();
  });

  it('tells its subtree the level, and a nested surface keeps the stricter one', () => {
    render(
      <>
        <LevelProbe />
        <Protected level="guarded">
          <LevelProbe />
          <Protected level="locked">
            <LevelProbe />
          </Protected>
        </Protected>
        <Protected level="locked">
          <Protected level="guarded">
            <LevelProbe />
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
    const nested = document.querySelectorAll('[data-protected="locked"] [data-protected]');
    expect([...nested].map((element) => element.getAttribute('data-protected'))).toEqual(['locked']);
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

interface LockedConfirmProps {
  readonly onConfirm: () => void;
}

/** A locked install notice as the plugin dialogs build it. */
function LockedConfirm(props: LockedConfirmProps): ReactElement {
  const [open, setOpen] = useState(true);
  const { armed, guard } = useArmedConfirm(open);
  return (
    <>
      <button type="button" onClick={(): void => setOpen(true)}>
        Open again
      </button>
      <span data-testid="armed">{armed ? 'armed' : 'waiting'}</span>
      <Protected level="locked">
        <AlertDialog open={open} onOpenChange={setOpen}>
          <AlertDialogContent testId="notice">
            <AlertDialogTitle>Install this plugin?</AlertDialogTitle>
            <AlertDialogFooter>
              <Button autoFocus onClick={(): void => setOpen(false)}>
                Cancel
              </Button>
              <Button variant="primary" onClick={guard(props.onConfirm)}>
                Install
              </Button>
            </AlertDialogFooter>
          </AlertDialogContent>
        </AlertDialog>
      </Protected>
    </>
  );
}

describe('useArmedConfirm()', () => {
  it('ignores the confirming click for the first 800 ms and never takes the first focus', () => {
    vi.useFakeTimers();
    const onConfirm = vi.fn();
    render(<LockedConfirm onConfirm={onConfirm} />);
    expect(screen.getByTestId('notice').closest('[data-protected="locked"]')).not.toBeNull();

    const install = screen.getByRole('button', { name: 'Install' });
    expect(document.activeElement).toBe(screen.getByRole('button', { name: 'Cancel' }));
    expect(screen.getByTestId('armed').textContent).toBe('waiting');

    // A click already on its way confirms nothing, and its default action is cancelled.
    expect(fireEvent.click(install)).toBe(false);
    act(() => {
      vi.advanceTimersByTime(ARMED_CONFIRM_DELAY_MS - 1);
    });
    expect(fireEvent.click(install)).toBe(false);
    expect(onConfirm).not.toHaveBeenCalled();

    act(() => {
      vi.advanceTimersByTime(1);
    });
    expect(screen.getByTestId('armed').textContent).toBe('armed');
    expect(fireEvent.click(install)).toBe(true);
    expect(onConfirm).toHaveBeenCalledTimes(1);
  });

  it('waits again each time the surface opens', () => {
    vi.useFakeTimers();
    const onConfirm = vi.fn();
    render(<LockedConfirm onConfirm={onConfirm} />);
    act(() => {
      vi.advanceTimersByTime(ARMED_CONFIRM_DELAY_MS);
    });
    fireEvent.click(screen.getByRole('button', { name: 'Cancel' }));
    expect(screen.queryByTestId('notice')).toBeNull();

    fireEvent.click(screen.getByRole('button', { name: 'Open again' }));
    expect(screen.getByTestId('armed').textContent).toBe('waiting');
    fireEvent.click(screen.getByRole('button', { name: 'Install' }));
    expect(onConfirm).not.toHaveBeenCalled();
    act(() => {
      vi.advanceTimersByTime(ARMED_CONFIRM_DELAY_MS);
    });
    fireEvent.click(screen.getByRole('button', { name: 'Install' }));
    expect(onConfirm).toHaveBeenCalledTimes(1);
  });

  it('guards a key handler the same way', () => {
    vi.useFakeTimers();
    const onConfirm = vi.fn();
    function KeyConfirm(): ReactElement {
      const { guard } = useArmedConfirm();
      const onKeyDown = guard((event: KeyboardEvent<HTMLDivElement>): void => {
        if (event.key === 'Enter') onConfirm();
      });
      return (
        <div role="alertdialog" aria-label="Notice" tabIndex={-1} onKeyDown={onKeyDown}>
          Notice
        </div>
      );
    }
    render(<KeyConfirm />);
    const notice = screen.getByRole('alertdialog');
    fireEvent.keyDown(notice, { key: 'Enter' });
    expect(onConfirm).not.toHaveBeenCalled();
    act(() => {
      vi.advanceTimersByTime(ARMED_CONFIRM_DELAY_MS);
    });
    fireEvent.keyDown(notice, { key: 'Enter' });
    expect(onConfirm).toHaveBeenCalledTimes(1);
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
  it('exports the theming API and the two barrels that later tasks fill', () => {
    expect(ui.part).toBe(part);
    expect(ui.Protected).toBe(Protected);
    expect(ui.Icon).toBe(Icon);
    expect(ui.useArmedConfirm).toBe(useArmedConfirm);
    expect(Object.keys(meters)).toEqual([]);
    expect(Object.keys(effects)).toEqual([]);
  });
});
