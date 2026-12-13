import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import { FlowWorkbench } from './FlowWorkbench';
import './styles.css';

const rootElement = document.getElementById('root');
if (rootElement === null) {
  throw new Error('Prometheon root mount element #root not found.');
}

createRoot(rootElement).render(
  <StrictMode>
    <FlowWorkbench />
  </StrictMode>,
);
