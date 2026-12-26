import type { ComponentType } from 'react';
import type {
  OutputKind,
  OutputRendererPlugin,
  OutputRendererProps,
} from '@prometheon/contracts';

type Loader = () => Promise<{
  readonly default: ComponentType<OutputRendererProps>;
}>;

function lazyRenderer(kind: OutputKind, loadComponent: Loader): OutputRendererPlugin {
  return { kind, loadComponent };
}

export const textOutputRendererPlugin: OutputRendererPlugin = lazyRenderer('Text', () =>
  import('./PlainOutputRenderer').then((mod) => ({ default: mod.TextOutputRenderer })),
);
export const dataOutputRendererPlugin: OutputRendererPlugin = lazyRenderer('Data', () =>
  import('./DataOutputRenderer'),
);
export const verdictOutputRendererPlugin: OutputRendererPlugin = lazyRenderer('Verdict', () =>
  import('./VerdictOutputRenderer'),
);
export const assetOutputRendererPlugin: OutputRendererPlugin = lazyRenderer('Asset', () =>
  import('./AssetOutputRenderer'),
);
export const defaultOutputRendererPlugin: OutputRendererPlugin = lazyRenderer('Any', () =>
  import('./PlainOutputRenderer'),
);

export const STARTER_OUTPUT_RENDERER_PLUGINS: readonly OutputRendererPlugin[] = [
  textOutputRendererPlugin,
  dataOutputRendererPlugin,
  verdictOutputRendererPlugin,
  assetOutputRendererPlugin,
];
