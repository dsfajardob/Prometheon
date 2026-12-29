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
  ensureNodePluginRegistry,
  hermesHarnessScreenPlugin,
  openCodeHarnessScreenPlugin,
  piHarnessScreenPlugin,
} from './registry';
import { createShellPluginRegistry, isShellPluginRegistry } from './shellRegistry';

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

  it('creates a lightweight shell registry and lazily upgrades it to full node plugins once per instance', () => {
    const shell = createShellPluginRegistry();
    expect(isShellPluginRegistry(shell)).toBe(true);
    expect(shell.getHarnessScreen('ClaudeCodeHarness')).toBe(claudeCodeHarnessScreenPlugin);
    expect(shell.getOutputRenderer('Text')).toBe(textOutputRendererPlugin);
    expect(() => shell.nodes.Start.createDefaultNode('start_1', { x: 0, y: 0 })).toThrow(
      /ensureNodePluginRegistry/i,
    );

    const upgraded = ensureNodePluginRegistry(shell);
    expect(upgraded).not.toBe(shell);
    expect(isShellPluginRegistry(upgraded)).toBe(false);
    expect(ensureNodePluginRegistry(shell)).toBe(upgraded);
    expect(upgraded.nodes.Code).toBe(codeNodePlugin);
    expect(upgraded.nodes.Start.createDefaultNode('start_1', { x: 0, y: 0 }).id).toBe('start_1');

    const full = createDefaultPluginRegistry();
    expect(ensureNodePluginRegistry(full)).toBe(full);
  });
});
