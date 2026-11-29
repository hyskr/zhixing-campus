import { fileURLToPath } from "node:url";
import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";

const mobileHost = process.env.TAURI_DEV_HOST;

export default defineConfig({
  resolve: { alias: { "@": fileURLToPath(new URL("./src", import.meta.url)) } },
  plugins: [react(), tailwindcss()],
  clearScreen: false,
  server: {
    host: mobileHost || "127.0.0.1",
    strictPort: true,
    watch: {
      ignored: ["**/src-tauri/**", "**/output/**", "**/.playwright-cli/**"],
    },
  },
  optimizeDeps: { exclude: ["onnxruntime-web"] },
});
