import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { GLOSSARY_TERMS } from './glossary';
import type { GlossaryTermId } from './glossary';
import { GlossaryNavigationProvider, TermHint } from './TermHint';
import { placeFloating } from './floating';
import { DrawerShell } from './DrawerShell';
import { Tooltip, TooltipContent, TooltipTrigger } from './ShadcnOverlays';

afterEach(() => {
  cleanup();
});

const REQUIRED_TERMS: readonly GlossaryTermId[] = [
  'gate', 'contract', 'step', 'round', 'turn', 'talk-line', 'brief', 'yolo', 'pin', 'loop',
  'flow', 'session', 'card', 'harness', 'delivery', 'worktree', 'override', 'breakpoint',
  'trigger', 'orchestrator',
];

describe('GLOSSARY_TERMS', () => {
  it('explains every product term in one or two short sentences of user words', () => {
    for (const id of REQUIRED_TERMS) {
      const entry = GLOSSARY_TERMS[id];
      expect(entry.id).toBe(id);
      const sentences = entry.explanation.split(/[.!?](?:\s|$)/u).filter((s) => s.trim() !== '');
      expect(sentences.length, id).toBeGreaterThanOrEqual(1);
      expect(sentences.length, id).toBeLessThanOrEqual(2);
      expect(entry.explanation).not.toMatch(/fan-out|scc|scheduler|loopcontroller/iu);
    }
  });
});

describe('TermHint', () => {
  const OPENERS: readonly (readonly [string, (el: HTMLElement) => void])[] = [
    ['hover', (el) => { fireEvent.mouseEnter(el); }],
    ['keyboard focus', (el) => { fireEvent.focus(el); }],
  ];

  for (const [name, openWith] of OPENERS) {
    it(`reveals its explanation on ${name} and closes on Escape`, () => {
      render(<p>Every <TermHint term="round" /> counts.</p>);
      const label = screen.getByTestId('term-hint-round');
      expect(label.tabIndex).toBe(0);
      expect(label.className).toContain('decoration-dotted');
      expect(screen.queryByRole('tooltip')).toBeNull();

      openWith(label);
      const hint = screen.getByRole('tooltip');
      expect(hint.textContent).toBe(GLOSSARY_TERMS.round.explanation);
      expect(label.getAttribute('aria-describedby')).toBe(hint.id);

      fireEvent.keyDown(name === 'hover' ? window : label, { key: 'Escape' });
      expect(screen.queryByRole('tooltip')).toBeNull();
    });
  }

  it('keeps an Escape on the term from reaching the surface around it', () => {
    const outer = vi.fn();
    render(<div onKeyDown={(e) => { outer(e.key); }}><TermHint term="gate" /></div>);
    const label = screen.getByTestId('term-hint-gate');
    fireEvent.focus(label);
    fireEvent.keyDown(label, { key: 'Escape' });
    expect(outer).not.toHaveBeenCalled();
    expect(screen.queryByRole('tooltip')).toBeNull();
  });

  it('closes a hovered hint with Escape and leaves the drawer it sits in open', () => {
    const closeDrawer = vi.fn();
    render(<DrawerShell title="Details" onClose={closeDrawer}><TermHint term="gate" /></DrawerShell>);
    fireEvent.mouseEnter(screen.getByTestId('term-hint-gate'));
    expect(screen.getByRole('tooltip')).not.toBeNull();
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(screen.queryByRole('tooltip')).toBeNull();
    expect(closeDrawer).not.toHaveBeenCalled();
    fireEvent.keyDown(window, { key: 'Escape' });
    expect(closeDrawer).toHaveBeenCalledTimes(1);
  });

  it('opens the matching Glossary entry from "Learn more"', () => {
    const openTerm = vi.fn();
    render(
      <GlossaryNavigationProvider onOpenTerm={openTerm}>
        <TermHint term="talk-line">talk lines</TermHint>
      </GlossaryNavigationProvider>,
    );
    const label = screen.getByTestId('term-hint-talk-line');
    expect(label.textContent).toBe('talk lines');
    fireEvent.focus(label);
    const learnMore = screen.getByRole('button', { name: 'Learn more' });
    // Tabbing from the term to the link keeps the hint open.
    fireEvent.blur(label, { relatedTarget: learnMore });
    fireEvent.click(screen.getByRole('button', { name: 'Learn more' }));
    expect(openTerm).toHaveBeenCalledWith('talk-line');
    expect(screen.queryByRole('tooltip')).toBeNull();
  });

  it('cancels its click, so a label around it never flips the switch', () => {
    render(<label><input type="checkbox" /> Human <TermHint term="gate">gate</TermHint></label>);
    // A browser runs a label's activation only for a click nobody cancelled.
    expect(fireEvent.click(screen.getByTestId('term-hint-gate'))).toBe(false);
  });

  it('shows no Learn more link where no Glossary is mounted', () => {
    render(<TermHint term="flow" />);
    fireEvent.focus(screen.getByTestId('term-hint-flow'));
    expect(screen.queryByRole('button', { name: 'Learn more' })).toBeNull();
  });
});

describe('hints and tooltips stay in the window (browser check 4, 7)', () => {
  const view = { width: 1440, height: 900 };
  const size = { width: 256, height: 120 };
  it('goes below, above when the window ends, left of a panel when asked, and never past an edge', () => {
    expect(placeFloating({ top: 100, left: 300, width: 60, height: 16 }, size, view, 'below', 6, false)).toEqual({ top: 122, left: 300 });
    // The launch form's Delivery hint at y 797: above the word, not cut off at the bottom.
    expect(placeFloating({ top: 790, left: 300, width: 60, height: 16 }, size, view, 'below', 6, false)).toEqual({ top: 664, left: 300 });
    // The YOLO hint goes left of the popover, off its first switch.
    expect(placeFloating({ top: 60, left: 687, width: 40, height: 16 }, size, view, 'start', 6, false)).toEqual({ top: 60, left: 425 });
    // The offline tooltip on Pause by the right edge stays in.
    expect(placeFloating({ top: 20, left: 1350, width: 70, height: 28 }, { width: 320, height: 24 }, view, 'below', 6, true)).toEqual({ top: 54, left: 1112 });
  });

  it('draws the hint and a tooltip fixed, so no scroll area cuts them off', () => {
    render(
      <div style={{ overflow: 'auto', height: 40 }}>
        <TermHint term="delivery" />
        <Tooltip><TooltipTrigger><button type="button">Pause</button></TooltipTrigger><TooltipContent>Not connected</TooltipContent></Tooltip>
      </div>,
    );
    fireEvent.focus(screen.getByTestId('term-hint-delivery'));
    expect(screen.getByTestId('term-hint-delivery-hint').style.position).toBe('fixed');
    fireEvent.mouseEnter(screen.getByText('Pause'));
    const tips = screen.getAllByRole('tooltip').filter((t) => t.textContent === 'Not connected');
    expect(tips[0]?.style.position).toBe('fixed');
  });
});
