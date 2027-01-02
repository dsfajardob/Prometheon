import type { ReactElement } from 'react';
import { Icon, IconContext, part, useI18n, useThemeSlot } from '@prometheon/ui';
import { shouldShowDockLabel } from '../../shell/nav/AppDock';
import { navItemClassName } from '../../shell/nav/navPageMeta';
import type { SpecimenEntry } from '../specimenContext';

function DockSpecimen(): ReactElement {
  const { t } = useI18n();
  const dockLabels = useThemeSlot('dock.labels');
  const activeShow = shouldShowDockLabel(dockLabels, true);
  const idleShow = shouldShowDockLabel(dockLabels, false);

  const itemClass = (show: boolean, active: boolean): string =>
    navItemClassName({ orientation: 'horizontal', compact: !show, labels: show ? 'under' : 'none' }, active);

  return (
    <div className="flex flex-col items-center gap-2 py-1">
      <IconContext context="nav">
        <nav
          {...part('dock')}
          aria-label={t('shell.sidebar.primary')}
          className="relative isolate inline-flex items-center gap-1 rounded-2xl border border-border bg-popover/90 px-2 py-1 text-popover-foreground shadow-pop backdrop-blur-md"
        >
          <button
            type="button"
            aria-current="page"
            {...(!activeShow ? { 'aria-label': t('shell.page.home') } : {})}
            {...part('nav-item', { variant: 'dock', state: { current: true, attention: true } })}
            className={itemClass(activeShow, true)}
          >
            <Icon name="home" className="h-4 w-4 shrink-0" aria-hidden="true" />
            {activeShow ? <span className="truncate">{t('shell.page.home')}</span> : null}
            <span className="absolute top-1 right-1 rounded-full bg-status-warning/16 px-1 py-0.5 text-4xs leading-none font-medium tabular-nums text-status-warning">
              2
            </span>
          </button>
          <button
            type="button"
            {...(!idleShow ? { 'aria-label': t('shell.page.agents') } : {})}
            {...part('nav-item', { variant: 'dock' })}
            className={itemClass(idleShow, false)}
          >
            <Icon name="bot" className="h-4 w-4 shrink-0" aria-hidden="true" />
            {idleShow ? <span className="truncate">{t('shell.page.agents')}</span> : null}
          </button>
          <button
            type="button"
            {...(!idleShow ? { 'aria-label': t('shell.page.flows') } : {})}
            {...part('nav-item', { variant: 'dock' })}
            className={itemClass(idleShow, false)}
          >
            <Icon name="git-branch" className="h-4 w-4 shrink-0" aria-hidden="true" />
            {idleShow ? <span className="truncate">{t('shell.page.flows')}</span> : null}
          </button>
          <button
            type="button"
            {...(!idleShow ? { 'aria-label': t('shell.nav.moreLabel') } : {})}
            {...part('nav-item', { variant: 'dock' })}
            className={itemClass(idleShow, false)}
          >
            <Icon name="chevron-up" className="h-4 w-4 shrink-0" aria-hidden="true" />
            {idleShow ? <span className="truncate">{t('shell.nav.more')}</span> : null}
          </button>
        </nav>
      </IconContext>
    </div>
  );
}

export const specimenEntry: SpecimenEntry = {
  id: 'dock',
  title: 'Navigation dock',
  order: 70,
  parts: ['dock', 'nav-item'],
  render: (): ReactElement => <DockSpecimen />,
};
