import type { ReactElement } from 'react';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { THEME_PROTECTED_FILES } from '@prometheon/contracts';
import type {
  CompiledThemePack, DeleteImpactPreview, DisclaimerView, LimitHoldSummary, OpenGate, PluginCopyFailure, PluginListEntry, PluginPreview,
  PluginTrustReview as TrustReview, PluginUpdatePreview, PrometheonPluginManifest, RecoveryBannerSummary, ThemePackPreview, UserQuestion,
} from '@prometheon/contracts';
import {
  createFakeQuestionApiClient, useConnectionStore, useDisclaimerStore, usePluginsStore, useQuestionStore, useRunTelemetryStore, useSessionStore,
  useThemePackStore,
} from '@prometheon/domain';
import type { NotificationPort, PluginsApiClient, RecoveryClient, RetentionApiClient, ThemesApiClient } from '@prometheon/domain';
import { ARMED_CONFIRM_DELAY_MS } from '@prometheon/ui';
import { ConnectionStatusStrip } from './ConnectionStatusStrip';
import { NotificationPrompt } from './NotificationPrompt';
import { RecoveryBannerStrip } from './RecoveryBannerStrip';
import { LimitHoldStrip } from './components/LimitHoldStrip';
import { AnswerContext, AnswerGatePanel } from './session/AnswerGatePanel';
import { TurnGateBanner } from './session/TurnGateBanner';
import { NavStopAlert, NavStopButton } from './shell/nav/NavFooterActions';
import type { StopEverything } from './shell/nav/useStopEverything';
import { DeleteImpactDialog } from './settings/DeleteImpactDialog';
import { PackNotice, RawCssNoticeBlock } from './settings/PackNotice';
import { PluginInstallBody } from './settings/PluginInstallDialog';
import { PluginTrustReview } from './settings/PluginTrustReview';
import { PluginUpdateBody } from './settings/PluginUpdateDialog';
import { PluginsSectionView } from './settings/PluginsSection';
import { RecordsChoice, RecordsGoneList } from './settings/ProjectRecordsChoice';
import { RawCssTrialDialog } from './settings/RawCssTrialDialog';
import { RawCssUseDialog } from './settings/RawCssUseDialog';
import { RawCssWarningDialog } from './settings/RawCssWarningDialog';
import { SafeThemeBanner } from './settings/SafeThemeBanner';
import { ThemeInstallBody, ThemeInstallDialog } from './settings/ThemeInstallDialog';
import { ThemeKeepBar, useThemeKeepStore } from './settings/ThemeKeepBar';
import { useSafeThemeStore } from './settings/themeRuntimeHost';
import { ExecutionDisclaimerDialog, ExecutionDisclaimerPanel } from './trust/ExecutionDisclaimerPanel';

/**
 * C10 and D-099: every trust and decision surface of this package that the theme contract lists
 * renders `<Protected>` at the contract's level, in every way it can show. The list is read from
 * the contract, so a file added to it later fails here until it is wrapped and given a case.
 */

const OWN = 'packages/canvas/src/';
/** Wrapped and tested in `@prometheon/ui` itself. */
const UI = 'packages/ui/src/';
/** Wrapped and tested in `@prometheon/inspectors` itself. */
const INSPECTORS = 'packages/inspectors/src/';
const OWN_FILES = Object.entries(THEME_PROTECTED_FILES).filter(([file]) => file.startsWith(OWN));
/** This package's sources by path, as the contract names them. */
const SOURCES = new Map(Object.entries(import.meta.glob<string>(['./**/*.tsx', '!./**/*.test.tsx'], { query: '?raw', import: 'default', eager: true }))
  .map(([path, text]) => [`${OWN}${path.slice(2)}`, text]));

/** Puts a store back as it was at the start. */
function keep<S>(store: { readonly getState: () => S; readonly setState: (state: S, replace: true) => void }): () => void {
  const first = store.getState();
  return () => { store.setState(first, true); };
}
const RESETS = [
  keep(useConnectionStore), keep(useDisclaimerStore), keep(usePluginsStore), keep(useQuestionStore),
  keep(useRunTelemetryStore), keep(useSafeThemeStore), keep(useSessionStore),
  keep(useThemeKeepStore), keep(useThemePackStore),
];
afterEach(() => {
  cleanup();
  vi.useRealTimers();
  RESETS.forEach((reset) => { reset(); });
});

const flush = (): Promise<void> => act(async () => { for (let i = 0; i < 8; i += 1) await Promise.resolve(); });
const wait = (ms: number): void => { act(() => { vi.advanceTimersByTime(ms); }); };
function rootOf(container: HTMLElement): HTMLElement {
  const root = container.firstElementChild;
  if (!(root instanceof HTMLElement)) throw new Error('the surface rendered nothing');
  return root;
}

