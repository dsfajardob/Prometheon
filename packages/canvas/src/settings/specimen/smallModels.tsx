import type { ReactElement } from 'react';
import { Panel, part, useI18n } from '@prometheon/ui';
import type { SpecimenEntry } from '../specimenContext';

function SmallModelsSpecimen(): ReactElement {
  const { t } = useI18n();
  const heading = t('themes.specimen.heading');
  const body = t('themes.specimen.body');

  return (
    <div className="flex flex-col gap-3">
      <Panel title={heading}>
        <div {...part('card')} className="relative mt-2 rounded-lg border border-border bg-card px-3 pb-3 pt-4">
          <span
            {...part('legend')}
            className="absolute top-0 left-3 -translate-y-1/2 bg-card px-1.5 text-mid font-medium tracking-tight text-foreground"
          >
            {heading}
          </span>
          <p className="text-xs text-muted-foreground">{body}</p>
        </div>
      </Panel>
    </div>
  );
}

export const specimenEntry: SpecimenEntry = {
  id: 'small-models',
  title: 'Legend headers',
  order: 75,
  parts: ['legend'],
  render: (): ReactElement => <SmallModelsSpecimen />,
};
