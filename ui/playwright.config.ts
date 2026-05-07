import { defineConfig } from "@playwright/test"

export default defineConfig({
  testDir: "./e2e",
  timeout: 30000,
  use: {
    baseURL: "http://localhost:5173",
  },
  webServer: [
    {
      command: "bun run server/index.ts",
      port: 3000,
      reuseExistingServer: true,
    },
    {
      command: "bun run dev:web",
      port: 5173,
      reuseExistingServer: true,
    },
  ],
})