// Plugins: a review that asks for something, an install preview and an update with a version to take.
const EMPTY_REVIEW: TrustReview = { runs: [], reads_env: [], writes: [], network_hosts: [], uses_grants: [], spends_quota: false, script_files: [] };
const REVIEW: TrustReview = { ...EMPTY_REVIEW, runs: ['node server.js'], network_hosts: ['embed.test'] };
const manifest = (id: string): PrometheonPluginManifest => ({ schema_version: 2, plugin_id: id, name: `Plugin ${id}`, version: '1.0.0', description: 't', capabilities: [], env_names: [], settings_schema: [] });
const PREVIEW: PluginPreview = {
  manifest: manifest('n'),
  compatibility: { status: 'compatible' },
  trust_review: REVIEW,
  review_hash: 'rh',
  pin: { kind: 'content_hash', hash: 'c1' },
  notice: {
    plugin_id: 'n',
    name: 'Plugin n',
    version: '1.0.0',
    author: 'Pat',
    runs_programs: ['node server.js'],
    requested_grants: [],
    spends_quota: false,
    reads_records: false,
    reviewed_by_prometheon: false,
    notice_hash: 'nh1',
  },
};
const ENTRY: PluginListEntry = {
  manifest: manifest('a'), state: 'on', compatibility: { status: 'compatible' }, trust_review: EMPTY_REVIEW, review_hash: 'h', env: [],
  record: { plugin_id: 'a', source_id: 's', version: '1.0.0', pin: { kind: 'commit', commit: 'a' }, approval: { status: 'pending' }, app_enabled: true },
};
const UPDATE: PluginUpdatePreview = {
  from_version: '1.0.0', to_version: '2.0.0', from_pin: { kind: 'commit', commit: 'a' }, to_pin: { kind: 'commit', commit: 'b' }, review_hash: 'rh2',
  compatibility: { status: 'compatible' }, diff: { added: { ...EMPTY_REVIEW, network_hosts: ['embed.test'] }, removed: EMPTY_REVIEW, widens: true },
};
const INCOMPATIBLE = { status: 'incompatible', reason: { reason: 'host_api_out_of_range', min: 3, max: 4, host: 2 } } as const;

function fakePlugins(overrides: Partial<PluginsApiClient> = {}): PluginsApiClient {
  return {
    list: vi.fn(() => Promise.resolve({ installed: [ENTRY], available: [] })), preview: vi.fn(() => Promise.resolve(PREVIEW)), install: vi.fn(() => Promise.resolve()),
    uninstall: vi.fn(() => Promise.resolve()), previewUpdate: vi.fn(() => Promise.resolve(UPDATE)), applyUpdate: vi.fn(() => Promise.resolve(ENTRY)),
    rollback: vi.fn(() => Promise.resolve(ENTRY)), dataUsage: vi.fn(() => Promise.resolve([])), setEnablement: vi.fn(() => Promise.resolve({})),
    setSettings: vi.fn(() => Promise.resolve()), getGrants: vi.fn(() => Promise.resolve({ requested: [], app: [], effective: [] })),
    setGrants: vi.fn(() => Promise.resolve({ requested: [], app: [], effective: [] })), scopes: vi.fn(), traces: vi.fn(), setAgentPlugin: vi.fn(),
    ...overrides,
  };
}
type Change = () => Promise<readonly PluginCopyFailure[]>;
/** The section's `act`: runs the change and reports success. */
const runChange = async (change: Change): Promise<boolean> => { await change(); return true; };

function showInstall(client: PluginsApiClient = fakePlugins()): HTMLElement {
  const { container } = render(<PluginInstallBody client={client} busy={false} act={vi.fn((_name: string, change: Change) => runChange(change))} onDone={vi.fn()} onCancel={vi.fn()} onError={vi.fn()} />);
  return rootOf(container);
}
async function lookAt(client: PluginsApiClient, shown: string): Promise<HTMLElement> {
  const root = showInstall(client);
  fireEvent.change(screen.getByTestId('plugin-install-location'), { target: { value: 'https://example.test/n.git' } });
  fireEvent.click(screen.getByTestId('plugin-install-preview-button'));
  await screen.findByTestId(shown);
  return root;
}
function showUpdate(preview: PluginUpdatePreview, client: PluginsApiClient = fakePlugins()): HTMLElement {
  const { container } = render(<PluginUpdateBody entry={ENTRY} preview={preview} client={client} busy={false} act={vi.fn(runChange)} onDone={vi.fn()} onCancel={vi.fn()} />);
  return rootOf(container);
}
async function showSection(client: PluginsApiClient = fakePlugins()): Promise<void> {
  render(<PluginsSectionView client={client} onDirtyChange={vi.fn()} focusedEntryId={null} />);
  await waitFor(() => { expect(usePluginsStore.getState().loaded).toBe(true); });
}
const openMenu = (item: string): void => { fireEvent.click(screen.getByTestId('plugin-menu-a')); fireEvent.click(screen.getByTestId(`plugin-${item}-a`)); };

