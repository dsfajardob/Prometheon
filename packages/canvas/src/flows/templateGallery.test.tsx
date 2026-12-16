import { useState } from 'react';
import type { ReactElement } from 'react';
import {
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type {
  AgentConfigFile,
  AgentConfigFileDocument,
  AgentId,
  AgentProfile,
  FlowConfigFile,
  FlowGraph,
  FlowId,
  HarnessCommandReport,
  HarnessId,
  HarnessOverview,
  RunHarnessCommandRequest,
} from '@prometheon/contracts';
import {
  createBlankTurnAwareFlow,
  createHarnessConfigApiClient,
  createStarterAgents,
  getFlowTemplatePrerequisites,
  getFlowTemplateSortIndex,
  instantiateFlowFromTemplate,
  listBuiltInFlowGraphTemplates,
  sortFlowTemplates,
  useFlowGraphStore,
  useNavigationStore,
} from '@prometheon/domain';
import type {
  HarnessConfigApiClient,
  InstantiateTemplateResponse,
} from '@prometheon/domain';
import { HomeOverviewPage } from '../home/HomeOverviewPage';
import { FlowTemplateGallery } from './FlowTemplateGallery';
import { FlowsOverviewPage } from './FlowsOverviewPage';

function makeStarterFixtureSet(): readonly FlowGraph[] {
  // Reverse order so tests prove FlowTemplateGallery/NewFlowModal sort by sort_index then id.
  return [...listBuiltInFlowGraphTemplates()].reverse();
}

function makeMockHarnessClient(
  instantiateFn?: HarnessConfigApiClient['instantiateFlowTemplate'],
): HarnessConfigApiClient {
  return {
    listHarnesses: vi.fn<() => Promise<HarnessOverview[]>>().mockResolvedValue([]),
    refreshHarnesses: vi.fn<() => Promise<HarnessOverview[]>>().mockResolvedValue([]),
    seedDefaultAgents: vi.fn<() => Promise<AgentProfile[]>>().mockResolvedValue([]),
    getAgentConfigFile: vi
      .fn<(agentId: AgentId) => Promise<AgentConfigFileDocument>>()
      .mockRejectedValue(new Error('unused')),
    runHarnessCommand: vi
      .fn<(harnessId: HarnessId, req: RunHarnessCommandRequest) => Promise<HarnessCommandReport>>()
      .mockRejectedValue(new Error('unused')),
    listFlowGraphTemplates: vi
      .fn<() => Promise<FlowGraph[]>>()
      .mockResolvedValue([...listBuiltInFlowGraphTemplates()]),
    importFlowConfig: vi
      .fn<(config: FlowConfigFile, asTemplate?: boolean) => Promise<FlowGraph>>()
      .mockRejectedValue(new Error('unused')),
    exportFlowConfig: vi
      .fn<(flowId: FlowId, isTemplate?: boolean) => Promise<FlowConfigFile>>()
      .mockRejectedValue(new Error('unused')),
    importAgentConfig: vi
      .fn<(config: AgentConfigFile) => Promise<AgentProfile>>()
      .mockRejectedValue(new Error('unused')),
    exportAgentConfig: vi
      .fn<(agentId: AgentId) => Promise<AgentConfigFile>>()
      .mockRejectedValue(new Error('unused')),
    ...(instantiateFn !== undefined
      ? { instantiateFlowTemplate: instantiateFn }
      : {}),
  };
}

beforeEach(() => {
  window.innerWidth = 1440;
  window.innerHeight = 900;
  useNavigationStore.getState().resetNavigation();
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe('Starter Flow Template Gallery, NewFlowModal & Home Integration (1440x900)', () => {
  it('1) FlowTemplateGallery renders sort_index-ordered templates (Small Fix, Review My Code, Research and Report), MiniFlowGraphPreview, prerequisites, and confirmation modals on Duplicate/Delete', async () => {
    const templates = makeStarterFixtureSet();
    const onUse = vi.fn<(tpl: FlowGraph) => void>();
    const onDuplicate = vi.fn<(tpl: FlowGraph) => Promise<void>>().mockResolvedValue(undefined);
    const onDelete = vi.fn<(id: FlowId) => Promise<void>>().mockResolvedValue(undefined);
    const onExport = vi.fn<(tpl: FlowGraph) => void>();

    render(
      <FlowTemplateGallery
        templates={templates}
        onUseTemplate={onUse}
        onDuplicateTemplate={onDuplicate}
        onExportTemplate={onExport}
        onDeleteTemplate={onDelete}
      />,
    );

    const gallery = screen.getByTestId('flow-template-gallery');
    const cardIds = Array.from(gallery.querySelectorAll('article')).map((el) =>
      el.getAttribute('data-testid'),
    );
    const smallFixPos = cardIds.indexOf('flow-template-card-tpl_small_fix');
    const reviewPos = cardIds.indexOf('flow-template-card-tpl_review_my_code');
    const researchPos = cardIds.indexOf('flow-template-card-tpl_research_report');
    expect(smallFixPos).toBeGreaterThanOrEqual(0);
    expect(reviewPos).toBeGreaterThan(smallFixPos);
    expect(researchPos).toBeGreaterThan(reviewPos);

    const smallFixTemplate = templates.find((t) => t.id === 'tpl_small_fix');
    if (smallFixTemplate === undefined) {
      throw new Error('Missing tpl_small_fix built-in template');
    }
    expect(getFlowTemplateSortIndex(smallFixTemplate)).toBe(15);
    expect(getFlowTemplatePrerequisites(smallFixTemplate)).toEqual([
      'Git repository workspace',
      'At least one installed coding CLI harness',
    ]);

    const smallFixCard = screen.getByTestId('flow-template-card-tpl_small_fix');
    expect(
      within(smallFixCard).getByTestId('mini-graph-preview-tpl_small_fix'),
    ).toBeTruthy();
    expect(
      within(smallFixCard).getByTestId('template-prerequisites-tpl_small_fix')
        .textContent,
    ).toContain('Git repository workspace');
    expect(
      within(smallFixCard).getByTestId('template-prerequisites-tpl_small_fix')
        .textContent,
    ).toContain('At least one installed coding CLI harness');

    fireEvent.click(screen.getByTestId('template-use-tpl_small_fix'));
    expect(onUse).toHaveBeenCalledTimes(1);
    expect(onUse.mock.calls[0]?.[0]?.id).toBe('tpl_small_fix');

    // Duplicate confirmation: Cancel aborts, Confirm calls onDuplicateTemplate
    fireEvent.click(screen.getByTestId('flow-template-menu-tpl_review_my_code'));
    fireEvent.click(
      screen.getByTestId('duplicate-flow-template-tpl_review_my_code'),
    );
    expect(screen.getByTestId('flow-confirm-modal').textContent).toContain(
      'Duplicate template?',
    );
    fireEvent.click(screen.getByTestId('flow-confirm-cancel'));
    expect(onDuplicate).not.toHaveBeenCalled();

    fireEvent.click(screen.getByTestId('flow-template-menu-tpl_review_my_code'));
    fireEvent.click(
      screen.getByTestId('duplicate-flow-template-tpl_review_my_code'),
    );
    fireEvent.click(screen.getByTestId('flow-confirm-accept'));
    await waitFor(() => {
      expect(onDuplicate).toHaveBeenCalledTimes(1);
    });

    // Delete confirmation: Cancel aborts, Confirm calls onDeleteTemplate
    fireEvent.click(
      screen.getByTestId('flow-template-menu-tpl_research_report'),
    );
    fireEvent.click(
      screen.getByTestId('delete-flow-template-tpl_research_report'),
    );
    expect(screen.getByTestId('flow-confirm-modal').textContent).toContain(
      'Delete template?',
    );
    fireEvent.click(screen.getByTestId('flow-confirm-cancel'));
    expect(onDelete).not.toHaveBeenCalled();

    fireEvent.click(
      screen.getByTestId('flow-template-menu-tpl_research_report'),
    );
    fireEvent.click(
      screen.getByTestId('delete-flow-template-tpl_research_report'),
    );
    fireEvent.click(screen.getByTestId('flow-confirm-accept'));
    await waitFor(() => {
      expect(onDelete).toHaveBeenCalledWith('tpl_research_report');
    });
  });

  it('2) NewFlowModal offers blank flow creation and starter template instantiation via instantiateFlowTemplate, refreshes created flows, and leaves source templates untouched', async () => {
    const starterTemplates = listBuiltInFlowGraphTemplates().filter((tpl) =>
      ['tpl_small_fix', 'tpl_review_my_code', 'tpl_research_report'].includes(
        tpl.id,
      ),
    );
    const createdAgents = createStarterAgents(1_765_000_000_000).slice(0, 1);

    const instantiateMock = vi
      .fn<
        (
          templateId: FlowId,
          options?: { readonly name?: string | undefined },
        ) => Promise<InstantiateTemplateResponse>
      >()
      .mockImplementation(async (templateId, options) => {
        const source = starterTemplates.find((tpl) => tpl.id === templateId);
        if (source === undefined) {
          throw new Error(`Missing template ${templateId}`);
        }
        return {
          flow: instantiateFlowFromTemplate(source, options?.name),
          created_agents: createdAgents,
          reused_agent_ids: ['agt_starter_reviewer'],
        };
      });

    const harnessClient = makeMockHarnessClient(instantiateMock);
    const onCreateBlank = vi.fn<() => void>();
    const onOpenCreated = vi.fn<(flow: FlowGraph) => void>();
    const onRefreshFlows = vi.fn<() => Promise<void>>().mockResolvedValue(undefined);

    function HarnessWrapper(): ReactElement {
      const [createdFlows, setCreatedFlows] = useState<readonly FlowGraph[]>([]);
      const [activeFlow, setActiveFlow] = useState<FlowGraph>(
        createBlankTurnAwareFlow('Initial Flow'),
      );

      return (
        <FlowsOverviewPage
          savedFlows={[]}
          createdFlows={createdFlows}
          deletedFlowIds={new Set()}
          activeFlowGraph={activeFlow}
          templates={starterTemplates}
          harnessClient={harnessClient}
          onOpenActiveGraph={vi.fn()}
          onCreateNewFlow={onCreateBlank}
          onOpenCreatedFlow={(flow): void => {
            setActiveFlow(flow);
            onOpenCreated(flow);
          }}
          onOpenSavedFlow={vi.fn()}
          onDuplicateFlow={vi.fn()}
          onDeleteFlow={vi.fn()}
          onUseTemplate={vi.fn()}
          onDuplicateTemplate={vi.fn()}
          onDeleteTemplate={vi.fn()}
          onRefreshFlows={onRefreshFlows}
          onTemplateInstantiated={(result): void => {
            setCreatedFlows((prev) => [result.flow, ...prev]);
          }}
        />
      );
    }

    render(<HarnessWrapper />);

    // Open NewFlowModal from "+ New flow"
    fireEvent.click(screen.getByTestId('flows-open-new-flow-modal'));
    const modal = screen.getByTestId('new-flow-modal');
    expect(within(modal).getByTestId('new-flow-start-blank')).toBeTruthy();

    // Blank flow creation works with 1 click
    fireEvent.click(within(modal).getByTestId('new-flow-start-blank'));
    await waitFor(() => {
      expect(onCreateBlank).toHaveBeenCalledTimes(1);
      expect(screen.queryByTestId('new-flow-modal')).toBeNull();
    });

    // Reopen and instantiate Small Fix with custom name
    fireEvent.click(screen.getByTestId('flows-open-new-flow-modal'));
    const reopenedModal = screen.getByTestId('new-flow-modal');
    fireEvent.change(within(reopenedModal).getByTestId('new-flow-name-input'), {
      target: { value: 'Fix login race' },
    });
    fireEvent.click(
      within(reopenedModal).getByTestId('new-flow-template-use-tpl_small_fix'),
    );

    await waitFor(() => {
      expect(instantiateMock).toHaveBeenCalledWith('tpl_small_fix', {
        name: 'Fix login race',
      });
      expect(onRefreshFlows).toHaveBeenCalledTimes(1);
      expect(onOpenCreated).toHaveBeenCalledTimes(1);
      expect(screen.queryByTestId('new-flow-modal')).toBeNull();
    });

    const openedFlow = onOpenCreated.mock.calls[0]?.[0];
    expect(openedFlow?.name).toBe('Fix login race');
    expect(openedFlow?.ui_meta?.is_template).toBe(false);
    expect(openedFlow?.id).not.toBe('tpl_small_fix');

    // Created flows list refreshed with the new flow, while source templates remain untouched
    expect(
      screen.getByTestId('flows-created-section').textContent,
    ).toContain('Fix login race');
    expect(screen.getByTestId('flows-templates-count').textContent).toBe('3');
    const sourceSmallFix = starterTemplates.find((t) => t.id === 'tpl_small_fix');
    expect(sourceSmallFix?.name).toBe('Small Fix');
    expect(sourceSmallFix?.ui_meta?.is_template).toBe(true);
  });

  it('3) HomeOverviewPage renders the Starter templates gallery cleanly and instantiates a starter flow directly from Home', async () => {
    const starterTemplates = sortFlowTemplates(
      listBuiltInFlowGraphTemplates().filter((tpl) =>
        ['tpl_small_fix', 'tpl_review_my_code', 'tpl_research_report'].includes(
          tpl.id,
        ),
      ),
    );
    const instantiateMock = vi
      .fn<
        (
          templateId: FlowId,
          options?: { readonly name?: string | undefined },
        ) => Promise<InstantiateTemplateResponse>
      >()
      .mockImplementation(async (templateId) => {
        const source = starterTemplates.find((tpl) => tpl.id === templateId);
        if (source === undefined) {
          throw new Error(`Missing template ${templateId}`);
        }
        return {
          flow: instantiateFlowFromTemplate(source),
          created_agents: [],
          reused_agent_ids: [],
        };
      });

    const harnessClient = makeMockHarnessClient(instantiateMock);
    const onTemplateInstantiated = vi.fn<(res: InstantiateTemplateResponse) => void>();

    render(
      <HomeOverviewPage
        sessions={[]}
        agents={[]}
        projects={[]}
        templates={starterTemplates}
        harnessClient={harnessClient}
        onOpenSession={vi.fn()}
        onOpenProject={vi.fn()}
        onCreateProject={vi.fn().mockResolvedValue(null)}
        onDeleteProject={vi.fn().mockResolvedValue(true)}
        onTemplateInstantiated={onTemplateInstantiated}
      />,
    );

    const starterSection = screen.getByTestId('home-section-starter-templates');
    expect(
      within(starterSection).getByTestId('home-starter-templates-count')
        .textContent,
    ).toBe('3');
    expect(
      within(starterSection).getByTestId('flow-template-card-tpl_small_fix'),
    ).toBeTruthy();
    expect(
      within(starterSection).getByTestId('flow-template-card-tpl_review_my_code'),
    ).toBeTruthy();
    expect(
      within(starterSection).getByTestId(
        'flow-template-card-tpl_research_report',
      ),
    ).toBeTruthy();

    fireEvent.click(
      within(starterSection).getByTestId('template-use-tpl_review_my_code'),
    );

    await waitFor(() => {
      expect(instantiateMock).toHaveBeenCalledWith(
        'tpl_review_my_code',
        undefined,
      );
      expect(onTemplateInstantiated).toHaveBeenCalledTimes(1);
    });
    expect(onTemplateInstantiated.mock.calls[0]?.[0]?.flow.name).toBe(
      'Review My Code',
    );
    expect(useFlowGraphStore.getState()).toBeTruthy();
  });

  it('4) createHarnessConfigApiClient.instantiateFlowTemplate posts to /api/flow-graph-templates/{id}/instantiate and parses response', async () => {
    const source = makeStarterFixtureSet()[0];
    if (source === undefined) {
      throw new Error('Missing fixture template');
    }
    const instantiated = instantiateFlowFromTemplate(source, 'Custom Run');
    const fetchSpy = vi
      .spyOn(globalThis, 'fetch')
      .mockResolvedValue(
        new Response(
          JSON.stringify({
            flow: instantiated,
            created_agents: [],
            reused_agent_ids: ['agt_starter_researcher'],
          }),
          {
            status: 200,
            headers: { 'Content-Type': 'application/json' },
          },
        ),
      );

    const client = createHarnessConfigApiClient('http://127.0.0.1:4310');
    const response = await client.instantiateFlowTemplate(source.id, {
      name: 'Custom Run',
    });

    expect(fetchSpy).toHaveBeenCalledWith(
      `http://127.0.0.1:4310/api/flow-graph-templates/${encodeURIComponent(source.id)}/instantiate`,
      expect.objectContaining({
        method: 'POST',
        body: JSON.stringify({ name: 'Custom Run' }),
      }),
    );
    expect(response.flow.name).toBe('Custom Run');
    expect(response.reused_agent_ids).toEqual(['agt_starter_researcher']);
  });
});
