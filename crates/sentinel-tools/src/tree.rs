//! FastTree, IQ-TREE 2 and TreeTime.
//!
//! The three are not interchangeable and the choice is cost, not taste:
//!
//! | method   | 500 ORF5 seqs | gives you                                  |
//! |----------|---------------|--------------------------------------------|
//! | FastTree | ~5 s          | topology, no reliable support               |
//! | IQ-TREE  | ~3-10 min     | ML topology, model selection, UFBoot        |
//! | TreeTime | ~30 s on top  | time-scaled tree, clock rate, date outliers |
//!
//! The default is FastTree for anything interactive and IQ-TREE only when the
//! caller asks for support values or is producing a report. Routing every
//! question to IQ-TREE is the single easiest way to make this system feel
//! broken on a small VPS.

use crate::proc::{self, Limits, ProgressSink};
use crate::{Result, ToolError};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use tokio::sync::watch;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TreeMethod {
    /// Approximate ML. Interactive speed; SH-like supports only.
    FastTree,
    /// Full ML with ModelFinder and ultrafast bootstrap.
    IqTree,
}

#[derive(Debug, Clone, Serialize, Deserialize, schemars::JsonSchema)]
pub struct TreeRequest {
    pub method: TreeMethod,
    /// Substitution model. `None` runs ModelFinder (IQ-TREE only), which costs
    /// real time; pin it once for a pathogen/gene and reuse.
    pub model: Option<String>,
    /// Ultrafast bootstrap replicates. IQ-TREE only. 1000 is the usual minimum
    /// for the support values to mean anything.
    pub ufboot: Option<u32>,
    pub outgroup: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Tree {
    pub newick: String,
    pub method: TreeMethod,
    pub model_used: Option<String>,
    pub log_likelihood: Option<f64>,
    pub tool_version: String,
    pub args: Vec<String>,
    pub duration_ms: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

/// Rough wall-clock guess, used to decide whether a request runs inline or is
/// handed back as a job id, and to warn before a caller starts something long.
pub fn estimate_seconds(method: TreeMethod, n_seqs: usize, n_sites: usize, ufboot: bool) -> u64 {
    let n = n_seqs as f64;
    let l = n_sites as f64;
    let base = match method {
        TreeMethod::FastTree => n * n.log2().max(1.0) * l * 2.0e-7,
        TreeMethod::IqTree => n * n.log2().max(1.0) * l * 6.0e-6,
    };
    let mult = if ufboot && method == TreeMethod::IqTree { 2.5 } else { 1.0 };
    (base * mult).ceil().max(1.0) as u64
}

pub async fn build(
    req: &TreeRequest,
    alignment_path: &Path,
    workdir: &Path,
    limits: &Limits,
    cancel: watch::Receiver<bool>,
    progress: Option<ProgressSink>,
) -> Result<Tree> {
    match req.method {
        TreeMethod::FastTree => fasttree(req, alignment_path, limits, cancel, progress).await,
        TreeMethod::IqTree => iqtree(req, alignment_path, workdir, limits, cancel, progress).await,
    }
}

async fn fasttree(
    req: &TreeRequest,
    alignment: &Path,
    limits: &Limits,
    cancel: watch::Receiver<bool>,
    progress: Option<ProgressSink>,
) -> Result<Tree> {
    // Distributions disagree on the binary name; try both before giving up.
    let tool: &'static str = if which("FastTree").await { "FastTree" } else { "fasttree" };
    let args = vec!["-nt".to_string(), "-gtr".to_string(), "-gamma".to_string(),
                    alignment.display().to_string()];
    let version = proc::version_of(tool, "-expert").await.unwrap_or_else(|_| "unknown".into());
    let out = proc::run(tool, &args, limits, cancel, progress).await?;

    let mut warnings = vec![];
    if req.ufboot.is_some() {
        warnings.push(
            "FastTree does not compute ultrafast bootstrap; the requested replicates were ignored. \
             Its local support values are SH-like and are not comparable to IQ-TREE UFBoot."
                .to_string(),
        );
    }

    Ok(Tree {
        newick: out.stdout.trim().to_string(),
        method: TreeMethod::FastTree,
        model_used: Some("GTR+G (fixed)".into()),
        log_likelihood: None,
        tool_version: version,
        args,
        duration_ms: out.duration_ms,
        warnings,
    })
}

async fn iqtree(
    req: &TreeRequest,
    alignment: &Path,
    workdir: &Path,
    limits: &Limits,
    cancel: watch::Receiver<bool>,
    progress: Option<ProgressSink>,
) -> Result<Tree> {
    let tool: &'static str = if which("iqtree2").await { "iqtree2" } else { "iqtree" };
    let prefix = workdir.join("iqtree");

    let mut args = vec![
        "-s".to_string(), alignment.display().to_string(),
        "-T".to_string(), limits.threads.to_string(),
        "--prefix".to_string(), prefix.display().to_string(),
        "-redo".to_string(),
    ];
    match &req.model {
        Some(m) => { args.push("-m".into()); args.push(m.clone()); }
        None => { args.push("-m".into()); args.push("MFP".into()); }
    }
    if let Some(b) = req.ufboot {
        args.push("-B".into());
        args.push(b.to_string());
    }
    if let Some(o) = &req.outgroup {
        args.push("-o".into());
        args.push(o.clone());
    }

    let version = proc::version_of(tool, "--version").await?;
    let out = proc::run(tool, &args, limits, cancel, progress).await?;

    let treefile = PathBuf::from(format!("{}.treefile", prefix.display()));
    let newick = tokio::fs::read_to_string(&treefile).await.map_err(|_| ToolError::Failed {
        tool,
        code: 0,
        stderr: format!("iqtree reported success but {} is missing", treefile.display()),
    })?;

    let log = tokio::fs::read_to_string(format!("{}.log", prefix.display()))
        .await
        .unwrap_or_default();

    let mut warnings = vec![];
    if req.ufboot.is_none() {
        warnings.push(
            "No bootstrap replicates were requested, so branch support is unknown. \
             Do not read clade membership off this tree as if it were supported."
                .to_string(),
        );
    }

    Ok(Tree {
        newick: newick.trim().to_string(),
        method: TreeMethod::IqTree,
        model_used: parse_best_model(&log).or_else(|| req.model.clone()),
        log_likelihood: parse_log_likelihood(&log),
        tool_version: version,
        args,
        duration_ms: out.duration_ms,
        warnings,
    })
}

fn parse_best_model(log: &str) -> Option<String> {
    log.lines()
        .find(|l| l.contains("Best-fit model"))
        .and_then(|l| l.split(':').nth(1))
        .map(|s| s.split("chosen").next().unwrap_or(s).trim().to_string())
        .filter(|s| !s.is_empty())
}

fn parse_log_likelihood(log: &str) -> Option<f64> {
    log.lines()
        .filter(|l| l.contains("BEST SCORE FOUND") || l.contains("Log-likelihood of the tree"))
        .last()
        .and_then(|l| {
            l.split_whitespace()
                .filter_map(|t| t.trim_end_matches(['(', ')', ',']).parse::<f64>().ok())
                .find(|v| *v < 0.0)
        })
}

// ---------------------------------------------------------------------------
// TreeTime
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TimeTree {
    pub newick: String,
    /// Substitutions per site per year.
    pub clock_rate: Option<f64>,
    pub clock_r_squared: Option<f64>,
    /// Tips whose genetic divergence is inconsistent with their stated date.
    /// Usually a metadata error rather than biology, which is exactly why they
    /// are reported instead of dropped.
    pub date_outliers: Vec<String>,
    pub tool_version: String,
    pub args: Vec<String>,
    pub duration_ms: u64,
    pub warnings: Vec<String>,
}

pub async fn time_tree(
    newick_path: &Path,
    alignment_path: &Path,
    dates_csv_path: &Path,
    workdir: &Path,
    limits: &Limits,
    cancel: watch::Receiver<bool>,
    progress: Option<ProgressSink>,
) -> Result<TimeTree> {
    const TOOL: &str = "treetime";
    let outdir = workdir.join("treetime");
    let args = vec![
        "--tree".to_string(), newick_path.display().to_string(),
        "--aln".to_string(), alignment_path.display().to_string(),
        "--dates".to_string(), dates_csv_path.display().to_string(),
        "--outdir".to_string(), outdir.display().to_string(),
        // Reroot to maximise temporal signal and mark, rather than silently
        // remove, tips that break the clock.
        "--reroot".to_string(), "best".to_string(),
        "--clock-filter".to_string(), "3".to_string(),
        "--keep-polytomies".to_string(),
    ];

    let version = proc::version_of(TOOL, "--version").await?;
    let out = proc::run(TOOL, &args, limits, cancel, progress).await?;

    let newick = tokio::fs::read_to_string(outdir.join("timetree.nexus"))
        .await
        .or(tokio::fs::read_to_string(outdir.join("divergence_tree.nexus")).await)
        .unwrap_or_default();

    let combined = format!("{}\n{}", out.stdout, out.stderr);
    let clock_rate = parse_labeled_float(&combined, "rate:");
    let r2 = parse_labeled_float(&combined, "r^2:");

    let mut warnings = vec![];
    if r2.is_some_and(|v| v < 0.3) {
        warnings.push(format!(
            "Weak temporal signal (r^2 = {:.2}). Divergence dates from this tree are not \
             trustworthy; treat the time axis as decorative.",
            r2.unwrap()
        ));
    }

    Ok(TimeTree {
        newick,
        clock_rate,
        clock_r_squared: r2,
        date_outliers: parse_outliers(&combined),
        tool_version: version,
        args,
        duration_ms: out.duration_ms,
        warnings,
    })
}

fn parse_labeled_float(text: &str, label: &str) -> Option<f64> {
    text.lines().find(|l| l.contains(label)).and_then(|l| {
        l.split(label).nth(1)?.split_whitespace().next()?.trim_matches(',').parse().ok()
    })
}

fn parse_outliers(text: &str) -> Vec<String> {
    text.lines()
        .filter(|l| l.contains("outlier") || l.contains("Excluding"))
        .filter_map(|l| l.split_whitespace().last().map(str::to_string))
        .collect()
}

async fn which(bin: &str) -> bool {
    tokio::process::Command::new(bin)
        .arg("--version")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .await
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iqtree_is_budgeted_far_above_fasttree() {
        let ft = estimate_seconds(TreeMethod::FastTree, 500, 603, false);
        let iq = estimate_seconds(TreeMethod::IqTree, 500, 603, true);
        assert!(iq > ft * 10, "fasttree {ft}s vs iqtree {iq}s");
    }

    #[test]
    fn estimates_grow_with_cohort_size() {
        let small = estimate_seconds(TreeMethod::IqTree, 100, 603, false);
        let big = estimate_seconds(TreeMethod::IqTree, 5000, 603, false);
        assert!(big > small * 10);
    }

    #[test]
    fn best_model_parsed_from_log() {
        let log = "Akaike...\nBest-fit model: GTR+F+I+G4 chosen according to BIC\nmore";
        assert_eq!(parse_best_model(log).as_deref(), Some("GTR+F+I+G4"));
    }

    #[test]
    fn log_likelihood_parsed() {
        let log = "BEST SCORE FOUND : -12345.678";
        assert_eq!(parse_log_likelihood(log), Some(-12345.678));
    }

    #[test]
    fn clock_rate_parsed() {
        let t = "--rate:\t4.5e-3\nr^2: 0.82";
        assert_eq!(parse_labeled_float(t, "rate:"), Some(0.0045));
        assert_eq!(parse_labeled_float(t, "r^2:"), Some(0.82));
    }
}