function disclaimer(status: DisclaimerView['status']): DisclaimerView {
  return {
    disclaimer: {
      schema_version: 1, text_version: 1, title: 'Before agents run on this computer', summary: 'They act as you.',
      sections: [{ topic: 'shell_commands', heading: 'They can run commands', body: 'Agents can run shell commands.' }], accept_label: 'I understand',
    },
    status,
  };
}
function showDisclaimerDialog(state: { readonly view: DisclaimerView | null; readonly loadError: string | null }): HTMLElement {
  useDisclaimerStore.setState({ ...state, promptOpen: true });
  render(<ExecutionDisclaimerDialog />);
  return screen.getByTestId('execution-disclaimer-dialog');
}

const IMPACT: DeleteImpactPreview = {
  removed: { sessions: 2, runs: 5, cards: 0, flows: 0, agents: 0, assets: 0 }, kept_folders: ['/w/app'], kept_delivered_commits: 0,
  undelivered_branches: [], restorable_until_utc_ms: 1,
};
function fakeRetention(): RetentionApiClient {
  return {
    previewDelete: vi.fn(() => Promise.resolve(IMPACT)), setArchived: vi.fn(() => Promise.resolve()), listRecentlyDeleted: vi.fn(() => Promise.resolve([])),
    restore: vi.fn(() => Promise.resolve()), purge: vi.fn(() => Promise.resolve()), cleanUpBlobs: vi.fn(() => Promise.resolve({ blobs_removed: 0, bytes_removed: 0 })),
  };
}
const DELETED = { kind: 'project', id: 'prj_a', name: 'App', deleted_at_utc_ms: 1, restorable_until_utc_ms: 2, folder: '/w/app' } as const;

const QUESTION: UserQuestion = {
  id: 'qst_1', session_id: 'ses_1', turn_id: 'trn_1', node_id: 'n', invocation_id: 'inv_1', round_number: 1, dedup_key: 'k',
  prompt_text: 'Which layout?', rationale: 'The page needs one.', choices: ['Grid', 'List'], default_answer: 'Grid', asked_at_utc_ms: 1,
};
const GATE: OpenGate = { gate_id: 'gate_1', session_id: 'ses_g', kind: 'approve_output', version: 1, prompt: 'Ship it?', turn_id: 'trn_build', card_id: null, opened_at_utc_ms: 1 };
const WAITING: RecoveryBannerSummary = {
  sessions: [{ session_id: 's-1', title: 'Fix login', pause_reason: { reason: 'restart' }, stopped_at_utc_ms: 1, workspace: 'Alpha' }], triggers_suspended: true,
};
const RECOVERY: RecoveryClient = { getRecoveryBanner: vi.fn(() => Promise.resolve(WAITING)) };
const HOLD: LimitHoldSummary = {
  harness_id: 'Held', workspace_root: '/w', why: 'quota', next_try_at_utc_ms: Date.now() + 65_000, retry_in_ms: 65_000, tries: 1,
  affected_agents: ['a1'], moved_agents: [], waiting: [{ invocation_id: 'inv-1', agent_id: 'a1' }],
};
const PORT: NotificationPort = { permission: () => 'default', requestPermission: vi.fn(() => Promise.resolve('default' as const)), show: vi.fn(), hasFocus: () => true, focusWindow: vi.fn(), playSound: vi.fn() };
const STOP: StopEverything = { stopping: false, error: null, hint: 'Ctrl+Shift+X', stop: vi.fn() };

