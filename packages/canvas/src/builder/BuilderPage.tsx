import type { ReactElement } from 'react';
import { BuilderDraftGraphEditor } from '../flows/DedicatedFlowGraphView';
import { BuilderWorkspace } from './BuilderWorkspace';
import type { BuilderDraftEditorContext, BuilderWorkspaceProps } from './BuilderWorkspace';

export type { BuilderSettingsClient } from './BuilderWorkspace';

export type BuilderPageProps = Omit<BuilderWorkspaceProps, 'renderDraftEditor'>;

const renderDraftEditor = (context: BuilderDraftEditorContext): ReactElement => (
  <BuilderDraftGraphEditor {...context} />
);

export function BuilderPage(props: BuilderPageProps): ReactElement {
  return <BuilderWorkspace {...props} renderDraftEditor={renderDraftEditor} />;
}
