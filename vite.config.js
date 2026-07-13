import { defineConfig } from "vite";

// @ts-check
const host = process.env.TAURI_DEV_HOST;

// https://vite.dev/config/
export default defineConfig(async () => ({
  root: "src",
  build: {
    outDir: "../dist",
    emptyOutDir: true,
    // main.js uses top-level await; target a modern engine (this app only
    // ships to macOS WKWebView) so esbuild doesn't reject it.
    target: "esnext",
  },
  // Vite options tailored for Tauri development
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    host: host || false,
    hmr: host
      ? {
          protocol: "ws",
          host,
          port: 1421,
        }
      : undefined,
    watch: {
      ignored: ["**/src-tauri/**"],
    },
  },
}));
