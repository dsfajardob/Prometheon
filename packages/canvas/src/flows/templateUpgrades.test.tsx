import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { AgentConfigFileDocument, DefinitionUpdates, EntityVersionDetail, EntityVersionSummary, FlowConfigFileDocument, FlowGraph, FlowId } from '@prometheon/contracts';
import { createStarterAgents, findBuiltInFlowGraphTemplate, turnRoundFlowEngine } from '@prometheon/domain';
import type { HarnessConfigApiClient, VersionsApiClient } from '@prometheon/domain';
import { Toaster, clearToasts } from '@prometheon/ui';
import { HomeOverviewPage } from '../home/HomeOverviewPage';
import { AgentsTab } from '../workspace/AgentsTab';
import { FlowsOverviewPage } from './FlowsOverviewPage';

const FORBIDDEN_CLASSES = /#[0-9a-f]{3,8}\b|\b(bg|text|border)-(zinc|slate|gray|neutral)-\d|\bbg-(black|white)\b|\bdark:|transition-all/i;
const base = findBuiltInFlowGraphTemplate('tpl_parallel_fanout');
const tplA: FlowGraph = { ...base, id: 'tpl_alpha', name: 'Alpha team' };
const tplB: FlowGraph = { ...base, id: 'tpl_beta', name: 'Beta team' };
const [agentA, agentB] = createStarterAgents();
const OFFER: DefinitionUpdates = { flow_templates: [{ id: 'tpl_alpha', installed_version: 1, available_version: 2 }], agents: [{ id: agentA?.id ?? '', installed_version: 3, available_version: 4 }] };
const NONE: DefinitionUpdates = { flow_templates: [], agents: [] };
const summary = (revision: number): EntityVersionSummary => ({ revision, saved_at_utc_ms: revision, summary: `Revision ${String(revision)}` });
/** [7, 5, 4] when the install returns; anything read later answers [9, 8], so a second read would restore 8. */
function versionsOnce(): () => Promise<EntityVersionSummary[]> {
  let reads = 0;
  return () => Promise.resolve((reads++ === 0 ? [7, 5, 4] : [9, 8]).map(summary));
}
const restored: EntityVersionDetail = { version: { revision: 6, saved_at_utc_ms: 3, summary: 'Restored' }, definition: null };

/** Answers the offers in turn (the last one repeats); every call is a spy. */
function fakeClient(answers: readonly (DefinitionUpdates | Error)[], install?: Error) {
  let reads = 0;
  const spies = {
    getDefinitionUpdates: vi.fn((): Promise<DefinitionUpdates> => {
      const a = answers[Math.min(reads++, answers.length - 1)] ?? NONE;
      return a instanceof Error ? Promise.reject(a) : Promise.resolve(a);
    }),
    installFlowTemplateUpdate: vi.fn((_id: string): Promise<FlowConfigFileDocument> => (install !== undefined ? Promise.reject(install) : Promise.resolve(turnRoundFlowEngine.buildConfigFileDocument(tplA)))),
    installAgentUpdate: vi.fn((id: string): Promise<AgentConfigFileDocument> => Promise.resolve({ agent_id: id, backing_kind: 'ConfigFile', harness_class: 'ClaudeCodeHarness', raw_json: '{}' })),
    listFlowTemplateVersions: vi.fn(versionsOnce()),
    restoreFlowTemplateVersion: vi.fn((_id: string, _rev: number): Promise<EntityVersionDetail> => Promise.resolve(restored)),
  };
  const client: HarnessConfigApiClient = {
    listHarnesses: () => Promise.resolve([]), refreshHarnesses: () => Promise.resolve([]), seedDefaultAgents: () => Promise.resolve([]),
    getAgentConfigFile: () => Promise.reject(new Error('offline')), runHarnessCommand: () => Promise.reject(new Error('offline')),
    listFlowGraphTemplates: () => Promise.resolve([]), ...spies,
  };
  return { client, ...spies };
}

