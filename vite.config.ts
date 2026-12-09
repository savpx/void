import { svelte } from "@sveltejs/vite-plugin-svelte";
import { defineConfig } from "vitest/config";

// Vite options tailored for Tauri development.
// https://v2.tauri.app/start/frontend/vite/
export default defineConfig({
  plugins: [svelte()],

  // Vitest renders components through the SSR pipeline, which otherwise picks
  // Svelte's server build. Only a test run needs the browser condition, and
  // the production build keeps Vite's default conditions.
  resolve: process.env.VITEST ? { conditions: ["browser"] } : undefined,

  test: {
    environment: "jsdom",
  },

  // Prevent Vite from hiding Rust errors in `tauri dev`.
  clearScreen: false,

  server: {
    // Tauri expects a fixed port, fail if that port is not available.
    port: 1420,
    strictPort: true,
    host: process.env.TAURI_DEV_HOST || "127.0.0.1",
    hmr: process.env.TAURI_DEV_HOST
      ? {
          protocol: "ws",
          host: process.env.TAURI_DEV_HOST,
          port: 1421,
        }
      : undefined,
    watch: {
      // Do not watch the Rust side.
      ignored: ["**/src-tauri/**"],
    },
  },
});
