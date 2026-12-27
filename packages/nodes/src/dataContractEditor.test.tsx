import { useState } from 'react';
import type { ReactElement } from 'react';
import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { ReactFlowProvider } from '@xyflow/react';
import { afterEach, describe, expect, it } from 'vitest';
import { buildAgentOutputContract, createDefaultPortsForKind, validateDataFields } from '@prometheon/contracts';
import type { AgentProfile, DataFieldDef, FlowNode, NodeKind, OutputContract, OutputKind } from '@prometheon/contracts';
import { DataFieldsEditor, setLocale } from '@prometheon/ui';
import { dataFieldErrors } from './dataFieldWords';
import { AgentCard } from './AgentCard';
import { codeNodePlugin } from './codeNodePlugin';

const FORBIDDEN_DESIGN_RE =
  /\b(?:bg|text|border|ring|from|to|via)-(?:zinc|slate|gray|neutral|black|white)(?:-\d+)?\b|#[0-9a-fA-F]{3,8}|\bdark:|transition-all/;

const PRICE_FIELD: DataFieldDef = { name: 'price', field_type: 'number', required: true, description: 'Total in euros' };
const THREE_FIELDS: readonly DataFieldDef[] = [
  PRICE_FIELD,
  { name: 'summary', field_type: 'text', required: true, description: null },
  { name: 'passed', field_type: 'yes_no', required: false, description: null },
];

function makeAgent(id: string, contract: OutputContract): AgentProfile {
  return {
    id, project_id: null, name: 'Data Analyst', role: 'Extracts metrics', avatar_cas_hash: null,
    runtime: {
      runtime_kind: 'cli_harness', provider: 'ClaudeCode', model: 'claude-sonnet-4-6', effort: null,
      system_prompt: 'Be concise.', main_prompt: '{{brief}}',
      tools: { read: true, edit: false, shell: false, web: false, library_item_ids: [] },
    },
    output_contract: contract,
    budgets: { timeout_secs: 300, max_turns: 4, max_consults: 0 },
    created_at_utc_ms: 0, updated_at_utc_ms: 0,
  };
}

function makeCodeFlowNode(id: string, outputKind: OutputKind, dataFields?: DataFieldDef[] | null): FlowNode {
  const kind: NodeKind = {
    Code: {
      language: 'Python', script: 'print("{}")', output_kind: outputKind, reviewed: true,
      ...(dataFields !== undefined ? { data_fields: dataFields } : {}),
    },
  };
  const ports = createDefaultPortsForKind(kind);
  return { id, label: 'Extractor', position: { x: 0, y: 0 }, kind, inputs: ports.inputs, outputs: ports.outputs };
}

afterEach(() => { cleanup(); });

