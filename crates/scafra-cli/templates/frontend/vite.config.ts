import __PLUGIN__ from "@vitejs/plugin-__PLUGIN__";
import { defineConfig } from "vite";

export default defineConfig({
  plugins: [__PLUGIN__()],
  server: {
    port: 5173,
    proxy: {
      // The page and the API have the same address, as they will have behind
      // your proxy, so no other site has to be let in.
      "/api": {
        target: process.env["API_URL"] ?? "http://127.0.0.1:8080",
        rewrite: (path) => path.replace(/^\/api/, ""),
        // The token of `application-dev.yaml`. It never reaches the browser.
        headers: { Authorization: "Bearer dev-token" },
      },
    },
  },
});
