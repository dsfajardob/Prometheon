import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import {
  createArtifactsApiClient,
  createCatalogApiClient,
  createConversationsApiClient,
  createInvocationsApiClient,
  createLanguagesApiClient,
  createLimitsApiClient,
  createPluginsApiClient,
  createStorageApiClient,
  createThemesApiClient,
  createWorkerApiClient,
  setNotificationSoundUrl,
  startDesktopNotifications,
  startNavigationAddressSync,
  useAppSettingsStore,
} from '@prometheon/domain';
import { getThemeRuntime, subscribeThemeRuntime } from '@prometheon/ui';
import { FlowWorkbench } from './FlowWorkbench';
import { NotificationPrompt } from './NotificationPrompt';
import { resolveApiBaseUrl } from './origin';
import { ConversationsClientContext } from './session/ConversationThreadsPanel';
import { startApplyingSettings } from './settings/applySettings';
import { startPluginsSearch } from './settings/builtinSections';
import { ThemePackProvider } from './settings/ThemePackProvider';
import './styles.css';

// One worker client, one themes client, and one languages client for the app; preferences, the
// saved theme copy, and installed language packs apply before the first render so every screen
// reads them without flashing. A failed read leaves defaults in place.
const apiBaseUrl = resolveApiBaseUrl();
const workerClient = createWorkerApiClient(apiBaseUrl);
const themesClient = createThemesApiClient(apiBaseUrl);
const languagesClient = createLanguagesApiClient(apiBaseUrl);
startApplyingSettings(workerClient, { themes: themesClient, languages: languagesClient });
void useAppSettingsStore.getState().load(workerClient).catch(() => undefined);
// The plugin list, so the Settings search finds plugins by name from the start.
startPluginsSearch(createPluginsApiClient(apiBaseUrl));
// Hand the active theme's notification sound URL to `@prometheon/domain` so domain stays theme-free.
const syncThemeNotificationSound = (): void => {
  const runtime = getThemeRuntime();
  const soundId = runtime.sounds['notify'];
  setNotificationSoundUrl(typeof soundId === 'string' && soundId.length > 0 ? runtime.assetUrl(soundId) : null);
};
syncThemeNotificationSound();
subscribeThemeRuntime(syncThemeNotificationSound);
// Desktop notifications stay silent until the user turns them on (in Settings or the one question).
startDesktopNotifications();
// The place lives in the address (`#/session/<id>/board`): Back, reload and a pasted link keep it. After the start screen is read.
startNavigationAddressSync();

const rootElement = document.getElementById('root');
if (rootElement === null) {
  throw new Error('Prometheon root mount element #root not found.');
}

createRoot(rootElement).render(
  <StrictMode>
    <ThemePackProvider themesClient={themesClient}>
      <ConversationsClientContext value={createConversationsApiClient(apiBaseUrl)}>
        <FlowWorkbench
          artifactsClient={createArtifactsApiClient(apiBaseUrl)}
          catalogClient={createCatalogApiClient(apiBaseUrl)}
          invocationsClient={createInvocationsApiClient(apiBaseUrl)}
          limitsClient={createLimitsApiClient(apiBaseUrl)}
          storageClient={createStorageApiClient(apiBaseUrl)}
          themesClient={themesClient}
          languagesClient={languagesClient}
          workerClient={workerClient}
          enableFirstRunWizard
        />
      </ConversationsClientContext>
      <NotificationPrompt settingsClient={workerClient} />
    </ThemePackProvider>
  </StrictMode>,
);
