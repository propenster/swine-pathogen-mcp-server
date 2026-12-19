// Mirrors the Rust types in sentinel-mcp::types. Kept hand-written and small
// rather than generated: the surface is nine tools, and a codegen step is more
// machinery than it saves.

export interface ResultContext {
  corpus_version: string;
  /** Canonical query string — rendered verbatim under every number. */
  query: string;
  n: number;
  excluded_qc: number;
  excluded_imprecise_date: number;
  collapsed_duplicates: number;
  caveats: string[];
}

export interface AggregateRow {
  keys: string[];
  n: number;
  proportion: number | null;
  /** Wilson 95% interval. Null only when n is 0. */
  ci95: [number, number] | null;
}

export interface AggregateResponse {
  rows: AggregateRow[];
  context: ResultContext;
}

export interface DivergenceFinding {
  accession: string;
  nearest_reference: string | null;
  nearest_distance: number;
  distance_percentile: number;
  placement_support: number | null;
  breaks_monophyly: boolean | null;
  recombination_p: number | null;
  temporal_outlier: boolean | null;
  composite_score: number;
  evidence: string[];
  alternative_explanations: string[];
  review_state: 'pending' | 'confirmed' | 'rejected' | 'artefact';
}

export interface RecordSummary {
  accession: string;
  strain_name: string | null;
  collected: string | null;
  date_precision: string | null;
  country: string | null;
  state: string | null;
  host: string | null;
  lineage: string | null;
  lineage_support: number | null;
  rflp: string | null;
  length: number;
  analysis_grade: boolean;
}

export interface SearchResponse {
  records: RecordSummary[];
  context: ResultContext;
  truncated: boolean;
}

export interface TreeResult {
  newick: string;
  method: string;
  model_used: string | null;
  n_tips: number;
  alignment_columns: number | null;
  duration_ms: number;
  warnings: string[];
  context?: ResultContext;
}

export interface ClassifyCall {
  id: string;
  label: string | null;
  parent_label: string | null;
  support: number;
  method: string;
  unclassified_reason: string | null;
  warnings?: string[];
}

export interface ClassifyResponse {
  calls: ClassifyCall[];
  scheme: string;
  scheme_version: string;
  warnings?: string[];
}

export type StreamEvent =
  | { type: 'status'; text: string }
  | { type: 'thinking'; text: string }
  | { type: 'token'; text: string }
  | { type: 'tool_start'; tool: string; summary: string }
  | { type: 'tool_end'; tool: string; ms: number; ok: boolean; error?: string }
  | { type: 'job'; job_id: string; state: string; progress: number | null; eta_s: number | null }
  | { type: 'result'; kind: 'aggregate' | 'search' | 'divergence' | 'tree' | 'coverage' | 'classify'; payload: unknown }
  | { type: 'error'; message: string }
  | { type: 'done'; ms?: number };

/** Severity banding for a divergence score. Thresholds live here so the UI and
 *  the review queue cannot drift apart. */
export function scoreBand(score: number): 'high' | 'med' | 'low' {
  if (score >= 0.75) return 'high';
  if (score >= 0.4) return 'med';
  return 'low';
}

/** Formats a proportion with its interval. Never returns a bare percentage:
 *  the interval is the part that stops 3/5 reading as a firm 60%. */
export function fmtProportion(p: number | null, ci: [number, number] | null): string {
  if (p === null) return '—';
  const pct = (x: number) => `${(x * 100).toFixed(1)}%`;
  return ci ? `${pct(p)} (${pct(ci[0])}–${pct(ci[1])})` : pct(p);
}

/** True when two intervals overlap, i.e. the difference is not supported. */
export function intervalsOverlap(a: [number, number], b: [number, number]): boolean {
  return a[0] <= b[1] && b[0] <= a[1];
}
