import adapter from '@sveltejs/adapter-node';
import { vitePreprocess } from '@sveltejs/vite-plugin-svelte';

export default {
  preprocess: vitePreprocess(),
  kit: {
    // Node adapter: one small process behind the Rust API, no serverless
    // cold starts, trivially containerised.
    adapter: adapter({ out: 'build' }),

    // CSP belongs here, not in a hand-written header. SvelteKit emits inline
    // scripts for hydration and injects a nonce into them; a hand-rolled
    // `default-src 'self'` blocks exactly those, and the symptom is a page
    // that renders server-side and is then completely inert.
    csp: {
      mode: 'auto',
      directives: {
        'default-src': ['self'],
        'script-src': ['self', 'https://www.googletagmanager.com'],
        'style-src': ['self', 'unsafe-inline'],
        'img-src': ['self', 'data:', 'https://www.googletagmanager.com', 'https://www.google-analytics.com', 'https://*.google-analytics.com'],
        'font-src': ['self', 'data:'],
        'connect-src': ['self', 'https://www.googletagmanager.com', 'https://www.google-analytics.com', 'https://*.google-analytics.com', 'https://*.analytics.google.com'],
        'frame-ancestors': ['none'],
        'base-uri': ['self'],
        'form-action': ['self']
      }
    }
  }
};
