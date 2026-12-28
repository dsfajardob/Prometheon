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
  createWorkerApiClient,
  startDesktopNotifications,
  useAppSettingsStore,
} from '@prometheon/domain';
import { FlowWorkbench } from './FlowWorkbench';
import { NotificationPrompt } from './NotificationPrompt';
import { resolveApiBaseUrl } from './origin';
import { ConversationsClientContext } from './session/ConversationThreadsPanel';
import { startApplyingSettings } from './settings/applySettings';
import { startPluginsSearch } from './settings/builtinSections';
import './styles.css';

// One worker client for the app; the preferences load before the first render so every screen
// can read them without opening Settings. A failed read leaves the app defaults in place. The
// installed language packs are followed from the start, so the saved language shows anywhere.
const workerClient = createWorkerApiClient(resolveApiBaseUrl());
startApplyingSettings(workerClient, createLanguagesApiClient(resolveApiBaseUrl()));
void useAppSettingsStore.getState().load(workerClient).catch(() => undefined);
// The plugin list, so the Settings search finds plugins by name from the start.
startPluginsSearch(createPluginsApiClient(resolveApiBaseUrl()));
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
