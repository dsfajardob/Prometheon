import { useState } from 'react';
import type { ReactElement } from 'react';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { createDefaultPortsForKind, validateDataFields } from '@prometheon/contracts';
import type {
  CodeNodeTestRunRequest,
  CodeNodeTestRunResponse,
  FlowNode,
  NodeKind,
} from '@prometheon/contracts';
import { CodeNodeInspector } from './CodeNodeInspector';
import {
  STARTER_INSPECTOR_PLUGINS,
  codeNodeInspectorPlugin,
  getHighlightTokenClassName,
  tokenizeCode,
} from './index';

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

function makeCodeNode(overrides?: Partial<Extract<NodeKind, { Code: unknown }>['Code']>): FlowNode {
  const kind: NodeKind = {
    Code: {
      language: 'Python',
      script: 'import json\n# check\nprint(json.dumps({"ok": True, "count": 2}))\n',
      output_kind: 'Verdict',
      writes_code: false,
      timeout_secs: 120,
      env_names: ['CI'],
      reviewed: true,
      ...overrides,
    },
  };
  const ports = createDefaultPortsForKind(kind);
  return {
    id: 'code_1',
    label: 'Gate Script',
    position: { x: 100, y: 100 },
    kind,
    inputs: ports.inputs,
    outputs: ports.outputs,
  };
}

