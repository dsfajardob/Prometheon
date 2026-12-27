import type { ReactElement } from 'react';
import { cleanup, render } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import type { AssetWorkerConfig, FlowTurnDef } from '@prometheon/contracts';
import { formatDurationShort, setLocale } from '@prometheon/ui';
import { AssetWorkerFormSection } from './AssetWorkerFormSection';
import { ModelControl } from './ModelControl';
import { TurnGroupContainer } from './TurnGroupContainer';

beforeEach(() => { setLocale('es'); });
afterEach(() => { cleanup(); setLocale(null); });

const TURN: FlowTurnDef = { id: 'turn-es', order_index: 1, title: 'Spec', description: 'Write the spec', conversation_turns: 2 };
const BLOCK: AssetWorkerConfig = { ways: ['template', 'by_hand'], output_path: 'art/ui', max_tries: 5, candidate_count: 2, watch_folder: 'inbox' };

/** Each piece of the agent editor and the flow graph, the Spanish it shows, and the English it showed before. */
const PIECES: readonly (readonly [string, () => ReactElement, readonly string[], readonly string[]])[] = [
  ['model control', () => <ModelControl boundLayer="agent" provider="ClaudeCode" model={null} effort={null} harnesses={[]} onChange={vi.fn()} />,
    ['Modelo predeterminado', 'Predeterminado'], ['Default model']],
  ['asset worker', () => <AssetWorkerFormSection block={BLOCK} capabilities={{}} libraryToolsOn={[]} problemOf={(): undefined => undefined} folderHost={undefined} submitting={false} onChange={vi.fn()} />,
    ['Recursos', 'Formas que puede usar', 'Plantillas', 'A mano: lo haces tú', 'Vigilando', 'Dejar de vigilar', 'Guardar los archivos en', 'Intentos por recurso'],
    ['Ways it may use', 'Templates', 'By hand', 'Watching', 'Stop watching', 'Save files in', 'Tries per asset']],
  ['step container', () => <TurnGroupContainer turn={TURN} tone="slate" width={280} height={220} memberCount={0} />,
    ['0 nodos', 'Conversación · 2 turnos', 'Suelta un agente aquí'], ['nodes', 'Conversation', 'Drop an agent']],
];

it.each(PIECES)('shows the %s in Spanish', (_name, view, spanish, english) => {
  render(view());
  const text = document.body.textContent;
  for (const words of spanish) expect(text).toContain(words);
  for (const words of english) expect(text).not.toContain(words);
});

it('writes short durations with Spanish units and decimal mark', () => {
  expect([850, 2_400, 63_000].map((ms) => formatDurationShort(ms, 'es'))).toEqual(['850 ms', '2,4 s', '1 min 3 s']);
  expect([850, 2_400, 63_000].map((ms) => formatDurationShort(ms, 'en'))).toEqual(['850ms', '2.4s', '1m 3s']);
});