function renderFlows(client: HarnessConfigApiClient | undefined, templates: readonly FlowGraph[] = [tplA, tplB], onTemplatesChanged = vi.fn()): void {
  render(<><FlowsOverviewPage savedFlows={[]} createdFlows={[]} deletedFlowIds={new Set<FlowId>()} activeFlowGraph={{ ...base, ui_meta: { turns: [], is_template: true, template_badge: null } }} templates={templates}
    onOpenActiveGraph={vi.fn()} onCreateNewFlow={vi.fn()} onOpenCreatedFlow={vi.fn()} onOpenSavedFlow={vi.fn()} onDuplicateFlow={vi.fn()} onDeleteFlow={vi.fn()}
    onUseTemplate={vi.fn()} onDuplicateTemplate={vi.fn()} onDeleteTemplate={vi.fn()} harnessClient={client} onTemplatesChanged={onTemplatesChanged} /><Toaster /></>);
}
function renderHome(client: HarnessConfigApiClient | undefined, templates: readonly FlowGraph[] = [tplA, tplB]): void {
  render(<HomeOverviewPage sessions={[]} agents={[]} projects={[]} onOpenSession={vi.fn()} onOpenProject={vi.fn()} onCreateProject={vi.fn()} onDeleteProject={vi.fn()} templates={templates} definitionUpdatesClient={client} />);
}
function renderAgents(client: HarnessConfigApiClient, versionsClient?: VersionsApiClient): void {
  render(<><AgentsTab projectId={null} agents={[agentA, agentB].flatMap((a) => (a !== undefined ? [a] : []))} harnesses={[]} onRefreshHarnesses={vi.fn()} onCreateAgent={vi.fn()} onUpdateAgent={vi.fn()} onDuplicateAgent={vi.fn()} onDeleteAgent={vi.fn()} harnessClient={client} versionsClient={versionsClient} /><Toaster /></>);
}
const openTemplateMenu = (id: string): void => { fireEvent.click(screen.getByTestId(`flow-template-menu-${id}`)); };

