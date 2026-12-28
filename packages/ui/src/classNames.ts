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
 * The h-6, h-7 and h-8 these replace were 6, 7 and 8 spacing units, so they shrank with the page
 * spacing unit under Compact density. Each class keeps that: its token plus as many times
 * (spacing - 0.25rem), never under 18px (`control.min_scaled_px`). With today's tokens that is 24,
 * 28 and 32px at Comfortable and 19.2, 22.4 and 25.6px at Compact, as before; where the spacing
 * unit is the normal one (outside page columns, in the canvas) it is the token itself.
 *
 * The bracket form matters: Tailwind sorts it where h-6 to h-8 sorted among a caller's own height
 * classes, after h-<number> and before h-auto or h-full, so a caller's class wins or loses as it did.
 */
export const CONTROL_HEIGHT_CLASS: Readonly<Record<ControlHeight, string>> = {
  xs: 'h-[max(18px,calc(var(--control-height-xs)+(var(--spacing)-0.25rem)*6))]',
  sm: 'h-[max(18px,calc(var(--control-height-sm)+(var(--spacing)-0.25rem)*7))]',
  md: 'h-[max(18px,calc(var(--control-height-md)+(var(--spacing)-0.25rem)*8))]',
};

/** The same heights as a square, for icon buttons (size-7 and size-8 before). */
export const CONTROL_SQUARE_CLASS: Readonly<Record<Exclude<ControlHeight, 'xs'>, string>> = {
  sm: 'size-[max(18px,calc(var(--control-height-sm)+(var(--spacing)-0.25rem)*7))]',
  md: 'size-[max(18px,calc(var(--control-height-md)+(var(--spacing)-0.25rem)*8))]',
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
