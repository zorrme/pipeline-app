import { defineConfig, devices } from '@playwright/test'

/**
 * E2E runs against whatever `E2E_BASE_URL` points at:
 *   - local:  http://localhost:5173 (scripts/e2e-local.sh boots the full stack)
 *   - preview/production: your Vercel URL (see .github/workflows/deploy-e2e.yml)
 *
 * Single-project, serial-by-design: the app shares one SQLite state file, so parallel
 * workers would race on deals. Mobile viewport keeps the "open it on my phone" check
 * honest (SC-8 targets in spec §11).
 */
const baseURL = process.env.E2E_BASE_URL ?? 'http://localhost:5173'

export default defineConfig({
  testDir: './e2e',
  fullyParallel: false,
  workers: 1,
  retries: process.env.CI ? 1 : 0,
  timeout: 30_000,
  expect: { timeout: 5_000 },
  reporter: [['list']],
  use: {
    baseURL,
    trace: 'on-first-retry',
  },
  projects: [
    {
      // iPhone viewport + touch emulation, but on Chromium: devices[] carries
      // defaultBrowserType: 'webkit', and webkit-on-CI-Linux is neither real
      // Safari nor installed in our workflows (chromium-only installs).
      name: 'chromium-phone',
      use: { ...devices['iPhone 13'], browserName: 'chromium' },
    },
  ],
})
