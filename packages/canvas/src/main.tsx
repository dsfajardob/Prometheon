import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import {
  createCatalogApiClient,
  createInvocationsApiClient,
  createWorkerApiClient,
} from '@prometheon/domain';
import { syncThemeFromStorage } from '@prometheon/ui';
import { FlowWorkbench } from './FlowWorkbench';
import { resolveApiBaseUrl } from './origin';
import './styles.css';

syncThemeFromStorage();

const rootElement = document.getElementById('root');
if (rootElement === null) {
  throw new Error('Prometheon root mount element #root not found.');
}

createRoot(rootElement).render(
  <StrictMode>
    <FlowWorkbench
      catalogClient={createCatalogApiClient(resolveApiBaseUrl())}
      invocationsClient={createInvocationsApiClient(resolveApiBaseUrl())}
      workerClient={createWorkerApiClient(resolveApiBaseUrl())}
    />
  </StrictMode>,
);
