import { StrictMode, useRef } from 'react';
import type { ReactElement } from 'react';
import { cleanup, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it } from 'vitest';
import { useFocusReturn } from './focusTrap';

afterEach(() => {
  cleanup();
});

function FocusSurface(props: { readonly autoFocusSecond?: boolean; readonly cycle?: number }): ReactElement {
  const panelRef = useRef<HTMLDivElement>(null);
  useFocusReturn(panelRef, (panel) => panel.querySelector<HTMLElement>('[data-testid="first-btn"]'));
  return (
    <div ref={panelRef} data-testid="panel" data-cycle={props.cycle} tabIndex={-1}>
      <button type="button" data-testid="first-btn">First</button>
      <button type="button" data-testid="second-btn" autoFocus={props.autoFocusSecond === true}>Second</button>
    </div>
  );
}

describe('useFocusReturn', () => {
  it('restores autoFocus target under StrictMode when cleanup put focus back on opener', () => {
    const opener = document.createElement('button');
    opener.textContent = 'Open';
    document.body.appendChild(opener);
    opener.focus();
    try {
      render(
        <StrictMode>
          <FocusSurface autoFocusSecond />
        </StrictMode>,
      );
      expect(document.activeElement).toBe(screen.getByTestId('second-btn'));
    } finally {
      opener.remove();
    }
  });

  it('restores handedBack only when focus is still on opener; otherwise falls back to initial(panel)', () => {
    const opener = document.createElement('button');
    opener.textContent = 'Open';
    const bystander = document.createElement('button');
    bystander.textContent = 'Elsewhere';
    document.body.append(opener, bystander);
    opener.focus();

    // Passing a new `panelRef` identity isn't needed — re-rendering with `StrictMode` triggers the
    // cleanup->re-run cycle, and moving focus to `bystander` during the opener's focus handler
    // simulates focus no longer sitting on `opener` when the effect runs again (the Suspense
    // re-suspend guard at focusTrap.ts:55).
    let divertOnce = false;
    opener.addEventListener('focus', () => {
      if (divertOnce) {
        divertOnce = false;
        bystander.focus();
      }
    });

    try {
      divertOnce = true;
      render(
        <StrictMode>
          <FocusSurface autoFocusSecond />
        </StrictMode>,
      );
      // Cleanup ran opener.focus(), which diverted focus to bystander; re-run must NOT restore
      // `second-btn`, falling back to `initial(panel)` (`first-btn`) because focus !== opener.
      expect(document.activeElement).toBe(screen.getByTestId('first-btn'));
    } finally {
      opener.remove();
      bystander.remove();
    }
  });
});
