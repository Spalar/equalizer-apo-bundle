import { defineConfig, devices } from '@playwright/test';
export default defineConfig({
  testDir: '.', testMatch: '*.journey.ts',
  workers: 1,
  reporter: [['json', { outputFile: '/tmp/journeys/report.json' }]], outputDir: '/tmp/journeys/results',
  use: { channel: 'chromium', baseURL: process.env.BASE_URL, trace: 'on', screenshot: 'on',
    actionTimeout: 5_000, navigationTimeout: 15_000 },
  projects: [{ name: 'desktop', use: { viewport: { width: 1280, height: 800 } } },
             { name: 'phone', use: { ...devices['Pixel 7'], viewport: { width: 390, height: 844 } } }],
});
