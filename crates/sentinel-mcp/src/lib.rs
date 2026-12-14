//! The MCP surface.
//!
//! ## Tool design
//!
//! The spec this replaces had twelve narrow tools — one per pathogen per
//! operation — and expected the model to chain four or five of them per
//! question. That multiplies the per-call failure rate and burns a round trip
//! each time. Here the same capability is nine tools, split by *kind of work*
//! rather than by pathogen, with the pathogen as a parameter:
//!
//! - `corpus_coverage`  — what the corpus actually holds. Call this first.
//! - `corpus_search`    — records matching a filter.
//! - `corpus_aggregate` — counts and proportions over one or two dimensions.
//!                        Replaces lineage_distribution, clade_distribution and
//!                        compare_periods, which were the same GROUP BY.
//! - `classify`         — lineage/clade assignment for submitted sequences.
//! - `align`            — MAFFT.
//! - `build_tree`       — FastTree or IQ-TREE.
//! - `time_tree`        — TreeTime.
//! - `screen_divergence`— the honest replacement for `flag_novel_*`.
//! - `job`              — status, result, cancel, list.
//!
//! `surveillance_report` is deliberately *not* an MCP tool. Chaining five steps
//! is a fixed pipeline, and a fixed pipeline belongs in Rust where it is
//! deterministic, cached and testable — not in a model's context window where
//! it is none of those. The API exposes it as one endpoint.

pub mod server;
pub mod types;

pub use server::SentinelServer;
