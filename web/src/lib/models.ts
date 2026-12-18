/**
 * Model catalogue.
 *
 * The orchestrator no longer asks the model to *call tools*. It asks for one
 * JSON object under a schema (Ollama's `format`, which constrains decoding) and
 * then for a short prose summary. Both work with any chat model Ollama serves,
 * so the picker lists what is actually installed rather than a hand-kept list
 * gated on native tool calling.
 *
 * The notes below are advisory: they tell a CPU-only user what to expect.
 */

export interface ModelNote {
  label: string;
  note: string;
  speed: 'fast' | 'ok' | 'slow';
}

const NOTES: Record<string, ModelNote> = {
  'gemini-2.5-flash-lite': {
    label: 'Gemini 2.5 Flash-Lite',
    speed: 'fast',
    note: 'Cloud · Gemini API. Sub-second, ultra-low cost (pennies per 1,000 queries).'
  },
  'gemini-2.5-flash': {
    label: 'Gemini 2.5 Flash',
    speed: 'fast',
    note: 'Cloud · Gemini API. High-accuracy routing & summaries in <1 s.'
  },
  'qwen2.5:3b': {
    label: 'Qwen2.5 3B',
    speed: 'fast',
    note: 'Best local CPU sweet spot (~10–20 s). No <think> scratchpad overhead.'
  },
  'qwen2.5:1.5b': {
    label: 'Qwen2.5 1.5B',
    speed: 'fast',
    note: 'Fastest on CPU (~3x a 4B). Routing is still reliable because the JSON schema does the heavy lifting.'
  },
  'qwen3:4b': {
    label: 'Qwen3 4B',
    speed: 'ok',
    note: 'Good routing. A reasoning model: the API suppresses its <think> output, which it would otherwise spend 30-60 s on.'
  },
  'qwen2.5:7b': {
    label: 'Qwen2.5 7B',
    speed: 'slow',
    note: 'Best prose, roughly half the speed of a 4B on CPU.'
  },
  'qwen3:8b': { label: 'Qwen3 8B', speed: 'slow', note: 'Reliable; slow without a GPU.' },
  'llama3.1:8b': { label: 'Llama 3.1 8B', speed: 'slow', note: 'Works; slow without a GPU.' },
  'gemma3:4b': {
    label: 'Gemma 3 4B',
    speed: 'ok',
    note: 'Works for routing (schema-constrained JSON does not need tool calling).'
  }
};

/** Embedding-only models cannot chat; never offer them. */
const NOT_CHAT = /embed|nomic|bge|minilm|rerank/i;

export interface ModelOption extends ModelNote {
  id: string;
}

export function catalogue(installed: string[]): ModelOption[] {
  return installed
    .filter((id) => !NOT_CHAT.test(id))
    .map((id) => ({ id, ...(NOTES[id] ?? { label: id, note: '', speed: 'ok' as const }) }))
    .sort((a, b) => order(a.speed) - order(b.speed) || a.id.localeCompare(b.id));
}

const order = (s: ModelNote['speed']) => (s === 'fast' ? 0 : s === 'ok' ? 1 : 2);

/** Persisted per browser; the server still validates what it is handed. */
export function loadModel(installed: string[], serverDefault: string | null): string {
  try {
    const saved = localStorage.getItem('sentinel-model');
    if (saved && (installed.length === 0 || installed.includes(saved))) return saved;
  } catch {
    /* private mode */
  }
  return serverDefault ?? installed.find((m) => !NOT_CHAT.test(m)) ?? '';
}

export function saveModel(id: string): void {
  try {
    if (id) localStorage.setItem('sentinel-model', id);
  } catch {
    /* private mode */
  }
}
