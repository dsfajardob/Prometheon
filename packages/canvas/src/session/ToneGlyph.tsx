import type { ReactElement } from 'react';
import { Icon, cn, getLocale, translate } from '@prometheon/ui';
import { tonePresentation } from './timelineTone';
import type { TimelineTone } from './timelineTone';

/**
 * A tone's glyph, so a timeline line never reads by colour alone; nothing for the normal tone.
 * `onFill`: drawn on a fill of the tone's own colour, so in the page's colour instead of the tone's.
 */
export function ToneGlyph(props: { readonly tone: TimelineTone; readonly className?: string; readonly onFill?: boolean }): ReactElement | null {
  const look = tonePresentation(props.tone);
  if (look.icon === null || look.label === null) return null;
  const label = translate(getLocale(), look.label);
  return <Icon name={look.icon} aria-label={label} className={cn('shrink-0', props.onFill === true ? 'text-background' : look.glyph, props.className)} />;
}
