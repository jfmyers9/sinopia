import { fileURLToPath } from 'node:url';
import { defineConfig } from '@playwright/test';

const origin = 'http://127.0.0.1:8045';

export default defineConfig({
  testDir: '.',
  projects: [
    { name: 'wide', use: { viewport: { width: 1100, height: 440 } } },
    { name: 'narrow', use: { viewport: { width: 390, height: 440 } } },
  ],
  use: {
    baseURL: origin,
    browserName: 'chromium',
    screenshot: 'only-on-failure',
    trace: 'retain-on-failure',
  },
  webServer: {
    command: 'python3 platforms/web/e2e/serve.py',
    cwd: fileURLToPath(new URL('../../../', import.meta.url)),
    url: `${origin}/sinopia_web_bg.wasm`,
  },
});
