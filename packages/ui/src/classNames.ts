export type ClassValue = string | false | null | undefined;

export function joinClassNames(...parts: readonly ClassValue[]): string {
  const classes: string[] = [];
  for (const part of parts) {
    if (typeof part === 'string') {
      const trimmed = part.trim();
      if (trimmed.length > 0) {
        classes.push(trimmed);
      }
    }
  }
  return classes.join(' ');
}

export function cn(...parts: readonly ClassValue[]): string {
  return joinClassNames(...parts);
}

/** The three control heights of the theme contract (`control.height-xs`, `-sm`, `-md`). */
export type ControlHeight = 'xs' | 'sm' | 'md';

/**
 * Heights of buttons, fields and toggle items, read from the `--control-height-*` tokens.
 *
 * At Comfortable (and inside the flow canvas, where `--control-scale` is 1) each class is its
 * `--control-height-*` token in px: 24, 28 and 32px in the built-in look, matching the old h-6,
 * h-7 and h-8 at a 16px root. Under Compact on `.prometheon-page`, `--control-scale` is the
 * compiler's `--control-scale-compact` ratio (`density.compact / density.comfortable`: 0.8 in
 * base -> 19.2, 22.4 and 25.6px), and never drops below the 18px floor (`control.min_scaled_px`).
 * Because the tokens are px lengths, the floor does not depend on the root font size: it engages
 * whenever `control.height-* * (density.compact / density.comfortable) < 18px` (for example, at
 * the contract's lowest ratio 0.2 / 0.3, any height under 27px floors at 18px, including base's
 * 24px xs or a pack's 20px xs/sm/md).
 *
 * Sort order: Tailwind puts the bracket form after every h-<number> and after the h-[length]
 * values in use, and before h-auto, h-fit, h-full and h-screen (size-[...] likewise among size-*).
 * So a caller's h-<number> or h-[length] never wins over it, smaller or larger; h-auto, h-fit and
 * h-full still do. To change a control's height, pass a size instead.
 */
export const CONTROL_HEIGHT_CLASS: Readonly<Record<ControlHeight, string>> = {
  xs: 'h-[max(18px,calc(var(--control-height-xs)*var(--control-scale,1)))]',
  sm: 'h-[max(18px,calc(var(--control-height-sm)*var(--control-scale,1)))]',
  md: 'h-[max(18px,calc(var(--control-height-md)*var(--control-scale,1)))]',
};

/** The same heights as a square, for icon buttons (size-7 and size-8 before). */
export const CONTROL_SQUARE_CLASS: Readonly<Record<Exclude<ControlHeight, 'xs'>, string>> = {
  sm: 'size-[max(18px,calc(var(--control-height-sm)*var(--control-scale,1)))]',
  md: 'size-[max(18px,calc(var(--control-height-md)*var(--control-scale,1)))]',
};

/**
 * House recipe for text inputs, selects and textareas (see DESIGN.md §2.2):
 * a hairline on the recessed `bg-field` surface with the shared focus ring, at the md control
 * height. An element that wears it is the part `field` (`part('field', { size: 'md' })`).
 */
export const FIELD_CLASS: string =
  `${CONTROL_HEIGHT_CLASS.md} rounded-md border border-input bg-field px-2.5 text-xs text-foreground placeholder:text-muted-foreground transition-colors hover:border-border-strong focus:border-ring focus:outline-none focus:ring-2 focus:ring-ring/25`;

/** A dialog or an alert dialog is open: single keys and Escape belong to it. */
export function isDialogOpen(): boolean {
  return typeof document !== 'undefined' && document.querySelector('[role="dialog"], [role="alertdialog"]') !== null;
}

export function isEditableElementFocused(
  target?: EventTarget | null,
): boolean {
  const candidate =
    target !== undefined && target !== null
      ? target
      : typeof document !== 'undefined'
        ? document.activeElement
        : null;

  if (!(candidate instanceof HTMLElement)) {
    return false;
  }

  const tag = candidate.tagName;
  if (tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT') {
    return true;
  }
  if (candidate.isContentEditable) {
    return true;
  }
  return candidate.closest('[contenteditable="true"]') !== null;
}
