import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { useState } from 'react';
import type { ReactElement } from 'react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { FlipCard, flipTipSide } from './FlipCard';

// The card that turns over (UIFIX-CARDSB): a controlled primitive, at 1440x900.

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

interface HarnessProps {
  readonly initial?: boolean;
  readonly renderBack?: () => ReactElement;
  readonly onParentClick?: () => void;
  readonly onParentKey?: (key: string) => void;
  readonly minHeight?: number;
}

const backAction = (): ReactElement => <button type="button">Back action</button>;

/** A node around the card: its click and keys must not fire when the card's button is used. */
function Harness(props: HarnessProps): ReactElement {
  const [turned, setTurned] = useState(props.initial ?? false);
  return (
    <div style={{ width: 1440, height: 900 }}>
      <div role="button" tabIndex={0} data-testid="node" onClick={props.onParentClick} onKeyDown={(event) => props.onParentKey?.(event.key)}>
        <FlipCard
          turned={turned}
          onTurnedChange={setTurned}
          label="Plan"
          faceClassName="rounded-xl border p-3"
          faceAttributes={{ 'data-part': 'node-card', 'data-selected': 'false' }}
          front={<button type="button">Front action</button>}
          renderBack={props.renderBack ?? backAction}
          minHeight={props.minHeight}
        />
      </div>
    </div>
  );
}

const face = (name: 'front' | 'back'): HTMLElement => screen.getByTestId(`flip-card-${name}`);
const turnButton = (): HTMLElement => screen.getByTestId('flip-card-turn');
const surface = (name: 'front' | 'back'): HTMLElement => {
  const el = face(name).firstElementChild;
  if (!(el instanceof HTMLElement)) throw new Error(`no ${name} surface`);
  return el;
};

