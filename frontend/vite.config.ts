import { defineConfig } from "vitest/config";
import react from "@vitejs/plugin-react";
import pkg from "./package.json" with { type: "json" };

// The CSP the Tauri shell applies (docs/security-requirements.md S13). `vite preview` serves the
// production build under it so the bundle can be checked in a plain browser.
// xterm.js sets inline styles, which is the one tolerated exception.
const CSP = [
  "default-src 'self'",
  "script-src 'self'",
  "style-src 'self' 'unsafe-inline'",
  "font-src 'self'",
  "img-src 'self'",
  "connect-src 'self'",
  "object-src 'none'",
  "base-uri 'none'",
  "frame-ancestors 'none'",
].join("; ");

export default defineConfig({
  plugins: [react()],
  define: { __APP_VERSION__: JSON.stringify(pkg.version) },
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    host: "localhost",
  },
  preview: {
    port: 1421,
    strictPort: true,
    host: "localhost",
    headers: { "Content-Security-Policy": CSP },
  },
  build: {
    outDir: "dist",
    target: "es2022",
    // Never inline assets as data: URIs; everything is served from 'self'.
    assetsInlineLimit: 0,
    sourcemap: false,
    chunkSizeWarningLimit: 1500,
  },
  test: {
    environment: "node",
    include: ["tests/**/*.test.ts"],
  },
});
