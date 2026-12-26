import { describe, expect, it } from 'vitest';
import type { FlowNode, OutputKind } from '@prometheon/contracts';
import {
  assetOutputRendererPlugin,
  codeNodeInspectorPlugin,
  dataOutputRendererPlugin,
  defaultOutputRendererPlugin,
  textOutputRendererPlugin,
  verdictOutputRendererPlugin,
} from '@prometheon/inspectors';
import { codeNodePlugin } from '@prometheon/nodes';
import {
  antigravityHarnessScreenPlugin,
  claudeCodeHarnessScreenPlugin,
  codexHarnessScreenPlugin,
  createDefaultPluginRegistry,
  defaultHarnessScreenPlugin,
  hermesHarnessScreenPlugin,
  openCodeHarnessScreenPlugin,
  piHarnessScreenPlugin,
} from './registry';

describe('createDefaultPluginRegistry output renderers', () => {
  it('returns dedicated renderers for Text, Data, Verdict, and Asset and plain fallback for other kinds', () => {
    const registry = createDefaultPluginRegistry();

    expect(registry.getOutputRenderer('Text')).toBe(textOutputRendererPlugin);
    expect(registry.getOutputRenderer('Data')).toBe(dataOutputRendererPlugin);
    expect(registry.getOutputRenderer('Verdict')).toBe(
      verdictOutputRendererPlugin,
    );
    expect(registry.getOutputRenderer('Asset')).toBe(assetOutputRendererPlugin);

    const fallbackKinds: readonly OutputKind[] = ['Any', 'Code', 'Cards'];
    for (const kind of fallbackKinds) {
      expect(registry.getOutputRenderer(kind)).toBe(
        defaultOutputRendererPlugin,
      );
    }
  });

  it('returns dedicated screen plugins for all 6 registered harnesses and default fallback for others', () => {
    const registry = createDefaultPluginRegistry();

    expect(registry.getHarnessScreen('ClaudeCodeHarness')).toBe(
      claudeCodeHarnessScreenPlugin,
    );
    expect(registry.getHarnessScreen('CodexHarness')).toBe(
      codexHarnessScreenPlugin,
    );
    expect(registry.getHarnessScreen('OpenCodeHarness')).toBe(
      openCodeHarnessScreenPlugin,
    );
    expect(registry.getHarnessScreen('AntigravityHarness')).toBe(
      antigravityHarnessScreenPlugin,
    );
    expect(registry.getHarnessScreen('HermesHarness')).toBe(
      hermesHarnessScreenPlugin,
    );
    expect(registry.getHarnessScreen('PiHarness')).toBe(
      piHarnessScreenPlugin,
    );
    for (const other of ['CustomHarness']) {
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
