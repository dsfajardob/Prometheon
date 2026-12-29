import { act, cleanup, render, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { LogLineEntry } from '@prometheon/contracts';
import { XtermLogViewer } from './XtermLogViewer';

type TrackedMediaListener =
  | EventListenerOrEventListenerObject
  | ((this: MediaQueryList, ev: MediaQueryListEvent) => unknown);

interface ListenerTracker {
  readonly activeResize: Set<EventListenerOrEventListenerObject>;
  readonly activeMedia: Set<TrackedMediaListener>;
  readonly getResizeAddedCount: () => number;
  readonly getMediaAddedCount: () => number;
  readonly restore: () => void;
}

function installXtermListenerTracker(): ListenerTracker {
  const activeResize = new Set<EventListenerOrEventListenerObject>();
  const activeMedia = new Set<TrackedMediaListener>();
  let resizeAddedCount = 0;
  let mediaAddedCount = 0;

  const originalAdd = window.addEventListener.bind(window);
  const originalRemove = window.removeEventListener.bind(window);

  const addSpy = vi
    .spyOn(window, 'addEventListener')
    .mockImplementation(
      (
        type: string,
        listener: EventListenerOrEventListenerObject,
        options?: boolean | AddEventListenerOptions,
      ): void => {
        if (type === 'resize') {
          activeResize.add(listener);
          resizeAddedCount += 1;
        }
        originalAdd(type, listener, options);
      },
    );

  const removeSpy = vi
    .spyOn(window, 'removeEventListener')
    .mockImplementation(
      (
        type: string,
        listener: EventListenerOrEventListenerObject,
        options?: boolean | EventListenerOptions,
      ): void => {
        if (type === 'resize') {
          activeResize.delete(listener);
        }
        originalRemove(type, listener, options);
      },
    );

  const matchMediaSpy = vi
    .spyOn(window, 'matchMedia')
    .mockImplementation((query: string): MediaQueryList => {
      const mql: MediaQueryList = {
        matches: false,
        media: query,
        onchange: null,
        addEventListener: (
          type: string,
          listener: EventListenerOrEventListenerObject | null,
        ): void => {
          if (type === 'change' && listener !== null) {
            activeMedia.add(listener);
            mediaAddedCount += 1;
          }
        },
        removeEventListener: (
          type: string,
          listener: EventListenerOrEventListenerObject | null,
        ): void => {
          if (type === 'change' && listener !== null) {
            activeMedia.delete(listener);
          }
        },
        addListener: (
          listener:
            | ((this: MediaQueryList, ev: MediaQueryListEvent) => unknown)
            | null,
        ): void => {
          if (listener !== null) {
            activeMedia.add(listener);
            mediaAddedCount += 1;
          }
        },
        removeListener: (
          listener:
            | ((this: MediaQueryList, ev: MediaQueryListEvent) => unknown)
            | null,
        ): void => {
          if (listener !== null) {
            activeMedia.delete(listener);
          }
        },
        dispatchEvent: (): boolean => false,
      };
      return mql;
    });

  return {
    activeResize,
    activeMedia,
    getResizeAddedCount: (): number => resizeAddedCount,
    getMediaAddedCount: (): number => mediaAddedCount,
    restore: (): void => {
      addSpy.mockRestore();
      removeSpy.mockRestore();
      matchMediaSpy.mockRestore();
    },
  };
}

async function flushDeferredDisposal(): Promise<void> {
  await act(async () => {
    await new Promise<void>((resolve) => {
      setTimeout(resolve, 25);
    });
  });
}

const SAMPLE_LOGS: readonly LogLineEntry[] = [
  {
    stream: 'Stdout',
    text: 'xterm lifecycle check',
    timestampUnixMs: 1_765_000_000_000,
  },
];

describe('XtermLogViewer ScreenDprMonitor listener lifecycle (PERF-007)', () => {
  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
  });

  it('leaks 0 window resize and 0 matchMedia listeners across 5 mount/unmount cycles', async () => {
    const tracker = installXtermListenerTracker();

    try {
      for (let cycle = 0; cycle < 5; cycle += 1) {
        const view = render(
          <XtermLogViewer
            nodeId={`node_cycle_${String(cycle)}`}
            logs={SAMPLE_LOGS}
            testId="xterm-lifecycle-viewer"
          />,
        );

        await waitFor(() => {
          const textarea = screen
            .getByTestId('xterm-lifecycle-viewer')
            .querySelector('textarea');
          expect(textarea).not.toBeNull();
        });

        expect(tracker.activeResize.size).toBeGreaterThanOrEqual(1);
        expect(tracker.activeMedia.size).toBeGreaterThanOrEqual(1);

        view.unmount();
        await flushDeferredDisposal();

        expect(tracker.activeResize.size).toBe(0);
        expect(tracker.activeMedia.size).toBe(0);
      }

      expect(tracker.getResizeAddedCount()).toBeGreaterThanOrEqual(5);
      expect(tracker.getMediaAddedCount()).toBeGreaterThanOrEqual(5);
      expect(tracker.activeResize.size).toBe(0);
      expect(tracker.activeMedia.size).toBe(0);
    } finally {
      tracker.restore();
    }
  });

  it('disposes previous ScreenDprMonitor listeners when switching nodeId in place', async () => {
    const tracker = installXtermListenerTracker();

    try {
      const view = render(
        <XtermLogViewer
          nodeId="node_first"
          logs={SAMPLE_LOGS}
          testId="xterm-switch-viewer"
        />,
      );

      await waitFor(() => {
        expect(
          screen.getByTestId('xterm-switch-viewer').querySelector('textarea'),
        ).not.toBeNull();
      });

      const mountedResizeCount = tracker.activeResize.size;
      const mountedMediaCount = tracker.activeMedia.size;
      expect(mountedResizeCount).toBeGreaterThanOrEqual(1);
      expect(mountedMediaCount).toBeGreaterThanOrEqual(1);

      for (const nextId of ['node_second', 'node_third']) {
        view.rerender(
          <XtermLogViewer
            nodeId={nextId}
            logs={SAMPLE_LOGS}
            testId="xterm-switch-viewer"
          />,
        );

        await waitFor(() => {
          expect(
            screen.getByTestId('xterm-switch-viewer').querySelector('textarea'),
          ).not.toBeNull();
        });
        await flushDeferredDisposal();

        expect(tracker.activeResize.size).toBe(mountedResizeCount);
        expect(tracker.activeMedia.size).toBe(mountedMediaCount);
      }

      view.unmount();
      await flushDeferredDisposal();

      expect(tracker.activeResize.size).toBe(0);
      expect(tracker.activeMedia.size).toBe(0);
    } finally {
      tracker.restore();
    }
  });
});
