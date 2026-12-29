import { createContext } from 'react';
import type { Context } from 'react';

/** Opens a card's detail drawer; `null` where no session screen holds one (the Board alone in tests). */
export const CardDetailContext: Context<((cardId: string) => void) | null> =
  createContext<((cardId: string) => void) | null>(null);
