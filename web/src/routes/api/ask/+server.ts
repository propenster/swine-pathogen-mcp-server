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

const MAX_QUESTION = 4000;
const MAX_ATTACHMENT_BYTES = 8 * 1024 * 1024;

export const POST: RequestHandler = async ({ request, fetch, locals }) => {
  const api = env.SENTINEL_API ?? 'http://127.0.0.1:8080';
  const body = await request.json().catch(() => null);

  if (typeof body?.question !== 'string' || body.question.length > MAX_QUESTION) {
    return new Response(`question must be a string under ${MAX_QUESTION} characters`, {
      status: 400
    });
  }

  // Forward everything the orchestrator understands. The previous relay sent
  // only `question`, so the model picker and attached sequences were silently
  // dropped on the floor.
  const sequences = Array.isArray(body.sequences)
    ? body.sequences
        .filter((s: unknown): s is { name: string; fasta: string } =>
          typeof (s as any)?.name === 'string' && typeof (s as any)?.fasta === 'string')
        .map((s: { name: string; fasta: string }) => ({ name: s.name, fasta: s.fasta }))
    : [];
  const attachedBytes = sequences.reduce((n: number, s: { fasta: string }) => n + s.fasta.length, 0);
  if (attachedBytes > MAX_ATTACHMENT_BYTES) {
    return new Response('attached sequences exceed 8 MB; ingest them instead', { status: 413 });
  }

  const clientIp =
    request.headers.get('cf-connecting-ip') ??
    request.headers.get('x-forwarded-for')?.split(',')[0]?.trim() ??
    'anonymous';
  const userKey = locals.user?.email ?? clientIp;

  let upstream: Response;
  try {
    upstream = await fetch(`${api}/v1/ask`, {
      method: 'POST',
      headers: {
        'content-type': 'application/json',
        // Identity comes from the edge (Cloudflare Access) or visitor IP in open demo mode.
        'x-sentinel-user': userKey
      },
      body: JSON.stringify({
        question: body.question,
        model: typeof body.model === 'string' ? body.model : null,
        sequences
      }),
      // Propagate a browser abort (Stop button, closed tab) to the Rust API so
      // it stops generating. Without this an abandoned turn keeps the single
      // Ollama slot busy and every later question queues behind it.
      signal: request.signal
    });
  } catch (e) {
    return new Response(`sentinel-api is not reachable at ${api}: ${(e as Error).message}`, {
      status: 502
    });
  }

  if (!upstream.ok || !upstream.body) {
    const detail = await upstream.text().catch(() => '');
    const status = upstream.status === 429 ? 429 : 502;
    return new Response(detail || `upstream error ${upstream.status}`, { status });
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