describe('FlipCard', () => {
  it('builds no back until it is turned, then hides the front from focus, pointers and readers', () => {
    const back = vi.fn((): ReactElement => <p>What it did</p>);
    render(<Harness renderBack={back} />);
    expect(back).not.toHaveBeenCalled();
    expect(screen.queryByTestId('flip-card-back')).toBeNull();
    expect(turnButton().getAttribute('aria-pressed')).toBe('false');
    expect(turnButton().getAttribute('aria-label')).toBe('Turn Plan over');
    // Drawn at rest: no animation runs on the first paint.
    expect(screen.getByTestId('flip-card').getAttribute('data-flip-moved')).toBeNull();

    fireEvent.click(turnButton());
    expect(back).toHaveBeenCalled();
    const root = screen.getByTestId('flip-card');
    expect(root.getAttribute('data-turned')).toBe('true');
    expect(root.getAttribute('data-flip-moved')).toBe('true');
    expect(turnButton().getAttribute('aria-pressed')).toBe('true');
    expect(face('front').hasAttribute('inert')).toBe(true);
    expect(face('front').getAttribute('aria-hidden')).toBe('true');
    expect(face('back').hasAttribute('inert')).toBe(false);
    expect(face('back').getAttribute('aria-hidden')).toBeNull();
    // Both faces wear the same surface, and the back scrolls inside the front's height.
    const backSurface = face('back').firstElementChild;
    expect(backSurface?.getAttribute('data-part')).toBe('node-card');
    expect(face('front').firstElementChild?.getAttribute('data-part')).toBe('node-card');
    expect(face('back').className).toContain('absolute inset-0');
    expect(backSurface?.className).toContain('nowheel nodrag flex h-full flex-col overflow-hidden');
    expect(backSurface?.querySelector('[data-flip-scroll]')?.className).toContain('overflow-y-auto');
  });

  it('keeps the button out of the faces and its clicks and keys to itself', () => {
    const onParentClick = vi.fn();
    const onParentKey = vi.fn();
    render(<Harness onParentClick={onParentClick} onParentKey={onParentKey} />);
    expect(face('front').contains(turnButton())).toBe(false);
    fireEvent.keyDown(turnButton(), { key: 'Enter' });
    fireEvent.click(turnButton());
    expect(onParentClick).not.toHaveBeenCalled();
    expect(onParentKey).not.toHaveBeenCalled();
    expect(face('back').contains(turnButton())).toBe(false);
  });

  it('says what the button will do in its tooltip', () => {
    render(<Harness />);
    fireEvent.mouseEnter(turnButton().parentElement ?? turnButton());
    expect(screen.getByRole('tooltip').textContent).toBe('Turn over');
    fireEvent.click(turnButton());
    expect(screen.getByRole('tooltip').textContent).toBe('Turn back');
  });

  it('turns back on Esc from inside the back and gives focus to the button; Esc on the front is left alone', () => {
    const onParentKey = vi.fn();
    render(<Harness onParentKey={onParentKey} />);
    fireEvent.keyDown(screen.getByText('Front action'), { key: 'Escape' });
    expect(onParentKey).toHaveBeenCalledWith('Escape');
    onParentKey.mockClear();

    fireEvent.click(turnButton());
    const action = screen.getByText('Back action');
    action.focus();
    fireEvent.keyDown(action, { key: 'Escape' });
    expect(onParentKey).not.toHaveBeenCalled();
    expect(screen.getByTestId('flip-card').getAttribute('data-turned')).toBe('false');
    expect(document.activeElement).toBe(turnButton());
    expect(face('back').hasAttribute('inert')).toBe(true);
    expect(face('front').hasAttribute('inert')).toBe(false);
  });

  it('unmounts the back once it has turned away, so a hidden back reads nothing', () => {
    vi.useFakeTimers();
    render(<Harness />);
    fireEvent.click(turnButton());
    expect(screen.getByText('Back action')).toBeTruthy();
    fireEvent.click(turnButton());
    // Still there while it turns away.
    expect(screen.queryByText('Back action')).not.toBeNull();
    act(() => { vi.advanceTimersByTime(400); });
    expect(screen.queryByTestId('flip-card-back')).toBeNull();
  });

  it('gives a short card one least height on both faces, so its back has room and nothing moves on a turn (m6)', () => {
    render(<Harness minHeight={216} />);
    // The front's surface sets the card's height: at least the least height.
    expect(surface('front').style.minHeight).toBe('216px');
    fireEvent.click(turnButton());
    // The back fills the same box (the root's), so the turn changes no size.
    expect(face('back').className).toContain('absolute inset-0');
    expect(surface('back').className).toContain('h-full');
    expect(surface('front').style.minHeight).toBe('216px');
    cleanup();
    // Without one, the front keeps its own height.
    render(<Harness />);
    expect(surface('front').style.minHeight).toBe('');
  });

  it('can keep its button in the upper corner with no strip, and give the back its own attributes (a flow editor node)', () => {
    render(
      <FlipCard
        turned
        onTurnedChange={() => undefined}
        label="Plan"
        corner="top"
        faceAttributes={{ 'data-testid': 'node-card-n1', 'data-part': 'node-card' }}
        backFaceAttributes={{ 'data-testid': 'node-card-back-n1', 'data-part': 'node-card' }}
        front={<p>Front</p>}
        renderBack={backAction}
      />,
    );
    expect(document.querySelector('[data-flip-gutter]')).toBeNull();
    expect(turnButton().closest('span.absolute')?.className).toContain('top-1');
    expect(screen.getByTestId('node-card-n1').getAttribute('data-part')).toBe('node-card');
    expect(screen.getByTestId('node-card-back-n1').getAttribute('data-part')).toBe('node-card');
    expect(face('front').contains(screen.getByTestId('node-card-back-n1'))).toBe(false);
  });

  it('draws a card that is turned from the start on its back, with no animation', () => {
    render(<Harness initial />);
    const root = screen.getByTestId('flip-card');
    expect(root.getAttribute('data-turned')).toBe('true');
    expect(root.getAttribute('data-flip-moved')).toBeNull();
    expect(screen.getByText('Back action')).toBeTruthy();
  });

  it('keeps the turn button\'s tip inside the area that clips the card: below it when the button sits at that area\'s top (#40)', () => {
    expect(flipTipSide(400, 200)).toBe('top');
    // A card mostly above a graph canvas's top edge: "Turn back" would sit on the tab bar.
    expect(flipTipSide(210, 200)).toBe('bottom');
  });
});
