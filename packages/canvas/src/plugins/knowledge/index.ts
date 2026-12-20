import { createElement } from 'react';
import type { PluginSurfaceProps, PluginUiModule } from '@prometheon/contracts';
import { BrainPanel } from './BrainPanel';
import { KnowledgePathPanel } from './KnowledgePathPanel';
import { KnowledgeSection } from './KnowledgeSection';
import { TurnBrainWrites } from './TurnBrainWrites';
import { TurnKnowledgeLine } from './TurnKnowledgeLine';

/** The surface id of the project Knowledge status, gaps and graph section. */
export const KNOWLEDGE_SURFACE: string = 'knowledge';
/** The surface id the knowledge manifest gives its project Brain panel. */
export const BRAIN_SURFACE: string = 'brain';
/** The surface id of its turn-scoped Brain writes section (`session_view_section`). */
export const TURN_BRAIN_WRITES_SURFACE: string = 'turn_brain_writes';
/** The surface id of the run-scoped Knowledge path inspector panel (`inspector_panel`). */
export const KNOWLEDGE_PATH_SURFACE: string = 'knowledge_path';
/** The surface id of the compact Turn-view Knowledge used line (`session_view_section`). */
export const TURN_KNOWLEDGE_LINE_SURFACE: string = 'turn_knowledge_line';

/** The Knowledge plugin's compiled screens. */
export function createKnowledgeUi(): PluginUiModule {
  return {
    components: {
      [KNOWLEDGE_SURFACE]: (props: PluginSurfaceProps) =>
        createElement(KnowledgeSection, props),
      [BRAIN_SURFACE]: (props: PluginSurfaceProps) =>
        createElement(BrainPanel, props),
      [TURN_BRAIN_WRITES_SURFACE]: (props: PluginSurfaceProps) =>
        createElement(TurnBrainWrites, props),
      [KNOWLEDGE_PATH_SURFACE]: (props: PluginSurfaceProps) =>
        createElement(KnowledgePathPanel, props),
      [TURN_KNOWLEDGE_LINE_SURFACE]: (props: PluginSurfaceProps) =>
        createElement(TurnKnowledgeLine, props),
    },
  };
}