describe('@prometheon/inspectors CodeNodeInspector (1440x900 baseline)', () => {
  it('resolves CodeNodeInspector lazily via codeNodeInspectorPlugin and supports only Code nodes', async () => {
    expect(window.innerWidth).toBe(1440);
    expect(window.innerHeight).toBe(900);
    expect(STARTER_INSPECTOR_PLUGINS[0]).toBe(codeNodeInspectorPlugin);

    const codeNode = makeCodeNode();
    expect(codeNodeInspectorPlugin.supports(codeNode)).toBe(true);
    const startNode: FlowNode = { id: 'start', label: 'Start', position: { x: 0, y: 0 }, kind: { Start: {} }, inputs: [], outputs: [] };
    expect(codeNodeInspectorPlugin.supports(startNode)).toBe(false);

    const mod = await codeNodeInspectorPlugin.loadComponent();
    expect(mod.default).toBe(CodeNodeInspector);
  });

  it('tokenizes Python and Shell scripts with semantic OKLCH token classes', () => {
    const pyLines = tokenizeCode('def run():\n  # hi\n  return "ok" # 42', 'Python');
    expect(pyLines[0]?.some((t) => t.kind === 'keyword' && t.text === 'def')).toBe(true);
    expect(pyLines[1]?.some((t) => t.kind === 'comment')).toBe(true);
    expect(pyLines[2]?.some((t) => t.kind === 'string' && t.text === '"ok"')).toBe(true);

    const shLines = tokenizeCode('echo "$HOME" 42', 'Shell');
    expect(shLines[0]?.some((t) => t.kind === 'keyword' && t.text === 'echo')).toBe(true);
    expect(shLines[0]?.some((t) => t.kind === 'number' && t.text === '42')).toBe(true);
    expect(getHighlightTokenClassName('keyword')).toContain('text-status-accent');
    expect(getHighlightTokenClassName('string')).toContain('text-status-success');
  });

  it('enforces HC2 env_names (rejects KEY=VALUE, zero password fields) and updates configuration controls', () => {
    const onUpdateNode = vi.fn<(updated: FlowNode) => void>();
    const node = makeCodeNode();
    const { container } = render(
      <CodeNodeInspector
        node={node}
        runtime={undefined}
        logs={[]}
        apiBaseUrl="http://127.0.0.1:4310"
        onClose={vi.fn()}
        onUpdateNode={onUpdateNode}
      />,
    );

    expect(container.querySelectorAll('input[type="password"]')).toHaveLength(0);
    expect(screen.getByTestId('code-node-safety-notice').textContent).toContain(
      'Scripts run directly as your OS user with access to files and network.',
    );

    const timeoutInput = screen.getByTestId('code-node-timeout-input');
    expect(timeoutInput.className).toContain('tabular-nums');
    fireEvent.change(timeoutInput, { target: { value: '90' } });
    expect(onUpdateNode).toHaveBeenLastCalledWith(
      expect.objectContaining({ kind: { Code: expect.objectContaining({ timeout_secs: 90 }) } }),
    );

    fireEvent.change(screen.getByTestId('code-node-language-select'), { target: { value: 'Shell' } });
    expect(onUpdateNode).toHaveBeenLastCalledWith(
      expect.objectContaining({ kind: { Code: expect.objectContaining({ language: 'Shell' }) } }),
    );

    fireEvent.change(screen.getByTestId('code-node-output-kind-select'), { target: { value: 'Data' } });
    expect(onUpdateNode).toHaveBeenLastCalledWith(
      expect.objectContaining({ kind: { Code: expect.objectContaining({ output_kind: 'Data' }) } }),
    );

    fireEvent.click(screen.getByTestId('code-node-writes-code-toggle'));
    expect(onUpdateNode).toHaveBeenLastCalledWith(
      expect.objectContaining({ kind: { Code: expect.objectContaining({ writes_code: true }) } }),
    );

    const envInput = screen.getByTestId('code-node-env-name-input');
    fireEvent.change(envInput, { target: { value: 'MY_ENV_VAR=sample_val' } });
    fireEvent.click(screen.getByTestId('code-node-env-add-button'));
    expect(screen.getByTestId('code-node-env-error').textContent).toContain('=');

    fireEvent.change(envInput, { target: { value: 'MY_CUSTOM_FLAG' } });
    fireEvent.click(screen.getByTestId('code-node-env-add-button'));
    expect(screen.queryByTestId('code-node-env-error')).toBeNull();
    expect(onUpdateNode).toHaveBeenLastCalledWith(
      expect.objectContaining({ kind: { Code: expect.objectContaining({ env_names: ['CI', 'MY_CUSTOM_FLAG'] }) } }),
    );
  });

  it('keeps the environment Add button off until a name is typed, so it never does nothing', () => {
    const onUpdateNode = vi.fn<(updated: FlowNode) => void>();
    render(
      <CodeNodeInspector node={makeCodeNode()} runtime={undefined} logs={[]} apiBaseUrl="http://127.0.0.1:4310" onClose={vi.fn()} onUpdateNode={onUpdateNode} />,
    );
    const add = screen.getByTestId<HTMLButtonElement>('code-node-env-add-button');
    const input = screen.getByTestId('code-node-env-name-input');
    expect(add.disabled).toBe(true);
    fireEvent.change(input, { target: { value: '   ' } });
    expect(add.disabled).toBe(true);
    fireEvent.change(input, { target: { value: 'MY_FLAG' } });
    expect(add.disabled).toBe(false);
    fireEvent.click(add);
    expect(onUpdateNode).toHaveBeenLastCalledWith(
      expect.objectContaining({ kind: { Code: expect.objectContaining({ env_names: ['CI', 'MY_FLAG'] }) } }),
    );
    // The field empties after the add, and the button goes quiet again.
    expect(add.disabled).toBe(true);
  });

  it('shows unreviewed lock banner and approves code on "I have read this code, enable"', async () => {
    const onMarkCodeNodeReviewed = vi.fn<() => Promise<void>>().mockResolvedValue(undefined);
    const onUpdateNode = vi.fn<(updated: FlowNode) => void>();
    const node = makeCodeNode({ reviewed: false });

    render(
      <CodeNodeInspector
        node={node}
        runtime={undefined}
        logs={[]}
        apiBaseUrl="http://127.0.0.1:4310"
        onClose={vi.fn()}
        onUpdateNode={onUpdateNode}
        onMarkCodeNodeReviewed={onMarkCodeNodeReviewed}
      />,
    );

    expect(screen.getByTestId('code-node-review-banner')).toBeTruthy();
    const approveBtn = screen.getByTestId('code-node-approve-button');
    expect(approveBtn.textContent).toBe('I have read this code, enable');
    fireEvent.click(approveBtn);

    await waitFor(() => {
      expect(onMarkCodeNodeReviewed).toHaveBeenCalledTimes(1);
      expect(onUpdateNode).toHaveBeenCalledWith(
        expect.objectContaining({ kind: { Code: expect.objectContaining({ reviewed: true }) } }),
      );
    });
  });

  it('invokes onTestRunCodeNode with sample stdin JSON and renders parsed stdout, stderr, exit code, and tabular-nums duration', async () => {
    const response: CodeNodeTestRunResponse = {
      ok: true,
      exit_code: 0,
      timed_out: false,
      duration_ms: 42,
      parsed_output: { Json: { verdict: 'pass' } },
      brief: 'pass',
      stdout: '{"verdict":"pass"}\n',
      stderr: 'debug trace line\n',
      error: null,
    };
    const onTestRunCodeNode = vi.fn<(req: CodeNodeTestRunRequest) => Promise<CodeNodeTestRunResponse>>().mockResolvedValue(response);

    render(
      <CodeNodeInspector
        node={makeCodeNode()}
        runtime={undefined}
        logs={[]}
        apiBaseUrl="http://127.0.0.1:4310"
        workspaceRoot="/tmp/ws"
        onClose={vi.fn()}
        onTestRunCodeNode={onTestRunCodeNode}
      />,
    );

    fireEvent.change(screen.getByTestId('code-node-test-stdin-input'), {
      target: { value: '{"prompt": "run gate"}' },
    });
    fireEvent.click(screen.getByTestId('code-node-test-run-button'));

    await waitFor(() => {
      expect(onTestRunCodeNode).toHaveBeenCalledTimes(1);
    });
    expect(onTestRunCodeNode).toHaveBeenCalledWith(
      expect.objectContaining({
        workspace_root: '/tmp/ws',
        language: 'Python',
        output_kind: 'Verdict',
        inputs: { prompt: { Json: 'run gate' } },
      }),
    );

    expect(screen.getByTestId('code-node-test-result-stdin').textContent).toContain('"prompt": "run gate"');
    expect(screen.getByTestId('code-node-test-result-parsed').textContent).toContain('"verdict": "pass"');
    expect(screen.getByTestId('code-node-test-result-stderr').textContent).toContain('debug trace line');
    const exitEl = screen.getByTestId('code-node-test-result-exit-code');
    expect(exitEl.textContent).toBe('exit 0');
    expect(exitEl.className).toContain('tabular-nums');
    const durEl = screen.getByTestId('code-node-test-result-duration');
    expect(durEl.textContent).toBe('42 ms');
    expect(durEl.className).toContain('tabular-nums');
  });

  it('shows Fields under Output kind only for Data, writes data_fields, validates names, and clears on kind change', () => {
    const FORBIDDEN_RE = /\b(?:bg|text|border|ring|from|to|via)-(?:zinc|slate|gray|neutral|black|white)(?:-\d+)?\b|#[0-9a-fA-F]{3,8}|\bdark:|transition-all/;
    let latest: FlowNode = makeCodeNode({ output_kind: 'Verdict' });
    function Harness(): ReactElement {
      const [current, setCurrent] = useState<FlowNode>(latest);
      return (
        <CodeNodeInspector
          node={current} runtime={undefined} logs={[]} apiBaseUrl="http://127.0.0.1:4310"
          onClose={vi.fn()} onUpdateNode={(next): void => { latest = next; setCurrent(next); }}
        />
      );
    }
    const { container } = render(<Harness />);
    expect(window.innerWidth).toBe(1440);
    expect(window.innerHeight).toBe(900);
    expect(screen.queryByTestId('data-fields-editor')).toBeNull();

    const kindSelect = screen.getByTestId('code-node-output-kind-select');
    fireEvent.change(kindSelect, { target: { value: 'Data' } });
    const editor = screen.getByTestId('data-fields-editor');
    expect(Boolean(kindSelect.compareDocumentPosition(editor) & Node.DOCUMENT_POSITION_FOLLOWING)).toBe(true);

    fireEvent.click(screen.getByTestId('data-field-add-btn'));
    for (const word of ['Fields', 'Add field', 'Name', 'Type', 'Required']) {
      expect(editor.textContent).toContain(word);
    }
    expect(screen.getByTestId('data-field-description-0').getAttribute('placeholder')).toBe('Description (optional)');
    expect(editor.textContent?.toLowerCase()).not.toMatch(/\b(?:contract|schema)\b/);

    for (const badName of ['Total', 'type']) {
      fireEvent.change(screen.getByTestId('data-field-name-0'), { target: { value: badName } });
      const expected = validateDataFields([{ name: badName, field_type: 'text', required: true, description: null }])['output_contract.fields[0].name'];
      expect(container.querySelector('#data-field-name-error-0')?.textContent).toBe(expected);
    }

    fireEvent.change(screen.getByTestId('data-field-name-0'), { target: { value: 'price' } });
    fireEvent.change(screen.getByTestId('data-field-type-0'), { target: { value: 'number' } });
    fireEvent.click(screen.getByTestId('data-field-required-0'));
    fireEvent.change(screen.getByTestId('data-field-description-0'), { target: { value: 'Total in euros' } });
    expect(container.querySelector('#data-field-name-error-0')).toBeNull();
    expect('Code' in latest.kind && latest.kind.Code.data_fields).toEqual([
      { name: 'price', field_type: 'number', required: false, description: 'Total in euros' },
    ]);
    expect(container.innerHTML).not.toMatch(FORBIDDEN_RE);

    fireEvent.click(screen.getByTestId('data-field-remove-0'));
    expect('Code' in latest.kind && latest.kind.Code.data_fields).toBeUndefined();

    fireEvent.click(screen.getByTestId('data-field-add-btn'));
    fireEvent.change(screen.getByTestId('data-field-name-0'), { target: { value: 'count' } });
    fireEvent.change(kindSelect, { target: { value: 'Text' } });
    expect(screen.queryByTestId('data-fields-editor')).toBeNull();
    expect('Code' in latest.kind && latest.kind.Code.data_fields).toBeUndefined();
  });

  it('calls POST /api/flows/{id}/nodes/{node_id}/test-run (never /api/code-nodes/test-run), aborts on unmount, and fails cleanly without flowId', async () => {
    const fetchSpy = vi.spyOn(globalThis, 'fetch').mockResolvedValue(
      new Response(
        JSON.stringify({
          ok: true,
          exit_code: 0,
          timed_out: false,
          duration_ms: 19,
          parsed_output: { Json: { passed: true } },
          brief: 'ok',
          stdout: '{"passed":true}\n',
          stderr: '',
          error: null,
        }),
        { status: 200, headers: { 'Content-Type': 'application/json' } },
      ),
    );

    const node = makeCodeNode();
    // 1. Without onTestRunCodeNode and without flowId/graph.id: fails explicitly and NEVER calls fetch.
    const { rerender, unmount } = render(
      <CodeNodeInspector
        node={node}
        runtime={undefined}
        logs={[]}
        apiBaseUrl="http://127.0.0.1:4310"
        onClose={vi.fn()}
      />,
    );
    fireEvent.click(screen.getByTestId('code-node-test-run-button'));
    await waitFor(() => {
      expect(screen.getByTestId('code-node-test-run-error').textContent).toContain('No test-run handler or daemon URL configured.');
    });
    expect(fetchSpy).not.toHaveBeenCalled();

    // 2. With flowId supplied: calls the real daemon route `/api/flows/{id}/nodes/{node_id}/test-run` with AbortSignal.
    rerender(
      <CodeNodeInspector
        node={node}
        flowId="flw_real_1"
        runtime={undefined}
        logs={[]}
        apiBaseUrl="http://127.0.0.1:4310/"
        onClose={vi.fn()}
      />,
    );
    fireEvent.click(screen.getByTestId('code-node-test-run-button'));
    await waitFor(() => {
      expect(screen.getByTestId('code-node-test-result-parsed').textContent).toContain('"passed": true');
    });
    expect(fetchSpy).toHaveBeenCalledTimes(1);
    const [calledUrl, calledInit] = fetchSpy.mock.calls[0] ?? [];
    expect(calledUrl).toBe('http://127.0.0.1:4310/api/flows/flw_real_1/nodes/code_1/test-run');
    expect(typeof calledUrl === 'string' && !calledUrl.includes('/api/code-nodes/test-run')).toBe(true);
    expect(calledInit?.method).toBe('POST');
    expect(calledInit?.signal).toBeInstanceOf(AbortSignal);

    // 2b. Resolves flowId from `graph.id` (how LazyInspectorHost supplies it) and surfaces HTTP error details.
    fetchSpy.mockResolvedValueOnce(
      new Response(JSON.stringify({ detail: 'Code node execution refused' }), { status: 422 }),
    );
    rerender(
      <CodeNodeInspector
        node={node}
        graph={{ id: 'flw_from_graph', name: 'G', description: '', nodes: [node], edges: [] }}
        runtime={undefined}
        logs={[]}
        apiBaseUrl="http://127.0.0.1:4310"
        onClose={vi.fn()}
      />,
    );
    fireEvent.click(screen.getByTestId('code-node-test-run-button'));
    await waitFor(() => {
      expect(screen.getByTestId('code-node-test-run-error').textContent).toContain('Code node execution refused');
    });
    expect(fetchSpy.mock.calls[1]?.[0]).toBe(
      'http://127.0.0.1:4310/api/flows/flw_from_graph/nodes/code_1/test-run',
    );

    // 3. Unmounting while a test-run fetch is in flight aborts its AbortSignal cleanly.
    let capturedSignal: AbortSignal | null | undefined;
    fetchSpy.mockImplementationOnce((_input, init) => {
      capturedSignal = init?.signal;
      return new Promise<Response>(() => {});
    });
    fireEvent.click(screen.getByTestId('code-node-test-run-button'));
    await waitFor(() => { expect(capturedSignal).toBeInstanceOf(AbortSignal); });
    expect(capturedSignal?.aborted).toBe(false);
    unmount();
    expect(capturedSignal?.aborted).toBe(true);
  });
});
