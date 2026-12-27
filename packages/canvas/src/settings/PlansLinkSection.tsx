import type { ReactElement } from 'react';
import type { SettingsSectionProps } from '@prometheon/contracts';
import { useNavigationStore } from '@prometheon/domain';
import { Button, useI18n } from '@prometheon/ui';

/** Settings > Plans and prices: the prices and limits live on the Plans page now (METER-04). */
export default function PlansLinkSection(_props: SettingsSectionProps): ReactElement {
  const { t } = useI18n();
  return (
    <div className="flex flex-col items-start gap-3">
      <p className="text-xs text-muted-foreground">{t('settings.plansLink.note')}</p>
      <Button type="button" size="sm" variant="secondary" testId="settings-open-plans" onClick={(): void => { useNavigationStore.getState().setActivePage('plans'); }}>
        {t('settings.plansLink.open')}
      </Button>
    </div>
  );
}
