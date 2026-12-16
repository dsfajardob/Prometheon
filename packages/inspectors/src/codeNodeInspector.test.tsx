import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { createDefaultPortsForKind } from '@prometheon/contracts';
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
});
