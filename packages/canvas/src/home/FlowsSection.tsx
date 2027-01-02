import { useState } from 'react';
import type { ReactElement } from 'react';
import type { FlowGraph, FlowId, FlowSummary } from '@prometheon/contracts';
import { instantiateTemplateWithFallback, useFlowGraphStore, useNavigationStore } from '@prometheon/domain';
import type { HarnessConfigApiClient, InstantiateTemplateResponse } from '@prometheon/domain';
import { Button, Icon, SectionHeading, part, useI18n } from '@prometheon/ui';
import { FlowTemplateGallery } from '../flows/FlowTemplateGallery';
import { FlowRunFacts } from '../flows/FlowRunFacts';
import type { FlowsStartWith } from '../flows/FlowRunFacts';
import type { DefinitionUpdatesView } from '../flows/useDefinitionUpdates';

export interface FlowsSectionProps {
  /** The flows used last first (`useHomeOverview().flows`). */
  readonly flows: readonly FlowSummary[];
  /** The starter templates in their order (`useHomeOverview().starterTemplates`). */
  readonly templates: readonly FlowGraph[];
  /**
   * Whether any session exists: then the templates stay on Flows (and in the new-session form) and Home
   * lists only the flows used last; before the first session Home offers the first few to start from.
   */
  readonly hasSessions: boolean;
  /** The offers of newer shipped templates (`useHomeOverview().definitionUpdates`). */
  readonly definitionUpdates: DefinitionUpdatesView;
  readonly harnessClient?: HarnessConfigApiClient | undefined;
  readonly onOpenFlow?: ((flowId: FlowId) => void) | undefined;
  /** Opens Flows, with its New flow or Import JSON dialog; without it neither is offered. */
  readonly onOpenFlows?: ((startWith: FlowsStartWith) => void) | undefined;
  readonly onUseTemplate?:
    | ((template: FlowGraph) => void | Promise<void>)
    | undefined;
  readonly onTemplateInstantiated?:
    | ((result: InstantiateTemplateResponse) => void | Promise<void>)
    | undefined;
}

/** How many starter templates Home offers before the first session. */
export const HOME_STARTER_COUNT = 3;

/** "Flows": the flows used last; before the first session also a few starter templates. */
export function FlowsSection(props: FlowsSectionProps): ReactElement {
  const { flows, templates, hasSessions, definitionUpdates, harnessClient, onOpenFlow, onOpenFlows, onUseTemplate, onTemplateInstantiated } = props;
  const { t } = useI18n();
  const starters = hasSessions ? [] : templates.slice(0, HOME_STARTER_COUNT);
  const [pendingTemplateId, setPendingTemplateId] = useState<FlowId | null>(null);

  const handleUseStarterTemplate = async (template: FlowGraph): Promise<void> => {
    if (onUseTemplate !== undefined) {
      await onUseTemplate(template);
      return;
    }
    setPendingTemplateId(template.id);
    try {
      const result = await instantiateTemplateWithFallback(template, harnessClient);
      if (onTemplateInstantiated !== undefined) {
        await onTemplateInstantiated(result);
      } else {
        useFlowGraphStore.getState().loadFlow(result.flow);
        useNavigationStore.getState().setActivePage('flows');
      }
    } finally {
      setPendingTemplateId(null);
    }
  };

  return (
    <section
      data-testid="home-section-flows"
      aria-label={t('home.flows')}
      className="space-y-2"
    >
      <SectionHeading
        title={starters.length > 0 ? t('home.flows') : t('shell.page.flows')}
        actions={
          onOpenFlows !== undefined ? (
            <>
              <Button variant="ghost" size="sm" testId="home-import-flow" onClick={(): void => { onOpenFlows('import_json'); }}>
                <Icon name="upload" aria-hidden="true" />
                <span>{t('home.flows.import')}</span>
              </Button>
              <Button variant="ghost" size="sm" testId="home-new-flow" onClick={(): void => { onOpenFlows('new_flow'); }}>
                <Icon name="plus" aria-hidden="true" />
                <span>{t('home.flows.new')}</span>
              </Button>
            </>
          ) : undefined
        }
      />
      {flows.length > 0 ? (
        <ul data-testid="home-flows-list">
          {flows.map((flow) => (
            <li key={flow.id} data-testid={`home-flow-${flow.id}`} className="flex items-center gap-3 rounded-md px-2 py-1.5 text-mid">
              <button
                {...part('link')}
                type="button"
                title={flow.name}
                disabled={onOpenFlow === undefined}
                onClick={(): void => { onOpenFlow?.(flow.id); }}
                className="min-w-0 flex-1 cursor-pointer truncate rounded-sm text-left font-medium text-foreground transition-colors hover:text-primary focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/50 disabled:cursor-default"
              >
                {flow.name}
              </button>
              <FlowRunFacts flowId={flow.id} summary={flow} graph={null} />
            </li>
          ))}
        </ul>
      ) : null}
      {starters.length > 0 ? (
        <FlowTemplateGallery
          templates={starters}
          compact
          pendingTemplateId={pendingTemplateId}
          onUseTemplate={handleUseStarterTemplate}
          updates={definitionUpdates.updates?.flow_templates}
          onInstallUpdate={(tpl, offer): Promise<void> => definitionUpdates.install('flow_template', offer, tpl.name)}
        />
      ) : null}
    </section>
  );
}