describe('Upgrade offers for shipped templates and agents (1440x900)', () => {
  beforeEach(() => {
    Object.defineProperty(window, 'innerWidth', { writable: true, value: 1440 });
    Object.defineProperty(window, 'innerHeight', { writable: true, value: 900 });
    vi.stubGlobal('fetch', (): Promise<Response> => Promise.resolve(new Response('Not found', { status: 404 })));
  });
  afterEach(() => { cleanup(); clearToasts(); vi.unstubAllGlobals(); });

  it('reads the offers once per page and marks only the offered template and agent', async () => {
    for (const [name, draw] of [['flows', renderFlows], ['home', renderHome]] as const) {
      const fake = fakeClient([OFFER]);
      draw(fake.client);
      const badge = await screen.findByTestId('flow-template-update-tpl_alpha');
      expect(badge.textContent).toContain('Version 2 is available (you have 1)');
      expect(badge.getAttribute('title')).toBe('Version 2 is available (you have 1)');
      expect(badge.className.split(/\s+/)).toEqual(expect.arrayContaining(['bg-secondary', 'h-5']));
      expect(screen.queryByTestId('flow-template-update-tpl_beta'), name).toBeNull();
      openTemplateMenu('tpl_alpha');
      expect(screen.getByText('Install updated version')).toBeTruthy();
      expect(fake.getDefinitionUpdates).toHaveBeenCalledTimes(1);
      const classes = Array.from(document.querySelectorAll('[class]')).map((el) => el.getAttribute('class') ?? '');
      expect(classes.filter((c) => FORBIDDEN_CLASSES.test(c))).toEqual([]);
      cleanup();
    }
    const fake = fakeClient([OFFER]);
    renderAgents(fake.client);
    await screen.findByTestId(`agent-update-badge-${agentA?.id ?? ''}`);
    expect(screen.queryByTestId(`agent-update-badge-${agentB?.id ?? ''}`)).toBeNull();
    fireEvent.click(screen.getByTestId(`agent-actions-menu-${agentA?.id ?? ''}`));
    expect(screen.getByTestId(`agent-install-update-${agentA?.id ?? ''}`)).toBeTruthy();
    expect(fake.getDefinitionUpdates).toHaveBeenCalledTimes(1);
  });

  it('installs a template after one confirmation, reads the lists again, and brings back the revision below the newest when the install returned', async () => {
    const fake = fakeClient([OFFER, NONE, OFFER]);
    const onTemplatesChanged = vi.fn();
    renderFlows(fake.client, [tplA, tplB], onTemplatesChanged);
    await screen.findByTestId('flow-template-update-tpl_alpha');
    openTemplateMenu('tpl_alpha');
    fireEvent.click(screen.getByTestId('install-flow-template-update-tpl_alpha'));
    expect(screen.getByTestId('flow-confirm-modal').textContent).toContain('Install version 2 of Alpha team? It replaces your copy. Your copy is kept and you can bring it back.');
    fireEvent.click(screen.getByTestId('flow-confirm-accept'));
    await screen.findByText('Version 2 of Alpha team installed');
    expect(fake.installFlowTemplateUpdate).toHaveBeenCalledWith('tpl_alpha');
    expect(onTemplatesChanged).toHaveBeenCalledTimes(1);
    expect(fake.getDefinitionUpdates).toHaveBeenCalledTimes(2);
    expect(screen.queryByTestId('flow-template-update-tpl_alpha')).toBeNull();

    fireEvent.click(screen.getByText('Bring back my copy'));
    await screen.findByTestId('flow-template-update-tpl_alpha');
    expect(fake.restoreFlowTemplateVersion).toHaveBeenCalledWith('tpl_alpha', 5);
    expect(fake.listFlowTemplateVersions).toHaveBeenCalledTimes(1);
    expect(onTemplatesChanged).toHaveBeenCalledTimes(2);
    expect(fake.getDefinitionUpdates).toHaveBeenCalledTimes(3);
  });

  it('installs an agent from its own menu and restores the revision below the newest when the install returned', async () => {
    const fake = fakeClient([OFFER, NONE]);
    const restoreVersion = vi.fn((): Promise<EntityVersionDetail> => Promise.resolve(restored));
    const listVersions = vi.fn(versionsOnce());
    const versionsClient: VersionsApiClient = {
      listVersions, getVersion: () => Promise.resolve(restored), diffVersions: () => Promise.reject(new Error('unused')),
      restoreVersion, listDeletedItems: () => Promise.resolve([]), restoreDeletedItem: () => Promise.reject(new Error('unused')), purgeDeletedItem: () => Promise.resolve(),
    };
    renderAgents(fake.client, versionsClient);
    const id = agentA?.id ?? '';
    await screen.findByTestId(`agent-update-badge-${id}`);
    fireEvent.click(screen.getByTestId(`agent-actions-menu-${id}`));
    fireEvent.click(screen.getByTestId(`agent-install-update-${id}`));
    fireEvent.click(within(screen.getByTestId('flow-confirm-modal')).getByTestId('flow-confirm-accept'));
    await screen.findByText(`Version 4 of ${agentA?.name ?? ''} installed`);
    expect(fake.installAgentUpdate).toHaveBeenCalledWith(id);
    fireEvent.click(screen.getByText('Bring back my copy'));
    await waitFor(() => { expect(restoreVersion).toHaveBeenCalledWith('agent', id, 5); });
    expect(listVersions).toHaveBeenCalledTimes(1);
  });

  it("shows the offer on the agent's own page as its card does, with no second read", async () => {
    const fake = fakeClient([OFFER, NONE]);
    renderAgents(fake.client);
    const id = agentA?.id ?? '';
    const cardBadge = await screen.findByTestId(`agent-update-badge-${id}`);
    fireEvent.click(screen.getByTestId(`agent-edit-${id}`));
    const pageBadge = screen.getByTestId(`agent-page-update-badge-${id}`);
    expect(pageBadge.getAttribute('title')).toBe(cardBadge.getAttribute('title'));
    expect(pageBadge.textContent).toContain('Version 4 is available (you have 3)');
    fireEvent.click(screen.getByTestId('agent-page-install-update'));
    fireEvent.click(within(screen.getByTestId('flow-confirm-modal')).getByTestId('flow-confirm-accept'));
    await waitFor(() => { expect(fake.installAgentUpdate).toHaveBeenCalledWith(id); });
    await waitFor(() => { expect(screen.queryByTestId(`agent-page-update-badge-${id}`)).toBeNull(); });
    expect(fake.getDefinitionUpdates).toHaveBeenCalledTimes(2);
  });

  it('draws no badge and no error when the offers cannot be read', async () => {
    const fake = fakeClient([new Error('daemon offline')]);
    renderFlows(fake.client);
    await waitFor(() => { expect(fake.getDefinitionUpdates).toHaveBeenCalledTimes(1); });
    expect(screen.queryByTestId('flow-template-update-tpl_alpha')).toBeNull();
    expect(screen.queryByText(/daemon offline/)).toBeNull();
  });

  it('shows the refusal and keeps the badge when an install is refused', async () => {
    const fake = fakeClient([OFFER], new Error('Nothing newer is offered for this template.'));
    const onTemplatesChanged = vi.fn();
    renderFlows(fake.client, [tplA, tplB], onTemplatesChanged);
    await screen.findByTestId('flow-template-update-tpl_alpha');
    openTemplateMenu('tpl_alpha');
    fireEvent.click(screen.getByTestId('install-flow-template-update-tpl_alpha'));
    fireEvent.click(screen.getByTestId('flow-confirm-accept'));
    await screen.findByText('Nothing newer is offered for this template.');
    expect(screen.getByTestId('flow-template-update-tpl_alpha')).toBeTruthy();
    expect(onTemplatesChanged).not.toHaveBeenCalled();
  });

  it('shows the seeded Standard product team on Home and Flows with no gate in front', () => {
    const seeded: FlowGraph = { ...base, id: 'tpl_seeded', name: 'Standard product team' };
    for (const draw of [renderFlows, renderHome]) {
      draw(undefined, [seeded]);
      expect(within(screen.getByTestId('flow-template-card-tpl_seeded')).getByText('Standard product team')).toBeTruthy();
      expect(screen.getByText('Use template')).toBeTruthy();
      expect(screen.queryByRole('dialog')).toBeNull();
      cleanup();
    }
  });
});
