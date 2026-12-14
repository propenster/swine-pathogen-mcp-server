//! Domain model for swine pathogen genomic surveillance.
//!
//! Everything here is deliberately free of I/O. The hard-won value in this crate
//! is in [`normalize`] (GenBank metadata is far messier than it looks) and in
//! [`taxonomy`] (the lineage/clade nomenclatures are specific, versioned, and
//! easy to get subtly wrong).

pub mod fasta;
pub mod normalize;
pub mod provenance;
pub mod record;
pub mod taxonomy;

pub use record::{Pathogen, Segment, SequenceRecord};

use thiserror::Error;

#[derive(Debug, Error)]
pub enum CoreError {
    #[error("invalid FASTA: {0}")]
    Fasta(String),
    #[error("unknown pathogen/gene combination: {pathogen}/{gene}")]
    UnknownTarget { pathogen: String, gene: String },
    #[error("sequence {id} failed QC: {reason}")]
    QualityControl { id: String, reason: String },
}

pub type Result<T> = std::result::Result<T, CoreError>;
