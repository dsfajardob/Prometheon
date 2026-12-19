import { createElement } from 'react';
import type { PluginSurfaceProps, PluginUiModule } from '@prometheon/contracts';
import { PromptLabPage } from './PromptLabPage';
import type { PromptLabClient } from './PromptLabPage';

/** The surface id the prompt-lab manifest gives its app page. */
export const PROMPT_LAB_SURFACE = 'lab';

/** The Prompt Lab's compiled screens, bound to the API client the registry injects. */
export function createPromptLabUi(client: PromptLabClient): PluginUiModule {
  return { components: { [PROMPT_LAB_SURFACE]: (props: PluginSurfaceProps) => createElement(PromptLabPage, { ...props, client }) } };
}
