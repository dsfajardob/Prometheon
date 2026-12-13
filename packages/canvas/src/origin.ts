const DEFAULT_DAEMON_ORIGIN: string = 'http://127.0.0.1:3000';
const DAEMON_ORIGIN_GLOBAL_KEY = '__PROMETHEON_DAEMON_ORIGIN__' as const;

function trimTrailingSlashes(origin: string): string {
  return origin.replace(/\/+$/, '');
}

function hasDaemonOriginGlobal(
  target: object,
): target is { readonly [DAEMON_ORIGIN_GLOBAL_KEY]?: unknown } {
  return DAEMON_ORIGIN_GLOBAL_KEY in target;
}

function hasViteApiBaseUrl(
  target: object,
): target is { readonly VITE_API_BASE_URL?: unknown } {
  return 'VITE_API_BASE_URL' in target;
}

function readGlobalDaemonOrigin(): string | null {
  const root: object = globalThis;
  if (hasDaemonOriginGlobal(root)) {
    const candidate = root[DAEMON_ORIGIN_GLOBAL_KEY];
    if (typeof candidate === 'string') {
      const trimmed = candidate.trim();
      if (trimmed.length > 0) {
        return trimTrailingSlashes(trimmed);
      }
    }
  }
  return null;
}

function readViteApiBaseUrl(): string | null {
  const env: unknown = import.meta.env;
  if (typeof env === 'object' && env !== null && hasViteApiBaseUrl(env)) {
    const candidate = env.VITE_API_BASE_URL;
    if (typeof candidate === 'string') {
      const trimmed = candidate.trim();
      if (trimmed.length > 0) {
        return trimTrailingSlashes(trimmed);
      }
    }
  }
  return null;
}

function readWindowOrigin(): string | null {
  if (typeof window === 'undefined') {
    return null;
  }
  const { protocol, origin, hostname } = window.location;
  if (
    protocol === 'file:' ||
    protocol === 'tauri:' ||
    protocol === 'about:' ||
    hostname === 'tauri.localhost' ||
    origin === 'null'
  ) {
    return null;
  }
  if (protocol === 'http:' || protocol === 'https:') {
    const trimmed = origin.trim();
    if (trimmed.length > 0) {
      return trimTrailingSlashes(trimmed);
    }
  }
  return null;
}

export function resolveApiBaseUrl(): string {
  return (
    readGlobalDaemonOrigin() ??
    readViteApiBaseUrl() ??
    readWindowOrigin() ??
    DEFAULT_DAEMON_ORIGIN
  );
}
