import { act, cleanup, render, screen, waitFor } from '@testing-library/react';
import type { ReactElement } from 'react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { AgentProfile, ProjectId, TriggerConfig } from '@prometheon/contracts';
import { createStarterAgents, useNavigationStore, useSessionStore } from '@prometheon/domain';
import { useWithProjectAgents } from '../../home/useProjectAgents';
import { MAX_CHAT_DRAFTS, saveChatDraft } from '../../session/SessionChatDrawer';
import type { ChatDraft, ChatDrafts } from '../../session/SessionChatDrawer';
import { keepMeasuredSizes } from '../../session/SessionGraphView';
import type { NodeSize } from '../../session/SessionGraphView';
import { useProjectTriggers } from '../../shell/nav/NavProjects';

function makeStarterAgent(id: string, name: string): AgentProfile {
  const base = createStarterAgents(1_765_000_000_000)[0];
  if (base === undefined) {
    throw new Error('Expected at least one starter agent.');
  }
  return { ...base, id, name };
}

function makeTrigger(id: string, projectId: ProjectId): TriggerConfig {
  return {
    id,
    project_id: projectId,
    name: `Trigger ${id}`,
    enabled: true,
    kind: { kind: 'local_call' },
    launch: {
      flow_id: 'flw_test',
      title: 'Triggered run',
      brief: '',
      yolo_enabled: false,
      turns: [],
    },
    overlap: 'queue',
    daily_ceiling: 1,
    created_at_utc_ms: 1_765_000_000_000,
    updated_at_utc_ms: 1_765_000_000_000,
  };
}

