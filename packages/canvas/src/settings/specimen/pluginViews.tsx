import type { ReactElement } from 'react';
import { THEME_PART_TONES } from '@prometheon/contracts';
import { part, useI18n } from '@prometheon/ui';
import type { SpecimenEntry } from '../specimenContext';

function PluginViewsSpecimen(): ReactElement {
  const { t } = useI18n();
  const heading = t('themes.specimen.heading');

  return (
    <section {...part('plugin-surface')} className="flex flex-col gap-2 rounded-lg border border-border bg-card p-3 text-card-foreground">
      <h5 {...part('view-heading')} className="text-xs font-medium text-foreground">
        {heading}
      </h5>
      <div className="grid grid-cols-3 gap-1.5">
        {THEME_PART_TONES['matrix-cell'].map((tone, i) => (
          <div
            key={tone}
            {...part('matrix-cell', { tone, ...(i === 0 ? { state: 'selected' } : {}) })}
            className="rounded-sm border border-border bg-muted/50 px-2 py-1 text-center font-mono text-3xs tabular-nums text-foreground"
          >
            {tone}
          </div>
        ))}
      </div>
    </section>
  );
}

export const specimenEntry: SpecimenEntry = {
  id: 'plugin-views',
  title: 'Plugin views',
  order: 80,
  parts: ['plugin-surface', 'view-heading', 'matrix-cell'],
  render: (): ReactElement => <PluginViewsSpecimen />,
};
