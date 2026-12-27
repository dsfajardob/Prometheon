import { beforeEach } from 'vitest';

// Tests never reach a real server. happy-dom's origin is http://localhost:3000, which is the
// user's own running instance (and 5173 their dev UI), as are the defaults 8421 and 5421: any
// unmocked request there fails like a refused connection. Installed once at load, so a test
// file's own fetch stub still wins.
const USER_INSTANCE_PORTS: ReadonlySet<string> = new Set(['3000', '5173', '8421', '5421']);
const realFetch: typeof fetch = globalThis.fetch.bind(globalThis);
globalThis.fetch = (input: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
  const raw = input instanceof Request ? input.url : String(input);
  const url = new URL(raw, window.location.href);
  const loopback = ['localhost', '127.0.0.1', '[::1]'].includes(url.hostname);
  if (loopback && USER_INSTANCE_PORTS.has(url.port)) {
    return Promise.reject(new TypeError(`blocked in tests: ${url.origin} is the user's instance`));
  }
  return realFetch(input, init);
};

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
