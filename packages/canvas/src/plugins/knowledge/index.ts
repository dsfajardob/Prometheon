import { createElement } from 'react';
import type { PluginSurfaceProps, PluginUiModule } from '@prometheon/contracts';
import { BrainPanel } from './BrainPanel';
import { TurnBrainWrites } from './TurnBrainWrites';

/** The surface id the knowledge manifest gives its project Brain panel. */
export const BRAIN_SURFACE: string = 'brain';
/** The surface id of its turn-scoped Brain writes section (`session_view_section`). */
export const TURN_BRAIN_WRITES_SURFACE: string = 'turn_brain_writes';

/** The Knowledge plugin's compiled screens. */
export function createKnowledgeUi(): PluginUiModule {
  return {
    components: {
      [BRAIN_SURFACE]: (props: PluginSurfaceProps) =>
        createElement(BrainPanel, props),
      [TURN_BRAIN_WRITES_SURFACE]: (props: PluginSurfaceProps) =>
        createElement(TurnBrainWrites, props),
    },
  };
}
