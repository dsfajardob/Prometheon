/** Marker placed where a key-shaped value was removed before a run's text was stored or sent on. */
export const SECRET_REMOVED_MARK = '[secret removed]';

/** Whether `text` holds at least one `[secret removed]` marker. */
export function holdsSecretMark(text: string | null | undefined): boolean {
  return typeof text === 'string' && text.includes(SECRET_REMOVED_MARK);
}
