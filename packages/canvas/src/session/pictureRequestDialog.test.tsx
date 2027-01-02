import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { PictureRequest, PictureRequestDetail } from '@prometheon/contracts';
import { PICTURE_NOT_SUPPORTED_MESSAGE, PICTURE_TOO_LARGE_MESSAGE, Spec002ApiError, usePictureRequestStore } from '@prometheon/domain';
import type { PictureRequestApiClient } from '@prometheon/domain';
import { makeSession } from '@prometheon/domain/testing';
import { PictureRequestDialog } from './PictureRequestDialog';
import { SessionWorkspace } from './index';

const PENDING: PictureRequest = {
  id: 'pic_1', session_id: 'ses_fixture_1', turn_id: 'trn_1', run_id: 'run_1', node_id: 'node_1', invocation_id: 'inv_1',
  agent_id: 'agt_1', try_id: 'ast_1', name: 'Hero banner', prompt: '<b>Bold</b> hero\u202E on a hill', size: { width: 512, height: 256 },
  references: [{ hash: 'abc123', kind: 'Image', mime: 'image/png', size_bytes: 10, filename: 'ref.png', producer_node: 'node_1' }],
  watch_folder: 'art/inbox', target_stem: 'assets/hero', asked_at_utc_ms: 1, state: { state: 'pending' },
};
const FULFILLED: PictureRequest = {
  ...PENDING,
  state: { state: 'fulfilled', file: { ...PENDING.references[0]!, hash: 'def456', filename: 'hero.png' }, by: 'upload', original_name: 'hero.png', at_utc_ms: 2 },
};
const DETAIL: PictureRequestDetail = { request: PENDING, watched_files: [{ name: 'shot.png', mime: 'image/png', size_bytes: 4, modified_at_utc_ms: 3 }] };
const FILE = new File(['png'], 'mine.png', { type: 'image/png' });

function fakeClient(over: Partial<PictureRequestApiClient> = {}): PictureRequestApiClient {
  return {
    listPictureRequests: vi.fn<PictureRequestApiClient['listPictureRequests']>(() => Promise.resolve([PENDING])),
    getPictureRequest: vi.fn<PictureRequestApiClient['getPictureRequest']>(() => Promise.resolve(DETAIL)),
    watchedFileUrl: (_s, _r, name) => `http://daemon/watched/${name}`,
    uploadPicture: vi.fn<PictureRequestApiClient['uploadPicture']>(() => Promise.resolve(FULFILLED)),
    pickWatchedFile: vi.fn<PictureRequestApiClient['pickWatchedFile']>(() => Promise.resolve(FULFILLED)),
    ...over,
  };
}

function renderDialog(client: PictureRequestApiClient, onFulfilled = vi.fn()): void {
  render(<PictureRequestDialog request={PENDING} client={client} assetUrl={(hash) => `http://daemon/api/assets/${hash}`} onFulfilled={onFulfilled} onClose={() => undefined} />);
}

beforeEach(() => {
  URL.createObjectURL = vi.fn(() => 'blob:chosen');
  URL.revokeObjectURL = vi.fn();
  usePictureRequestStore.setState({ bySession: {} });
});
afterEach(cleanup);

