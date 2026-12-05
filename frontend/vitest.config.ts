import react from '@vitejs/plugin-react';
import { defineConfig } from 'vitest/config';

// Separate from vite.config.ts (build target): tests need the DOM, not just SSR-ability.
export default defineConfig({
  plugins: [react()],
  test: { environment: 'jsdom' },
});
