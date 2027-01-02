/** How many frames a floating surface gets to be placed and shown before the focus gives up. */
const MAX_FRAMES = 20;

const nextFrame = (run: () => void): (() => void) => {
  if (typeof requestAnimationFrame === 'function') {
    const id = requestAnimationFrame(run);
    return (): void => { cancelAnimationFrame(id); };
  }
  const id = setTimeout(run, 16);
  return (): void => { clearTimeout(id); };
};

/**
 * Focuses the element `find` returns once it can take the focus. A popover or menu is drawn
 * hidden until it is placed (and may mount a frame later), and a hidden element refuses the
 * focus: this tries again each frame until the element holds it. Returns the cancel (an effect's
 * cleanup), so a surface closed meanwhile is left alone.
 */
export function focusWhenShown(find: () => HTMLElement | null | undefined): () => void {
  let frames = 0;
  let cancel: (() => void) | null = null;
  const attempt = (): void => {
    cancel = null;
    const el = find();
    if (el !== null && el !== undefined) {
      el.focus({ preventScroll: true });
      if (el.ownerDocument.activeElement === el) return;
    }
    frames += 1;
    if (frames < MAX_FRAMES) cancel = nextFrame(attempt);
  };
  attempt();
  return (): void => { cancel?.(); };
}
