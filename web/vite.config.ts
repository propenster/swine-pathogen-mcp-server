import { sveltekit } from '@sveltejs/kit/vite';
import { defineConfig } from 'vite';

export default defineConfig({
  plugins: [sveltekit()],
  server: {
    proxy: {
      // In dev the Rust API runs separately; in production SvelteKit talks to
      // it over the internal Docker network and it is never exposed publicly.
      '/api': { target: process.env.SENTINEL_API ?? 'http://127.0.0.1:8080', changeOrigin: true }
    }
  }
});
