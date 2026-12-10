import { defineConfig } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';

// In development the backend runs separately (`kicatalog serve`); Vite proxies /api to it.
const backend = process.env.KICATALOG_BACKEND ?? 'http://127.0.0.1:7766';

export default defineConfig({
  plugins: [svelte()],
  server: { port: 5173, strictPort: true, proxy: { '/api': backend } },
  build: { outDir: 'dist', emptyOutDir: true },
});
