import { defineConfig } from 'vitest/config';

export default defineConfig({
  test: {
    environment: 'happy-dom',
    globals: true,
    include: ['packages/**/*.test.{ts,tsx}', 'plugins/**/*.test.{ts,tsx}'],
    setupFiles: ['scripts/vitest.setup.ts'],
  },
});
