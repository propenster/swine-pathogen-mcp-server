import { sveltekit } from '@sveltejs/kit/vite';
import { defineConfig } from 'vite';

// No dev proxy. `/api/*` is served by SvelteKit's own +server.ts routes, which
// relay to the Rust API (`SENTINEL_API`, default http://127.0.0.1:8080/v1/*).
//
// An earlier version proxied `/api` straight to the Rust API. Vite's proxy runs
// *before* SvelteKit, so `/api/ask` was forwarded to `:8080/api/ask` — a route
// that does not exist (the Rust API serves `/v1/ask`) — and every question
// silently 404'd while the UI sat on "waiting for the model".
export default defineConfig({
  plugins: [sveltekit()]
});
