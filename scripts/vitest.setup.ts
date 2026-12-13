import { beforeEach } from 'vitest';

// Desktop 1440x900 baseline viewport per AGENTS.md & SPEC-001.
beforeEach(() => {
  Object.defineProperty(window, 'innerWidth', {
    writable: true,
    configurable: true,
    value: 1440,
  });
  Object.defineProperty(window, 'innerHeight', {
    writable: true,
    configurable: true,
    value: 900,
  });

  if (typeof globalThis.ResizeObserver === 'undefined') {
    class MockResizeObserver implements ResizeObserver {
      observe(): void {}
      unobserve(): void {}
      disconnect(): void {}
    }
    globalThis.ResizeObserver = MockResizeObserver;
  }

  if (typeof globalThis.DOMMatrixReadOnly === 'undefined') {
    class MockDOMMatrixReadOnly {
      m22 = 1;
      m11 = 1;
    }
    Object.defineProperty(globalThis, 'DOMMatrixReadOnly', {
      value: MockDOMMatrixReadOnly,
      configurable: true,
    });
  }
});