const THEME_COMPILED: CompiledThemePack = {
  id: 'phosphor', version: '1.0.0', modes: ['dark'], compiled_hash: 'h-theme',
  stylesheet: '[data-theme-preview="phosphor"] {}', runtime: {},
};
const THEME_PREVIEW: ThemePackPreview = {
  manifest: {
    schema_version: 1, id: 'phosphor', name: 'Phosphor', version: '1.0.0', author: 'Alex',
    core: { min: '0.1.0' }, contract: 1, modes: ['dark'], theme: 'theme.json', touches: ['tokens'],
  },
  compatibility: { status: 'compatible' },
  report: { applied: [{ layer: 'tokens', applied: 4 }], unknown: 0, unknown_names: [], aliased: 0, aliases: [], contrast: [], assets: [] },
  notice: {
    id: 'phosphor', name: 'Phosphor', version: '1.0.0', author: 'Alex', reviewed_by_prometheon: false,
    touches: ['tokens'], modes: ['dark'], ignored: 0, notice_hash: 'nh-1',
  },
  compiled: THEME_COMPILED,
};
function fakeThemes(overrides: Partial<ThemesApiClient> = {}): ThemesApiClient {
  return {
    list: vi.fn<ThemesApiClient['list']>(() => Promise.resolve({
      core_version: '0.2.0', contract_version: 1, builtin: { id: 'base', name: 'Base', modes: ['light', 'dark'] }, installed: [],
    })),
    preview: vi.fn<ThemesApiClient['preview']>(() => Promise.resolve(THEME_PREVIEW)),
    install: vi.fn<ThemesApiClient['install']>(() => Promise.resolve({
      manifest: THEME_PREVIEW.manifest, compatibility: THEME_PREVIEW.compatibility, report: THEME_PREVIEW.report,
      record: { installed_at_utc_ms: 1, confirmed_notice_hash: 'nh-1', content_hash: 'ch-1', origin: 'user' }, compiled_hash: 'h-theme',
    })),
    get: vi.fn<ThemesApiClient['get']>(), compiled: vi.fn<ThemesApiClient['compiled']>(() => Promise.resolve(THEME_COMPILED)),
    setRawCss: vi.fn<ThemesApiClient['setRawCss']>(), remove: vi.fn<ThemesApiClient['remove']>(() => Promise.resolve()),
    address: (path) => path,
    ...overrides,
  };
}

interface Showing {
  /** One way the surface can show: a return path or a state of it. */
  readonly name: string;
  /** Renders it and gives back the surface's root element (or the dialog panel a wrapper holds). */
  readonly show: () => HTMLElement | Promise<HTMLElement>;
  /** `false`: the mark is on a `<Protected as>` element around it (a dialog), not on the element itself. */
  readonly marksItself?: false;
}

