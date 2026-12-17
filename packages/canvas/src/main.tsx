import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import {
  createArtifactsApiClient,
  createCatalogApiClient,
  createConversationsApiClient,
  createInvocationsApiClient,
  createLimitsApiClient,
  createWorkerApiClient,
} from '@prometheon/domain';
import { syncThemeFromStorage } from '@prometheon/ui';
import { FlowWorkbench } from './FlowWorkbench';
import { resolveApiBaseUrl } from './origin';
import { ConversationsClientContext } from './session/ConversationThreadsPanel';
import './styles.css';

syncThemeFromStorage();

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
        workerClient={createWorkerApiClient(resolveApiBaseUrl())}
      />
    </ConversationsClientContext>
  </StrictMode>,
);
