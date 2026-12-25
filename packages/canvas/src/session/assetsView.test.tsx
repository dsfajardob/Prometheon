import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { Mock } from 'vitest';
import type { AssetCatalogRecord, AssetDetailResponse, AssetKind, Session } from '@prometheon/contracts';
import { useSessionStore } from '@prometheon/domain';
import type { AssetCatalogApiClient, DurableEventFrame, EventStreamClient, EventStreamListener } from '@prometheon/domain';
import { makeSession } from '@prometheon/domain/testing';
import { AssetsView } from './AssetsView';

const SESSION = 'ses_assets';

function record(id: string, kind: AssetKind, mime: string, over: Partial<AssetCatalogRecord> = {}): AssetCatalogRecord {
  const relative_path = over.relative_path ?? `assets/${id}`;
  return {
    id, session_id: SESSION, run_id: 'run_1', node_id: 'artist', iteration: 1, relative_path,
    file: { hash: `h_${id}`, kind, mime, size_bytes: 12_288, filename: relative_path.split('/').pop() ?? id, producer_node: 'artist' },
    made_by: { by: 'not_reported' }, version: 1, collected_at_utc_ms: 1_765_000_000_000, ...over,
  };
}

const LOGO_V3 = record('asc_logo3', 'Image', 'image/png', { relative_path: 'assets/logo.png', version: 3, measures: { width_px: 1024, height_px: 512 }, description: 'The logo, blue', made_by: { by: 'try', try_id: 'try_1' } });
const LOGO_V2 = record('asc_logo2', 'Image', 'image/png', { relative_path: 'assets/logo.png', version: 2 });
const LOGO_V1 = record('asc_logo1', 'Image', 'image/png', { relative_path: 'assets/logo.png', version: 1 });
const THEME = record('asc_theme', 'Audio', 'audio/ogg', { relative_path: 'assets/theme.ogg', measures: { duration_ms: 12_000 }, description: '<b>loud</b> theme' });

const DETAILS: Readonly<Record<string, AssetDetailResponse>> = {
  asc_logo3: {
    asset: LOGO_V3, versions: [LOGO_V1, LOGO_V2], in_project: 'changed',
    made: { id: 'try_1', run_id: 'run_1', node_id: 'artist', invocation_id: 'inv_1', agent_id: 'agt_art', name: 'logo', try_number: 1, source: { from: 'picture', prompt: 'a blue logo' }, started_at_utc_ms: 1 },
  },
  asc_theme: { asset: THEME, versions: [], in_project: 'not_there' },
};

type Lister = AssetCatalogApiClient['listSessionAssets'];

function fakeClient(pages: readonly (readonly AssetCatalogRecord[])[]): AssetCatalogApiClient & { readonly listSessionAssets: Mock<Lister> } {
  let call = 0;
  const listSessionAssets = vi.fn<Lister>(() => {
    const assets = pages[Math.min(call, pages.length - 1)] ?? [];
    call += 1;
    return Promise.resolve({ assets: [...assets] });
  });
  return {
    listSessionAssets,
    getSessionAsset: (_sessionId, assetId) => {
      const detail = DETAILS[assetId];
      return detail === undefined ? Promise.reject(new Error('gone')) : Promise.resolve(detail);
    },
    assetContentUrl: (sessionId, assetId) => `http://daemon/api/sessions/${sessionId}/assets/${assetId}/content`,
  };
}

const listeners: EventStreamListener[] = [];
const stream: EventStreamClient = {
  openSessionStream: (sessionId, listener) => {
    listeners.push(listener);
    return { sessionId, follow: vi.fn(), unfollow: vi.fn(), getLastSeq: () => 0, close: vi.fn() };
  },
  follow: vi.fn(), unfollow: vi.fn(), subscribeGlobal: () => () => {}, subscribeInvocation: () => () => {},
  getSessionLastSeq: () => 0, getGlobalLastSeq: () => 0, closeAll: vi.fn(),
};

function frame(sessionId: string, eventType: string): DurableEventFrame {
  return {
    seq: 1, ts_utc_ms: 1, session_id: sessionId, run_id: null, turn_id: null, card_id: null, node_id: 'artist', invocation_id: null,
    top_session_id: null, session_path: null, stream: 'session', eventType, event: { type: eventType, node_id: 'artist', kept: 1 },
  };
}

function view(client: AssetCatalogApiClient, session: Session = makeSession({ id: SESSION })): ReturnType<typeof render> {
  return render(
    <AssetsView session={session} agents={[]} flows={[]} selectedTurnId={null} onSelectTurn={() => {}} onOpenView={() => {}} visibleViewIds={[]} onAddTurn={() => {}} catalogClient={client} />,
  );
}

