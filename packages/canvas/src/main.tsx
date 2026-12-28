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
import './styles.css';

// One worker client for the app; the preferences load before the first render so every screen
// can read them without opening Settings. A failed read leaves the app defaults in place.
const workerClient = createWorkerApiClient(resolveApiBaseUrl());
startApplyingSettings(workerClient);
void useAppSettingsStore.getState().load(workerClient).catch(() => undefined);
// The plugin list, so the Settings search finds plugins by name from the start.
startPluginsSearch(createPluginsApiClient(resolveApiBaseUrl()));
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
    <ConversationsClientContext value={createConversationsApiClient(resolveApiBaseUrl())}>
      <FlowWorkbench
        artifactsClient={createArtifactsApiClient(resolveApiBaseUrl())}
        catalogClient={createCatalogApiClient(resolveApiBaseUrl())}
        invocationsClient={createInvocationsApiClient(resolveApiBaseUrl())}
        limitsClient={createLimitsApiClient(resolveApiBaseUrl())}
        storageClient={createStorageApiClient(resolveApiBaseUrl())}
        workerClient={workerClient}
      />
    </ConversationsClientContext>
    <NotificationPrompt settingsClient={workerClient} />
  </StrictMode>,
);