describe('PictureRequestDialog', () => {
  it('shows the prompt as plain text, copies it, and shows the size, the references and the watched pictures', async () => {
    const writeText = vi.fn(() => Promise.resolve());
    Object.defineProperty(navigator, 'clipboard', { value: { writeText }, configurable: true });
    renderDialog(fakeClient());
    const prompt = screen.getByTestId('picture-request-prompt');
    expect(prompt.textContent).toBe('<b>Bold</b> hero on a hill');
    expect(prompt.querySelector('b')).toBeNull();
    expect(screen.getByTestId('picture-request-size').textContent).toBe('512 × 256 px');
    expect(screen.getByAltText('ref.png').getAttribute('src')).toBe('http://daemon/api/assets/abc123');
    expect((await screen.findByAltText('shot.png')).getAttribute('src')).toBe('http://daemon/watched/shot.png');
    fireEvent.click(screen.getByTestId('picture-request-copy'));
    expect(writeText).toHaveBeenCalledWith('<b>Bold</b> hero on a hill');
    expect(await screen.findByText('Copied')).toBeTruthy();
    expect(document.querySelector('iframe')).toBeNull();
  });

  it.each([
    ['chosen', (file: File): void => { fireEvent.change(screen.getByTestId('picture-request-file'), { target: { files: [file] } }); }],
    ['dropped', (file: File): void => { fireEvent.drop(screen.getByTestId('picture-request-drop'), { dataTransfer: { files: [file] } }); }],
  ])('shows a %s file and sends it with "Use this picture"', async (_how, give) => {
    const client = fakeClient();
    const onFulfilled = vi.fn();
    renderDialog(client, onFulfilled);
    expect(screen.getByTestId('picture-request-send').hasAttribute('disabled')).toBe(true);
    give(FILE);
    expect(screen.getByTestId('picture-request-preview').getAttribute('src')).toBe('blob:chosen');
    fireEvent.click(screen.getByTestId('picture-request-send'));
    await waitFor(() => { expect(onFulfilled).toHaveBeenCalledWith(FULFILLED); });
    expect(client.uploadPicture).toHaveBeenCalledWith('ses_fixture_1', 'pic_1', FILE, 'mine.png');
    expect(client.pickWatchedFile).not.toHaveBeenCalled();
  });

  it('sends the pick of a watched picture', async () => {
    const client = fakeClient();
    renderDialog(client);
    fireEvent.click(await screen.findByTestId('picture-request-watched-shot.png'));
    expect(screen.getByTestId('picture-request-preview').getAttribute('src')).toBe('http://daemon/watched/shot.png');
    fireEvent.click(screen.getByTestId('picture-request-send'));
    await waitFor(() => { expect(client.pickWatchedFile).toHaveBeenCalledWith('ses_fixture_1', 'pic_1', 'shot.png'); });
    expect(client.uploadPicture).not.toHaveBeenCalled();
  });

  it.each([
    [413, PICTURE_TOO_LARGE_MESSAGE],
    [422, PICTURE_NOT_SUPPORTED_MESSAGE],
  ])('shows the sentence of a %i and keeps the button off while sending', async (status, sentence) => {
    let refuse: (err: unknown) => void = () => undefined;
    const client = fakeClient({ uploadPicture: vi.fn(() => new Promise<PictureRequest>((_ok, no) => { refuse = no; })) });
    renderDialog(client);
    fireEvent.change(screen.getByTestId('picture-request-file'), { target: { files: [FILE] } });
    fireEvent.click(screen.getByTestId('picture-request-send'));
    expect(screen.getByTestId('picture-request-send').hasAttribute('disabled')).toBe(true);
    await act(async () => { refuse(new Spec002ApiError(status, sentence)); await Promise.resolve(); });
    expect(screen.getByTestId('picture-request-error').textContent).toBe(sentence);
    expect(screen.getByTestId('picture-request-send').hasAttribute('disabled')).toBe(false);
  });

  it('reads the watched folder again when the window gets the focus', async () => {
    const client = fakeClient();
    renderDialog(client);
    await waitFor(() => { expect(client.getPictureRequest).toHaveBeenCalledTimes(1); });
    fireEvent.focus(window);
    expect(client.getPictureRequest).toHaveBeenCalledTimes(2);
  });
});

describe('the session line', () => {
  const renderSession = (client: PictureRequestApiClient): void => {
    render(<SessionWorkspace session={makeSession({ status: 'NeedsYou' })} activeTab="summary" agents={[]} onChangeTab={() => undefined} onBackToHome={() => undefined} pictureClient={client} />);
  };

  it('shows "Waiting for your picture" while a request is pending, opens the dialog, and both close once it is fulfilled', async () => {
    const client = fakeClient();
    renderSession(client);
    expect((await screen.findByTestId('session-picture-waiting')).textContent).toContain('Waiting for your picture');
    expect(screen.queryByTestId('picture-request-dialog')).toBeNull();
    fireEvent.click(screen.getByTestId('session-picture-open'));
    expect(screen.getByTestId('picture-request-dialog')).toBeTruthy();
    fireEvent.change(screen.getByTestId('picture-request-file'), { target: { files: [FILE] } });
    fireEvent.click(screen.getByTestId('picture-request-send'));
    await waitFor(() => { expect(screen.queryByTestId('picture-request-dialog')).toBeNull(); });
    expect(screen.queryByTestId('session-picture-waiting')).toBeNull();
  });

  it('shows no line when nothing is pending', async () => {
    const client = fakeClient({ listPictureRequests: vi.fn(() => Promise.resolve([FULFILLED])) });
    renderSession(client);
    await waitFor(() => { expect(client.listPictureRequests).toHaveBeenCalledWith('ses_fixture_1'); });
    await act(async () => { await Promise.resolve(); });
    expect(screen.queryByTestId('session-picture-waiting')).toBeNull();
  });
});
