import type { ReactElement } from 'react';
import { StatusIndicator, part, useI18n } from '@prometheon/ui';
import type { SpecimenEntry } from '../specimenContext';

function HomeSpecimen(): ReactElement {
  const { t } = useI18n();
  const heading = t('themes.specimen.heading');
  const body = t('themes.specimen.body');

  return (
    <div className="flex flex-col gap-3">
      <div {...part('hero')} className="flex flex-col gap-1 rounded-lg border border-border bg-card p-3 text-card-foreground">
        <div {...part('hero-value')} className="flex items-baseline gap-2 text-2xl font-semibold tracking-tight tabular-nums">
          <span {...part('hero-numeral', { status: 'running' })}>4</span>
          <span {...part('hero-word', { status: 'running' })}>running</span>
        </div>
        <p {...part('hero-line', { status: 'idle' })} className="text-xs text-muted-foreground">
          {body}
        </p>
      </div>
      <div className="grid grid-cols-2 gap-2">
        <div {...part('session-tile', { state: 'first', status: 'running' })} className="flex flex-col gap-1 rounded-lg border border-border bg-card p-2.5 text-card-foreground shadow-card">
          <div className="flex items-center justify-between gap-2">
            <span {...part('session-tile-title')} className="truncate text-xs font-medium text-foreground">{heading}</span>
            <StatusIndicator shape="running" />
          </div>
          <span className="text-2xs tabular-nums text-muted-foreground">{t('themes.specimen.item', { n: 1 })}</span>
        </div>
        <div {...part('session-tile', { state: 'last', status: 'done' })} className="flex flex-col gap-1 rounded-lg border border-border bg-card p-2.5 text-card-foreground shadow-card">
          <div className="flex items-center justify-between gap-2">
            <span {...part('session-tile-title')} className="truncate text-xs font-medium text-foreground">{t('themes.specimen.item', { n: 2 })}</span>
            <StatusIndicator shape="done" />
          </div>
          <span className="text-2xs tabular-nums text-muted-foreground">{t('themes.specimen.note')}</span>
        </div>
      </div>
    </div>
  );
}

export const specimenEntry: SpecimenEntry = {
  id: 'home',
  title: 'Home hero & tiles',
  order: 45,
  parts: [
    'hero', 'hero-value', 'hero-numeral', 'hero-word', 'hero-line',
    'session-tile', 'session-tile-title',
  ],
  render: (): ReactElement => <HomeSpecimen />,
};
