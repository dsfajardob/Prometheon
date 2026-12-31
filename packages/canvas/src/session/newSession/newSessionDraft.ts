/**
 * The brief typed on Home, handed to the New session form that Home opens next. Home leaves it
 * here and opens the form; the form reads it when it opens and clears it once it is shown, so the
 * text travels without a prop through the shell. Nothing is stored: a reload forgets it.
 */
let pendingBrief: string | null = null;

/** Leaves `brief` for the next New session form; blank text leaves nothing. */
export function leaveNewSessionDraft(brief: string): void {
  const trimmed = brief.trim();
  pendingBrief = trimmed.length > 0 ? trimmed : null;
}

/** The brief waiting for the form, without taking it (a form may render twice before it shows). */
export function peekNewSessionDraft(): string | null {
  return pendingBrief;
}

/** Forgets the waiting brief: the form that showed it calls this once it is on screen. */
export function clearNewSessionDraft(): void {
  pendingBrief = null;
}