describe('CONTEXT-03B DataFieldsEditor & node card field marks (1440x900)', () => {
  it('renders exact calm vocabulary, edits fields, and shows validateDataFields sentences without DESIGN.md violations', () => {
    expect(window.innerWidth).toBe(1440);
    expect(window.innerHeight).toBe(900);
    function EditorHarness(): ReactElement {
      const [fields, setFields] = useState<readonly DataFieldDef[]>([]);
      const errors = fields.length > 0 ? validateDataFields(fields) : {};
      return (
        <DataFieldsEditor
          fields={fields} submitting={false} emptyHint="No fields listed — any JSON object passes."
          getFieldError={(key): string | undefined => errors[key]}
          onChange={setFields} clearLocalErrors={(): void => undefined}
        />
      );
    }
    const { container } = render(<EditorHarness />);
    fireEvent.click(screen.getByTestId('data-field-add-btn'));
    const editor = screen.getByTestId('data-fields-editor');
    for (const word of ['Fields', 'Add field', 'Name', 'Type', 'Required', 'Text', 'Number', 'Yes / No', 'List', 'Object', 'Date & time']) {
      expect(editor.textContent).toContain(word);
    }
    expect(screen.getByTestId('data-field-description-0').getAttribute('placeholder')).toBe('Description (optional)');

    for (const bad of ['Upper', '2bad', 'type', 'a'.repeat(41)]) {
      fireEvent.change(screen.getByTestId('data-field-name-0'), { target: { value: bad } });
      const expected = validateDataFields([{ name: bad, field_type: 'text', required: true, description: null }])['output_contract.fields[0].name'];
      expect(container.querySelector('#data-field-name-error-0')?.textContent).toBe(expected);
    }
    fireEvent.change(screen.getByTestId('data-field-name-0'), { target: { value: 'price' } });
    expect(container.querySelector('#data-field-name-error-0')).toBeNull();
    expect(editor.textContent?.toLowerCase()).not.toMatch(/\b(?:contract|schema)\b/);
    expect(container.innerHTML).not.toMatch(FORBIDDEN_DESIGN_RE);
  });

  it('shows one quiet tabular-nums field mark beside output type on AgentCard and CodeNodeCard without adding a row', () => {
    const CodeCard = codeNodePlugin.CardComponent;
    const cases: readonly {
      readonly id: string;
      readonly kind: OutputKind;
      readonly fields?: readonly DataFieldDef[] | null;
      readonly expectedLabel: string | null;
      readonly expectedTitle?: string;
    }[] = [
      { id: 'd3', kind: 'Data', fields: THREE_FIELDS, expectedLabel: '3 fields', expectedTitle: 'price (number), summary (text), passed (yes / no)' },
      { id: 'd1', kind: 'Data', fields: [PRICE_FIELD], expectedLabel: '1 field', expectedTitle: 'price (number)' },
      { id: 'da', kind: 'Data', fields: null, expectedLabel: 'any fields' },
      { id: 'tx', kind: 'Text', expectedLabel: null },
      { id: 'co', kind: 'Code', expectedLabel: null },
      { id: 'cd', kind: 'Cards', expectedLabel: null },
      { id: 'vd', kind: 'Verdict', expectedLabel: null },
      { id: 'as', kind: 'Asset', expectedLabel: null },
      { id: 'an', kind: 'Any', expectedLabel: null },
    ];

    const textAgentRender = render(<AgentCard agent={makeAgent('base_txt', { kind: 'text', expected_files: [] })} />);
    const baseAgentRows = screen.getByTestId('agent-card-base_txt').children.length;
    textAgentRender.unmount();

    const textCodeRender = render(<ReactFlowProvider><CodeCard node={makeCodeFlowNode('base_code', 'Text')} selected={false} runtime={undefined} /></ReactFlowProvider>);
    const baseCodeRows = screen.getByTestId('node-card-base_code').children.length;
    textCodeRender.unmount();

    for (const tc of cases) {
      const contract: OutputContract = tc.kind === 'Data'
        ? { kind: 'data', ...(tc.fields !== undefined ? { fields: tc.fields ? [...tc.fields] : null } : {}) }
        : buildAgentOutputContract({ outputKind: tc.kind, expectedFilesText: '', checkCommand: '', acceptedMimesText: '' });
      const { container, unmount } = render(
        <div>
          <AgentCard agent={makeAgent(`agt_${tc.id}`, contract)} />
          <ReactFlowProvider>
            <CodeCard node={makeCodeFlowNode(`code_${tc.id}`, tc.kind, tc.fields ? [...tc.fields] : tc.fields ?? null)} selected={false} runtime={undefined} />
          </ReactFlowProvider>
        </div>,
      );

      expect(screen.getByTestId(`agent-card-agt_${tc.id}`).children.length).toBe(baseAgentRows);
      expect(screen.getByTestId(`node-card-code_${tc.id}`).children.length).toBe(baseCodeRows);
      expect(container.innerHTML).not.toMatch(FORBIDDEN_DESIGN_RE);
      expect(container.textContent?.toLowerCase()).not.toMatch(/\b(?:contract|schema)\b/);

      const agentMark = screen.queryByTestId(`agent-data-fields-mark-agt_${tc.id}`);
      const codeMark = screen.queryByTestId(`code-node-data-fields-mark-code_${tc.id}`);
      if (tc.expectedLabel === null) {
        expect(agentMark).toBeNull();
        expect(codeMark).toBeNull();
      } else {
        expect(agentMark?.textContent).toBe(tc.expectedLabel);
        expect(codeMark?.textContent).toBe(tc.expectedLabel);
        expect(agentMark?.className).toContain('tabular-nums');
        expect(codeMark?.className).toContain('tabular-nums');
        expect(screen.getByTestId(`agent-output-badge-agt_${tc.id}`).nextElementSibling).toBe(agentMark);
        expect(screen.getByTestId(`code-node-output-pill-code_${tc.id}`).nextElementSibling).toBe(codeMark);
        expect(agentMark?.getAttribute('title') ?? undefined).toBe(tc.expectedTitle);
        expect(codeMark?.getAttribute('title') ?? undefined).toBe(tc.expectedTitle);
      }
      unmount();
    }
  });
});

describe('data field problems in Spanish (LANGUAGE-VALID4)', () => {
  afterEach(() => { setLocale(null); });

  it('keeps the keys of validateDataFields and says each problem in Spanish', () => {
    setLocale('es');
    const fields: readonly DataFieldDef[] = [{ name: 'Bad', field_type: 'text' }, PRICE_FIELD, PRICE_FIELD];
    const said = dataFieldErrors(fields);
    expect(Object.keys(said)).toEqual(Object.keys(validateDataFields(fields)));
    const cases: readonly (readonly [string, string])[] = [
      [said['output_contract.fields[0].name'] ?? '', "El nombre de campo 'Bad' debe empezar por una minúscula"],
      [said['output_contract.fields[2].name'] ?? '', "El nombre de campo 'price' ya está declarado."],
      [dataFieldErrors([])['output_contract.fields'] ?? '', 'Un contrato de salida de datos debe declarar al menos un campo.'],
    ];
    for (const [text, expected] of cases) expect(text).toContain(expected);
  });
});
