import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

// Builds the controller as a plain static site, served directly by the private server
// (server/src/app.ts serves server/public) — no browser extension needed.
export default defineConfig({
  plugins: [react()],
  build: {
    outDir: "../server/public",
    emptyOutDir: true,
  },
});