/** Every way each protected file of this package shows. */
const SHOWINGS: Readonly<Record<string, readonly Showing[]>> = {
  'packages/canvas/src/settings/PluginTrustReview.tsx': [
    { name: 'what a plugin asks for', show: () => rootOf(render(<PluginTrustReview review={REVIEW} />).container) },
  ],
  'packages/canvas/src/settings/PluginInstallDialog.tsx': [
    { name: 'asking where the plugin is', show: () => showInstall() },
    { name: 'with its review and Install', show: () => lookAt(fakePlugins(), 'plugin-install-confirm') },
    { name: 'refusing an incompatible plugin', show: () => lookAt(fakePlugins({ preview: vi.fn(() => Promise.resolve({ ...PREVIEW, compatibility: INCOMPATIBLE })) }), 'plugin-install-incompatible') },
  ],
  'packages/canvas/src/settings/PluginUpdateDialog.tsx': [
    { name: 'already up to date', show: () => showUpdate({ ...UPDATE, to_version: '1.0.0', to_pin: UPDATE.from_pin }) },
    { name: 'refusing an incompatible version', show: () => showUpdate({ ...UPDATE, compatibility: INCOMPATIBLE }) },
    { name: 'with what widens', show: () => showUpdate(UPDATE) },
    { name: 'asking for nothing new', show: () => showUpdate({ ...UPDATE, diff: { ...UPDATE.diff, widens: false } }) },
  ],
  'packages/canvas/src/settings/PluginsSection.tsx': [
    { name: 'the install dialog', marksItself: false, show: async () => { await showSection(); fireEvent.click(screen.getByTestId('plugins-install')); return screen.getByTestId('plugins-dialog'); } },
    { name: 'the update dialog', marksItself: false, show: async () => { await showSection(); openMenu('update'); await screen.findByTestId('plugin-update-versions'); return screen.getByTestId('plugins-dialog'); } },
  ],
  'packages/canvas/src/trust/ExecutionDisclaimerPanel.tsx': [
    { name: 'the panel, to accept', show: () => { useDisclaimerStore.setState({ view: disclaimer({ status: 'not_accepted' }) }); render(<ExecutionDisclaimerPanel />); return screen.getByTestId('execution-disclaimer-panel'); } },
    { name: 'the panel, accepted, to read again', show: () => { useDisclaimerStore.setState({ view: disclaimer({ status: 'accepted' }) }); render(<ExecutionDisclaimerPanel showAccepted />); return screen.getByTestId('execution-disclaimer-panel'); } },
    { name: 'the dialog, reading', marksItself: false, show: () => showDisclaimerDialog({ view: null, loadError: null }) },
    { name: 'the dialog, unread', marksItself: false, show: () => showDisclaimerDialog({ view: null, loadError: 'refused' }) },
    { name: 'the dialog, to accept', marksItself: false, show: () => showDisclaimerDialog({ view: disclaimer({ status: 'outdated_version', accepted_version: 1, current_version: 2 }), loadError: null }) },
    { name: 'the dialog, accepted', marksItself: false, show: () => showDisclaimerDialog({ view: disclaimer({ status: 'accepted' }), loadError: null }) },
  ],
  'packages/canvas/src/settings/SafeThemeBanner.tsx': [
    { name: 'safe theme active', show: () => { useSafeThemeStore.setState({ active: true }); render(<SafeThemeBanner />); return screen.getByTestId('safe-theme-banner'); } },
  ],
  'packages/canvas/src/settings/PackNotice.tsx': [
    { name: 'third-party pack notice', show: () => { render(<PackNotice title="Install Phosphor?" authorLine="Made by Alex." summaryLines={['Data only.']} />); return screen.getByTestId('pack-notice'); } },
    { name: 'modal language pack notice', marksItself: false, show: () => { render(<PackNotice open onCancel={vi.fn()} kind="Language pack" name="Español" version="1.0.0" author="Alex" notReviewed="Not reviewed by Prometheon." actions={<button type="button">Cancel</button>} testId="language-pack-notice-modal" />); return screen.getByTestId('language-pack-notice-modal'); } },
    { name: 'raw CSS notice block (on)', show: () => { render(<RawCssNoticeBlock switchOn packName="Phosphor" bytes={256} css=".a { color: red; }" consented={false} onConsentChange={vi.fn()} />); return screen.getByTestId('raw-css-notice'); } },
  ],
  'packages/canvas/src/settings/RawCssWarningDialog.tsx': [
    { name: 'developer switch warning', marksItself: false, show: () => { render(<RawCssWarningDialog open onCancel={vi.fn()} onConfirm={vi.fn()} />); return screen.getByTestId('raw-css-warning-dialog'); } },
  ],
  'packages/canvas/src/settings/RawCssUseDialog.tsx': [
    {
      name: 'per-pack raw CSS notice dialog',
      marksItself: false,
      show: () => {
        const pack = {
          manifest: { ...THEME_PREVIEW.manifest, touches: ['tokens', 'raw_css'] as const },
          compatibility: THEME_PREVIEW.compatibility,
          report: { ...THEME_PREVIEW.report, raw_css: { bytes: 256, used: false } },
          record: { installed_at_utc_ms: 1, confirmed_notice_hash: 'nh-1', content_hash: 'ch-1', origin: 'user' as const },
          compiled_hash: 'h-theme',
          raw_css: { bytes: 256, notice_hash: 'raw-nh-1', css: '.a { color: red; }' },
        };
        const client = fakeThemes({ get: vi.fn<ThemesApiClient['get']>(() => Promise.resolve({ ...pack, manifest: { ...pack.manifest, touches: [...pack.manifest.touches] } })) });
        render(<RawCssUseDialog pack={{ ...pack, manifest: { ...pack.manifest, touches: [...pack.manifest.touches] } }} client={client} onCancel={vi.fn()} onConfirmed={vi.fn()} />);
        return screen.getByTestId('raw-css-use-dialog');
      },
    },
  ],
  'packages/canvas/src/settings/RawCssTrialDialog.tsx': [
    { name: 'trial-end locked decision dialog', marksItself: false, show: () => { render(<RawCssTrialDialog open packName="Phosphor" armKey="phosphor@1.0.0:raw-1" onKeep={vi.fn()} onWithoutRawCss={vi.fn()} onGoBack={vi.fn()} />); return screen.getByTestId('raw-css-trial-dialog'); } },
  ],
  'packages/canvas/src/settings/ThemeInstallDialog.tsx': [
    { name: 'install dialog choosing source', marksItself: false, show: () => { render(<ThemeInstallDialog open client={fakeThemes()} onOpenChange={vi.fn()} onInstalled={vi.fn()} />); return screen.getByTestId('theme-install-dialog'); } },
    { name: 'install body with preview', show: () => { useThemePackStore.setState({ preview: { source: { kind: 'folder', path: '/t/p' }, preview: THEME_PREVIEW }, previewing: false, failure: null }); return rootOf(render(<ThemeInstallBody open client={fakeThemes()} onCancel={vi.fn()} onInstalled={vi.fn()} />).container); } },
  ],
  'packages/canvas/src/settings/ThemeKeepBar.tsx': [
    { name: 'keep-or-revert countdown active', show: () => { useThemeKeepStore.setState({ pending: { packId: 'phosphor', packName: 'Phosphor', version: '1.0.0', previousPackId: null } }); render(<ThemeKeepBar />); return screen.getByTestId('theme-keep-bar'); } },
  ],
  'packages/canvas/src/settings/DeleteImpactDialog.tsx': [
    { name: 'describing the delete', marksItself: false, show: () => { render(<DeleteImpactDialog target={{ kind: 'flow', id: 'f1', name: 'Draft', permanent: true }} client={null} onCancel={vi.fn()} onConfirm={vi.fn(() => Promise.resolve())} />); return screen.getByTestId('delete-impact-dialog'); } },
    { name: 'with what goes and what stays', marksItself: false, show: async () => { render(<DeleteImpactDialog target={{ kind: 'session', id: 's1', name: 'Fix login' }} client={fakeRetention()} onCancel={vi.fn()} onConfirm={vi.fn(() => Promise.resolve())} />); await screen.findByTestId('delete-impact-removed'); return screen.getByTestId('delete-impact-dialog'); } },
  ],
  'packages/canvas/src/settings/ProjectRecordsChoice.tsx': [
    { name: 'the records choice', show: () => rootOf(render(<RecordsChoice item={DELETED} checked={false} onChange={vi.fn()} />).container) },
    { name: 'what the records take', show: async () => { const root = rootOf(render(<RecordsGoneList item={DELETED} client={fakeRetention()} onListed={vi.fn()} />).container); await screen.findByText('2 sessions'); return root; } },
  ],
  'packages/canvas/src/session/AnswerGatePanel.tsx': [
    {
      name: 'a pending question',
      show: () => {
        useQuestionStore.setState({ sessions: { ses_1: { questions: [QUESTION], loaded: true, error: null, refusal: null } } });
        render(<AnswerContext value={{ client: createFakeQuestionApiClient(), focusQuestionId: null, focusQuestion: vi.fn() }}><AnswerGatePanel sessionId="ses_1" scope={{ kind: 'turn', turnId: 'trn_1' }} /></AnswerContext>);
        return screen.getByTestId('answer-panel');
      },
    },
  ],
  'packages/canvas/src/session/TurnGateBanner.tsx': [
    { name: 'an open gate', show: () => { render(<TurnGateBanner gate={GATE} onOpenBoard={vi.fn()} />); return screen.getByTestId('turn-gate-banner'); } },
    { name: 'asking before it stops', marksItself: false, show: () => { render(<TurnGateBanner gate={GATE} onOpenBoard={vi.fn()} />); fireEvent.click(screen.getByTestId('turn-gate-menu')); fireEvent.click(screen.getByTestId('turn-gate-stop')); return screen.getByTestId('turn-gate-stop-confirm'); } },
  ],
  'packages/canvas/src/ConnectionStatusStrip.tsx': [
    { name: 'offline', show: () => { useConnectionStore.setState({ reach: 'offline', lastSeenUtcMs: null }); render(<ConnectionStatusStrip />); return screen.getByTestId('connection-offline-strip'); } },
    { name: 'a daemon of another version', show: () => { useConnectionStore.setState({ reach: 'online', daemonVersion: '0.2.0', clientVersion: '0.1.0' }); render(<ConnectionStatusStrip />); return screen.getByTestId('connection-version-strip'); } },
  ],
  'packages/canvas/src/RecoveryBannerStrip.tsx': [
    { name: 'sessions waiting after a restart', show: async () => { render(<RecoveryBannerStrip client={RECOVERY} />); return screen.findByTestId('recovery-banner-strip'); } },
  ],
  'packages/canvas/src/components/LimitHoldStrip.tsx': [
    { name: 'a CLI on hold', show: () => { useRunTelemetryStore.getState().setLimitHolds([HOLD]); render(<LimitHoldStrip client={null} harnesses={[]} agents={[]} />); return screen.getByTestId('limit-hold-strip'); } },
  ],
  'packages/canvas/src/NotificationPrompt.tsx': [
    { name: 'its region, asking or not', show: () => { render(<NotificationPrompt settingsClient={null} port={PORT} />); return screen.getByTestId('notification-prompt-region'); } },
  ],
  'packages/canvas/src/shell/nav/NavFooterActions.tsx': [
    { name: 'stop everything button', marksItself: false, show: () => { render(<NavStopButton orientation="vertical" compact={false} stop={STOP} />); return screen.getByTestId('sidebar-stop-everything'); } },
    { name: 'stop everything button compact with error', marksItself: false, show: () => { render(<NavStopButton orientation="vertical" compact stop={{ ...STOP, error: 'Daemon down', hint: 'Daemon down' }} />); return screen.getByTestId('sidebar-stop-everything'); } },
    { name: 'stop everything alert', show: () => { render(<NavStopAlert orientation="vertical" compact={false} stop={{ ...STOP, error: 'Daemon down', hint: 'Daemon down' }} />); return screen.getByTestId('sidebar-stop-everything-error'); } },
  ],
};

