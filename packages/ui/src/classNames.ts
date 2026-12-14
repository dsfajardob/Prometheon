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
