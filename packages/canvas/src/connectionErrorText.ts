import type { ConnectionErrorNote } from '@prometheon/domain';
import { replacementMessageText } from '@prometheon/inspectors';
import { validationErrorText } from './flows/validationWords';

/** The store's connection error in the person's language, when its note still describes that same text; else the text as it is. */
export function connectionErrorText(text: string, note: ConnectionErrorNote | null | undefined): string {
  if (note == null || note.text !== text || note.messages.length === 0) return text;
  return note.messages.map((m) => replacementMessageText(m, validationErrorText)).join(' ');
}
