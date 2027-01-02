import { useState } from 'react';
import type { ReactElement } from 'react';
import type { SummaryImage } from '@prometheon/contracts';
import { Button, Icon, part, useI18n } from '@prometheon/ui';

/** Product screenshots as thumbnails; one opens larger under the grid until closed. */
export function ScreenshotGallery(props: { readonly images: readonly SummaryImage[]; readonly contentUrl: (id: string) => string; readonly testIdPrefix: string }): ReactElement {
  const { images, contentUrl, testIdPrefix } = props;
  const { t } = useI18n();
  const [open, setOpen] = useState<string | null>(null);
  const shown = images.find((i) => i.artifact_id === open);
  return (
    <div className="space-y-2">
      <ul className="grid grid-cols-1 gap-2 sm:grid-cols-2 md:grid-cols-3">
        {images.map((image) => (
          <li key={image.artifact_id}>
            <button type="button" {...part('button', { variant: 'ghost', state: { pressed: open === image.artifact_id } })} data-testid={`${testIdPrefix}-${image.artifact_id}`} aria-pressed={open === image.artifact_id} onClick={() => { setOpen(open === image.artifact_id ? null : image.artifact_id); }} className="block w-full overflow-hidden rounded-md border border-border bg-muted text-left focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring">
              <img src={contentUrl(image.artifact_id)} alt={image.name} loading="lazy" className="aspect-video w-full object-cover" />
              <span className="block truncate px-2 py-1 text-2xs text-muted-foreground">{image.name}</span>
            </button>
          </li>
        ))}
      </ul>
      {shown !== undefined ? (
        <figure {...part('card')} data-testid={`${testIdPrefix}-open`} className="relative rounded-md border border-border bg-card p-2">
          <img src={contentUrl(shown.artifact_id)} alt={shown.name} className="max-h-[60vh] w-full object-contain" />
          <figcaption className="pt-1 text-2xs text-muted-foreground">{shown.name}</figcaption>
          <Button variant="ghost" size="sm" testId={`${testIdPrefix}-close`} ariaLabel={t('summary.closeScreenshot')} className="absolute top-1 right-1" onClick={() => { setOpen(null); }}><Icon name="x" /></Button>
        </figure>
      ) : null}
    </div>
  );
}
