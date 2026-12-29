import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import tailwindcss from '@tailwindcss/vite';
import react from '@vitejs/plugin-react';
import { defineConfig } from 'vite';
import type { UserConfig } from 'vite';

const inspectorsRequire = createRequire(
  new URL('../inspectors/package.json', import.meta.url),
);
const xtermCssPath: string = inspectorsRequire.resolve(
  '@xterm/xterm/css/xterm.css',
);

// The page's own version is the Cargo workspace's, which the daemon reports on GET /api/health.
const workspaceToml = readFileSync(new URL('../../Cargo.toml', import.meta.url), 'utf8');
const buildVersion: string = /\[workspace\.package\][^[]*?\nversion\s*=\s*"([^"]+)"/u.exec(workspaceToml)?.[1] ?? '';

const DEFAULT_DAEMON_ORIGIN = 'http://127.0.0.1:8421';

interface DaemonOrigins {
  readonly http: string;
  readonly ws: string;
}

function resolveDaemonOrigins(raw: string | undefined): DaemonOrigins {
  const trimmed = raw?.trim();
  const candidate = trimmed !== undefined && trimmed.length > 0 ? trimmed : DEFAULT_DAEMON_ORIGIN;
  const parsed = new URL(candidate);
  if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') {
    throw new Error(`FLOW_DAEMON_ORIGIN must use http:// or https://, got ${parsed.protocol}`);
  }
  if (parsed.username !== '' || parsed.password !== '') {
    throw new Error('FLOW_DAEMON_ORIGIN must not include credentials');
  }
  const wsProtocol = parsed.protocol === 'https:' ? 'wss:' : 'ws:';
  return {
    http: parsed.origin,
    ws: `${wsProtocol}//${parsed.host}`,
  };
}

function buildDevCsp(daemon: DaemonOrigins): string {
  return [
    "default-src 'self'",
    "script-src 'self' 'unsafe-inline'",
    `style-src 'self' 'unsafe-inline' ${daemon.http}`,
    `img-src 'self' data: blob: ${daemon.http}`,
    `font-src 'self' data: ${daemon.http}`,
    `media-src 'self' blob: ${daemon.http}`,
    `connect-src 'self' ${daemon.http} ${daemon.ws}`,
    "object-src 'none'",
    "base-uri 'self'",
    "form-action 'self'",
    "frame-src 'none'",
    "frame-ancestors 'none'",
  ].join('; ');
}

const daemonOrigins = resolveDaemonOrigins(process.env.FLOW_DAEMON_ORIGIN);
const devCsp = buildDevCsp(daemonOrigins);

const config: UserConfig = defineConfig({
  plugins: [react(), tailwindcss()],
  define: { 'import.meta.env.VITE_PROMETHEON_VERSION': JSON.stringify(buildVersion) },
  resolve: {
    alias: {
      '@xterm/xterm/css/xterm.css': xtermCssPath,
    },
  },
  server: {
    port: 5421,
    headers: {
      'Content-Security-Policy': devCsp,
    },
    proxy: {
      '/api': {
        target: daemonOrigins.http,
        changeOrigin: true,
        ws: true,
      },
      // The event stream: without it nothing live shows through the dev server.
      '/ws': {
        target: daemonOrigins.http,
        changeOrigin: true,
        ws: true,
      },
    },
  },
  build: {
    outDir: 'dist',
    emptyOutDir: true,
    rollupOptions: {
      output: {
        manualChunks(id: string): string | undefined {
          if (id.includes('@xterm/')) {
            return 'xterm';
          }
          if (id.includes('@xyflow/')) {
            return 'xyflow';
          }
          if (
            id.includes('node_modules/react/') ||
            id.includes('node_modules/react-dom/')
          ) {
            return 'react-vendor';
          }
          if (id.includes('lucide-react')) {
            return 'icons';
          }
          return undefined;
        },
      },
    },
  },
});

export default config;
