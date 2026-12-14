//! Request and response shapes for the MCP tools.
//!
//! Every response that carries a number also carries the conditions that
//! produced it. A bare count is not an answer a surveillance programme can act
//! on; a count plus its denominator, its QC policy and its corpus version is.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Attached to every result. The model is instructed to surface these, and the
/// UI renders them under the number rather than hiding them in a tooltip.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ResultContext {
    /// Corpus snapshot this answer came from.
    pub corpus_version: String,
    /// The exact query, in canonical form. Reproducible and diffable.
    pub query: String,
    /// Records considered after filtering.
    pub n: usize,
    /// Records dropped by QC, and why.
    pub excluded_qc: usize,
    /// Records whose date precision was too coarse to place in the window.
    pub excluded_imprecise_date: usize,
    /// Duplicate submissions collapsed by sequence hash.
    pub collapsed_duplicates: usize,
    /// Anything the reader needs in order not to over-read the number.
    /// Always serialised, even when empty: a field that disappears is a field
    /// a consumer forgets to look for.
    #[serde(default)]
    pub caveats: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct CoverageRequest {
    /// Omit to describe the whole corpus.
    pub pathogen: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct CoverageResponse {
    pub corpus_version: String,
    pub last_ingest: Option<String>,
    pub strata: Vec<CoverageStratum>,
    /// Stated plainly so that an empty result is never read as an absence of
    /// virus when it is an absence of data.
    pub interpretation_note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct CoverageStratum {
    pub pathogen: String,
    pub gene: String,
    pub records: usize,
    pub unique_sequences: usize,
    pub analysis_grade: usize,
    pub earliest: Option<String>,
    pub latest: Option<String>,
    /// Share with day-level collection dates. Below ~0.5, monthly and quarterly
    /// trends are not worth plotting.
    pub day_precision_fraction: f64,
    /// Share with no resolvable state. Geographic claims are unreliable above
    /// about 0.2.
    pub missing_state_fraction: f64,
    pub unclassified_fraction: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct SearchResponse {
    pub records: Vec<RecordSummary>,
    pub context: ResultContext,
    /// True when `limit` truncated the result, so the caller does not read a
    /// capped list as the complete picture.
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RecordSummary {
    pub accession: String,
    pub strain_name: Option<String>,
    pub collected: Option<String>,
    pub date_precision: Option<String>,
    pub country: Option<String>,
    pub state: Option<String>,
    pub host: Option<String>,
    pub lineage: Option<String>,
    pub lineage_support: Option<f64>,
    pub rflp: Option<String>,
    pub length: usize,
    pub analysis_grade: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct AggregateResponse {
    pub rows: Vec<AggregateRow>,
    pub context: ResultContext,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct AggregateRow {
    /// Dimension values in the order they were requested.
    pub keys: Vec<String>,
    pub n: usize,
    pub proportion: Option<f64>,
    /// Wilson interval on the proportion. A lineage at 3/5 sequences is not
    /// "60% of circulating virus", and the interval is how the UI stops that
    /// sentence from being written.
    pub ci95: Option<[f64; 2]>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ClassifyRequest {
    /// FASTA text, or accessions already present in the corpus.
    pub fasta: Option<String>,
    #[serde(default)]
    pub accessions: Vec<String>,
    pub pathogen: String,
    pub gene: String,
    /// Country of origin. Required for swine IAV, where the US and European
    /// nomenclatures are different systems and guessing silently is how a
    /// European genotype ends up on an Iowa sequence.
    pub country: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ClassifyResponse {
    pub calls: Vec<ClassifyCall>,
    pub scheme: String,
    pub scheme_version: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct ClassifyCall {
    pub id: String,
    pub label: Option<String>,
    pub parent_label: Option<String>,
    pub support: f64,
    pub method: String,
    /// Populated instead of `label` when QC failed. A lineage call on a
    /// 40%-covered sequence is a guess wearing a label's clothes.
    pub unclassified_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct JobRequest {
    /// `status`, `result`, `cancel` or `list`.
    pub action: String,
    pub job_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct JobResponse {
    pub jobs: Vec<JobView>,
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct JobView {
    pub id: String,
    pub kind: String,
    pub state: String,
    pub progress: Option<f64>,
    pub message: Option<String>,
    pub estimated_seconds: Option<u64>,
    pub queued_ahead: Option<usize>,
    pub result_ref: Option<String>,
    pub error: Option<String>,
}

/// Returned by any tool whose work was deferred. The model is told to report
/// the estimate and stop, not to poll in a loop.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Accepted {
    pub job_id: String,
    pub estimated_seconds: u64,
    pub queued_ahead: usize,
    pub note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct DivergenceRequest {
    pub pathogen: String,
    pub gene: String,
    pub from: Option<String>,
    pub to: Option<String>,
    #[serde(default)]
    pub states: Vec<String>,
    /// Percentile of the within-lineage distance distribution above which a
    /// sequence is worth a human's attention. 0.99 by default.
    #[serde(default = "default_percentile")]
    pub distance_percentile_threshold: f64,
}

fn default_percentile() -> f64 {
    0.99
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct DivergenceResponse {
    pub findings: Vec<DivergenceFinding>,
    pub context: ResultContext,
    /// Fixed text, always returned, because the single most likely misuse of
    /// this system is reading a screening hit as a discovery.
    pub interpretation: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct DivergenceFinding {
    pub accession: String,
    pub nearest_reference: Option<String>,
    pub nearest_distance: f64,
    pub distance_percentile: f64,
    pub placement_support: Option<f64>,
    pub breaks_monophyly: Option<bool>,
    /// Low p means recombination is a likelier explanation than novelty. PRRSV
    /// recombines readily, and this is the most common benign cause of a
    /// sequence that looks unplaceable.
    pub recombination_p: Option<f64>,
    pub temporal_outlier: Option<bool>,
    pub composite_score: f64,
    /// Plain-language account of what drove the score.
    pub evidence: Vec<String>,
    /// Alternative explanations ranked above or alongside "genuinely new".
    pub alternative_explanations: Vec<String>,
    pub review_state: String,
}

/// Wilson score interval. Used wherever a proportion is reported, because
/// surveillance denominators are small often enough that the naive proportion
/// is misleading most of the time.
pub fn wilson_interval(successes: usize, n: usize) -> Option<[f64; 2]> {
    if n == 0 {
        return None;
    }
    let z = 1.959_963_984_540_054_f64;
    let n = n as f64;
    let p = successes as f64 / n;
    let z2 = z * z;
    let denom = 1.0 + z2 / n;
    let centre = p + z2 / (2.0 * n);
    let margin = z * ((p * (1.0 - p) / n) + z2 / (4.0 * n * n)).sqrt();
    Some([
        ((centre - margin) / denom).max(0.0),
        ((centre + margin) / denom).min(1.0),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_denominators_produce_honestly_wide_intervals() {
        let [lo, hi] = wilson_interval(3, 5).unwrap();
        assert!(lo < 0.30 && hi > 0.85, "3/5 should not read as a firm 60%: [{lo}, {hi}]");
    }

    #[test]
    fn large_denominators_tighten() {
        let [lo, hi] = wilson_interval(600, 1000).unwrap();
        assert!(hi - lo < 0.07, "[{lo}, {hi}]");
        assert!(lo < 0.6 && hi > 0.6);
    }

    #[test]
    fn interval_stays_within_bounds_at_the_extremes() {
        let [lo, hi] = wilson_interval(0, 10).unwrap();
        assert!(lo >= 0.0 && hi <= 1.0 && lo < hi);
        let [lo, hi] = wilson_interval(10, 10).unwrap();
        assert!(lo > 0.6 && (hi - 1.0).abs() < 1e-9);
    }

    #[test]
    fn empty_denominator_has_no_interval() {
        assert!(wilson_interval(0, 0).is_none());
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct NcbiFetchRequest {
    #[serde(default)]
    pub accessions: Vec<String>,
    /// Free-text Entrez term, e.g. `PRRSV ORF5 Iowa 2026[PDAT]`.
    pub term: Option<String>,
    #[serde(default = "default_fetch_limit")]
    pub limit: usize,
}

fn default_fetch_limit() -> usize {
    50
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct NcbiFetchResponse {
    pub records: Vec<RecordSummary>,
    pub fetched: usize,
    /// Records that turned out to already be local. Reported so a user can see
    /// when a live fetch was unnecessary.
    pub already_in_corpus: usize,
    pub staged_for_ingest: usize,
    pub note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct RunPythonRequest {
    pub code: String,
    /// Prior job outputs or corpus exports to bind read-only, by name.
    #[serde(default)]
    pub inputs: Vec<String>,
    pub timeout_seconds: Option<u64>,
}
