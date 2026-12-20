import type { Handle } from '@sveltejs/kit';
import { env } from '$env/dynamic/private';

/**
 * Identity from Cloudflare Access.
 *
 * The original design put the whole app behind a Cloudflare Tunnel and stopped
 * there. A tunnel gives you TLS and hides the origin IP; it does not
 * authenticate anyone. Anybody with the hostname could queue phylogenetics jobs
 * on the box and read every query in the session. Access (free for up to 50
 * users) puts an identity gate in front, and this hook is where the app reads
 * the result of that gate.
 *
 * In production the JWT must be verified against Cloudflare's public keys —
 * the header alone is forgeable by anything that can reach the origin
 * directly, which is why the origin accepts connections only from cloudflared.
 */
export const handle: Handle = async ({ event, resolve }) => {
  const assertion = event.request.headers.get('cf-access-jwt-assertion');

  if (env.SENTINEL_AUTH_MODE === 'cloudflare-access') {
    if (!assertion) {
      return new Response('unauthenticated', { status: 401 });
    }
    const claims = await verifyAccessJwt(assertion, env.CF_ACCESS_AUD!, env.CF_ACCESS_TEAM!);
    if (!claims) return new Response('invalid access token', { status: 401 });
    event.locals.user = { email: claims.email, sub: claims.sub };
  } else if (env.SENTINEL_AUTH_MODE === 'open') {
    // Public demo mode: rate-limited per visitor IP in /api/ask.
    event.locals.user = undefined;
  } else {
    // Local development only. Refuses to start in production so that a missing
    // environment variable cannot silently ship an open instance.
    if (env.NODE_ENV === 'production') {
      throw new Error(
        'SENTINEL_AUTH_MODE is unset in production. Set it to cloudflare-access, ' +
          'or to "open" explicitly if this instance is genuinely meant to be public.'
      );
    }
    event.locals.user = { email: 'dev@localhost', sub: 'dev' };
  }

  const response = await resolve(event);
  // Content-Security-Policy is configured in svelte.config.js so that
  // SvelteKit can nonce its own inline scripts. Setting it here would
  // override that and leave the page inert.
  response.headers.set('x-content-type-options', 'nosniff');
  response.headers.set('referrer-policy', 'same-origin');
  return response;
};

interface AccessClaims {
  email: string;
  sub: string;
}

async function verifyAccessJwt(
  token: string,
  aud: string,
  team: string
): Promise<AccessClaims | null> {
  // Verifies RS256 against the team's rotating JWKS. Keys are cached for an
  // hour; Cloudflare rotates them, so pinning a key would fail silently later.
  const { jwtVerify, createRemoteJWKSet } = await import('jose');
  const jwks = createRemoteJWKSet(new URL(`https://${team}.cloudflareaccess.com/cdn-cgi/access/certs`));
  try {
    const { payload } = await jwtVerify(token, jwks, {
      issuer: `https://${team}.cloudflareaccess.com`,
      audience: aud
    });
    return { email: String(payload.email ?? ''), sub: String(payload.sub ?? '') };
  } catch {
    return null;
  }
}
