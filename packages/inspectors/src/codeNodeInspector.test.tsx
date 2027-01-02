import { useState } from 'react';
import type { ReactElement } from 'react';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { createDefaultPortsForKind, validateDataFields } from '@prometheon/contracts';
import type {
  BrowseWithFilesResponse,
  CodeNodeTestRunRequest,
  CodeNodeTestRunResponse,
  FlowNode,
  NodeKind,
  NodeRuntimeState,
} from '@prometheon/contracts';
import { CodeNodeInspector } from './CodeNodeInspector';
import { codeValueLines } from './CodeRunOutput';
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

    fireEvent.change(screen.getByTestId('code-node-runner-select'), { target: { value: 'Shell' } });
    expect(onUpdateNode).toHaveBeenLastCalledWith(
      expect.objectContaining({ kind: { Code: expect.objectContaining({ language: 'Shell', program: { runner: 'Shell' } }) } }),
    );

    fireEvent.change(screen.getByTestId('code-node-output-kind-select'), { target: { value: 'Data' } });
    expect(onUpdateNode).toHaveBeenLastCalledWith(
      expect.objectContaining({ kind: { Code: expect.objectContaining({ output_kind: 'Data' }) } }),
    );

    // Off, it says its files are not kept and how to keep them.
    expect(screen.getByTestId('code-node-writes-code-off').textContent).toContain('not kept');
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

/** The inspector with its node kept in state, as the flow editor keeps it. */
function Editable(props: {
  readonly start: FlowNode;
  readonly onNode: (next: FlowNode) => void;
  readonly projectRoot?: string | undefined;
  readonly browseFiles?: ((path?: string, includeHidden?: boolean) => Promise<BrowseWithFilesResponse>) | undefined;
}): ReactElement {
  const [current, setCurrent] = useState<FlowNode>(props.start);
  return (
    <CodeNodeInspector
      node={current} runtime={undefined} logs={[]} apiBaseUrl="http://127.0.0.1:4310" onClose={vi.fn()}
      projectRoot={props.projectRoot} browseFiles={props.browseFiles}
      onUpdateNode={(next): void => { props.onNode(next); setCurrent(next); }}
    />
  );
}

const programOf = (node: FlowNode | null): unknown => (node !== null && 'Code' in node.kind ? node.kind.Code.program : undefined);

