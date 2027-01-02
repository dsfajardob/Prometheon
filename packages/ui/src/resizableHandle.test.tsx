import { cleanup, fireEvent, render, screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { ResizableHandle } from './ShadcnLayout';

interface WindowDragListenerTracker {
  readonly mousemove: Set<EventListenerOrEventListenerObject>;
  readonly mouseup: Set<EventListenerOrEventListenerObject>;
  readonly restore: () => void;
}

function trackWindowDragListeners(): WindowDragListenerTracker {
  const mousemove = new Set<EventListenerOrEventListenerObject>();
  const mouseup = new Set<EventListenerOrEventListenerObject>();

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
        if (type === 'mousemove') mousemove.add(listener);
        if (type === 'mouseup') mouseup.add(listener);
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
        if (type === 'mousemove') mousemove.delete(listener);
        if (type === 'mouseup') mouseup.delete(listener);
        originalRemove(type, listener, options);
      },
    );

  return {
    mousemove,
    mouseup,
    restore: (): void => {
      addSpy.mockRestore();
      removeSpy.mockRestore();
    },
  };
}

describe('ResizableHandle drag listener lifecycle', () => {
  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
  });

  it('reports vertical and horizontal drag deltas and removes listeners on mouseup', () => {
    const tracker = trackWindowDragListeners();
    const onDelta = vi.fn();

    try {
      const view = render(
        <ResizableHandle orientation="vertical" onDelta={onDelta} />,
      );
      const separator = screen.getByRole('separator');

      fireEvent.mouseDown(separator, { clientX: 100, clientY: 50 });
      expect(separator.getAttribute('data-state')).toBe('dragging');
      expect(tracker.mousemove.size).toBe(1);
      expect(tracker.mouseup.size).toBe(1);

      fireEvent.mouseMove(window, { clientX: 124, clientY: 80 });
      expect(onDelta).toHaveBeenCalledWith(24);

      fireEvent.mouseUp(window);
      expect(separator.getAttribute('data-state')).toBeNull();
      expect(tracker.mousemove.size).toBe(0);
      expect(tracker.mouseup.size).toBe(0);

      view.rerender(
        <ResizableHandle orientation="horizontal" onDelta={onDelta} />,
      );
      fireEvent.mouseDown(separator, { clientX: 10, clientY: 200 });
      fireEvent.mouseMove(window, { clientX: 90, clientY: 185 });
      expect(onDelta).toHaveBeenLastCalledWith(-15);
      fireEvent.mouseUp(window);
      expect(tracker.mousemove.size).toBe(0);
      expect(tracker.mouseup.size).toBe(0);
    } finally {
      tracker.restore();
    }
  });

  it('deterministically removes window mousemove and mouseup listeners if unmounted mid-drag', () => {
    const tracker = trackWindowDragListeners();
    const onDelta = vi.fn();

    try {
      const view = render(
        <ResizableHandle orientation="vertical" onDelta={onDelta} />,
      );
      const separator = screen.getByRole('separator');

      fireEvent.mouseDown(separator, { clientX: 200, clientY: 100 });
      expect(tracker.mousemove.size).toBe(1);
      expect(tracker.mouseup.size).toBe(1);

      fireEvent.mouseMove(window, { clientX: 215, clientY: 100 });
      expect(onDelta).toHaveBeenCalledTimes(1);
      expect(onDelta).toHaveBeenCalledWith(15);

      // Unmount before mouseup arrives.
      view.unmount();

      expect(tracker.mousemove.size).toBe(0);
      expect(tracker.mouseup.size).toBe(0);

      fireEvent.mouseMove(window, { clientX: 260, clientY: 100 });
      fireEvent.mouseUp(window);
      expect(onDelta).toHaveBeenCalledTimes(1);
    } finally {
      tracker.restore();
    }
  });

  it('replaces an active drag listener pair cleanly if mousedown fires twice without mouseup', () => {
    const tracker = trackWindowDragListeners();
    const onDelta = vi.fn();

    try {
      render(<ResizableHandle orientation="vertical" onDelta={onDelta} />);
      const separator = screen.getByRole('separator');

      fireEvent.mouseDown(separator, { clientX: 100 });
      fireEvent.mouseDown(separator, { clientX: 120 });

      expect(tracker.mousemove.size).toBe(1);
      expect(tracker.mouseup.size).toBe(1);

      fireEvent.mouseMove(window, { clientX: 130 });
      expect(onDelta).toHaveBeenCalledTimes(1);
      expect(onDelta).toHaveBeenCalledWith(10);

      fireEvent.mouseUp(window);
      expect(tracker.mousemove.size).toBe(0);
      expect(tracker.mouseup.size).toBe(0);
    } finally {
      tracker.restore();
    }
  });
});
