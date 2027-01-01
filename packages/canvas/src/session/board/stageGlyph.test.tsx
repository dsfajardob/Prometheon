import { cleanup, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import { ALL_BOARD_COLUMNS } from '@prometheon/contracts';
import type { BoardColumn } from '@prometheon/contracts';
import { STAGE_TONE, StageGlyph, stageShapeOf } from './StageGlyph';
import type { StageShape } from './StageGlyph';

afterEach(cleanup);

const SHAPES: Readonly<Record<BoardColumn, StageShape>> = {
  Backlog: 'dashed',
  InProgress: 'quarter',
  ToTest: 'half',
  HumanReview: 'three_quarters',
  Done: 'check',
  Blocked: 'bar',
};

const HARD_COLOUR = /#[0-9a-fA-F]{3,8}\b|\b(?:rgba?|hsla?|oklch|oklab|lab|lch)\(|\b(?:bg|text|border|fill|stroke)-(?:zinc|slate|gray|neutral|black|white)\b|\bdark:/;

describe('StageGlyph', () => {
  it('draws one shape per stage, and a plain ring for a Backlog card chosen for the round', () => {
    for (const column of ALL_BOARD_COLUMNS) {
      expect(stageShapeOf(column, false)).toBe(SHAPES[column]);
      const { unmount } = render(<StageGlyph column={column} testId="glyph" />);
      expect(screen.getByTestId('glyph').getAttribute('data-shape')).toBe(SHAPES[column]);
      unmount();
    }
    expect(stageShapeOf('Backlog', true)).toBe('ring');
    render(<StageGlyph column="Backlog" chosenForRound testId="chosen" />);
    expect(screen.getByTestId('chosen').getAttribute('data-shape')).toBe('ring');
    // Chosen only changes a Backlog card.
    expect(stageShapeOf('InProgress', true)).toBe('quarter');
  });

  it('takes the stage tone by default and a card light tone when given, as a status glyph colour', () => {
    render(<><StageGlyph column="HumanReview" testId="stage" /><StageGlyph column="HumanReview" tone="idle" testId="card" /></>);
    const stage = screen.getByTestId('stage');
    expect(STAGE_TONE.HumanReview).toBe('warning');
    expect(stage.getAttribute('data-tone')).toBe('warning');
    expect(stage.className).toContain('text-status-warning-glyph');
    const card = screen.getByTestId('card');
    expect(card.getAttribute('data-tone')).toBe('idle');
    expect(card.className).toContain('text-status-idle-glyph');
    expect(STAGE_TONE).toEqual({ Backlog: 'idle', InProgress: 'running', ToTest: 'running', HumanReview: 'warning', Done: 'success', Blocked: 'error' });
  });

  it('live adds data-live and the turning arc; at rest there is neither', () => {
    render(<><StageGlyph column="InProgress" tone="running" live testId="live" /><StageGlyph column="InProgress" testId="rest" /></>);
    const live = screen.getByTestId('live');
    expect(live.getAttribute('data-live')).toBe('true');
    expect(live.querySelector('[data-live-arc]')).not.toBeNull();
    const rest = screen.getByTestId('rest');
    expect(rest.hasAttribute('data-live')).toBe(false);
    expect(rest.querySelector('[data-live-arc]')).toBeNull();
  });

  it('speaks its label as an image; without a label it is hidden from assistive tech', () => {
    render(<><StageGlyph column="ToTest" label="Being checked" testId="named" /><StageGlyph column="ToTest" testId="plain" /></>);
    const named = screen.getByRole('img', { name: 'Being checked' });
    expect(named).toBe(screen.getByTestId('named'));
    expect(named.getAttribute('title')).toBe('Being checked');
    const plain = screen.getByTestId('plain');
    expect(plain.getAttribute('aria-hidden')).toBe('true');
    expect(plain.hasAttribute('role')).toBe(false);
  });

  it('draws in currentColor and the page colour only, no hard-coded colour', () => {
    const { container } = render(
      <>
        {ALL_BOARD_COLUMNS.map((column) => <StageGlyph key={column} column={column} live label={column} />)}
        <StageGlyph column="Backlog" chosenForRound size="header" />
      </>,
    );
    expect(container.innerHTML).not.toMatch(HARD_COLOUR);
    for (const el of container.querySelectorAll('svg *')) {
      for (const attr of ['fill', 'stroke']) {
        const value = el.getAttribute(attr);
        if (value !== null) expect(['none', 'currentColor', 'var(--background)']).toContain(value);
      }
    }
  });
});
