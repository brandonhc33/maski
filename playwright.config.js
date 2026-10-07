import { defineConfig } from "@playwright/test";

export default defineConfig({
  testDir: "./tests",
  fullyParallel: true,
  use: {
    baseURL: "http://127.0.0.1:1432",
    browserName: "chromium",
    launchOptions: process.env.MASKI_CHROMIUM_PATH ? { executablePath: process.env.MASKI_CHROMIUM_PATH } : {},
    screenshot: "only-on-failure",
    trace: "retain-on-failure",
  },
  webServer: {
    command: "npm run preview -- --host 127.0.0.1 --port 1432 --strictPort",
    url: "http://127.0.0.1:1432",
    reuseExistingServer: !process.env.CI,
  },
});
