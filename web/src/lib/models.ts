/**
 * Model catalogue.
 *
 * The binding constraint here is not speed or quality of prose — it is whether
 * the model can reliably emit a tool call against an eleven-tool schema. A
 * model that writes beautifully and cannot call `corpus_aggregate` is useless
 * to this application, so `tools` is the first field and the UI refuses to
 * select a model where it is 'none'.
 */

export type ToolSupport = 'native' | 'prompted' | 'none';

export interface ModelOption {
  id: string;
  label: string;
  provider: 'ollama' | 'api';
  /** Download size at Q4_K_M, for local models. */
  size?: string;
  /** Rough RAM needed to run it alongside the rest of the stack. */
  ram?: string;
  tools: ToolSupport;
  note: string;
  recommended?: boolean;
}

export const MODELS: ModelOption[] = [
  {
    id: 'qwen3:4b',
    label: 'Qwen3 4B',
    provider: 'ollama',
    size: '2.5 GB',
    ram: '6 GB',
    tools: 'native',
    note: 'Smallest model with native tool calling. Good first choice on WSL.',
    recommended: true
  },
  {
    id: 'qwen3:8b',
    label: 'Qwen3 8B',
    provider: 'ollama',
    size: '5.2 GB',
    ram: '10 GB',
    tools: 'native',
    note: 'Noticeably more reliable on multi-step tool chains. The usual default.'
  },
  {
    id: 'llama3.1:8b',
    label: 'Llama 3.1 8B',
    provider: 'ollama',
    size: '4.9 GB',
    ram: '10 GB',
    tools: 'native',
    note: 'Well documented; weaker than Qwen3 at parallel calls.'
  },
  {
    id: 'llama3-groq-tool-use:8b',
    label: 'Llama 3 Groq Tool Use 8B',
    provider: 'ollama',
    size: '4.7 GB',
    ram: '10 GB',
    tools: 'native',
    note: 'Function-calling specialist. A router, not a conversationalist.'
  },
  {
    id: 'gemma3:4b',
    label: 'Gemma 3 4B',
    provider: 'ollama',
    size: '3.3 GB',
    ram: '7 GB',
    tools: 'none',
    note: 'No tool calling on Ollama at any size — its chat template has no tool section. Cannot drive this app.'
  },
  {
    id: 'claude-sonnet',
    label: 'Claude Sonnet',
    provider: 'api',
    tools: 'native',
    note: 'Requires SENTINEL_LLM_KEY. Fastest and most reliable; data leaves the machine.'
  }
];

export const DEFAULT_MODEL = 'qwen3:4b';

export function usable(m: ModelOption): boolean {
  return m.tools !== 'none';
}

/** Persisted per browser; the server still validates what it is handed. */
export function loadModel(): string {
  try {
    const saved = localStorage.getItem('sentinel-model');
    if (saved && MODELS.some((m) => m.id === saved && usable(m))) return saved;
  } catch { /* private mode */ }
  return DEFAULT_MODEL;
}

export function saveModel(id: string): void {
  try { localStorage.setItem('sentinel-model', id); } catch { /* private mode */ }
}
