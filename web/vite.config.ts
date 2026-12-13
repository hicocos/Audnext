import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import tailwindcss from "@tailwindcss/vite";
import path from "node:path";

const apiTarget = process.env.AUDNEXT_API_TARGET || "https://localhost:8443";

export default defineConfig(({ command }) => ({
  base: command === "build" ? "./" : "/",
  plugins: [react(), tailwindcss()],
  resolve: {
    alias: {
      "@": path.resolve(__dirname, "src"),
    },
  },
  build: {
    target: "es2022",
    assetsInlineLimit: 0,
    sourcemap: false,
    rollupOptions: {
      output: {
        // Avoid a separate network round trip for each shared menu or player
        // icon. Keep Base UI features and page components in their lazy routes.
        manualChunks(id) {
          if (/\/node_modules\/(react|react-dom|scheduler|lucide-react)\//.test(id)) return "ui";
        },
      },
    },
  },
  server: {
    host: "localhost",
    port: 5173,
    proxy: {
      "/api": {
        target: apiTarget,
        changeOrigin: true,
        secure: true,
        cookieDomainRewrite: "",
        configure(proxy) {
          proxy.on("proxyReq", (proxyReq) => {
            proxyReq.setHeader("origin", apiTarget);
            proxyReq.setHeader("referer", `${apiTarget}/app/`);
          });
        },
      },
      "/abs": {
        target: apiTarget,
        changeOrigin: true,
        secure: true,
      },
      "/extensions": {
        target: apiTarget,
        changeOrigin: true,
        secure: true,
      },
    },
  },
}));
