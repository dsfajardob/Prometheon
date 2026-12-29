import type { ReactElement } from 'react';
import { part, resolveAnnotationText, useI18n, useThemeSlot } from '@prometheon/ui';
import type { SpecimenEntry } from '../specimenContext';

function AnnotationsSpecimen(): ReactElement {
  const { locale } = useI18n();
  const mode = useThemeSlot('annotations');
  const maxPerView = useThemeSlot('annotations.max-per-view');

  return (
    <div className="flex flex-col gap-2.5">
      <div className="flex flex-wrap items-center gap-3 text-2xs text-muted-foreground">
        <span>Slot: <strong className="font-medium text-foreground">{mode}</strong></span>
        <span>Max per view: <strong className="font-medium text-foreground tabular-nums">{String(maxPerView)}</strong></span>
      </div>
      <div className="flex flex-wrap items-center gap-4">
        <span
          {...part('annotation')}
          data-annotation-anchor="home.live"
          className="pointer-events-none inline-flex shrink-0 select-none items-center gap-1 whitespace-nowrap font-note text-note leading-tight text-primary"
        >
          <svg
            viewBox="0 0 16 12"
            width="16"
            height="12"
            fill="none"
            stroke="currentColor"
            strokeWidth="1.5"
            strokeLinecap="round"
            strokeLinejoin="round"
            aria-hidden="true"
            className="h-3 w-4 shrink-0"
          >
            <path d="M15 4.5C11.5 5 6.5 6.5 2 8.5M2 8.5L5.2 5.2M2 8.5L5.8 10.6" />
          </svg>
          <span>{resolveAnnotationText('home.live', locale, 4)}</span>
        </span>
        <span
          {...part('annotation')}
          data-annotation-anchor="turns.halfway"
          className="pointer-events-none inline-flex shrink-0 select-none items-center gap-1 whitespace-nowrap font-note text-note leading-tight text-primary"
        >
          <svg
            viewBox="0 0 16 12"
            width="16"
            height="12"
            fill="none"
            stroke="currentColor"
            strokeWidth="1.5"
            strokeLinecap="round"
            strokeLinejoin="round"
            aria-hidden="true"
            className="h-3 w-4 shrink-0"
          >
            <path d="M15 4.5C11.5 5 6.5 6.5 2 8.5M2 8.5L5.2 5.2M2 8.5L5.8 10.6" />
          </svg>
          <span>{resolveAnnotationText('turns.halfway', locale)}</span>
        </span>
      </div>
    </div>
  );
}

export const specimenEntry: SpecimenEntry = {
  id: 'annotations',
  title: 'Margin notes',
  order: 38,
  parts: ['annotation'],
  render: (): ReactElement => <AnnotationsSpecimen />,
};
