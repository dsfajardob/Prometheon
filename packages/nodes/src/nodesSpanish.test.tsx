import type { ReactElement } from 'react';
import { cleanup, render } from '@testing-library/react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';
import type { AssetWorkerConfig, FlowTurnDef, NodePlugin } from '@prometheon/contracts';
import { formatDurationShort, setLocale } from '@prometheon/ui';
import { AssetWorkerFormSection } from './AssetWorkerFormSection';
import { ModelControl } from './ModelControl';
import { TurnGroupContainer } from './TurnGroupContainer';
import { inputNodePlugin } from './inputNodePlugin';
import { loopControllerNodePlugin } from './loopControllerNodePlugin';
import { routerNodePlugin } from './routerNodePlugin';
import { startNodePlugin } from './startNodePlugin';

beforeEach(() => { setLocale('es'); });
afterEach(() => { cleanup(); setLocale(null); });

const TURN: FlowTurnDef = { id: 'turn-es', order_index: 1, title: 'Spec', description: 'Write the spec', conversation_turns: 2 };
const BLOCK: AssetWorkerConfig = { ways: ['template', 'by_hand'], output_path: 'art/ui', max_tries: 5, candidate_count: 2, watch_folder: 'inbox' };

/** A node plugin's config editor on its default node. */
function editorOf(plugin: NodePlugin): ReactElement {
  const Editor = plugin.ConfigEditorComponent;
  return Editor === undefined ? <p /> : <Editor node={plugin.createDefaultNode('n_es', { x: 0, y: 0 })} onChange={vi.fn()} />;
}

/** Each piece of the agent editor and the flow graph, the Spanish it shows, and the English it showed before. */
const PIECES: readonly (readonly [string, () => ReactElement, readonly string[], readonly string[]])[] = [
  ['model control', () => <ModelControl boundLayer="agent" provider="ClaudeCode" model={null} effort={null} harnesses={[]} onChange={vi.fn()} />,
    ['Modelo predeterminado', 'Predeterminado'], ['Default model']],
  ['asset worker', () => <AssetWorkerFormSection block={BLOCK} capabilities={{}} libraryToolsOn={[]} problemOf={(): undefined => undefined} folderHost={undefined} submitting={false} onChange={vi.fn()} />,
    ['Recursos', 'Formas que puede usar', 'Plantillas', 'A mano: lo haces tú', 'Vigilando', 'Dejar de vigilar', 'Guardar los archivos en', 'Intentos por recurso'],
    ['Ways it may use', 'Templates', 'By hand', 'Watching', 'Stop watching', 'Save files in', 'Tries per asset']],
  ['step container', () => <TurnGroupContainer turn={TURN} tone="slate" width={280} height={220} memberCount={0} />,
    ['0 nodos', 'Conversación · 2 turnos', 'Suelta un agente aquí'], ['nodes', 'Conversation', 'Drop an agent']],
  ['loop editor', () => editorOf(loopControllerNodePlugin),
    ['Etiqueta del nodo', 'Máximo de rondas', 'Condiciones de datos (0)', 'Añadir condición', 'Termina cuando el revisor aprueba'],
    ['Node Label', 'Max Iterations', 'Data Predicates', 'Add Predicate', 'Ends when the checker approves']],
  ['router editor', () => editorOf(routerNodePlugin), ['Ramas', 'Añadir rama', 'No hay ramas condicionales'], ['Branches', 'Add branch', 'No conditional branches']],
  ['input editor', () => editorOf(inputNodePlugin), ['Tipo de medio de la entrada', 'Brief de texto'], ['Input Media Type', 'Text Brief']],
  ['start editor', () => editorOf(startNodePlugin), ['Etiqueta de inicio'], ['Start Label']],
];

it.each(PIECES)('shows the %s in Spanish', (_name, view, spanish, english) => {
  render(view());
  const text = document.body.textContent;
  for (const words of spanish) expect(text).toContain(words);
  for (const words of english) expect(text).not.toContain(words);
});

it('names the node kinds in the palette in Spanish', () => {
  expect([loopControllerNodePlugin, routerNodePlugin, inputNodePlugin, startNodePlugin].map((p) => p.displayName)).toEqual(['Bucle', 'Enrutador', 'Entrada', 'Inicio']);
  expect(routerNodePlugin.description).toBe('Dirige la ejecución por ramas de salida condicionales.');
});

it('writes short durations with Spanish units and decimal mark', () => {
  expect([850, 2_400, 63_000].map((ms) => formatDurationShort(ms, 'es'))).toEqual(['850 ms', '2,4 s', '1 min 3 s']);
  expect([850, 2_400, 63_000].map((ms) => formatDurationShort(ms, 'en'))).toEqual(['850ms', '2.4s', '1m 3s']);
});
