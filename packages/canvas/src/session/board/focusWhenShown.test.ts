import { afterEach, describe, expect, it } from 'vitest';
import { focusWhenShown } from './focusWhenShown';

const frame = (): Promise<void> => new Promise((resolve) => { requestAnimationFrame(() => { resolve(); }); });

afterEach(() => { document.body.replaceChildren(); });

describe('focusWhenShown', () => {
  it('tries again each frame until the element takes the focus (a surface placed a frame later)', async () => {
    const button = document.createElement('button');
    button.disabled = true;
    document.body.append(button);
    focusWhenShown(() => button);
    expect(document.activeElement).not.toBe(button);
    button.disabled = false;
    await frame();
    await frame();
    expect(document.activeElement).toBe(button);
  });

  it('leaves the focus alone once cancelled (the surface closed meanwhile)', async () => {
    const button = document.createElement('button');
    button.disabled = true;
    document.body.append(button);
    const cancel = focusWhenShown(() => button);
    cancel();
    button.disabled = false;
    await frame();
    await frame();
    expect(document.activeElement).not.toBe(button);
  });
});
