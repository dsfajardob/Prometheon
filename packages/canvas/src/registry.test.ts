import { describe, expect, it } from 'vitest';
import type { OutputKind } from '@prometheon/contracts';
import {
  dataOutputRendererPlugin,
  defaultOutputRendererPlugin,
  textOutputRendererPlugin,
  verdictOutputRendererPlugin,
} from '@prometheon/inspectors';
import { createDefaultPluginRegistry } from './registry';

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
});
