import type { LayoutServerLoad } from './$types';
import { env } from '$env/dynamic/private';

export const load: LayoutServerLoad = async ({ fetch, locals }) => {
  const api = env.SENTINEL_API ?? 'http://127.0.0.1:8080';
  // Corpus coverage is loaded with the shell, not lazily: the sidebar counts
  // are how a user knows whether an empty answer means "no virus" or "no data".
  const [cov, mod] = await Promise.all([
    fetch(`${api}/v1/coverage`).catch(() => null),
    fetch(`${api}/v1/models`).catch(() => null)
  ]);
  const corpus = cov?.ok
    ? await cov.json()
    : { version: 'unavailable', strata: [], last_ingest: null, degraded: true };
  const models: { installed: string[]; default: string | null; reachable: boolean } = mod?.ok
    ? await mod.json()
    : { installed: [], default: null, reachable: false };
  return { corpus, models, apiReachable: !!cov?.ok, user: locals.user ?? null };
};
