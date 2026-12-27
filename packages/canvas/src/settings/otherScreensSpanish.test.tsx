import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { cleanup, render, screen, waitFor } from '@testing-library/react';
import type { ReactElement } from 'react';
import type { WorkerApiClient } from '@prometheon/domain';
import { codeNodeInspectorPlugin, nodeInspectorPlugin, subflowNodeInspectorPlugin } from '@prometheon/inspectors';
import { setLocale } from '@prometheon/ui';
import { GeneralGuardSettings } from './GeneralGuardSettings';
import { ConcurrencyConflictDialog } from '../versions/ConcurrencyConflictDialog';
import { UndoBanner } from '../versions/UndoBanner';

type Client = Pick<WorkerApiClient, 'getSettings' | 'patchSettings'>;
const client: Client = { getSettings: vi.fn<Client['getSettings']>().mockResolvedValue({}), patchSettings: vi.fn<Client['patchSettings']>() };
const noop = (): void => {};

beforeEach(() => { setLocale('es'); });
afterEach(() => { cleanup(); setLocale(null); });

describe('settings and other screens in Spanish', () => {
  it('names the starter inspector plugins in the chosen language', () => {
    expect([codeNodeInspectorPlugin.label, subflowNodeInspectorPlugin.label, nodeInspectorPlugin.label])
      .toEqual(['Inspector de nodos de código', 'Inspector de pasos de flujo', 'Inspector de nodos']);
  });

  /** A screen, Spanish text it shows, and English chrome that must be gone; names people gave stay as written. */
  const SCREENS: readonly (readonly [string, () => ReactElement, readonly string[], readonly string[]])[] = [
    ['stall guard', () => <GeneralGuardSettings workerClient={client} />, ['Vigilancia de bloqueos', 'Avisar tras un silencio de', 'minutos'], ['Stall guard', 'minutes']],
    ['undo banner', () => <UndoBanner message="Saved Ada." onUndo={noop} onDismiss={noop} />, ['Deshacer', 'Saved Ada.'], ['Undo']],
    ['conflict dialog', () => (
      <ConcurrencyConflictDialog
        open entityKindLabel="flow" entityName="Calculadora" onKeepMine={noop} onTakeTheirs={noop} onCancel={noop}
        conflict={{ current_revision: 4, summary: 'Renamed the flow.', changes: [{ field: 'name', before: 'A', after: 'B' }] }}
      />
    ), ['Este flujo cambió antes de que guardaras', 'Calculadora se actualizó en otro lugar', '1 campo cambiado', 'Conservar lo mío', 'Renamed the flow.'], ['Keep mine', 'Take theirs', 'changed field']],
  ];

  it.each(SCREENS)('%s', async (_name, view, spanish, english) => {
    render(view());
    await waitFor(() => { expect(document.body.textContent).toContain(spanish[0]); });
    const text = document.body.textContent;
    for (const words of spanish) expect(text).toContain(words);
    for (const words of english) expect(text).not.toContain(words);
    expect(screen.queryAllByRole('alert')).toHaveLength(0);
  });
});
