import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { ThemePreviewProvider } from '@prometheon/ui';
import { TalkingLine } from './TalkingLine';

const FORBIDDEN = /\b(?:bg|text|border|ring|from|to|via)-(?:zinc|slate|gray|neutral|black|white)\b|#[0-9a-fA-F]{3,8}\b|\bdark:|transition-all/;
const REVIEWER = { agentId: 'agt_rev', name: 'Reviewer' };

afterEach(cleanup);

describe('TalkingLine', () => {
  it('draws nothing for an agent that never talked', () => {
    const { container } = render(<TalkingLine testId="line" />);
    expect(container.innerHTML).toBe('');
  });

  it('is an accent chip with the peer, the first words of the question and a pulse while the consult runs', () => {
    const onOpen = vi.fn();
    const onCard = vi.fn();
    const question = 'Should the export keep the old column order, or follow the new layout the designer drew last week for the report?';
    render(<div onClick={onCard} onKeyDown={onCard}><TalkingLine testId="line" live={{ role: 'asks', peer: REVIEWER, preview: question }} onOpen={onOpen} /></div>);
    const chip = screen.getByTestId('line');
    expect([chip.getAttribute('data-part'), chip.getAttribute('data-tone'), chip.getAttribute('data-talk-live')]).toEqual(['chip', 'accent', 'asks']);
    expect(chip.textContent).toContain('asks Reviewer');
    expect(chip.textContent).toContain('· Should the export keep the old column order, or follow the…');
    expect(chip.title).toBe(`asks Reviewer: ${question}`);
    expect(chip.querySelector('[data-part="avatar"]')?.getAttribute('data-seed')).toBe('agt_rev');
    expect(screen.getByTestId('line-pulse').className).toContain('animate-pulse');
    fireEvent.click(chip);
    fireEvent.keyDown(chip, { key: 'Enter' });
    expect([onOpen.mock.calls.length, onCard.mock.calls.length]).toEqual([1, 0]);
    expect(FORBIDDEN.test(chip.outerHTML)).toBe(false);
  });

  it('says it answers on the asked agent, and stands still when effects are reduced', () => {
    render(
      <ThemePreviewProvider pack={null} effectsLevel="reduced">
        <TalkingLine testId="line" live={{ role: 'answers', peer: { name: 'Coder' } }} />
      </ThemePreviewProvider>,
    );
    expect(screen.getByTestId('line').textContent).toContain('answers Coder');
    expect(screen.getByTestId('line-pulse').className).not.toContain('animate-pulse');
  });

  it('is a quiet line after the talk: the latest peer with its questions, the last answer and the others in the title', () => {
    render(<TalkingLine testId="line" settled={[
      { peer: REVIEWER, questions: 2, lastAnswer: 'Keep the old order.' },
      { peer: { name: 'Tester' }, questions: 1 },
    ]} />);
    const line = screen.getByTestId('line');
    expect([line.getAttribute('data-tone'), line.getAttribute('data-talk-live')]).toEqual(['neutral', null]);
    expect(line.textContent).toBe('Reviewer · 2 questions+1');
    expect(line.title).toBe('Keep the old order.\nTester · 1 question');
    expect(screen.queryByTestId('line-pulse')).toBeNull();
    // The row's own ink, never the muted one: a theme that fills a selected row keeps it readable.
    expect(line.className).toContain('text-current/70');
    expect(line.className).not.toContain('text-muted-foreground');
  });
});
