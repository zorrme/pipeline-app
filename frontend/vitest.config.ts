import react from '@vitejs/plugin-react';
import { defineConfig } from 'vitest/config';

// Separate from vite.config.ts (build target): tests need the DOM, not just SSR-ability.
export default defineConfig({
  plugins: [react()],
  test: {
    environment: 'jsdom',
    // e2e/ holds Playwright specs — vitest must not import them (its default
    // include pattern would, and Playwright errors on being loaded outside its runner).
    exclude: ['e2e/**', 'node_modules/**'],
  },
});
