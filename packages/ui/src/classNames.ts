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

/**
 * House recipe for text inputs, selects and textareas (see DESIGN.md §2.2):
 * a hairline on the recessed `bg-field` surface with the shared focus ring.
 */
export const FIELD_CLASS: string =
  'h-8 rounded-md border border-input bg-field px-2.5 text-xs text-foreground placeholder:text-muted-foreground transition-colors hover:border-border-strong focus:border-ring focus:outline-none focus:ring-2 focus:ring-ring/25';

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
