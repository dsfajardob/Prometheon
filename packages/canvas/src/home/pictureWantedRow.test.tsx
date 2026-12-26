import { cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { PictureRequest } from '@prometheon/contracts';
import { useAttentionStore, usePictureRequestStore, useSessionStore } from '@prometheon/domain';
import type { AttentionRow, PictureRequestApiClient } from '@prometheon/domain';
import { HomeOverviewPage } from './HomeOverviewPage';

const request = (id: string, name: string): PictureRequest => ({
  id, session_id: 'ses_a', turn_id: 'trn_1', run_id: 'run_1', node_id: 'node_1', invocation_id: 'inv_1', agent_id: 'agt_1',
  try_id: 'ast_1', name, prompt: `Draw ${name}`, references: [], target_stem: 'assets/x', asked_at_utc_ms: 1, state: { state: 'pending' },
});
const HERO = request('pic_hero', 'Hero banner');
const OTHER = request('pic_other', 'Side icon');
const fulfilled = (r: PictureRequest): PictureRequest => ({
  ...r,
  state: { state: 'fulfilled', file: { hash: 'h1', kind: 'Image', mime: 'image/png', size_bytes: 3, filename: 'mine.png', producer_node: 'node_1' }, by: 'upload', original_name: 'mine.png', at_utc_ms: 2 },
});
const ROW: AttentionRow = {
  id: 'att_pic_pic_hero', kind: 'PictureWanted', session_id: 'ses_a', session_title: 'Calculator', project_id: 'prj_1', project_name: 'calc',
  turn_id: 'trn_1', sentence: 'Make this picture: Hero banner', action_label: 'Hand in', reason: 'Painter', waiting_since_utc_ms: Date.now(),
};

function fakeClient(listed: readonly PictureRequest[]): PictureRequestApiClient {
  return {
    listPictureRequests: vi.fn<PictureRequestApiClient['listPictureRequests']>(() => Promise.resolve([...listed])),
    getPictureRequest: vi.fn<PictureRequestApiClient['getPictureRequest']>((_s, id) => Promise.resolve({ request: id === HERO.id ? HERO : OTHER, watched_files: [] })),
    watchedFileUrl: (_s, _r, name) => `http://daemon/watched/${name}`,
    uploadPicture: vi.fn<PictureRequestApiClient['uploadPicture']>(() => Promise.resolve(fulfilled(HERO))),
    pickWatchedFile: vi.fn<PictureRequestApiClient['pickWatchedFile']>(() => Promise.resolve(fulfilled(HERO))),
  };
}

function renderHome(client: PictureRequestApiClient): void {
  render(<HomeOverviewPage sessions={[]} agents={[]} projects={[]} pictureClient={client} onOpenSession={vi.fn()} onOpenProject={vi.fn()} onCreateProject={vi.fn().mockResolvedValue(null)} onDeleteProject={vi.fn()} />);
}

beforeEach(() => {
  URL.createObjectURL = vi.fn(() => 'blob:chosen');
  URL.revokeObjectURL = vi.fn();
  useSessionStore.getState().reset();
  useAttentionStore.getState().reset();
  usePictureRequestStore.setState({ bySession: {} });
  useAttentionStore.setState({ items: [ROW], notices: [], activity: [], loaded: true });
});
afterEach(cleanup);

describe('A wanted picture under Needs you', () => {
  it('shows its sentence and "Hand in", which opens the dialog of that request', async () => {
    const client = fakeClient([OTHER, HERO]);
    renderHome(client);
    const row = screen.getByTestId('attention-item-att_pic_pic_hero');
    expect(row.textContent).toContain('Make this picture: Hero banner');
    expect(within(row).getAllByRole('button').map((b) => b.textContent)).toEqual(['Hand in']);
    fireEvent.click(within(row).getByText('Hand in'));
    const dialog = await screen.findByTestId('picture-request-dialog');
    expect(dialog.textContent).toContain('Hero banner');
    expect(screen.getByTestId('picture-request-prompt').textContent).toBe('Draw Hero banner');
    expect(client.listPictureRequests).toHaveBeenCalledWith('ses_a');
  });

  it.each([
    ['handed in from the dialog', [HERO], true],
    ['already handed in elsewhere', [fulfilled(HERO)], false],
  ] as const)('the row is gone, with no reload, once the picture is %s', async (_how, listed, opens) => {
    const client = fakeClient(listed);
    renderHome(client);
    fireEvent.click(within(screen.getByTestId('attention-item-att_pic_pic_hero')).getByText('Hand in'));
    if (opens) {
      fireEvent.change(await screen.findByTestId('picture-request-file'), { target: { files: [new File(['png'], 'mine.png', { type: 'image/png' })] } });
      fireEvent.click(screen.getByTestId('picture-request-send'));
      await waitFor(() => { expect(screen.queryByTestId('picture-request-dialog')).toBeNull(); });
      expect(client.uploadPicture).toHaveBeenCalledWith('ses_a', 'pic_hero', expect.any(File), 'mine.png');
      expect(usePictureRequestStore.getState().bySession['ses_a']?.requests[0]?.state.state).toBe('fulfilled');
    }
    await waitFor(() => { expect(screen.queryByTestId('attention-item-att_pic_pic_hero')).toBeNull(); });
    expect(screen.getByTestId('home-needs-you-empty')).toBeTruthy();
    expect(screen.queryByTestId('picture-request-dialog')).toBeNull();
  });
});
