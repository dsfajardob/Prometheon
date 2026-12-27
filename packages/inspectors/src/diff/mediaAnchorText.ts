import { mediaAnchorChip } from '@prometheon/contracts';
import type { AssetMeasures, MediaCommentAnchor } from '@prometheon/contracts';
import { getLocale, translate } from '@prometheon/ui';

/** `mediaAnchorChip` in the person's language: the chip words are translated; clock times and the detailed title stay as written. */
export function mediaAnchorChipText(anchor: MediaCommentAnchor, measures?: AssetMeasures | null): { readonly label: string; readonly title: string } {
  const chip = mediaAnchorChip(anchor, measures);
  const locale = getLocale();
  switch (anchor.kind) {
    case 'image_point': return { label: translate(locale, 'mediaAnchor.point'), title: chip.title };
    case 'image_box': return { label: translate(locale, 'mediaAnchor.box'), title: chip.title };
    case 'media_timestamp': return chip;
    case 'candidate_choice': {
      const label = translate(locale, 'mediaAnchor.candidate', { n: anchor.candidate_index + 1 });
      return { label, title: label };
    }
    default: return anchor satisfies never;
  }
}
