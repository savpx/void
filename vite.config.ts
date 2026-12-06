import { svelte } from "@sveltejs/vite-plugin-svelte";
import { defineConfig } from "vite";

// Vite options tailored for Tauri development.
// https://v2.tauri.app/start/frontend/vite/
export default defineConfig({
  plugins: [svelte()],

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
