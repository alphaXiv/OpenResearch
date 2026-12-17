import { defineConfig, devices } from '@playwright/test'

if (!process.env.ORX_E2E_BINARY) throw new Error('Run the suite with node e2e/run.ts, which builds orx and the dashboard first')

export default defineConfig({
  testDir: './tests',
  fullyParallel: true,
  workers: process.env.ORX_E2E_WORKERS ? Number(process.env.ORX_E2E_WORKERS) : 4,
  retries: 0,
  forbidOnly: !!process.env.CI,
  timeout: 60_000,
  expect: { timeout: 10_000 },
  reporter: process.env.CI ? [['github'], ['html', { open: 'never' }]] : [['list'], ['html', { open: 'never' }]],
  use: {
    ...devices['Desktop Chrome'],
    trace: 'retain-on-failure',
    screenshot: 'only-on-failure',
  },
})
