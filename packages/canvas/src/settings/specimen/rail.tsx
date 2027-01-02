import type { ReactElement } from 'react';
import { Icon, IconContext, Protected, part, useI18n, useThemeSlot } from '@prometheon/ui';
import { navItemClassName } from '../../shell/nav/navPageMeta';
import type { SpecimenEntry } from '../specimenContext';

function RailSpecimen(): ReactElement {
  const { t } = useI18n();
  const stopModel = useThemeSlot('stop.model');
  const itemClass = (active: boolean): string =>
    navItemClassName({ orientation: 'vertical', compact: false, labels: 'under' }, active);

  return (
    <div className="flex items-start gap-3 py-1">
      <IconContext context="nav">
        <aside
          {...part('rail')}
          style={{ width: 'var(--nav-rail-width)' }}
          className="relative isolate flex flex-col items-center gap-2 rounded-lg border border-sidebar-border bg-sidebar px-1.5 py-2 text-sidebar-foreground"
        >
          <div className="flex w-full flex-col items-center gap-1">
            <button
              type="button"
              aria-current="page"
              {...part('nav-item', { variant: 'rail', state: { current: true, attention: true } })}
              className={itemClass(true)}
            >
              <Icon name="home" className="h-4 w-4 shrink-0" aria-hidden="true" />
              <span className="max-w-full truncate text-center">{t('shell.page.home')}</span>
              <span className="absolute top-1 right-1 rounded-full bg-status-warning/16 px-1 py-0.5 text-4xs leading-none font-medium tabular-nums text-status-warning">
                2
              </span>
            </button>
            <button
              type="button"
              {...part('nav-item', { variant: 'rail' })}
              className={itemClass(false)}
            >
              <Icon name="bot" className="h-4 w-4 shrink-0" aria-hidden="true" />
              <span className="max-w-full truncate text-center">{t('shell.page.agents')}</span>
            </button>
            <button
              type="button"
              {...part('nav-item', { variant: 'rail' })}
              className={itemClass(false)}
            >
              <Icon name="git-branch" className="h-4 w-4 shrink-0" aria-hidden="true" />
              <span className="max-w-full truncate text-center">{t('shell.page.flows')}</span>
            </button>
            <button
              type="button"
              {...part('nav-item', { variant: 'rail' })}
              className={itemClass(false)}
            >
              <Icon name="chevron-right" className="h-4 w-4 shrink-0" aria-hidden="true" />
              <span className="max-w-full truncate text-center">{t('shell.nav.more')}</span>
            </button>
          </div>
          <div className="mt-1 flex w-full flex-col items-center gap-1 border-t border-sidebar-border pt-2">
            <Protected level="guarded" as="span">
              <span className="flex w-full flex-col items-center gap-1">
                <button
                  type="button"
                  aria-label={t('shell.sidebar.stopEverything')}
                  {...part('button', { variant: stopModel === 'round' ? 'danger' : 'ghost', size: 'icon' })}
                  className={
                    stopModel === 'round'
                      ? 'flex size-10 items-center justify-center rounded-full bg-destructive text-destructive-foreground shadow-sm'
                      : 'flex size-8 items-center justify-center rounded-md text-status-error hover:bg-status-error/12'
                  }
                >
                  <Icon name="octagon-x" className="h-4 w-4" aria-hidden="true" />
                </button>
                <span aria-hidden="true" className="max-w-full truncate text-center text-4xs leading-tight font-medium text-destructive">
                  {t('shell.sidebar.stopEverything')}
                </span>
              </span>
            </Protected>
          </div>
        </aside>
      </IconContext>
    </div>
  );
}

export const specimenEntry: SpecimenEntry = {
  id: 'rail',
  title: 'Navigation rail',
  order: 68,
  parts: ['rail', 'nav-item'],
  render: (): ReactElement => <RailSpecimen />,
};
