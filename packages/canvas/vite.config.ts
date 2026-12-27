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
    proxy: {
      '/api': {
        target: process.env.FLOW_DAEMON_ORIGIN ?? 'http://127.0.0.1:8421',
        changeOrigin: true,
        ws: true,
      },
      // The event stream: without it nothing live shows through the dev server.
      '/ws': {
        target: process.env.FLOW_DAEMON_ORIGIN ?? 'http://127.0.0.1:8421',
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
