import { formatMediaAnchor, mediaAnchorChip } from '@prometheon/contracts';
import type { AssetMeasures, MediaCommentAnchor } from '@prometheon/contracts';
import { getLocale, translate } from '@prometheon/ui';

/**
 * `formatMediaAnchor` in the person's language. The contracts text mirrors Rust and keeps one fixed shape
 * (`point (…; … px of …)`, `timestamp … of …`, `candidate #n (index i, try t)`), so only its words are swapped; numbers stay.
 */
export function mediaAnchorDetailText(anchor: MediaCommentAnchor, measures?: AssetMeasures | null): string {
  const locale = getLocale();
  const word = (key: 'point' | 'box' | 'timestamp' | 'candidate' | 'of' | 'index' | 'try'): string => translate(locale, `mediaAnchor.detail.${key}`);
  return formatMediaAnchor(anchor, measures)
    .replace(/^(point|box|timestamp|candidate) /u, (_m, head: 'point' | 'box' | 'timestamp' | 'candidate') => `${word(head)} `)
    .replace(/ of /gu, ` ${word('of')} `)
    .replace(/\(index (\d+), try /u, (_m, index: string) => `(${word('index')} ${index}, ${word('try')} `);
}

/** `mediaAnchorChip` in the person's language: the chip words are translated; clock times and the detailed title stay as written. */
export function mediaAnchorChipText(anchor: MediaCommentAnchor, measures?: AssetMeasures | null): { readonly label: string; readonly title: string } {
  const chip = mediaAnchorChip(anchor, measures);
  const locale = getLocale();
  switch (anchor.kind) {
    case 'image_point': return { label: translate(locale, 'mediaAnchor.point'), title: mediaAnchorDetailText(anchor, measures) };
    case 'image_box': return { label: translate(locale, 'mediaAnchor.box'), title: mediaAnchorDetailText(anchor, measures) };
    case 'media_timestamp': return { label: chip.label, title: mediaAnchorDetailText(anchor, measures) };
    case 'candidate_choice': {
      const label = translate(locale, 'mediaAnchor.candidate', { n: anchor.candidate_index + 1 });
      return { label, title: label };
    }
    default: return anchor satisfies never;
  }
}
