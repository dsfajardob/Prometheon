import { act, cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type {
  AppSettings,
  BuilderChat,
  EffectivePreferences,
  FlowNode,
  LanguagesListResponse,
  WatchActiveInvocation,
  WatchActiveResponse,
} from '@prometheon/contracts';
import {
  createStarterAgents,
  findBuiltInFlowGraphTemplate,
  useAgentRosterStore,
  useAppSettingsStore,
  useBuilderStore,
  useFlowGraphStore,
  useLanguagesStore,
  useNavigationStore,
  useRunTelemetryStore,
  useSessionStore,
  useThemePackStore,
} from '@prometheon/domain';
import type { BuilderApiClient, LanguagesApiClient, WatchWallStream } from '@prometheon/domain';
import { XtermLogViewer } from '@prometheon/inspectors/drawer';
import { DrawerShell, clearActiveThemePack, clearStoredEffectsProbe, setEffectsLevel, setThemePreference } from '@prometheon/ui';
import { BuilderPage } from '../../builder/BuilderPage';
import { NewFlowModal } from '../../flows/NewFlowModal';
import { LazyInspectorHost } from '../../LazyInspectorHost';
import { WatchWallPage } from '../../pages/WatchWallPage';
import { createDefaultPluginRegistry } from '../../registry';
import { startApplyingSettings } from '../../settings/applySettings';
import { SettingsPage } from '../../settings/SettingsPage';
import { useSafeThemeStore } from '../../settings/themeRuntimeHost';

interface TrackedListener {
  readonly target: 'window' | 'document';
  readonly type: string;
  readonly listener: EventListenerOrEventListenerObject;
  readonly capture: boolean;
}

interface ListenerTracker {
  readonly activeCount: () => number;
  readonly activeTypes: () => readonly string[];
  readonly restore: () => void;
}

function captureOption(options?: boolean | AddEventListenerOptions | EventListenerOptions): boolean {
  if (typeof options === 'boolean') return options;
  return options?.capture === true;
}

/**
 * Instruments `window` and `document` addEventListener/removeEventListener to verify
 * deterministic zero-leak teardown across repeated mount/unmount cycles.
 */
function createListenerTracker(): ListenerTracker {
  const active: TrackedListener[] = [];
  const origWinAdd = window.addEventListener.bind(window);
  const origWinRemove = window.removeEventListener.bind(window);
  const origDocAdd = document.addEventListener.bind(document);
  const origDocRemove = document.removeEventListener.bind(document);

  const trackAdd = (
    target: 'window' | 'document',
    type: string,
    listener: EventListenerOrEventListenerObject | null,
    options?: boolean | AddEventListenerOptions,
  ): void => {
    if (listener === null) return;
    const capture = captureOption(options);
    const exists = active.some(
      (entry) => entry.target === target && entry.type === type && entry.listener === listener && entry.capture === capture,
    );
    if (!exists) active.push({ target, type, listener, capture });
  };

  const trackRemove = (
    target: 'window' | 'document',
    type: string,
    listener: EventListenerOrEventListenerObject | null,
    options?: boolean | EventListenerOptions,
  ): void => {
    if (listener === null) return;
    const capture = captureOption(options);
    const idx = active.findIndex(
      (entry) => entry.target === target && entry.type === type && entry.listener === listener && entry.capture === capture,
    );
    if (idx >= 0) active.splice(idx, 1);
  };

  const winAddSpy = vi.spyOn(window, 'addEventListener').mockImplementation((
    type: string,
    listener: EventListenerOrEventListenerObject | null,
    options?: boolean | AddEventListenerOptions,
  ): void => {
    trackAdd('window', type, listener, options);
    if (listener !== null) origWinAdd(type, listener, options);
  });

  const winRemoveSpy = vi.spyOn(window, 'removeEventListener').mockImplementation((
    type: string,
    listener: EventListenerOrEventListenerObject | null,
    options?: boolean | EventListenerOptions,
  ): void => {
    trackRemove('window', type, listener, options);
    if (listener !== null) origWinRemove(type, listener, options);
  });

  const docAddSpy = vi.spyOn(document, 'addEventListener').mockImplementation((
    type: string,
    listener: EventListenerOrEventListenerObject | null,
    options?: boolean | AddEventListenerOptions,
  ): void => {
    trackAdd('document', type, listener, options);
    if (listener !== null) origDocAdd(type, listener, options);
  });

  const docRemoveSpy = vi.spyOn(document, 'removeEventListener').mockImplementation((
    type: string,
    listener: EventListenerOrEventListenerObject | null,
    options?: boolean | EventListenerOptions,
  ): void => {
    trackRemove('document', type, listener, options);
    if (listener !== null) origDocRemove(type, listener, options);
  });

  return {
    activeCount: (): number => active.length,
    activeTypes: (): readonly string[] => active.map((entry) => `${entry.target}:${entry.type}`),
    restore: (): void => {
      winAddSpy.mockRestore();
      winRemoveSpy.mockRestore();
      docAddSpy.mockRestore();
      docRemoveSpy.mockRestore();
    },
  };
}

function makeWatchInvocation(n: number): WatchActiveInvocation {
  return {
    session_id: 'ses_watch',
    session_title: 'Watch session',
    project_name: 'Proj',
    running: {
      invocation_id: `inv_${String(n)}`,
      node_id: 'n1',
      agent_id: 'agt_1',
      started_at_utc_ms: 1_000 + n,
    },
    agent_name: `Agent ${String(n)}`,
    state: { kind: 'writing' },
    elapsed_ms: 2_000,
  };
}

function makeBuilderChatFixture(id: string): BuilderChat {
  return {
    id,
    title: `Chat ${id}`,
    summary: null,
    archived: false,
    orchestrator_agent_id: null,
    cli_conversation_id: null,
    target_flow_id: null,
    target_agent_id: null,
    draft_id: null,
    created_at_utc_ms: 1_000,
    updated_at_utc_ms: 1_000,
  };
}

function findAgentNode(): FlowNode {
  const graph = findBuiltInFlowGraphTemplate('tpl_software_factory');
  const found = graph.nodes.find((node) => 'Agent' in node.kind);
  if (found === undefined) throw new Error('Expected at least one Agent node in tpl_software_factory');
  return found;
}

beforeEach(() => {
  localStorage.clear();
  clearStoredEffectsProbe();
  clearActiveThemePack();
  setEffectsLevel('full');
  setThemePreference('light');
  useSafeThemeStore.setState({ active: false });
  useNavigationStore.getState().resetNavigation();
  useAppSettingsStore.setState({ settings: {}, effective: null, projectEffective: {} });
  useThemePackStore.setState({
    list: null,
    listError: null,
    preview: null,
    previewing: false,
    failure: null,
    active: null,
    activeFailure: null,
  });
  useLanguagesStore.setState({ list: null, error: null });
  useRunTelemetryStore.getState().reset();
  useSessionStore.getState().reset();
  useBuilderStore.getState().resetBuilderStore();
  useFlowGraphStore.getState().loadFlow(findBuiltInFlowGraphTemplate('tpl_software_factory'));
  useAgentRosterStore.setState({
    agents: [...createStarterAgents(1_700_000_000_000)],
    errorMessage: null,
    fieldErrors: {},
  });
});

afterEach(() => {
  cleanup();
  Reflect.deleteProperty(navigator, 'wakeLock');
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe('Phase 3 characterization — repeated mount/unmount resource & listener hygiene (5-cycle probe)', () => {
  it('startApplyingSettings cleans up all window listeners across 5 repeated start/stop cycles', () => {
    const tracker = createListenerTracker();
    try {
      const settingsClient = {
        getSettings: vi.fn((): Promise<AppSettings> => Promise.resolve({})),
        getEffectivePreferences: vi.fn((): Promise<EffectivePreferences> => Promise.resolve({
          settings: {},
          sources: {},
          default_cli: { status: 'not_set', source: 'app_default', can_run_builder: true },
        })),
        patchSettings: vi.fn((patch: AppSettings): Promise<AppSettings> => Promise.resolve(patch)),
      };
      const languagesClient: LanguagesApiClient = {
        list: vi.fn((): Promise<LanguagesListResponse> => Promise.resolve({
          core_version: '1.0.0',
          builtin: { language: 'en', name: 'English', keys: 1 },
          installed: [],
        })),
        get: vi.fn(() => Promise.reject(new Error('unused'))),
        preview: vi.fn(() => Promise.reject(new Error('unused'))),
        install: vi.fn(() => Promise.reject(new Error('unused'))),
        remove: vi.fn(() => Promise.resolve()),
        catalog: vi.fn(() => Promise.reject(new Error('unused'))),
      };

      for (let cycle = 0; cycle < 5; cycle += 1) {
        const stop = startApplyingSettings(settingsClient, { languages: languagesClient });
        // Registers window focus (language + theme re-check) & languagechange listeners while active.
        expect(tracker.activeCount()).toBeGreaterThan(0);
        stop();
        expect(tracker.activeTypes()).toEqual([]);
      }
    } finally {
      tracker.restore();
    }
  });

  it('WatchWallPage releases document listeners, wakeLock, clock intervals, and stream subscriptions across 5 cycles', async () => {
    const tracker = createListenerTracker();
    try {
      const releaseSpy = vi.fn(() => Promise.resolve());
      const requestWakeLock = vi.fn(() => Promise.resolve({ release: releaseSpy }));
      Object.defineProperty(navigator, 'wakeLock', {
        value: { request: requestWakeLock },
        configurable: true,
      });
      document.documentElement.requestFullscreen = vi.fn(() => Promise.resolve());

      let activeGlobalSubs = 0;
      let activeInvocationSubs = 0;
      const stream: WatchWallStream = {
        subscribeGlobal: () => {
          activeGlobalSubs += 1;
          return (): void => { activeGlobalSubs -= 1; };
        },
        subscribeInvocation: () => {
          activeInvocationSubs += 1;
          return (): void => { activeInvocationSubs -= 1; };
        },
      };
      const answer: WatchActiveResponse = { invocations: [makeWatchInvocation(1), makeWatchInvocation(2)] };
      const reader = { getWatchActive: vi.fn(() => Promise.resolve(answer)) };

      let postWarmupCount: number | null = null;
      for (let cycle = 0; cycle < 5; cycle += 1) {
        const view = render(
          <WatchWallPage
            reader={reader}
            stream={stream}
            apiBaseUrl="http://127.0.0.1:4321"
            secondScreen
            onSecondScreenChange={(): void => {}}
          />,
        );
        await screen.findByTestId('wall-grid');
        await act(async () => { await Promise.resolve(); });

        expect(activeGlobalSubs).toBe(1);
        expect(activeInvocationSubs).toBe(2);
        expect(tracker.activeTypes()).toContain('document:fullscreenchange');
        expect(tracker.activeTypes()).toContain('document:keydown');
        expect(tracker.activeTypes()).toContain('document:visibilitychange');

        view.unmount();
        expect(activeGlobalSubs).toBe(0);
        expect(activeInvocationSubs).toBe(0);
        // Ignore React 19's one-time document-level `selectionchange` singleton; all WatchWall listeners must be gone.
        const appListeners = tracker.activeTypes().filter((t) => t !== 'document:selectionchange');
        expect(appListeners).toEqual([]);
        if (postWarmupCount === null) postWarmupCount = tracker.activeCount();
        else expect(tracker.activeCount()).toBe(postWarmupCount);
      }
      expect(releaseSpy).toHaveBeenCalledTimes(5);
    } finally {
      tracker.restore();
    }
  });

  it('NewFlowModal, DrawerShell, LazyInspectorHost (non-xterm modes), and SettingsPage leave zero leaked listeners across 5 cycles', async () => {
    const tracker = createListenerTracker();
    try {
      const registry = createDefaultPluginRegistry();
      const agentNode = findAgentNode();
      const appListeners = (): readonly string[] =>
        tracker.activeTypes().filter((t) => t !== 'document:selectionchange');

      // 1. NewFlowModal open/close cycles
      for (let cycle = 0; cycle < 5; cycle += 1) {
        const view = render(
          <NewFlowModal
            isOpen
            templates={[]}
            onClose={(): void => {}}
            onCreateBlankFlow={(): void => {}}
            onTemplateInstantiated={(): void => {}}
          />,
        );
        expect(appListeners()).toContain('window:keydown');
        view.unmount();
        expect(appListeners()).toEqual([]);
      }

      // 2. DrawerShell cycles
      for (let cycle = 0; cycle < 5; cycle += 1) {
        const view = render(
          <DrawerShell title="Inspector" onClose={(): void => {}}>
            <div>Body</div>
          </DrawerShell>,
        );
        expect(appListeners()).toContain('window:keydown');
        view.unmount();
        expect(appListeners()).toEqual([]);
      }

      // 3. LazyInspectorHost cycles (use custom sync inspector plugin so xterm is not mounted & Suspense settles cleanly)
      const syncRegistry = createDefaultPluginRegistry();
      const customRegistry = {
        ...syncRegistry,
        getInspectorsForNode: (): readonly [] => [],
      };
      for (let cycle = 0; cycle < 5; cycle += 1) {
        const view = render(
          <LazyInspectorHost
            node={agentNode}
            registry={customRegistry}
            apiBaseUrl="http://127.0.0.1:4321"
            onClose={(): void => {}}
            onUpdateNode={(): void => {}}
          />,
        );
        fireEvent.click(screen.getByTestId('inspector-host-tab-replace'));
        expect(appListeners()).toContain('window:resize');
        view.unmount();
        expect(appListeners()).toEqual([]);
      }

      // 4. SettingsPage cycles (flush lazy section suspension inside act)
      for (let cycle = 0; cycle < 5; cycle += 1) {
        const view = render(<SettingsPage registry={registry} />);
        await act(async () => {
          await new Promise<void>((resolve) => { setTimeout(resolve, 10); });
        });
        view.unmount();
        expect(appListeners()).toEqual([]);
        expect(useNavigationStore.getState().beforeLeaveGuard).toBeNull();
      }
    } finally {
      tracker.restore();
    }
  });

  it('BuilderPage unsubscribes previous chat stream on chat switch and unmount across 5 cycles', async () => {
    const registry = createDefaultPluginRegistry();
    const chatA = makeBuilderChatFixture('bchat_A');
    const chatB = makeBuilderChatFixture('bchat_B');

    let activeStreams = 0;
    const subscribedIds: string[] = [];
    const builderClient: BuilderApiClient = {
      listChats: vi.fn(() => Promise.resolve([chatA, chatB])),
      createChat: vi.fn(() => Promise.reject(new Error('unused'))),
      getChat: vi.fn((chatId) => Promise.resolve({
        chat: chatId === 'bchat_A' ? chatA : chatB,
        messages: [],
        draft: null,
      })),
      updateChat: vi.fn(() => Promise.reject(new Error('unused'))),
      deleteChat: vi.fn(() => Promise.resolve()),
      sendMessage: vi.fn(() => Promise.reject(new Error('unused'))),
      getDraft: vi.fn(() => Promise.reject(new Error('unused'))),
      updateDraftByHand: vi.fn(() => Promise.reject(new Error('unused'))),
      revertDraftToStep: vi.fn(() => Promise.reject(new Error('unused'))),
      getSavePreview: vi.fn(() => Promise.reject(new Error('unused'))),
      saveDraft: vi.fn(() => Promise.reject(new Error('unused'))),
      dropDraft: vi.fn(() => Promise.resolve()),
      subscribeChatStream: (chatId): (() => void) => {
        activeStreams += 1;
        subscribedIds.push(chatId);
        return (): void => { activeStreams -= 1; };
      },
    };

    for (let cycle = 0; cycle < 5; cycle += 1) {
      useBuilderStore.setState({ chats: [chatA, chatB], activeChatId: 'bchat_A' });
      const view = render(
        <BuilderPage
          registry={registry}
          apiBaseUrl="http://127.0.0.1:4321"
          builderClient={builderClient}
          skipInitialLoad
        />,
      );
      expect(activeStreams).toBe(1);

      // Switching activeChatId unsubscribes chatA before subscribing chatB -> still exactly 1 active stream.
      await act(async () => {
        useBuilderStore.setState({ activeChatId: 'bchat_B' });
        await Promise.resolve();
      });
      expect(activeStreams).toBe(1);

      view.unmount();
      expect(activeStreams).toBe(0);
    }

    expect(subscribedIds).toHaveLength(10);
  });

  it('XtermLogViewer cleans up its own ResizeObserver & rAF on unmount (and documents PERF-007 +2 listeners/cycle upstream root cause)', async () => {
    /**
     * ROOT CAUSE OF `+2 JSEventListeners/cycle` LEAK IN `runtime-baseline.md` (`PERF-007`):
     * In `@xterm/xterm@5.5.0` (`lib/xterm.js`, module 5114 `CoreBrowserService`):
     *   - `Terminal.open(container)` registers `CoreBrowserService` with `Terminal._disposables`.
     *   - `CoreBrowserService`'s constructor instantiates `this._screenDprMonitor = new ScreenDprMonitor(this._window)`
     *     WITHOUT wrapping it in `this.register(...)` and WITHOUT overriding `dispose()`.
     *   - `ScreenDprMonitor`'s constructor attaches EXACTLY TWO global listeners:
     *       1. `window.addEventListener('resize', ...)` (`this._windowResizeListener`)
     *       2. `window.matchMedia('screen and (resolution: <dpr>dppx)').addListener(this._outerListener)`
     *   - When `XtermLogViewer` unmounts and calls `terminal.dispose()`, `ScreenDprMonitor.dispose()` is
     *     NEVER called, leaking exactly +2 global JSEventListeners (and 0 DOM nodes) per Inspector Drawer
     *     open/close cycle!
     *
     * Per D-005, this characterization test asserts ONLY Prometheon's own wrapper cleanup (ResizeObserver
     * disconnect & rAF cancellation) and does NOT pin the upstream xterm leak as a permanent invariant so
     * Phase 8/10's fix will continue to pass cleanly.
     */
    let activeObservers = 0;
    const origResizeObserver = globalThis.ResizeObserver;
    class CountingResizeObserver implements ResizeObserver {
      private disconnected = false;
      observe(): void {
        activeObservers += 1;
      }
      unobserve(): void {}
      disconnect(): void {
        if (!this.disconnected) {
          this.disconnected = true;
          activeObservers -= 1;
        }
      }
    }
    globalThis.ResizeObserver = CountingResizeObserver;

    try {
      for (let cycle = 0; cycle < 3; cycle += 1) {
        const view = render(
          <XtermLogViewer
            nodeId={`node_xterm_${String(cycle)}`}
            logs={[{ stream: 'Stdout', text: 'hello log', timestampUnixMs: 1_000 }]}
            testId="char-xterm"
          />,
        );
        // Allow requestAnimationFrame inside XtermLogViewer to mount Terminal and ResizeObserver.
        await act(async () => {
          await new Promise<void>((resolve) => { setTimeout(resolve, 25); });
        });
        view.unmount();
        // Allow XtermLogViewer's deferred setTimeout(..., 0) disposal to run.
        await act(async () => {
          await new Promise<void>((resolve) => { setTimeout(resolve, 10); });
        });
        expect(activeObservers).toBe(0);
      }
    } finally {
      globalThis.ResizeObserver = origResizeObserver;
    }
  });
});
