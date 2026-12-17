import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { Mock } from 'vitest';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import type {
  AgentProfile, CatalogHarnessEntry, CatalogModelEntry, CatalogRefreshDiff, HarnessCapabilities, HarnessOverview, ModelCatalogOverridesFile,
} from '@prometheon/contracts';
import { useCatalogStore } from '@prometheon/domain';
import type { CatalogApiClient } from '@prometheon/domain';
import { ModelsCatalogSettings, RemovedModelWarnings } from './ModelsCatalogSettings';

const CAPS: HarnessCapabilities = { structured_stream: true, list_models: true };
const HARNESS: HarnessOverview = {
  descriptor: {
    harness_id: 'FakeCli', harness_class: 'FakeHarness', display_name: 'Fake CLI', binary_name: 'fake',
    capabilities: CAPS, commands: [], default_model: 'm-b',
    models: [{ id: 'm-a', label: 'Model A', efforts: ['low'] }, { id: 'm-b', label: 'Model B', efforts: [] }],
  },
  detection: { harness_id: 'FakeCli', installed: true, login: 'signed_in' },
};
const LISTING_HARNESS: HarnessOverview = {
  ...HARNESS,
  descriptor: { ...HARNESS.descriptor, commands: [{ command: '/models', label: 'Models', description: 'Lists models', cli_args_preview: 'fake models', args: ['models'], output_parser: 'models' }] },
};
/** A saved file as the daemon returns it, with the merged view the daemon computes. */
const catalog = (
  entry: Record<string, CatalogHarnessEntry> = {}, entries?: readonly CatalogModelEntry[], suggestions: readonly string[] = [],
): ModelCatalogOverridesFile => ({
  schema_version: 1, harnesses: entry,
  ...(entries === undefined ? {} : { merged: { FakeCli: { entries: [...entries], suggestions: [...suggestions] } } }),
});
const shipped = (id: string, label: string): CatalogModelEntry => ({ model: { id, label, efforts: [] }, provenance: 'shipped' });

interface FakeCatalogClient {
  current: ModelCatalogOverridesFile;
  readonly getCatalog: Mock<CatalogApiClient['getCatalog']>;
  readonly putCatalog: Mock<CatalogApiClient['putCatalog']>;
  readonly refreshCatalog: Mock<CatalogApiClient['refreshCatalog']>;
}

function fakeClient(initial: ModelCatalogOverridesFile, diffs: readonly CatalogRefreshDiff[] = []): FakeCatalogClient {
  const client: FakeCatalogClient = {
    current: initial,
    getCatalog: vi.fn(() => Promise.resolve(client.current)),
    putCatalog: vi.fn((file: ModelCatalogOverridesFile) => { client.current = file; return Promise.resolve(file); }),
    refreshCatalog: vi.fn(() => Promise.resolve(diffs)),
  };
  return client;
}

const agent = (model: string): AgentProfile => ({
  id: 'agt_1', project_id: null, name: 'Writer', role: 'Writes', avatar_cas_hash: null,
  runtime: { runtime_kind: 'cli_harness', provider: 'FakeCli', model, system_prompt: '', main_prompt: '{{brief}}', tools: { read: true, edit: false, shell: false, web: false, library_item_ids: [] } },
  output_contract: { kind: 'text', expected_files: [] },
  budgets: { timeout_secs: 300, max_turns: null, max_consults: null },
  ui_meta: { category: 'Dev', archived: false, icon_glyph: null, icon_color: 'blue', brain_write: false, stop_on_repeat: true, fallback_models: [], fallback_when_judging: false, quota_windows: [], avatar_file: null },
  created_at_utc_ms: 1, updated_at_utc_ms: 1,
});

