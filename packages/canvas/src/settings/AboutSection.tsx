import { useContext, useEffect, useState } from 'react';
import type { ReactElement } from 'react';
import type { SettingsSectionProps } from '@prometheon/contracts';
import { useNavigationStore } from '@prometheon/domain';
import { Button, SettingRow, useI18n } from '@prometheon/ui';
import { useSetupWizardStore } from '../onboarding/setupWizardStore';
import { resolveApiBaseUrl } from '../origin';
import { BrandMark } from '../shell/nav/NavBrand';
import { SettingsClientsContext } from './settingsClientsContext';

/** About: the product, the daemon's version and where the app talks to it. */
export default function AboutSection(props: SettingsSectionProps): ReactElement {
  const { focusedEntryId } = props;
  const { workerClient } = useContext(SettingsClientsContext);
  const [version, setVersion] = useState<string | null>(null);
  const { t } = useI18n();

  useEffect((): (() => void) => {
    let live = true;
    void workerClient?.getSettingsStorage().then((info): void => { if (live) setVersion(info.daemon_version); }).catch((): void => undefined);
    return (): void => { live = false; };
  }, [workerClient]);

  return (
    <div className="flex max-w-2xl flex-col" data-testid="settings-section-about">
      <div className="flex items-center gap-3 py-3" data-testid="settings-about-product">
        <BrandMark size="md" />
        <div className="min-w-0">
          <p className="text-sm font-medium text-foreground">Prometheon</p>
          <p className="mt-0.5 text-xs text-muted-foreground">{t('settings.about.tagline')}</p>
        </div>
      </div>
      <SettingRow label={t('settings.entry.about-version')} source="app_default" testId="settings-about-version" focused={focusedEntryId === 'about-version'}>
        <span className="text-sm text-foreground tabular-nums" data-testid="settings-about-version-value">{version ?? '…'}</span>
      </SettingRow>
      <SettingRow label={t('settings.entry.about-address')} source="app_default" testId="settings-about-address" focused={focusedEntryId === 'about-address'}>
        <span className="font-mono text-xs text-foreground" data-testid="settings-about-address-value">{resolveApiBaseUrl()}</span>
      </SettingRow>
      <SettingRow label={t('settings.entry.about-diagnostics')} description={t('settings.about.diagnosticsHint')} source="app_default" testId="settings-about-diagnostics" focused={focusedEntryId === 'about-diagnostics'}>
        <Button type="button" size="sm" variant="secondary" testId="settings-open-diagnostics" onClick={(): void => { useNavigationStore.getState().setActivePage('diagnostics'); }}>
          {t('settings.about.openDiagnostics')}
        </Button>
      </SettingRow>
      <SettingRow label={t('settings.entry.about-setup-wizard')} description={t('settings.about.setupWizardHint')} source="app_default" testId="settings-about-setup-wizard" focused={focusedEntryId === 'about-setup-wizard'}>
        <Button type="button" size="sm" variant="secondary" testId="settings-run-setup-wizard" onClick={(): void => { useSetupWizardStore.getState().open(); }}>
          {t('settings.about.runSetupWizard')}
        </Button>
      </SettingRow>
    </div>
  );
}
