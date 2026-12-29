import { createContext, useContext } from 'react';
import type { Context, ReactElement } from 'react';
import type { ThemePartName } from '@prometheon/contracts';
import type { ResolvedTheme } from '@prometheon/ui';

/** A group of contract parts rendered inside `ThemeSpecimen`. */
export interface SpecimenEntry {
  /** Stable id for ordering and `data-testid="specimen-group-<id>"`. */
  readonly id: string;
  /** Group heading shown inside the specimen pane. */
  readonly title: string;
  /** Sort order (lower renders first). */
  readonly order: number;
  /** Contract parts demonstrated by this entry. */
  readonly parts: readonly ThemePartName[];
  /** Renders the group's samples inside the active `ThemePreviewProvider`. */
  readonly render: () => ReactElement;
}

export const SpecimenModeContext: Context<ResolvedTheme> = createContext<ResolvedTheme>('light');

/** Returns the color mode (`light` or `dark`) of the enclosing specimen pane. */
export function useSpecimenMode(): ResolvedTheme {
  return useContext(SpecimenModeContext);
}