describe('Settings > Models catalog (1440x900)', () => {
  beforeEach(() => {
    Object.defineProperty(window, 'innerWidth', { writable: true, value: 1440 });
    Object.defineProperty(window, 'innerHeight', { writable: true, value: 900 });
    useCatalogStore.setState({ saved: null, draft: null, dirty: false, status: 'idle', error: null, pendingDiffs: null });
  });
  afterEach(() => { cleanup(); });

  it('lists models with provenance, capabilities and login, and keeps unsaved edits across background refetches', async () => {
    const client = fakeClient(catalog(
      { FakeCli: { harness_id: 'FakeCli', cli_models: [{ id: 'm-c', label: 'Model C', efforts: [] }], user_overrides: [] } },
      [shipped('m-a', 'Model A'), shipped('m-b', 'Model B'), { model: { id: 'm-c', label: 'Model C', efforts: [] }, provenance: 'cli' }],
    ));
    render(<ModelsCatalogSettings harnesses={[HARNESS]} catalogClient={client} />);
    await waitFor(() => { expect(screen.getByTestId('catalog-provenance-m-c').textContent).toBe('cli'); });
    expect(screen.getByTestId('catalog-provenance-m-a').textContent).toBe('shipped');
    expect(screen.getByTestId('catalog-login-FakeCli').textContent).toBe('Signed in');
    expect(screen.getByText('structured stream · list models')).toBeTruthy();

    fireEvent.change(screen.getByTestId('catalog-label-m-a'), { target: { value: 'My A' } });
    expect(screen.getByTestId('catalog-provenance-m-a').textContent).toBe('user');
    client.current = catalog({ FakeCli: { harness_id: 'FakeCli', cli_models: [{ id: 'm-a', label: 'Server A', efforts: [] }], user_overrides: [] } });
    await act(async () => { window.dispatchEvent(new Event('focus')); await Promise.resolve(); });
    await waitFor(() => { expect(client.getCatalog).toHaveBeenCalledTimes(2); });
    expect(screen.getByTestId<HTMLInputElement>('catalog-label-m-a').value).toBe('My A');

    fireEvent.click(screen.getByTestId('catalog-save'));
    await waitFor(() => { expect(client.putCatalog).toHaveBeenCalledTimes(1); });
    expect(client.current.harnesses?.['FakeCli']?.user_overrides?.[0]?.label).toBe('My A');
  });

  it.each([
    ['discard', 'catalog-diff-discard', 0],
    ['accept', 'catalog-diff-accept', 1],
  ] as const)('previews refresh changes and saves only on accept (%s)', async (_name, button, puts) => {
    const diffs: CatalogRefreshDiff[] = [{
      harness_id: 'FakeCli',
      added: [{ model: { id: 'm-new', label: 'm-new', efforts: [] } }],
      changed: [{ before: { id: 'm-b', label: 'Model B', efforts: [] }, after: { id: 'm-b', label: 'Model B2', efforts: [] } }],
      removed: [{ model: { id: 'm-a', label: 'Model A', efforts: [] } }],
    }];
    const client = fakeClient(catalog(), diffs);
    render(<ModelsCatalogSettings harnesses={[LISTING_HARNESS]} catalogClient={client} />);
    await waitFor(() => { expect(client.getCatalog).toHaveBeenCalled(); });
    fireEvent.click(screen.getByTestId('catalog-refresh'));
    const preview = await screen.findByTestId('catalog-diff-preview');
    expect(preview.textContent).toContain('added m-new');
    expect(preview.textContent).toContain('changed m-b');
    expect(preview.textContent).toContain('removed m-a');
    expect(client.putCatalog).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId(button));
    await waitFor(() => { expect(screen.queryByTestId('catalog-diff-preview')).toBeNull(); });
    expect(client.putCatalog).toHaveBeenCalledTimes(puts);
    if (puts === 1) {
      const entry = client.current.harnesses?.['FakeCli'];
      expect(entry?.removed_model_ids).toEqual(['m-a']);
      expect(entry?.cli_models?.map((m) => m.id)).toEqual(['m-new', 'm-b']);
    }
  });

  it('warns about agents on removed models with suggestions and never changes the agent', async () => {
    const client = fakeClient(catalog(
      { FakeCli: { harness_id: 'FakeCli', cli_models: [], user_overrides: [], removed_model_ids: ['m-a'] } },
      [{ ...shipped('m-a', 'Model A'), removed: true }, shipped('m-b', 'Model B')], ['m-b'],
    ));
    const writer = agent('m-a');
    render(<RemovedModelWarnings agents={[writer]} catalogClient={client} />);
    const warning = await screen.findByTestId('removed-model-warning-agt_1');
    expect(warning.textContent).toContain('Writer uses m-a');
    expect(warning.textContent).toContain('Suggested: m-b.');
    expect(writer.runtime.runtime_kind === 'cli_harness' ? writer.runtime.model : '').toBe('m-a');
    expect(client.putCatalog).not.toHaveBeenCalled();
  });

  it('hides the CLI check when no installed CLI lists models, and fetches nothing without a client', async () => {
    const client = fakeClient(catalog());
    const { unmount } = render(<ModelsCatalogSettings harnesses={[HARNESS]} catalogClient={client} />);
    await waitFor(() => { expect(client.getCatalog).toHaveBeenCalled(); });
    expect(screen.queryByTestId('catalog-refresh')).toBeNull();
    unmount();
    useCatalogStore.setState({ saved: null, draft: null, dirty: false, status: 'idle', error: null, pendingDiffs: null });
    render(<ModelsCatalogSettings harnesses={[LISTING_HARNESS]} catalogClient={null} />);
    expect(screen.getByTestId('catalog-provenance-m-a').textContent).toBe('shipped');
    expect(screen.queryByTestId('catalog-refresh')).toBeNull();
    expect(useCatalogStore.getState().status).toBe('idle');
  });
});
