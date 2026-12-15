import type { ComponentType } from 'react';
import type {
  OutputRendererPlugin,
  OutputRendererProps,
} from '@prometheon/contracts';

export const textOutputRendererPlugin: OutputRendererPlugin = {
  kind: 'Text',
  loadComponent: (): Promise<{
    readonly default: ComponentType<OutputRendererProps>;
  }> => import('./TextOutputRenderer'),
};

export const dataOutputRendererPlugin: OutputRendererPlugin = {
  kind: 'Data',
  loadComponent: (): Promise<{
    readonly default: ComponentType<OutputRendererProps>;
  }> => import('./DataOutputRenderer'),
};

export const verdictOutputRendererPlugin: OutputRendererPlugin = {
  kind: 'Verdict',
  loadComponent: (): Promise<{
    readonly default: ComponentType<OutputRendererProps>;
  }> => import('./VerdictOutputRenderer'),
};

export const defaultOutputRendererPlugin: OutputRendererPlugin = {
  kind: 'Any',
  loadComponent: (): Promise<{
    readonly default: ComponentType<OutputRendererProps>;
  }> => import('./PlainOutputRenderer'),
};

export const STARTER_OUTPUT_RENDERER_PLUGINS: readonly OutputRendererPlugin[] =
  [
    textOutputRendererPlugin,
    dataOutputRendererPlugin,
    verdictOutputRendererPlugin,
  ];