beforeEach(() => {
  window.innerWidth = 1440;
  window.innerHeight = 900;
  listeners.length = 0;
  useSessionStore.getState().reset();
  useSessionStore.getState().setEventStreamClient(stream);
});
afterEach(cleanup);

describe('the Assets view lists what was collected (ASSETPATH-05E, 1440x900)', () => {
  it('shows the newest version of each path with its kind, size, measures, line and version in tabular-nums', async () => {
    view(fakeClient([[LOGO_V3, THEME, LOGO_V2, LOGO_V1]]));
    const cases = [
      { id: 'asc_logo3', path: 'assets/logo.png', facts: 'Image · 12.0 KB · 1024 × 512 · Version 3', line: 'The logo, blue' },
      { id: 'asc_theme', path: 'assets/theme.ogg', facts: 'Sound · 12.0 KB · 0:12', line: '<b>loud</b> theme' },
    ];
    for (const c of cases) {
      const row = await screen.findByTestId(`collected-asset-${c.id}`);
      expect(within(row).getByText(c.path)).toBeDefined();
      expect(within(row).getByText(c.line)).toBeDefined();
      const facts = screen.getByTestId(`collected-asset-facts-${c.id}`);
      expect(facts.textContent).toBe(c.facts);
      expect(facts.className).toContain('tabular-nums');
    }
    expect(screen.queryByTestId('collected-asset-asc_logo2')).toBeNull();
    // A line is text, never markup, and nothing is framed.
    expect(document.querySelector('b')).toBeNull();
    expect(document.querySelector('iframe')).toBeNull();
  });

  it('falls back to Session.assets for a session the list route has nothing for', async () => {
    const client = fakeClient([[]]);
    const session = makeSession({
      id: SESSION,
      assets: [{ id: 'ast_1', filename: 'old.png', kind: 'Image', mime: 'image/png', size_bytes: 10, producer_agent: 'Artist', created_at_utc_ms: 1 }],
    });
    view(client, session);
    await waitFor(() => { expect(client.listSessionAssets).toHaveBeenCalledWith(SESSION); });
    expect(await screen.findByTestId('asset-card-ast_1')).toBeDefined();
    expect(screen.queryByTestId('collected-assets')).toBeNull();
  });

  it.each([
    { id: 'asc_logo3', made: "Its CLI's picture maker · a blue logo", folder: 'Changed in the folder since', picture: true, versions: ['asc_logo2', 'asc_logo1'] },
    { id: 'asc_theme', made: 'Not reported', folder: 'Not in the folder now', picture: false, versions: [] },
  ])('the detail of $id shows how it was made, the folder, the picture or Download, and earlier versions', async (c) => {
    view(fakeClient([[LOGO_V3, THEME]]));
    fireEvent.click(await screen.findByTestId(`collected-asset-${c.id}`));
    const panel = await screen.findByTestId('asset-detail-panel');
    expect((await within(panel).findByTestId('asset-detail-made')).textContent).toBe(c.made);
    expect(within(panel).getByTestId('asset-detail-folder').textContent).toBe(c.folder);
    const content = `http://daemon/api/sessions/${SESSION}/assets/${c.id}/content`;
    const picture = within(panel).queryByTestId('asset-detail-picture');
    const download = within(panel).queryByTestId('asset-detail-download');
    if (c.picture) {
      expect(picture?.tagName).toBe('IMG');
      expect(picture?.getAttribute('src')).toBe(content);
      expect(download).toBeNull();
    } else {
      expect(picture).toBeNull();
      expect(download?.getAttribute('href')).toBe(content);
      expect(download?.textContent).toBe('Download');
    }
    const shown = within(panel).queryAllByTestId(/^asset-version-asc/).map((el) => el.getAttribute('data-testid'));
    expect(shown).toEqual(c.versions.map((id) => `asset-version-${id}`));
    if (c.versions.length > 0) expect(within(panel).getByTestId('asset-version-asc_logo2').textContent).toContain('Version 2');
    expect(document.querySelector('iframe')).toBeNull();
  });

  it('reads the list again when the session says assets were collected', async () => {
    const client = fakeClient([[THEME], [LOGO_V3, THEME]]);
    view(client);
    await screen.findByTestId('collected-asset-asc_theme');
    act(() => { for (const l of listeners) l.onEvent?.(frame('ses_other', 'assets_collected')); });
    act(() => { for (const l of listeners) l.onEvent?.(frame(SESSION, 'turn_started')); });
    expect(client.listSessionAssets).toHaveBeenCalledTimes(1);
    act(() => { for (const l of listeners) l.onEvent?.(frame(SESSION, 'assets_collected')); });
    expect(await screen.findByTestId('collected-asset-asc_logo3')).toBeDefined();
    expect(client.listSessionAssets).toHaveBeenCalledTimes(2);
  });
});