describe('protected surfaces (C10, D-099)', () => {
  it('the contract lists files of the core UI packages only, and each of this one has its showings here', () => {
    const elsewhere = Object.keys(THEME_PROTECTED_FILES).filter((file) => !file.startsWith(OWN) && !file.startsWith(UI) && !file.startsWith(INSPECTORS));
    expect(elsewhere).toEqual([]);
    expect(Object.keys(SHOWINGS).sort()).toEqual(OWN_FILES.map(([file]) => file).sort());
  });

  it.each(OWN_FILES)('%s renders <Protected level="%s"> and no other level', (file, level) => {
    const levels = [...(SOURCES.get(file) ?? '').matchAll(/<Protected\s+level="(\w+)"/g)].map((match) => match[1]);
    expect(levels.length).toBeGreaterThan(0);
    expect(new Set(levels)).toEqual(new Set([level]));
  });

  const cases = Object.entries(SHOWINGS).flatMap(([file, showings]) => showings.map((showing) => [file, showing.name, showing] as const));
  it.each(cases)('%s: %s', async (file, _name, showing) => {
    const surface = await showing.show();
    const marked = surface.closest('[data-protected]');
    expect(marked?.getAttribute('data-protected')).toBe(THEME_PROTECTED_FILES[file]);
    if (showing.marksItself === false) expect(marked).not.toBe(surface);
    else expect(marked).toBe(surface);
  });

  it('a plugin dialog that is no notice stays the theme’s', async () => {
    await showSection();
    openMenu('usage');
    await screen.findByText('No data in any project.');
    expect(screen.getByTestId('plugins-dialog').closest('[data-protected]')).toBeNull();
  });
});