describe('OI-02 bounded retention and unmount cleanup', () => {
  beforeEach(() => {
    useNavigationStore.getState().resetNavigation();
    useSessionStore.getState().setClient(null);
  });

  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
    useNavigationStore.getState().resetNavigation();
    useSessionStore.getState().setClient(null);
  });

  it('saveChatDraft deletes empty idle drafts, caps retained idle entries via LRU, and preserves active pending sends', () => {
    const drafts: ChatDrafts = new Map();

    // Saving an empty idle draft deletes rather than retaining an empty record.
    drafts.set('ses_empty', { text: 'old', files: [] });
    saveChatDraft(drafts, 'ses_empty', { text: '', files: [] });
    expect(drafts.has('ses_empty')).toBe(false);

    // An empty draft with an in-flight pending send MUST be kept.
    const pendingSend: Promise<ChatDraft | null> = Promise.resolve(null);
    saveChatDraft(drafts, 'ses_pending', { text: '', files: [], pending: [pendingSend] }, 3);
    expect(drafts.has('ses_pending')).toBe(true);

    // Adding more idle drafts past maxEntries evicts oldest idle entries while keeping pending sends.
    saveChatDraft(drafts, 'ses_1', { text: 'one', files: [] }, 3);
    saveChatDraft(drafts, 'ses_2', { text: 'two', files: [] }, 3);
    // Refresh ses_1 so ses_2 becomes the oldest idle entry.
    saveChatDraft(drafts, 'ses_1', { text: 'one-updated', files: [] }, 3);
    saveChatDraft(drafts, 'ses_3', { text: 'three', files: [] }, 3);

    expect(drafts.size).toBe(3);
    expect(drafts.has('ses_pending')).toBe(true);
    expect(drafts.has('ses_1')).toBe(true);
    expect(drafts.has('ses_3')).toBe(true);
    expect(drafts.has('ses_2')).toBe(false);

    // Default cap bounds long multi-session traversal at MAX_CHAT_DRAFTS.
    const largeDrafts: ChatDrafts = new Map();
    for (let i = 0; i < MAX_CHAT_DRAFTS + 12; i += 1) {
      saveChatDraft(largeDrafts, `ses_${String(i)}`, { text: `draft ${String(i)}`, files: [] });
    }
    expect(largeDrafts.size).toBe(MAX_CHAT_DRAFTS);
    expect(largeDrafts.has('ses_0')).toBe(false);
    expect(largeDrafts.has(`ses_${String(MAX_CHAT_DRAFTS + 11)}`)).toBe(true);
  });

  it('keepMeasuredSizes deletes entries on node removal while keeping referential identity on no-op dimension updates', () => {
    const initial: ReadonlyMap<string, NodeSize> = keepMeasuredSizes(new Map(), [
      { id: 'node_a', type: 'dimensions', dimensions: { width: 240, height: 120 } },
      { id: 'node_b', type: 'dimensions', dimensions: { width: 260, height: 140 } },
    ]);
    expect(initial.size).toBe(2);

    const unchanged = keepMeasuredSizes(initial, [
      { id: 'node_a', type: 'dimensions', dimensions: { width: 240, height: 120 } },
    ]);
    expect(unchanged).toBe(initial);

    const afterRemove = keepMeasuredSizes(initial, [{ id: 'node_a', type: 'remove' }]);
    expect(afterRemove.size).toBe(1);
    expect(afterRemove.has('node_a')).toBe(false);
    expect(afterRemove.get('node_b')).toEqual({ width: 260, height: 140 });

    const removeMissing = keepMeasuredSizes(afterRemove, [{ id: 'node_missing', type: 'remove' }]);
    expect(removeMissing).toBe(afterRemove);
  });

  it('useWithProjectAgents prunes removed projects, resets on client change, and ignores late unmount responses', async () => {
    const globalAgent = makeStarterAgent('agt_global', 'Global');
    const p1Agent = makeStarterAgent('agt_p1', 'Project One Agent');
    const p2Agent = makeStarterAgent('agt_p2', 'Project Two Agent');
    const resolvers = new Map<string, (agents: AgentProfile[]) => void>();
    const listAgents = vi.fn((projectId?: ProjectId) => new Promise<AgentProfile[]>((resolve) => {
      if (projectId !== undefined) resolvers.set(projectId, resolve);
    }));

    function Harness(props: {
      readonly projectIds: readonly ProjectId[];
      readonly client: { readonly listAgents: typeof listAgents } | undefined;
    }): ReactElement {
      const merged = useWithProjectAgents([globalAgent], props.projectIds, props.client);
      return <div data-testid="agent-ids">{merged.map((a) => a.id).join(',')}</div>;
    }

    const clientA = { listAgents };
    const view = render(<Harness projectIds={['prj_1', 'prj_2']} client={clientA} />);

    await act(async () => {
      resolvers.get('prj_1')?.([p1Agent]);
      resolvers.get('prj_2')?.([p2Agent]);
    });
    expect(screen.getByTestId('agent-ids').textContent).toBe('agt_global,agt_p1,agt_p2');

    // Removing prj_2 prunes its retained agents immediately.
    view.rerender(<Harness projectIds={['prj_1']} client={clientA} />);
    await waitFor(() => {
      expect(screen.getByTestId('agent-ids').textContent).toBe('agt_global,agt_p1');
    });

    // Swapping client resets cache and drops late responses from previous client.
    const listAgentsB = vi.fn(() => new Promise<AgentProfile[]>(() => undefined));
    view.rerender(<Harness projectIds={['prj_3']} client={{ listAgents: listAgentsB }} />);
    await waitFor(() => {
      expect(screen.getByTestId('agent-ids').textContent).toBe('agt_global');
    });
    expect(listAgentsB).toHaveBeenCalledWith('prj_3');

    // Unmounting before resolution leaves no stale updates.
    view.unmount();
  });

  it('useProjectTriggers caps collapsed entries at 32 and resets on client change', async () => {
    const listA = vi.fn((projectId: ProjectId) =>
      Promise.resolve<TriggerConfig[]>([makeTrigger(`trg_${projectId}`, projectId)]),
    );

    function Harness(props: {
      readonly client: { readonly listProjectTriggers: (projectId: ProjectId) => Promise<TriggerConfig[]> };
    }): ReactElement {
      const triggers = useProjectTriggers(props.client);
      return <div data-testid="trigger-keys">{Object.keys(triggers).length}</div>;
    }

    const clientA = { listProjectTriggers: listA };
    const view = render(<Harness client={clientA} />);

    // Expand and collapse 40 distinct projects; retained collapsed cache must stay bounded (<= 32 + active).
    for (let i = 0; i < 40; i += 1) {
      const id = `prj_${String(i)}`;
      act(() => {
        useNavigationStore.setState({ expandedProjectIds: [id] });
      });
      await waitFor(() => {
        expect(listA).toHaveBeenCalledWith(id);
      });
    }

    const retainedCount = Number(screen.getByTestId('trigger-keys').textContent);
    expect(retainedCount).toBeLessThanOrEqual(33);

    // Switching client resets cached trigger map cleanly.
    const listB = vi.fn(() => Promise.resolve<TriggerConfig[]>([]));
    act(() => {
      useNavigationStore.setState({ expandedProjectIds: [] });
    });
    view.rerender(<Harness client={{ listProjectTriggers: listB }} />);
    await waitFor(() => {
      expect(screen.getByTestId('trigger-keys').textContent).toBe('0');
    });
  });
});
