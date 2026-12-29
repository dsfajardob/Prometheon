import type { ReactElement } from 'react';
import { Icon, part, useI18n } from '@prometheon/ui';
import type { SpecimenEntry } from '../specimenContext';

function ShellSpecimen(): ReactElement {
  const { t } = useI18n();
  const heading = t('themes.specimen.heading');
  const placeholder = t('themes.specimen.placeholder');

  return (
    <div className="flex flex-col gap-3">
      <div {...part('well')} className="relative overflow-hidden rounded-lg border border-border bg-canvas p-3">
        <div {...part('app-backdrop')} aria-hidden="true" className="pointer-events-none absolute inset-0 bg-muted/20" />
        <div className="relative flex flex-col gap-2">
          <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
            <nav {...part('nav', { variant: 'sidebar' })} aria-label="nav" className="flex flex-col gap-1.5 rounded-md border border-sidebar-border bg-sidebar p-2 text-sidebar-foreground">
              <div {...part('nav-header')} className="border-b border-sidebar-border px-2 pb-1.5 text-xs font-semibold">
                {heading}
              </div>
              <div {...part('nav-section-label')} className="px-2 pt-0.5 text-2xs font-medium text-muted-foreground">
                {t('shell.page.flows')}
              </div>
            </nav>
            <div className="flex flex-col gap-2">
              <div {...part('context-bar')} className="flex items-center justify-between gap-2 rounded-md border border-border bg-popover/90 px-2.5 py-1.5 text-xs text-popover-foreground shadow-card">
                <span className="font-medium">{heading}</span>
                <span className="text-2xs text-muted-foreground">{t('themes.specimen.item', { n: 1 })}</span>
              </div>
              <div className="flex items-center gap-2">
                <div {...part('hud')} className="inline-flex items-center gap-1.5 rounded-md border border-border bg-popover/90 px-2 py-1 text-2xs text-popover-foreground shadow-card">
                  <span>100%</span>
                </div>
                <div {...part('toolbar')} className="inline-flex items-center gap-1.5 rounded-md border border-border bg-muted/65 px-2 py-1 text-2xs text-foreground">
                  <Icon name="search" className="size-3 shrink-0" aria-hidden="true" />
                  <span>{t('themes.specimen.action')}</span>
                </div>
              </div>
            </div>
          </div>
          <div {...part('command-line', { state: 'focus' })} className="flex items-center gap-2 rounded-md border border-border bg-popover px-3 py-1.5 text-xs text-popover-foreground shadow-card">
            <Icon name="terminal" className="size-3.5 shrink-0 text-muted-foreground" aria-hidden="true" />
            <span className="truncate text-muted-foreground">{placeholder}</span>
            <kbd {...part('kbd')} className="ml-auto rounded-sm border border-border bg-muted px-1 py-0.5 font-mono text-4xs text-muted-foreground">/</kbd>
          </div>
        </div>
      </div>
    </div>
  );
}

export const specimenEntry: SpecimenEntry = {
  id: 'shell',
  title: 'Shell & command line',
  order: 65,
  parts: [
    'app-backdrop', 'nav', 'nav-header', 'nav-section-label',
    'context-bar', 'command-line', 'hud', 'toolbar',
  ],
  render: (): ReactElement => <ShellSpecimen />,
};
