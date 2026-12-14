//! The local corpus.
//!
//! The design this replaces queried NCBI E-utilities on every question. That
//! cannot answer the questions it set out to answer: "what changed since last
//! quarter" over twenty years of records is tens of thousands of fetches, at
//! three requests a second, against a service that rate-limits you and returns
//! un-normalised free text. It is also not reproducible, because the answer
//! changes underneath you between runs.
//!
//! So the corpus is ingested once, normalised on the way in, versioned as
//! snapshots, and queried locally. A twenty-year lineage-frequency query becomes
//! a single scan of a columnar table measured in milliseconds.

pub mod query;
pub mod schema;

#[cfg(feature = "duckdb-backend")]
pub mod db;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("query rejected: {0}")]
    InvalidQuery(String),
    #[error("corpus has no data for {pathogen}/{gene}; run `sentinel ingest` first")]
    EmptyCorpus { pathogen: String, gene: String },
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

pub type Result<T> = std::result::Result<T, StoreError>;
