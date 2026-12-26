import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { GLOSSARY_TERMS } from './glossary';
import type { GlossaryTermId } from './glossary';
import { GlossaryNavigationProvider, TermHint } from './TermHint';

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
