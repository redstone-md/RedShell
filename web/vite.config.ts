import { fileURLToPath } from "node:url";
import tailwindcss from "@tailwindcss/vite";
import react from "@vitejs/plugin-react";
import { VitePWA } from "vite-plugin-pwa";
import { defineConfig } from "vitest/config";

const repoRoot = fileURLToPath(new URL("..", import.meta.url));

export default defineConfig({
  plugins: [
    react(),
    tailwindcss(),
    VitePWA({
      strategies: "injectManifest",
      srcDir: "src",
      filename: "sw.ts",
      // Registered from src/pwa/register.ts: the CSP allows no inline script.
      injectRegister: false,
      registerType: "prompt",
      manifest: {
        id: "/",
        name: "RedShell Remote",
        short_name: "RedShell",
        start_url: "/",
        scope: "/",
        display: "standalone",
        orientation: "any",
        background_color: "#0f0b0b",
        theme_color: "#0f0b0b",
        categories: ["developer", "utilities"],
        icons: [
          { src: "/pwa-64.png", sizes: "64x64", type: "image/png" },
          { src: "/pwa-192.png", sizes: "192x192", type: "image/png" },
          { src: "/pwa-512.png", sizes: "512x512", type: "image/png" },
          { src: "/maskable-512.png", sizes: "512x512", type: "image/png", purpose: "maskable" },
        ],
      },
      injectManifest: {
        globPatterns: ["**/*.{js,css,html,svg,png,ico,woff2,webmanifest}"],
        // The mock backend is for development and screenshots only.
        globIgnores: ["**/apple-splash-*.png", "**/mock-*.js"],
      },
    }),
  ],
  server: {
    fs: { allow: [repoRoot] },
    proxy: {
      "/api": { target: "http://127.0.0.1:4747", ws: true, changeOrigin: false },
    },
  },
  build: {
    target: "es2022",
    sourcemap: false,
  },
  test: {
    environment: "node",
    include: ["src/**/*.test.ts"],
  },
});
