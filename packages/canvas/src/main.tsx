import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import {
  createArtifactsApiClient,
  createCatalogApiClient,
  createConversationsApiClient,
  createInvocationsApiClient,
  createLimitsApiClient,
  createPluginsApiClient,
  createStorageApiClient,
  createThemesApiClient,
  createWorkerApiClient,
  setNotificationSoundUrl,
  startDesktopNotifications,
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

// One worker client and one themes client for the app; preferences and the saved theme copy apply
// before the first render so every screen reads them without flashing. A failed read leaves defaults.
const apiBaseUrl = resolveApiBaseUrl();
const workerClient = createWorkerApiClient(apiBaseUrl);
const themesClient = createThemesApiClient(apiBaseUrl);
startApplyingSettings(workerClient, themesClient);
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
          workerClient={workerClient}
        />
      </ConversationsClientContext>
      <NotificationPrompt settingsClient={workerClient} />
    </ThemePackProvider>
  </StrictMode>,
);
