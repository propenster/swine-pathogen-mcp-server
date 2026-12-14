//! Wrappers for the external phylogenetics binaries, plus the job model that
//! keeps them from taking the server down with them.
//!
//! MAFFT, IQ-TREE and TreeTime are minutes-to-hours processes with unbounded
//! memory appetite on a bad input. Nothing here runs inside a request handler:
//! every invocation becomes a [`job::Job`] with a wall-clock limit, a memory
//! limit, captured output, a cancellation path and a content-addressed cache
//! entry.

pub mod align;
pub mod cache;
pub mod job;
pub mod proc;
pub mod tree;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum ToolError {
    #[error("{tool} is not installed or not on PATH")]
    NotInstalled { tool: &'static str },
    #[error("{tool} exited with status {code}: {stderr}")]
    Failed { tool: &'static str, code: i32, stderr: String },
    #[error("{tool} exceeded its {limit_s}s time limit and was terminated")]
    Timeout { tool: &'static str, limit_s: u64 },
    #[error("{tool} exceeded its {limit_mb} MB memory limit and was terminated")]
    OutOfMemory { tool: &'static str, limit_mb: u64 },
    #[error("job was cancelled")]
    Cancelled,
    #[error("refusing to run {tool} on {n} sequences (limit {max}); narrow the cohort first")]
    CohortTooLarge { tool: &'static str, n: usize, max: usize },
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Core(#[from] sentinel_core::CoreError),
}

pub type Result<T> = std::result::Result<T, ToolError>;
