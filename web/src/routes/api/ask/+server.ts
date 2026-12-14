import type { RequestHandler } from './$types';
import { env } from '$env/dynamic/private';

/**
 * SSE relay between the browser and the Rust orchestrator.
 *
 * The browser never talks to the MCP server. MCP is a model-facing protocol
 * with a tool surface that assumes a trusted caller; putting it on the public
 * internet hands anyone who can reach it the ability to queue compute. The Rust
 * API is the only thing the browser sees, and it is the MCP *client*.
 */
export const POST: RequestHandler = async ({ request, fetch, locals }) => {
  const api = env.SENTINEL_API ?? 'http://127.0.0.1:8080';
  const body = await request.json();

  if (typeof body?.question !== 'string' || body.question.length > 4000) {
    return new Response('question must be a string under 4000 characters', { status: 400 });
  }

  const upstream = await fetch(`${api}/v1/ask`, {
    method: 'POST',
    headers: {
      'content-type': 'application/json',
      // Identity comes from the edge (Cloudflare Access), not from the client.
      'x-sentinel-user': locals.user?.email ?? 'anonymous'
    },
    body: JSON.stringify({ question: body.question, session_id: body.session_id ?? null })
  });

  if (!upstream.ok || !upstream.body) {
    return new Response(`upstream error: ${upstream.status}`, { status: 502 });
  }

  return new Response(upstream.body, {
    headers: {
      'content-type': 'text/event-stream',
      'cache-control': 'no-cache, no-transform',
      connection: 'keep-alive',
      // Without this, a reverse proxy may buffer the stream and the trace
      // arrives in one lump at the end, which defeats the point of streaming.
      'x-accel-buffering': 'no'
    }
  });
};
