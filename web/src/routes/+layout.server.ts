import type { LayoutServerLoad } from './$types';
import { env } from '$env/dynamic/private';

export const load: LayoutServerLoad = async ({ fetch, locals }) => {
  const api = env.SENTINEL_API ?? 'http://127.0.0.1:8080';
  // Corpus coverage is loaded with the shell, not lazily: the sidebar counts
  // are how a user knows whether an empty answer means "no virus" or "no data".
  const res = await fetch(`${api}/v1/coverage`).catch(() => null);
  const corpus = res?.ok
    ? await res.json()
    : { version: 'unavailable', strata: [], last_ingest: null, degraded: true };
  return { corpus, user: locals.user ?? null };
};
