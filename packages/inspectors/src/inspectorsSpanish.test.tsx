import { cleanup, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { createDefaultPortsForKind, describeLoopEndCondition } from '@prometheon/contracts';
import type { FlowNode, NodeKind, NodeReplacementMessage, ReviewComment } from '@prometheon/contracts';
import { setLocale } from '@prometheon/ui';
import { CodeNodeInspector } from './CodeNodeInspector';
import { SubFlowNodeInspector } from './SubFlowNodeInspector';
import { NodeReplacementPanel } from './NodeReplacementPanel';
import { InlineCommentThread, formatLineRange } from './diff/InlineCommentThread';
import { mediaAnchorChipText } from './diff/mediaAnchorText';
import { replacementMessageText } from './nodeReplacementText';
import { XtermLogViewer } from './XtermLogViewer';

afterEach(() => { cleanup(); setLocale(null); });

function node(id: string, kind: NodeKind): FlowNode {
  const ports = createDefaultPortsForKind(kind);
  return { id, label: '', position: { x: 0, y: 0 }, kind, inputs: ports.inputs, outputs: ports.outputs };
}

const comment: ReviewComment = {
  id: 'c1', session_id: 's1', folder_id: 'f1', commit_sha: 'abc', path: 'src/a.ts', side: 'New', start_line: 3, end_line: 3,
  line_text: 'x', body: 'hola', state: 'Open', anchor_status: 'Anchored', created_at_ms: 0, updated_at_ms: 0,
};

describe('inspector panels in Spanish (1440x900)', () => {
  it('names the chrome of the code, flow-step, replacement and comment panels in Spanish', () => {
    setLocale('es');
    const code = node('code_1', { Code: { language: 'Python', script: 'print(1)', output_kind: 'Text', writes_code: false, timeout_secs: 60, env_names: [], reviewed: false } });
    const sub = node('sub_1', { SubFlow: { flow_id: '', output_kind: 'Any' } });
    const start = node('start', { Start: {} });
    const view = render(
      <div>
        <CodeNodeInspector node={code} runtime={undefined} logs={[]} apiBaseUrl="" onClose={vi.fn()} onUpdateNode={vi.fn()} />
        <SubFlowNodeInspector node={sub} runtime={undefined} logs={[]} apiBaseUrl="" onClose={vi.fn()} onUpdateNode={vi.fn()} />
        <NodeReplacementPanel node={start} evaluation={{ targetNodeId: 'start', isReplaceable: false, nonReplaceableReason: null, compatible: [], incompatible: [] }} onReplaceNode={vi.fn()} />
        <InlineCommentThread comment={comment} onUpdate={vi.fn(async () => undefined)} />
      </div>,
    );
    const text = view.container.textContent ?? '';
    const rows: readonly (readonly [string, string])[] = [
      ['code review badge', 'Sin revisar'],
      ['code review title', 'Hace falta revisarlo antes de ejecutarlo'],
      ['code env', 'Variables de entorno (solo nombres)'],
      ['code test run', 'Ejecución de prueba'],
      ['sub-flow subtitle', 'Ejecuta otro flujo como un solo paso'],
      ['sub-flow limits', 'Límites dentro'],
      ['replacement', 'Sustitución no disponible'],
      ['replacement fallback', 'Este nodo no se puede sustituir.'],
      ['comment state', 'Abierto'],
      ['comment action', 'Resolver'],
    ];
    for (const [where, words] of rows) expect([where, text.includes(words)]).toEqual([where, true]);
    expect(screen.getByTestId('code-node-review-status-badge').textContent).toBe('Sin revisar');
    expect(formatLineRange(4, 9)).toBe('Líneas 4–9');
  });

  it('says replacement reasons, media anchors and the log terminal in Spanish, and keeps the English words', () => {
    const end = describeLoopEndCondition({ exit_when: 'approved == true', until_data: [] });
    const cases: readonly (readonly [NodeReplacementMessage, string, string])[] = [
      [{ code: 'boundary' }, 'Start and End are flow boundary anchors and cannot be replaced.', 'Inicio y Fin son los extremos del flujo y no se pueden sustituir.'],
      [{ code: 'lost_loop', maxRounds: 3, end }, 'This loop\'s settings (at most 3 rounds; ends when the checker approves) will be discarded.', 'Se descartarán los ajustes de este bucle (como mucho 3 rondas; termina cuando el revisor aprueba).'],
      [{ code: 'input_label', mode: 'Text' }, 'Text Input', 'Entrada de texto'],
      [{ code: 'upstream_missing', edge: 'e1' }, 'Upstream edge "e1" references missing source node or port.', 'La conexión de entrada "e1" apunta a un nodo o puerto de origen que no existe.'],
    ];
    for (const [message, english] of cases) expect(replacementMessageText(message)).toBe(english);
    setLocale('es');
    for (const [message, , spanish] of cases) expect(replacementMessageText(message)).toBe(spanish);
    expect(mediaAnchorChipText({ kind: 'candidate_choice', try_id: 't1', candidate_index: 1 }).label).toBe('Candidato 2');
    render(<XtermLogViewer nodeId="n1" logs={[]} />);
    expect(screen.getByText('Terminal en directo')).toBeTruthy();
  });
});
