import path from "node:path";
import tailwindcss from "@tailwindcss/vite";
import react from "@vitejs/plugin-react";
import { configDefaults, defineConfig } from "vitest/config";

export default defineConfig({
  plugins: [react(), tailwindcss()],
  resolve: {
    alias: { "@": path.resolve(__dirname, "src") },
  },
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    watch: { ignored: ["**/target/**", "**/release/**", "**/src-tauri/release-resources/**", "**/src-tauri/binaries/**"] },
  },
  test: {
    exclude: [...configDefaults.exclude, "**/target/**"],
    environment: "jsdom",
    setupFiles: "./src/test/setup.ts",
  },
});
