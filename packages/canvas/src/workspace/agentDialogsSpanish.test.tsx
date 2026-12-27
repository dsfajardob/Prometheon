import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import { createStarterAgents } from '@prometheon/domain';
import { makeHarnessOverviewsFromDefinitions } from '@prometheon/domain/testing';
import { setLocale } from '@prometheon/ui';
import { AgentsTab } from './AgentsTab';

beforeEach(() => {
  vi.stubGlobal('fetch', () => Promise.reject(new TypeError('no daemon in tests')));
  setLocale('es');
});
afterEach(() => { cleanup(); vi.unstubAllGlobals(); setLocale(null); });

const AGENTS = createStarterAgents(1_765_000_000_000);
const FIRST = AGENTS[0];

/** How each dialog opens, Spanish it must show, and English it showed before. */
const DIALOGS: readonly (readonly [string, (id: string) => void, readonly string[], readonly string[]])[] = [
  ['editor', (id) => { fireEvent.click(screen.getByTestId(`agent-edit-${id}`)); },
    ['Volver a Agentes', 'Editar agente ·', 'Prompts', 'Prompt de sistema', 'Skills y herramientas', 'Permisos', 'Límites', 'Tipo de salida', 'Variables de entorno (solo nombres)', 'Comandos personalizados', 'Si se agota'],
    ['Back to Agents', 'Edit Agent', 'System prompt', 'Skills and tools', 'Permissions', 'Limits', 'Output type', 'Environment variables', 'Personalized commands', 'If it runs out', 'Max agent turns']],
  ['test', (id) => { fireEvent.click(screen.getByTestId(`agent-actions-menu-${id}`)); fireEvent.click(screen.getByTestId(`agent-test-${id}`)); },
    ['Probar ', 'Carpeta de trabajo', 'Brief de la prueba', 'Ejecutar la prueba'],
    ['Test ', 'Workspace folder', 'Trial brief', 'Run trial']],
  ['import JSON', () => { fireEvent.click(screen.getByTestId('agents-more-actions')); fireEvent.click(screen.getByTestId('agents-import-json-button')); },
    ['Importar un JSON declarativo de agente', 'Elegir un archivo .json', 'Importar agente'],
    ['Import Declarative Agent JSON', 'Choose .json file', 'Import Agent']],
];

it.each(DIALOGS)('shows the %s dialog of the Agents page in Spanish', (_name, open, spanish, english) => {
  expect(FIRST).toBeDefined();
  if (FIRST === undefined) return;
  render(<AgentsTab projectId={null} agents={AGENTS} harnesses={makeHarnessOverviewsFromDefinitions()} onCreateAgent={vi.fn()} onUpdateAgent={vi.fn()} onDuplicateAgent={vi.fn()} onDeleteAgent={vi.fn()} />);
  open(FIRST.id);
  const text = document.body.textContent;
  for (const words of spanish) expect(text).toContain(words);
  for (const words of english) expect(text).not.toContain(words);
});
