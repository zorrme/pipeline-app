import react from '@vitejs/plugin-react'
import { defineConfig } from 'vite'

// https://vite.dev/config/
export default defineConfig({
  plugins: [react()],
  server: {
    port: 5173,
    // Phase 4/6: dev API runs as `cargo run --bin dev-server` on :3000.
    // Proxy keeps the frontend same-origin with /api/* in dev too.
    proxy: { '/api': 'http://localhost:3000' },
  },
})
