import { createElement } from 'react';
import type { PluginSurfaceProps, PluginUiModule } from '@prometheon/contracts';
import { AgentLabSection } from './AgentLabSection';
import { PromptLabPage } from './PromptLabPage';
import type { PromptLabClient } from './PromptLabPage';
import { ProposalsPanel, proposalsOf } from './ProposalsPanel';

/** The surface id the prompt-lab manifest gives its app page. */
export const PROMPT_LAB_SURFACE = 'lab';
/** The surface id of its section in the agent editor (`agent_section`). */
export const AGENT_LAB_SURFACE = 'agent_lab';
/** The surface id of its Coach proposals section in a session's Summary (`session_view_section`). */
export const COACH_PROPOSALS_SURFACE = 'coach_proposals';

/** The Prompt Lab's compiled screens, bound to the API client the registry injects. */
export function createPromptLabUi(client: PromptLabClient): PluginUiModule {
  const proposals = proposalsOf(client);
  return {
    components: {
      [PROMPT_LAB_SURFACE]: (props: PluginSurfaceProps) => createElement(PromptLabPage, { ...props, client }),
      [AGENT_LAB_SURFACE]: (props: PluginSurfaceProps) => createElement(AgentLabSection, { ...props, client }),
      ...(proposals === null ? {} : {
        [COACH_PROPOSALS_SURFACE]: (props: PluginSurfaceProps) => createElement(ProposalsPanel, { ...props, client: proposals }),
      }),
    },
  };
}