describe('CodeNodeInspector: the program a Code node runs', () => {
  it('points the node at a project file, refuses a path that leaves the project, and starts it with the runner picked', () => {
    let latest: FlowNode | null = null;
    render(<Editable start={makeCodeNode({ program: { runner: 'Python' } })} onNode={(next): void => { latest = next; }} />);

    // Written here: the text box shows, and a program that starts by itself cannot be picked.
    expect(screen.getByTestId('code-node-script-textarea')).toBeTruthy();
    const direct = screen.getByTestId<HTMLSelectElement>('code-node-runner-select').querySelector<HTMLOptionElement>('option[value="Direct"]');
    expect(direct?.disabled).toBe(true);

    fireEvent.click(screen.getByTestId('code-node-program-source-file'));
    expect(screen.queryByTestId('code-node-script-textarea')).toBeNull();
    // No project open: the path can be typed, Browse is off and says why.
    expect(screen.getByTestId<HTMLButtonElement>('code-node-program-browse').disabled).toBe(true);
    expect(screen.getByTestId('code-node-program-browse-off').textContent).toContain('Open a project');

    fireEvent.change(screen.getByTestId('code-node-program-file-input'), { target: { value: '../secrets/run.py' } });
    expect(screen.getByTestId('code-node-program-file-error').textContent).toContain("'../secrets/run.py' must be a relative path inside the project folder");
    fireEvent.change(screen.getByTestId('code-node-program-file-input'), { target: { value: '/etc/run.py' } });
    expect(screen.getByTestId('code-node-program-file-error')).toBeTruthy();
    fireEvent.change(screen.getByTestId('code-node-program-file-input'), { target: { value: 'scripts/loop.py' } });
    expect(screen.queryByTestId('code-node-program-file-error')).toBeNull();

    fireEvent.change(screen.getByTestId('code-node-runner-select'), { target: { value: 'Direct' } });
    expect(programOf(latest)).toEqual({ file: 'scripts/loop.py', runner: 'Direct' });

    // Fixed words sit under the closed More part, one per line.
    expect(screen.getByTestId('code-node-more').hasAttribute('open')).toBe(false);
    fireEvent.change(screen.getByTestId('code-node-args-input'), { target: { value: '--fast\n\nsmall' } });
    expect(programOf(latest)).toEqual({ file: 'scripts/loop.py', runner: 'Direct', args: ['--fast', 'small'] });

    // Back to text: the fixed words go with the file, and a program that starts by itself needs a
    // file, so it starts with Python again.
    fireEvent.click(screen.getByTestId('code-node-program-source-text'));
    expect(programOf(latest)).toEqual({ runner: 'Python' });
  });

  it('picks the file in the project folder and keeps its path relative; a file outside is refused', async () => {
    let latest: FlowNode | null = null;
    const root = '/work/calc';
    const browseFiles = vi.fn<(path?: string, includeHidden?: boolean) => Promise<BrowseWithFilesResponse>>().mockImplementation((path) => Promise.resolve({
      current_path: path ?? root,
      parent_path: '/work',
      is_writable_on_disk: true,
      shortcuts: [],
      entries: [{ name: 'tests', path: `${root}/tests`, is_writable_on_disk: true, is_hidden: false }],
      files: [{ name: 'run_tests.py', path: `${path ?? root}/run_tests.py`, is_hidden: false }, { name: 'other.py', path: '/elsewhere/other.py', is_hidden: false }],
    }));
    render(<Editable start={makeCodeNode({ program: { file: '' } })} onNode={(next): void => { latest = next; }} projectRoot={root} browseFiles={browseFiles} />);

    fireEvent.click(screen.getByTestId('code-node-program-browse'));
    await waitFor(() => { expect(screen.getByTestId('folder-picker-file-run_tests.py')).toBeTruthy(); });
    expect(browseFiles).toHaveBeenCalledWith(root, false);
    expect(screen.getByTestId('folder-picker-confirm').textContent).toBe('Pick this file');
    fireEvent.click(screen.getByTestId('folder-picker-file-run_tests.py'));
    fireEvent.click(screen.getByTestId('folder-picker-confirm'));
    expect(programOf(latest)).toEqual({ file: 'run_tests.py' });

    fireEvent.click(screen.getByTestId('code-node-program-browse'));
    await waitFor(() => { expect(screen.getByTestId('folder-picker-file-other.py')).toBeTruthy(); });
    fireEvent.click(screen.getByTestId('folder-picker-file-other.py'));
    fireEvent.click(screen.getByTestId('folder-picker-confirm'));
    expect(screen.getByTestId('code-node-program-pick-error').textContent).toContain('outside the project folder');
    expect(programOf(latest)).toEqual({ file: 'run_tests.py' });

    // A typed path whose folder does not exist: the picker opens the project folder instead.
    browseFiles.mockClear();
    browseFiles.mockImplementationOnce(() => Promise.reject(new Error('No such folder')));
    fireEvent.change(screen.getByTestId('code-node-program-file-input'), { target: { value: 'gone/run.py' } });
    fireEvent.click(screen.getByTestId('code-node-program-browse'));
    await waitFor(() => { expect(screen.getByTestId('folder-picker-file-run_tests.py')).toBeTruthy(); });
    expect(browseFiles.mock.calls.map((call) => call[0])).toEqual([`${root}/gone`, root]);
    expect(screen.queryByText('No such folder')).toBeNull();
  });

  it('keeps named inputs as rows of name, fixed value and required, and names a bad name', () => {
    let latest: FlowNode | null = null;
    render(<Editable start={makeCodeNode()} onNode={(next): void => { latest = next; }} />);
    expect(screen.getByTestId('code-node-inputs-panel').textContent).toContain('No named inputs');

    // A new row's empty name is not wrong until the person leaves it.
    fireEvent.click(screen.getByTestId('code-node-input-add'));
    expect(screen.queryByTestId('code-node-input-error')).toBeNull();
    expect(screen.getByTestId('code-node-input-name-0').getAttribute('aria-invalid')).toBe('false');
    fireEvent.blur(screen.getByTestId('code-node-input-name-0'));
    expect(screen.getByTestId('code-node-input-error').textContent).toContain("the input name '' must start with a small letter");
    fireEvent.change(screen.getByTestId('code-node-input-name-0'), { target: { value: 'wanted' } });
    fireEvent.change(screen.getByTestId('code-node-input-value-0'), { target: { value: '7' } });
    fireEvent.click(screen.getByTestId('code-node-input-required-0'));
    expect(programOf(latest)).toEqual({ inputs: [{ name: 'wanted', value: 7, required: false }] });
    expect(screen.queryByTestId('code-node-input-error')).toBeNull();

    // A fixed value that is not JSON stays text.
    fireEvent.change(screen.getByTestId('code-node-input-value-0'), { target: { value: 'pikachu' } });
    expect(programOf(latest)).toEqual({ inputs: [{ name: 'wanted', value: 'pikachu', required: false }] });

    // Input names are field-shaped: small letters, digits and '_' (the rule of `codeProgramRules`).
    for (const bad of ['9lives', 'Wanted']) {
      fireEvent.change(screen.getByTestId('code-node-input-name-0'), { target: { value: bad } });
      expect(screen.getByTestId('code-node-input-name-0').getAttribute('aria-invalid')).toBe('true');
      expect(screen.getByTestId('code-node-input-error').textContent).toContain(`the input name '${bad}' must start with a small letter`);
    }

    fireEvent.click(screen.getByTestId('code-node-input-remove-0'));
    expect(programOf(latest)).toEqual({});
  });

  it('says how it reads printed lines, caps the timeout at an hour, and shows the time line under it', () => {
    render(<Editable start={makeCodeNode({ output_kind: 'Data', timeout_secs: 300 })} onNode={vi.fn()} />);
    expect(screen.getByTestId('code-node-output-hint').textContent).toBe('Lines that are JSON objects count as values; print logs as plain text.');
    const line = screen.getByTestId('code-node-inspector-latency');
    expect(line.textContent).toBe('Stops after 5 min');
    expect(line.className).toContain('tabular-nums');
    fireEvent.change(screen.getByTestId('code-node-timeout-input'), { target: { value: '4000' } });
    expect(screen.getByTestId('code-node-timeout-error').textContent).toBe('A code node stops after at most 3600 seconds');
    expect(screen.getByTestId('code-node-inspector-latency').textContent).toBe('Stops after 60 min');
  });

  it('shows the last run: what it printed, data lines by weight, the values as key and value, and why it failed', () => {
    const node = makeCodeNode({ output_kind: 'Data', data_fields: [{ name: 'step', field_type: 'number', required: true, description: null }] });
    const runtime: NodeRuntimeState = {
      nodeId: 'code_1', status: 'Failed', iteration: 2, tokenUsage: { input_tokens: 0, output_tokens: 0 }, quotaStatus: 'Healthy',
      breakReason: null, outputs: { result: { Json: { step: 'six', fetched: 3 } } }, logAsset: null,
      error: "Field 'step' must be a number.", startedAtMs: 1_000, lastMs: 3_200,
    };
    render(
      <CodeNodeInspector
        node={node} runtime={runtime} apiBaseUrl="http://127.0.0.1:4310" onClose={vi.fn()}
        logs={[
          // The stream sends pieces: several lines in one, and a stderr line cut in two.
          { stream: 'Stdout', text: 'starting the fetch\nstep: six\n', timestampUnixMs: 1 },
          { stream: 'Stderr', text: 'warning: sl', timestampUnixMs: 2 },
          { stream: 'Stdout', text: '{"fetched": 3}\n', timestampUnixMs: 3 },
          { stream: 'Stderr', text: 'ow\n', timestampUnixMs: 4 },
        ]}
      />,
    );
    // The time line shows once, in the last run's head.
    expect(screen.getByTestId('code-node-last-run-latency').textContent).toBe('Took 3.2s');
    expect(screen.queryByTestId('code-node-inspector-latency')).toBeNull();
    const lines = screen.getByTestId('code-node-last-run-output-lines').children;
    expect(Array.from(lines).map((row) => row.textContent)).toEqual(['starting the fetch', 'step: six', '{"fetched": 3}', 'warning: slow']);
    expect(Array.from(lines).map((row) => row.getAttribute('data-line-kind'))).toEqual(['log', 'value', 'value', 'log']);
    expect(lines[1]?.className).toContain('font-semibold');
    expect(screen.getByTestId('code-node-last-run-output-value-step').textContent).toBe('stepsix');
    expect(screen.getByTestId('code-node-last-run-output-value-fetched').textContent).toBe('fetched3');
    expect(screen.getByTestId('code-node-last-run-output-error').textContent).toBe("Field 'step' must be a number.");
  });

  it('has no last run before the node starts, and keeps the last 200 printed lines', () => {
    const node = makeCodeNode({});
    const pending: NodeRuntimeState = {
      nodeId: 'code_1', status: 'Pending', iteration: 1, tokenUsage: { input_tokens: 0, output_tokens: 0 }, quotaStatus: 'Healthy',
      breakReason: null, outputs: {}, logAsset: null, error: null,
    };
    const { rerender } = render(<CodeNodeInspector node={node} runtime={pending} apiBaseUrl="http://127.0.0.1:4310" onClose={vi.fn()} logs={[]} />);
    expect(screen.queryByTestId('code-node-last-run')).toBeNull();
    expect(screen.getByTestId('code-node-inspector-latency').textContent).toBe('Stops after 2 min');
    const many = Array.from({ length: 250 }, (_, i) => `line ${String(i)}`).join('\n');
    rerender(<CodeNodeInspector node={node} runtime={{ ...pending, status: 'Running', startedAtMs: Date.now() }} apiBaseUrl="http://127.0.0.1:4310" onClose={vi.fn()} logs={[{ stream: 'Stdout', text: many, timestampUnixMs: 1 }]} />);
    const lines = screen.getByTestId('code-node-last-run-output-lines').children;
    expect([lines.length, lines[0]?.textContent, lines[199]?.textContent]).toEqual([200, 'line 50', 'line 249']);
  });

  it('marks the lines that gave values as the stdout reader reads them, an object over several lines included', () => {
    const line = (text: string): { readonly stream: 'Stdout'; readonly text: string } => ({ stream: 'Stdout', text });
    expect(codeValueLines([line('fetching'), line('{'), line("  'step': 2,"), line('  "done": False'), line('}'), line('step = 3'), { stream: 'Stderr', text: 'step: 4' }], ['step']))
      .toEqual([false, true, true, true, true, true, false]);
    // A stdout that is one JSON document as a whole gives values on every line.
    expect(codeValueLines([line('['), line('  1'), line(']')], [])).toEqual([true, true, true]);
  });

  it('test-runs the project file from the project folder', async () => {
    const onTestRunCodeNode = vi.fn<(req: CodeNodeTestRunRequest) => Promise<CodeNodeTestRunResponse>>().mockResolvedValue({
      ok: true, exit_code: 0, timed_out: false, duration_ms: 5, parsed_output: null, brief: null, stdout: '', stderr: '', error: null,
    });
    render(
      <CodeNodeInspector
        node={makeCodeNode({ program: { file: 'run_tests.py', runner: 'Python' } })} runtime={undefined} logs={[]}
        apiBaseUrl="http://127.0.0.1:4310" projectRoot="/work/calc" onClose={vi.fn()} onTestRunCodeNode={onTestRunCodeNode}
      />,
    );
    fireEvent.click(screen.getByTestId('code-node-test-run-button'));
    await waitFor(() => { expect(onTestRunCodeNode).toHaveBeenCalledTimes(1); });
    expect(onTestRunCodeNode).toHaveBeenCalledWith(expect.objectContaining({
      workspace_root: '/work/calc', program: { file: 'run_tests.py', runner: 'Python' },
    }));
  });
});
