import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import { workerCspMiddleware } from "./src/plugins/worker-csp.ts";

export default defineConfig({
  plugins: [
    react(),
    {
      name: "plugin-worker-csp",
      configureServer(server) {
        server.middlewares.use(workerCspMiddleware);
      },
    },
  ],
  clearScreen: false,
  server: { host: "127.0.0.1", port: 1420, strictPort: true },
  build: { target: "es2022", sourcemap: false },
  worker: { format: "es" },
});
