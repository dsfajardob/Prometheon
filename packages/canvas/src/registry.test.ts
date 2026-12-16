import { describe, expect, it } from 'vitest';
import type { FlowNode, OutputKind } from '@prometheon/contracts';
import {
  codeNodeInspectorPlugin,
  dataOutputRendererPlugin,
  defaultOutputRendererPlugin,
  textOutputRendererPlugin,
  verdictOutputRendererPlugin,
} from '@prometheon/inspectors';
import { codeNodePlugin } from '@prometheon/nodes';
import {
  antigravityHarnessScreenPlugin,
  createDefaultPluginRegistry,
  defaultHarnessScreenPlugin,
} from './registry';

describe('createDefaultPluginRegistry output renderers', () => {
  it('returns dedicated renderers for Text, Data, and Verdict and plain fallback for other kinds', () => {
    const registry = createDefaultPluginRegistry();

    expect(registry.getOutputRenderer('Text')).toBe(textOutputRendererPlugin);
    expect(registry.getOutputRenderer('Data')).toBe(dataOutputRendererPlugin);
    expect(registry.getOutputRenderer('Verdict')).toBe(
      verdictOutputRendererPlugin,
    );

    const fallbackKinds: readonly OutputKind[] = [
      'Any',
      'Code',
      'Asset',
      'Cards',
    ];
    for (const kind of fallbackKinds) {
      expect(registry.getOutputRenderer(kind)).toBe(
        defaultOutputRendererPlugin,
      );
    }
  });

  it('returns Antigravity screen plugin for AntigravityHarness and default fallback for other harnesses', () => {
    const registry = createDefaultPluginRegistry();

    expect(registry.getHarnessScreen('AntigravityHarness')).toBe(
      antigravityHarnessScreenPlugin,
    );
    for (const other of [
      'ClaudeCodeHarness',
      'CodexHarness',
      'PiHarness',
      'OpenCodeHarness',
      'HermesHarness',
      'CustomHarness',
    ]) {
      expect(registry.getHarnessScreen(other)).toBe(defaultHarnessScreenPlugin);
    }
  });

  it('registers codeNodePlugin and codeNodeInspectorPlugin for Code nodes', () => {
    const registry = createDefaultPluginRegistry();
    expect(registry.nodes.Code).toBe(codeNodePlugin);
    const codeNode: FlowNode = codeNodePlugin.createDefaultNode('code_reg', { x: 0, y: 0 });
    expect(registry.getNodePlugin(codeNode.kind)).toBe(codeNodePlugin);
    expect(registry.getInspectorsForNode(codeNode)[0]).toBe(codeNodeInspectorPlugin);
  });
});