describe('the plugin notices start on Cancel and arm late (§4.3)', () => {
  it('install and update open with the focus on Cancel, never on the confirming button', async () => {
    const client = fakePlugins();
    await showSection(client);
    fireEvent.click(screen.getByTestId('plugins-install'));
    expect(document.activeElement).toBe(screen.getByTestId('plugin-install-cancel'));
    fireEvent.click(screen.getByTestId('plugin-install-cancel'));
    expect(screen.queryByTestId('plugins-dialog')).toBeNull();

    openMenu('update');
    await screen.findByTestId('plugin-update-versions');
    expect(document.activeElement).toBe(screen.getByTestId('plugin-update-cancel'));
    fireEvent.click(screen.getByTestId('plugin-update-cancel'));
    expect(screen.queryByTestId('plugins-dialog')).toBeNull();
    expect([client.install, client.applyUpdate].map((call) => vi.mocked(call).mock.calls.length)).toEqual([0, 0]);
  });

  it('after "Look at it" the review shows with the focus on Cancel, not on Install in its place', async () => {
    showInstall();
    fireEvent.change(screen.getByTestId('plugin-install-location'), { target: { value: 'https://example.test/n.git' } });
    const look = screen.getByTestId('plugin-install-preview-button');
    look.focus();
    fireEvent.click(look);
    await screen.findByTestId('plugin-install-confirm');
    expect(document.activeElement).toBe(screen.getByTestId('plugin-install-cancel'));
  });

  it('a double click on "Look at it" installs nothing: Install shows in its place and waits', async () => {
    vi.useFakeTimers();
    const client = fakePlugins();
    showInstall(client);
    fireEvent.change(screen.getByTestId('plugin-install-location'), { target: { value: 'https://example.test/n.git' } });
    const look = screen.getByTestId('plugin-install-preview-button');
    fireEvent.click(look); // the first click of the double click
    await flush(); // the review is back at once
    const install = screen.getByTestId('plugin-install-confirm');
    expect(install).toBe(look); // the same button: the second click lands on Install
    fireEvent.click(install);
    fireEvent.doubleClick(install);
    wait(ARMED_CONFIRM_DELAY_MS - 1);
    fireEvent.click(install);
    await flush();
    expect(client.install).not.toHaveBeenCalled();

    wait(1);
    fireEvent.click(install);
    await flush();
    expect(client.install).toHaveBeenCalledTimes(1);
  });

  it('Install counts its wait from when it shows, not from when the dialog opened', async () => {
    vi.useFakeTimers();
    const client = fakePlugins();
    showInstall(client);
    wait(3000); // the location is typed while the dialog is open
    fireEvent.change(screen.getByTestId('plugin-install-location'), { target: { value: 'https://example.test/n.git' } });
    fireEvent.click(screen.getByTestId('plugin-install-preview-button'));
    await flush();
    const install = screen.getByTestId('plugin-install-confirm');
    fireEvent.click(install);
    wait(ARMED_CONFIRM_DELAY_MS - 1);
    fireEvent.click(install);
    await flush();
    expect(client.install).not.toHaveBeenCalled();

    wait(1);
    fireEvent.click(install);
    await flush();
    expect(client.install).toHaveBeenCalledTimes(1);
  });

  it('an update answer that replaces an armed one waits again, for a new pin and for a new review', async () => {
    vi.useFakeTimers();
    const client = fakePlugins();
    const body = (preview: PluginUpdatePreview): ReactElement => (
      <PluginUpdateBody entry={ENTRY} preview={preview} client={client} busy={false} act={vi.fn(runChange)} onDone={vi.fn()} onCancel={vi.fn()} />
    );
    const { rerender } = render(body(UPDATE));
    wait(ARMED_CONFIRM_DELAY_MS);
    const otherPin: PluginUpdatePreview = { ...UPDATE, to_pin: { kind: 'commit', commit: 'c' } };
    rerender(body(otherPin));
    fireEvent.click(screen.getByTestId('plugin-update-confirm'));
    await flush();
    expect(client.applyUpdate).not.toHaveBeenCalled();

    wait(ARMED_CONFIRM_DELAY_MS);
    rerender(body({ ...otherPin, review_hash: 'rh3' }));
    fireEvent.click(screen.getByTestId('plugin-update-confirm'));
    await flush();
    expect(client.applyUpdate).not.toHaveBeenCalled();

    wait(ARMED_CONFIRM_DELAY_MS);
    fireEvent.click(screen.getByTestId('plugin-update-confirm'));
    await flush();
    expect(client.applyUpdate).toHaveBeenCalledWith('a', { apply: true, approved_review_hash: 'rh3', expected_pin: { kind: 'commit', commit: 'c' } });
  });

  it('a double click on the update button as it shows updates nothing; once armed, one click does', async () => {
    vi.useFakeTimers();
    const client = fakePlugins();
    showUpdate(UPDATE, client);
    const confirm = screen.getByTestId('plugin-update-confirm');
    fireEvent.click(confirm);
    fireEvent.click(confirm);
    fireEvent.doubleClick(confirm);
    await flush();
    expect(client.applyUpdate).not.toHaveBeenCalled();

    wait(ARMED_CONFIRM_DELAY_MS);
    fireEvent.click(confirm);
    await flush();
    expect(client.applyUpdate).toHaveBeenCalledWith('a', { apply: true, approved_review_hash: 'rh2', expected_pin: { kind: 'commit', commit: 'b' } });
  });

  it('the theme install notice starts on Cancel, arms late on preview, and re-arms on a new notice hash', async () => {
    vi.useFakeTimers();
    const client = fakeThemes();
    useThemePackStore.setState({
      preview: { source: { kind: 'folder', path: '/t/p' }, preview: THEME_PREVIEW },
      previewing: false,
      failure: null,
    });
    render(<ThemeInstallBody open client={client} onCancel={vi.fn()} onInstalled={vi.fn()} />);
    expect(document.activeElement).toBe(screen.getByTestId('theme-install-cancel'));

    const confirm = screen.getByTestId('theme-install-confirm');
    fireEvent.click(confirm);
    wait(ARMED_CONFIRM_DELAY_MS - 1);
    fireEvent.click(confirm);
    await flush();
    expect(client.install).not.toHaveBeenCalled();

    wait(1);
    // A new notice_hash disarms and requires another full 800 ms wait.
    act(() => {
      useThemePackStore.setState({
        preview: {
          source: { kind: 'folder', path: '/t/p' },
          preview: { ...THEME_PREVIEW, notice: { ...THEME_PREVIEW.notice, notice_hash: 'nh-2' } },
        },
      });
    });
    fireEvent.click(screen.getByTestId('theme-install-confirm'));
    await flush();
    expect(client.install).not.toHaveBeenCalled();

    wait(ARMED_CONFIRM_DELAY_MS);
    fireEvent.click(screen.getByTestId('theme-install-confirm'));
    await flush();
    expect(client.install).toHaveBeenCalledWith({
      source: { kind: 'folder', path: '/t/p' },
      confirmed_notice_hash: 'nh-2',
    });
  });

  it('moves focus back to Cancel when a plugin look finishes after Chromium drops focus to document.body', async () => {
    let resolvePreview: ((p: PluginPreview) => void) | null = null;
    const client = fakePlugins({
      preview: vi.fn(() => new Promise<PluginPreview>((resolve) => { resolvePreview = resolve; })),
    });
    showInstall(client);
    fireEvent.change(screen.getByTestId('plugin-install-location'), { target: { value: 'https://example.test/n.git' } });
    fireEvent.click(screen.getByTestId('plugin-install-preview-button'));
    // Simulate Chromium dropping focus to <body> when "Look at it" becomes disabled.
    if (document.activeElement instanceof HTMLElement) document.activeElement.blur();
    expect(document.activeElement).toBe(document.body);

    await act(async () => {
      resolvePreview?.(PREVIEW);
      await Promise.resolve();
    });
    expect(document.activeElement).toBe(screen.getByTestId('plugin-install-cancel'));
  });
});
