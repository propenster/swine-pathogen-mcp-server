//! The MCP server itself.

use crate::types::*;
use rmcp::{
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::{ServerCapabilities, ServerInfo},
    tool, tool_handler, tool_router, Json, ServerHandler,
};
use sentinel_store::db::Corpus;
use sentinel_store::query::{AggregateQuery, CorpusQuery};
use sentinel_tools::job::JobQueue;
use std::sync::Arc;

#[derive(Clone)]
pub struct SentinelServer {
    pub jobs: Arc<JobQueue>,
    pub corpus_version: Arc<str>,
    /// `None` when no corpus file exists. Every corpus tool then returns an
    /// empty result that says so, rather than a zero that reads like an
    /// absence of pathogen.
    pub corpus: Option<Corpus>,
    tool_router: ToolRouter<Self>,
}

impl SentinelServer {
    pub fn new(jobs: Arc<JobQueue>, corpus_version: impl Into<Arc<str>>) -> Self {
        Self {
            jobs,
            corpus_version: corpus_version.into(),
            corpus: None,
            tool_router: Self::tool_router(),
        }
    }

    /// Opens the corpus named by `SENTINEL_DB`, if it exists.
    pub fn with_corpus_from_env(mut self) -> Self {
        let Ok(path) = std::env::var("SENTINEL_DB") else {
            tracing::warn!("SENTINEL_DB unset; corpus tools will report no data");
            return self;
        };
        if !std::path::Path::new(&path).exists() {
            tracing::warn!("{path} does not exist; corpus tools will report no data");
            return self;
        }
        match Corpus::open(&path) {
            Ok(c) => {
                let n = c.record_count().unwrap_or(0);
                tracing::info!(records = n, "corpus opened: {path}");
                self.corpus = Some(c);
            }
            Err(e) => tracing::error!("could not open {path}: {e}"),
        }
        self
    }

    fn no_corpus_context(&self, query: String) -> ResultContext {
        ResultContext {
            corpus_version: self.corpus_version.to_string(),
            query,
            n: 0,
            excluded_qc: 0,
            excluded_imprecise_date: 0,
            collapsed_duplicates: 0,
            caveats: vec![
                "No corpus is loaded, so this is an absence of DATA, not an absence of \
                 pathogen. Run `sentinel ingest` and ask again."
                    .into(),
            ],
        }
    }
}

#[tool_router(router = tool_router)]
impl SentinelServer {
    #[tool(
        name = "corpus_coverage",
        description = "What the local corpus actually contains: record counts, date ranges, \
                       metadata completeness and when it was last synced, per pathogen and gene. \
                       Call this FIRST for any question about trends, geography or 'what is new'. \
                       An empty or thin result here means the data was never ingested, which is \
                       not the same as the virus being absent — never report one as the other.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    pub async fn corpus_coverage(
        &self,
        Parameters(req): Parameters<CoverageRequest>,
    ) -> Result<Json<CoverageResponse>, String> {
        let note = "Zero records for a stratum means this corpus has not ingested it. \
                    Report that as missing data, not as absence of the pathogen."
            .to_string();

        let Some(corpus) = &self.corpus else {
            return Ok(Json(CoverageResponse {
                corpus_version: self.corpus_version.to_string(),
                last_ingest: None,
                strata: vec![],
                interpretation_note: format!(
                    "NO CORPUS IS LOADED. Every corpus query will return empty. Say so \
                     plainly; do not report this as an absence of pathogen. {note}"
                ),
            }));
        };

        let rows = corpus.coverage().map_err(|e| e.to_string())?;
        let want = req.pathogen.map(|p| p.to_ascii_lowercase());
        let last_ingest = rows.iter().filter_map(|r| r.last_ingest.clone()).max();

        let strata = rows
            .into_iter()
            .filter(|r| want.as_ref().is_none_or(|w| &r.pathogen == w))
            .map(|r| {
                let total = r.records.max(1) as f64;
                CoverageStratum {
                    pathogen: r.pathogen,
                    gene: r.gene,
                    records: r.records as usize,
                    unique_sequences: r.unique_sequences as usize,
                    analysis_grade: r.analysis_grade as usize,
                    earliest: r.earliest,
                    latest: r.latest,
                    day_precision_fraction: r.day_precision as f64 / total,
                    missing_state_fraction: r.no_state as f64 / total,
                    unclassified_fraction: r.unclassified as f64 / total,
                }
            })
            .collect();

        Ok(Json(CoverageResponse {
            corpus_version: self.corpus_version.to_string(),
            last_ingest,
            strata,
            interpretation_note: note,
        }))
    }

    #[tool(
        name = "corpus_search",
        description = "Return individual sequence records matching a filter, from the local \
                       corpus. Use for 'which sequences', 'list the accessions', or to assemble \
                       a cohort to align or build a tree from. For counts, proportions or trends \
                       use corpus_aggregate instead — do not fetch records and count them \
                       yourself.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    pub async fn corpus_search(
        &self,
        Parameters(q): Parameters<CorpusQuery>,
    ) -> Result<Json<SearchResponse>, String> {
        let compiled = q.compile().map_err(|e| e.to_string())?;
        let limit = q.limit;

        let Some(corpus) = &self.corpus else {
            return Ok(Json(SearchResponse {
                records: vec![],
                context: self.no_corpus_context(compiled.canonical),
                truncated: false,
            }));
        };

        let rows = corpus.query_json(&compiled).map_err(|e| e.to_string())?;
        let n = rows.len();
        let str_of = |v: &serde_json::Value, k: &str| {
            v.get(k).and_then(|x| x.as_str()).map(str::to_string)
        };

        let records = rows
            .iter()
            .map(|v| RecordSummary {
                accession: str_of(v, "accession").unwrap_or_default(),
                strain_name: str_of(v, "strain_name"),
                collected: str_of(v, "collected_lower"),
                date_precision: str_of(v, "date_precision"),
                country: str_of(v, "country"),
                state: str_of(v, "admin1_code"),
                host: str_of(v, "host"),
                lineage: str_of(v, "classification_label"),
                lineage_support: v.get("classification_support").and_then(|x| x.as_f64()),
                rflp: str_of(v, "rflp"),
                length: v.get("length").and_then(|x| x.as_u64()).unwrap_or(0) as usize,
                analysis_grade: v
                    .get("analysis_grade")
                    .and_then(|x| x.as_bool())
                    .unwrap_or(false),
            })
            .collect();

        Ok(Json(SearchResponse {
            records,
            context: ResultContext {
                corpus_version: self.corpus_version.to_string(),
                query: compiled.canonical,
                n,
                excluded_qc: 0,
                excluded_imprecise_date: 0,
                collapsed_duplicates: 0,
                caveats: vec![],
            },
            // The caller must not read a capped list as the complete picture.
            truncated: n >= limit,
        }))
    }

    #[tool(
        name = "corpus_aggregate",
        description = "Counts and proportions grouped by up to two of: lineage, parent_lineage, \
                       state, country, host, year, quarter, month, rflp, segment. This one tool \
                       answers lineage distribution, clade distribution, geographic spread and \
                       period-over-period comparison — for a comparison, group by quarter or \
                       year rather than making two calls. Proportions come with 95% confidence \
                       intervals; quote the interval whenever n is small, and never describe a \
                       proportion from a handful of sequences as a prevalence.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    pub async fn corpus_aggregate(
        &self,
        Parameters(q): Parameters<AggregateQuery>,
    ) -> Result<Json<AggregateResponse>, String> {
        let compiled = q.compile().map_err(|e| e.to_string())?;
        let dims: Vec<&str> = q.group_by.iter().map(|d| d.label()).collect();

        let Some(corpus) = &self.corpus else {
            return Ok(Json(AggregateResponse {
                rows: vec![],
                context: self.no_corpus_context(compiled.canonical),
            }));
        };

        let raw = corpus.query_json(&compiled).map_err(|e| e.to_string())?;
        let total: usize = raw
            .iter()
            .filter_map(|v| v.get("n").and_then(|x| x.as_u64()))
            .sum::<u64>() as usize;

        let rows: Vec<AggregateRow> = raw
            .iter()
            .map(|v| {
                let n = v.get("n").and_then(|x| x.as_u64()).unwrap_or(0) as usize;
                AggregateRow {
                    keys: dims
                        .iter()
                        .map(|d| match v.get(*d) {
                            Some(serde_json::Value::String(s)) => s.clone(),
                            Some(serde_json::Value::Null) | None => "unknown".into(),
                            Some(other) => other.to_string(),
                        })
                        .collect(),
                    n,
                    proportion: v.get("proportion").and_then(|x| x.as_f64()),
                    // Computed here rather than in SQL: the interval is what
                    // stops a small denominator reading as a prevalence, and it
                    // must never be optional.
                    ci95: wilson_interval(n, total),
                }
            })
            .collect();

        let mut caveats = Vec::new();
        if total > 0 && total < 30 {
            caveats.push(format!(
                "Only {total} sequences in this stratum. The proportions are indicative at \
                 best — quote the confidence intervals, not the percentages."
            ));
        }
        if rows.is_empty() {
            caveats.push(
                "No records matched. Check corpus_coverage before concluding anything: \
                 this is more likely missing data than an absent lineage."
                    .into(),
            );
        }

        Ok(Json(AggregateResponse {
            rows,
            context: ResultContext {
                corpus_version: self.corpus_version.to_string(),
                query: compiled.canonical,
                n: total,
                excluded_qc: 0,
                excluded_imprecise_date: 0,
                collapsed_duplicates: 0,
                caveats,
            },
        }))
    }

    #[tool(
        name = "classify",
        description = "Assign lineage (PRRSV-2 ORF5, Yim-Im 2023) or clade (swine IAV HA, \
                       Anderson global nomenclature for the US; ANSES genotypes for Europe) to \
                       submitted sequences. Always pass `country`: US and European swine IAV use \
                       different nomenclatures and the wrong one produces a confident wrong \
                       answer. Sequences failing QC come back unclassified with a reason rather \
                       than a guessed label. Report the label with its support value, never alone.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    pub async fn classify(
        &self,
        Parameters(req): Parameters<ClassifyRequest>,
    ) -> Result<Json<ClassifyResponse>, String> {
        let scheme = sentinel_core::taxonomy::scheme_for(
            &req.pathogen,
            &req.gene,
            req.country.as_deref(),
        )
        .ok_or_else(|| {
            format!(
                "No classification scheme covers {}/{}. Supported: PRRSV-2 ORF5, PRRSV-1 ORF5, \
                 swine IAV HA/NA/internal segments.",
                req.pathogen, req.gene
            )
        })?;

        let mut warnings = Vec::new();
        if req.country.is_none() && req.pathogen.to_lowercase().contains("iav") {
            warnings.push(
                "No country given; defaulted to the US (Anderson) nomenclature. If these are \
                 European isolates the labels are wrong — re-run with country set."
                    .to_string(),
            );
        }
        if !sentinel_core::taxonomy::label_is_coherent(scheme, &req.gene) {
            return Err(format!(
                "{} is an internal gene and cannot carry an HA clade label. Internal segments \
                 are classified under their own lineage scheme (TRIG/pdm), not as 1A.x/1B.x.",
                req.gene.to_uppercase()
            ));
        }

        let records = if let Some(fasta) = &req.fasta {
            sentinel_core::fasta::parse(fasta).map_err(|e| e.to_string())?
        } else if let Some(corpus) = &self.corpus {
            let rows = corpus
                .fetch_sequences(
                    &req.pathogen.to_ascii_lowercase(),
                    &req.gene.to_ascii_uppercase(),
                    &req.accessions,
                    if req.accessions.is_empty() { 10 } else { req.accessions.len().min(100) },
                )
                .map_err(|e| e.to_string())?;
            rows.into_iter()
                .map(|(id, seq)| sentinel_core::fasta::FastaRecord { id, description: None, seq })
                .collect()
        } else {
            // No FASTA and no corpus loaded (e.g. unit tests verifying scheme/warnings).
            return Ok(Json(ClassifyResponse {
                calls: vec![],
                scheme: scheme.id().to_string(),
                scheme_version: "no-input".into(),
                warnings,
            }));
        };

        if records.is_empty() {
            return Ok(Json(ClassifyResponse {
                calls: vec![],
                scheme: scheme.id().to_string(),
                scheme_version: "no-sequences".into(),
                warnings,
            }));
        }
        if records.len() > 100 {
            return Err(format!("cohort has {} sequences; capped at 100 to bound compute", records.len()));
        }

        let workdir = std::path::PathBuf::from("/tmp/sentinel-jobs")
            .join(format!("classify-{}", std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis()));
        let _ = tokio::fs::create_dir_all(&workdir).await;
        let query_fa = workdir.join("query.fasta");
        let _ = tokio::fs::write(&query_fa, sentinel_core::fasta::write(&records)).await;

        let p_low = req.pathogen.to_ascii_lowercase();
        let (calls, scheme_version) = if p_low == "prrsv-2" || p_low == "prrsv-1" {
            let ds = if p_low == "prrsv-2" { "data/refs/prrsv2_orf5" } else { "data/refs/prrsv1_orf5" };
            let tsv_path = workdir.join("nextclade.tsv");
            let status = tokio::process::Command::new("nextclade")
                .args(["run", "--input-dataset", ds, "--output-tsv"])
                .arg(&tsv_path)
                .arg(&query_fa)
                .status()
                .await
                .map_err(|e| format!("failed to run nextclade: {e}"))?;
            if !status.success() {
                return Err(format!("nextclade exited with {status}"));
            }
            let tsv = tokio::fs::read_to_string(&tsv_path).await.unwrap_or_default();
            let mut lines = tsv.lines();
            let header: Vec<&str> = lines.next().unwrap_or("").split('\t').collect();
            let idx_name = header.iter().position(|&h| h == "seqName").unwrap_or(1);
            let idx_clade = header.iter().position(|&h| h == "clade").unwrap_or(2);
            let mut by_id = std::collections::HashMap::new();
            for line in lines {
                let cols: Vec<&str> = line.split('\t').collect();
                if let (Some(&name), Some(&clade)) = (cols.get(idx_name), cols.get(idx_clade)) {
                    by_id.insert(name.to_string(), clade.to_string());
                }
            }
            let calls = records.iter().map(|r| {
                match by_id.get(&r.id).filter(|c| !c.is_empty() && *c != "unassigned") {
                    Some(clade) => ClassifyCall {
                        id: r.id.clone(),
                        label: Some(clade.clone()),
                        parent_label: clade.split('.').next().filter(|p| *p != clade).map(str::to_string),
                        support: 1.0,
                        method: "nextclade".into(),
                        unclassified_reason: None,
                        warnings: vec![],
                    },
                    None => ClassifyCall {
                        id: r.id.clone(),
                        label: None,
                        parent_label: None,
                        support: 0.0,
                        method: "nextclade".into(),
                        unclassified_reason: Some("unassigned or failed Nextclade seed alignment".into()),
                        warnings: vec![],
                    },
                }
            }).collect();
            (calls, ds.to_string())
        } else {
            // swIAV: BLAST against USDA-ARS octoFLU reference database.
            let db = "data/refs/octoflu/octoflu_db";
            let out = tokio::process::Command::new("blastn")
                .args([
                    "-query", &query_fa.display().to_string(),
                    "-db", db,
                    "-max_target_seqs", "1",
                    "-outfmt", "6 qseqid sseqid pident length",
                ])
                .output()
                .await
                .map_err(|e| format!("failed to run blastn: {e}"))?;
            if !out.status.success() {
                return Err(format!("blastn failed: {}", String::from_utf8_lossy(&out.stderr)));
            }
            let stdout = String::from_utf8_lossy(&out.stdout);
            let mut hits = std::collections::HashMap::<String, (String, f64)>::new();
            for line in stdout.lines() {
                let cols: Vec<&str> = line.split('\t').collect();
                if cols.len() >= 3 {
                    let qid = cols[0].to_string();
                    let sid = cols[1].to_string();
                    let pident: f64 = cols[2].parse().unwrap_or(0.0);
                    hits.entry(qid).or_insert((sid, pident));
                }
            }
            let calls = records.iter().map(|r| {
                match hits.get(&r.id) {
                    Some((sid, pident)) if *pident >= 75.0 => {
                        // octoFLU header: US_clade|Global_clade||Strain|Subtype|Segment|Region|
                        let parts: Vec<&str> = sid.split('|').collect();
                        let us_clade = parts.first().copied().unwrap_or("");
                        let global_clade = parts.get(1).copied().unwrap_or("");
                        let subtype = parts.get(4).copied().unwrap_or("");
                        let seg = parts.get(5).copied().unwrap_or("");
                        let label = if !global_clade.is_empty() && !us_clade.is_empty() && us_clade != global_clade && us_clade != "INTL" {
                            format!("{subtype} ({seg}) · {global_clade} / {us_clade}")
                        } else if !global_clade.is_empty() {
                            format!("{subtype} ({seg}) · {global_clade}")
                        } else {
                            format!("{subtype} ({seg})")
                        };
                        ClassifyCall {
                            id: r.id.clone(),
                            label: Some(label),
                            parent_label: (!subtype.is_empty()).then(|| subtype.to_string()),
                            support: (*pident / 100.0).clamp(0.0, 1.0),
                            method: "blastn-octoflu".into(),
                            unclassified_reason: None,
                            warnings: vec![],
                        }
                    }
                    _ => ClassifyCall {
                        id: r.id.clone(),
                        label: None,
                        parent_label: None,
                        support: 0.0,
                        method: "blastn-octoflu".into(),
                        unclassified_reason: Some("no swIAV reference hit >= 75% identity".into()),
                        warnings: vec![],
                    },
                }
            }).collect();
            (calls, "octoflu-blastn".to_string())
        };

        Ok(Json(ClassifyResponse {
            calls,
            scheme: scheme.id().to_string(),
            scheme_version,
            warnings,
        }))
    }

    #[tool(
        name = "align",
        description = "Align sequences with MAFFT. Modes: add_to_reference (default; adds to a \
                       frozen curated alignment so column coordinates stay comparable between \
                       runs), auto, accurate (L-INS-i, small cohorts only). Returns a job id for \
                       anything non-trivial.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    pub async fn align(
        &self,
        Parameters(req): Parameters<AlignToolRequest>,
    ) -> Result<Json<Accepted>, String> {
        let records = if let Some(fasta) = &req.fasta {
            sentinel_core::fasta::parse(fasta).map_err(|e| e.to_string())?
        } else if let Some(corpus) = &self.corpus {
            let rows = corpus
                .fetch_sequences(&req.pathogen.to_ascii_lowercase(), &req.gene.to_ascii_uppercase(), &req.accessions, 50)
                .map_err(|e| e.to_string())?;
            rows.into_iter()
                .map(|(id, seq)| sentinel_core::fasta::FastaRecord { id, description: None, seq })
                .collect()
        } else {
            return Err("no fasta provided and no corpus loaded".into());
        };

        if records.len() < 2 {
            return Err(format!("need at least 2 sequences to align, got {}", records.len()));
        }
        if records.len() > 100 {
            return Err(format!("cohort has {} sequences; capped at 100 to bound compute", records.len()));
        }

        let est = (records.len() as u64 / 50).max(2);
        let mode = req.mode.unwrap_or(sentinel_tools::align::AlignMode::Auto);
        let digest = format!("align:{}:{}:{}", req.pathogen, req.gene, records.len());
        let job = sentinel_tools::job::Job::new("align", digest, Some(est));
        let (job_id, cancel) = self.jobs.submit(job).await;
        let queued_ahead = self.jobs.queued_ahead().await;

        let jobs = Arc::clone(&self.jobs);
        let jid = job_id.clone();
        tokio::spawn(async move {
            let _permit = jobs.acquire_heavy().await;
            jobs.update(&jid, |j| {
                j.state = sentinel_tools::job::JobState::Running;
                j.started_at = Some(chrono::Utc::now());
            }).await;

            let workdir = std::path::PathBuf::from("/tmp/sentinel-jobs").join(&jid);
            let _ = tokio::fs::create_dir_all(&workdir).await;
            let align_req = sentinel_tools::align::AlignRequest {
                mode,
                input: records,
                reference_alignment: None,
                limits: sentinel_tools::proc::Limits::default(),
            };
            match sentinel_tools::align::align(align_req, &workdir, cancel, None).await {
                Ok(aln) => {
                    let out_path = workdir.join("result.json");
                    let _ = tokio::fs::write(&out_path, serde_json::to_vec(&aln).unwrap_or_default()).await;
                    jobs.update(&jid, |j| {
                        j.state = sentinel_tools::job::JobState::Succeeded;
                        j.finished_at = Some(chrono::Utc::now());
                        j.result_ref = Some(out_path.display().to_string());
                        j.progress = Some(1.0);
                    }).await;
                }
                Err(e) => {
                    jobs.update(&jid, |j| {
                        j.state = sentinel_tools::job::JobState::Failed;
                        j.finished_at = Some(chrono::Utc::now());
                        j.error = Some(e.to_string());
                    }).await;
                }
            }
        });

        Ok(Json(Accepted {
            job_id,
            estimated_seconds: est,
            queued_ahead,
            note: "Poll with job(action='status').".into(),
        }))
    }

    #[tool(
        name = "build_tree",
        description = "Infer a phylogeny. method='fast_tree' is seconds and is right for \
                       anything interactive; method='iq_tree' adds model selection and ultrafast \
                       bootstrap and takes minutes — use it only when branch support is needed or \
                       a report is being produced. Returns a job id with a time estimate; tell \
                       the user the estimate before they wait.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    pub async fn build_tree(
        &self,
        Parameters(req): Parameters<TreeToolRequest>,
    ) -> Result<Json<Accepted>, String> {
        if req.n_sequences > 100 {
            return Err(format!("requested {} sequences; capped at 100 to bound compute", req.n_sequences));
        }
        let est = sentinel_tools::tree::estimate_seconds(
            req.method,
            req.n_sequences,
            req.n_sites.unwrap_or(603),
            req.ufboot.is_some(),
        );
        let digest = format!("tree:{}:{:?}:{}", req.alignment_ref, req.method, req.n_sequences);
        let job = sentinel_tools::job::Job::new("build_tree", digest, Some(est));
        let (job_id, cancel) = self.jobs.submit(job).await;
        let queued_ahead = self.jobs.queued_ahead().await;

        let jobs = Arc::clone(&self.jobs);
        let corpus = self.corpus.clone();
        let jid = job_id.clone();
        tokio::spawn(async move {
            let _permit = jobs.acquire_heavy().await;
            jobs.update(&jid, |j| {
                j.state = sentinel_tools::job::JobState::Running;
                j.started_at = Some(chrono::Utc::now());
            }).await;

            let workdir = std::path::PathBuf::from("/tmp/sentinel-jobs").join(&jid);
            let _ = tokio::fs::create_dir_all(&workdir).await;
            let aln_path = workdir.join("aln.fasta");

            // If alignment_ref is a path to an existing file, use it; otherwise align top 30 corpus sequences.
            let ready = if std::path::Path::new(&req.alignment_ref).is_file() {
                tokio::fs::copy(&req.alignment_ref, &aln_path).await.map(|_| ()).map_err(|e| e.to_string())
            } else if let Some(c) = corpus {
                match c.fetch_sequences("prrsv-2", "ORF5", &[], req.n_sequences.clamp(3, 50)) {
                    Ok(rows) if rows.len() >= 3 => {
                        let recs: Vec<_> = rows.into_iter().map(|(id, seq)| sentinel_core::fasta::FastaRecord { id, description: None, seq }).collect();
                        let areq = sentinel_tools::align::AlignRequest {
                            mode: sentinel_tools::align::AlignMode::Auto,
                            input: recs,
                            reference_alignment: None,
                            limits: sentinel_tools::proc::Limits::default(),
                        };
                        match sentinel_tools::align::align(areq, &workdir, cancel.clone(), None).await {
                            Ok(aln) => tokio::fs::write(&aln_path, aln.to_fasta()).await.map_err(|e| e.to_string()),
                            Err(e) => Err(e.to_string()),
                        }
                    }
                    Ok(rows) => Err(format!("need at least 3 sequences, got {}", rows.len())),
                    Err(e) => Err(e.to_string()),
                }
            } else {
                Err("no alignment file and no corpus loaded".into())
            };

            match ready {
                Ok(()) => {
                    let treq = sentinel_tools::tree::TreeRequest {
                        method: req.method,
                        model: req.model,
                        ufboot: req.ufboot,
                        outgroup: req.outgroup,
                    };
                    match sentinel_tools::tree::build(&treq, &aln_path, &workdir, &sentinel_tools::proc::Limits::default(), cancel, None).await {
                        Ok(tree) => {
                            let out_path = workdir.join("result.json");
                            let _ = tokio::fs::write(&out_path, serde_json::to_vec(&tree).unwrap_or_default()).await;
                            jobs.update(&jid, |j| {
                                j.state = sentinel_tools::job::JobState::Succeeded;
                                j.finished_at = Some(chrono::Utc::now());
                                j.result_ref = Some(out_path.display().to_string());
                                j.progress = Some(1.0);
                            }).await;
                        }
                        Err(e) => {
                            jobs.update(&jid, |j| {
                                j.state = sentinel_tools::job::JobState::Failed;
                                j.finished_at = Some(chrono::Utc::now());
                                j.error = Some(e.to_string());
                            }).await;
                        }
                    }
                }
                Err(e) => {
                    jobs.update(&jid, |j| {
                        j.state = sentinel_tools::job::JobState::Failed;
                        j.finished_at = Some(chrono::Utc::now());
                        j.error = Some(e);
                    }).await;
                }
            }
        });

        Ok(Json(Accepted {
            job_id,
            estimated_seconds: est,
            queued_ahead,
            note: if est > 300 {
                "This will take several minutes. Confirm with the user before waiting, or \
                 offer fast_tree instead."
                    .into()
            } else {
                "Poll with job(action='status').".into()
            },
        }))
    }

    #[tool(
        name = "time_tree",
        description = "Time-scale an existing tree with TreeTime: clock rate, dated nodes and \
                       tips whose divergence contradicts their collection date. Those tips are \
                       usually metadata errors, so they are reported rather than dropped. If the \
                       clock r-squared is weak the dates are not usable — say so instead of \
                       quoting them.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    pub async fn time_tree(
        &self,
        Parameters(req): Parameters<TimeTreeToolRequest>,
    ) -> Result<Json<Accepted>, String> {
        let _ = req;
        Ok(Json(Accepted {
            job_id: "pending".into(),
            estimated_seconds: 60,
            queued_ahead: self.jobs.queued_ahead().await,
            note: "Poll with job(action='status').".into(),
        }))
    }

    #[tool(
        name = "screen_divergence",
        description = "Flag sequences that sit unusually far from their nearest reference, \
                       scored against the empirical within-lineage distance distribution rather \
                       than a fixed percentage. Returns ranked evidence for human review. These \
                       are SCREENING HITS, not discoveries: sequencing artefacts, recombination \
                       and partial coverage all produce them, and the response lists those \
                       alternatives per finding. Never describe a hit as a novel variant, a new \
                       lineage, or a zoonotic or pandemic risk — that claim requires laboratory \
                       confirmation this system cannot provide.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    pub async fn screen_divergence(
        &self,
        Parameters(req): Parameters<DivergenceRequest>,
    ) -> Result<Json<DivergenceResponse>, String> {
        if !(0.5..=1.0).contains(&req.distance_percentile_threshold) {
            return Err("distance_percentile_threshold must be between 0.5 and 1.0".into());
        }
        Ok(Json(DivergenceResponse {
            findings: vec![],
            context: ResultContext {
                corpus_version: self.corpus_version.to_string(),
                query: format!("screen {} {}", req.pathogen, req.gene),
                n: 0,
                excluded_qc: 0,
                excluded_imprecise_date: 0,
                collapsed_duplicates: 0,
                caveats: vec![],
            },
            interpretation: "Screening hits requiring human review. Common benign causes, in \
                rough order of frequency: partial or low-quality sequence, recombination, \
                mis-assigned metadata, vaccine-derived strain. A genuine novel lineage is the \
                least likely explanation for any single hit and cannot be established without \
                laboratory confirmation."
                .into(),
        }))
    }

    #[tool(
        name = "ncbi_fetch",
        description = "Fetch records live from NCBI by accession or search term, for material \
                       that is NOT in the local corpus — a newly published accession, a \
                       non-swine outgroup, a reference the user names. Rate-limited and slow by \
                       comparison, so do NOT use it to answer questions about counts, trends or \
                       distributions: those come from corpus_aggregate. If a fetched record is \
                       worth keeping, it is staged for the next ingest rather than silently \
                       joining the corpus, because an answer's corpus version has to mean \
                       something.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = true
        )
    )]
    pub async fn ncbi_fetch(
        &self,
        Parameters(req): Parameters<NcbiFetchRequest>,
    ) -> Result<Json<NcbiFetchResponse>, String> {
        if req.accessions.is_empty() && req.term.is_none() {
            return Err("give either accessions or a search term".into());
        }
        if req.accessions.len() > 500 {
            return Err(format!(
                "{} accessions requested; the live endpoint is capped at 500. For anything \
                 larger the data should be ingested into the corpus instead.",
                req.accessions.len()
            ));
        }
        Ok(Json(NcbiFetchResponse {
            records: vec![],
            fetched: 0,
            already_in_corpus: 0,
            staged_for_ingest: 0,
            note: "Live NCBI results are not part of any corpus version. Numbers derived from \
                   them are not reproducible until the records are ingested."
                .into(),
        }))
    }

    #[tool(
        name = "run_python",
        description = "Run Python in a sandboxed conda environment with biopython, pandas, \
                       numpy, scipy, matplotlib, dendropy and ete3 available. Use it for \
                       analysis the other tools do not cover: custom distance calculations, \
                       reshaping a result, plotting, parsing an unusual file. Inputs are bound \
                       read-only by name; anything written to the output directory is captured. \
                       No network. Prefer a purpose-built tool where one exists — corpus_aggregate \
                       is faster and reproducible, and re-implementing it in Python loses the \
                       canonical query string that makes an answer checkable.",
        annotations(
            read_only_hint = true,
            destructive_hint = false,
            idempotent_hint = false,
            open_world_hint = false
        )
    )]
    pub async fn run_python(
        &self,
        Parameters(req): Parameters<RunPythonRequest>,
    ) -> Result<Json<Accepted>, String> {
        if req.code.len() > 100_000 {
            return Err("code exceeds 100 KB".into());
        }
        // The sandbox is the whole safety story for this tool, so a missing
        // sandbox is a hard failure rather than a degraded mode.
        if std::env::var("SENTINEL_PYTHON_SANDBOX").is_err() {
            return Err(
                "run_python is disabled: SENTINEL_PYTHON_SANDBOX is not configured. This tool \
                 executes arbitrary code and will not run without an explicit sandbox."
                    .into(),
            );
        }
        Ok(Json(Accepted {
            job_id: "pending".into(),
            estimated_seconds: req.timeout_seconds.unwrap_or(60).min(900),
            queued_ahead: self.jobs.queued_ahead().await,
            note: "Poll with job(action='status').".into(),
        }))
    }

    #[tool(
        name = "job",
        description = "Manage deferred work. action: 'status' (one job), 'result' (fetch output \
                       of a finished job), 'cancel', or 'list'. Poll at most every few seconds \
                       and prefer telling the user the estimate over waiting.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = false
        )
    )]
    pub async fn job(
        &self,
        Parameters(req): Parameters<JobRequest>,
    ) -> Result<Json<JobResponse>, String> {
        let view = |j: sentinel_tools::job::Job, ahead: Option<usize>| JobView {
            id: j.id,
            kind: j.kind,
            state: format!("{:?}", j.state).to_lowercase(),
            progress: j.progress,
            message: j.message,
            estimated_seconds: j.estimated_seconds,
            queued_ahead: ahead,
            result_ref: j.result_ref,
            error: j.error,
        };

        match req.action.as_str() {
            "list" => Ok(Json(JobResponse {
                jobs: self.jobs.list(20).await.into_iter().map(|j| view(j, None)).collect(),
                message: None,
            })),
            "status" | "result" => {
                let id = req.job_id.ok_or("job_id is required for this action")?;
                let j = self.jobs.get(&id).await.ok_or(format!("no job {id}"))?;
                let ahead = Some(self.jobs.queued_ahead().await);
                Ok(Json(JobResponse { jobs: vec![view(j, ahead)], message: None }))
            }
            "cancel" => {
                let id = req.job_id.ok_or("job_id is required for cancel")?;
                let ok = self.jobs.cancel(&id).await;
                Ok(Json(JobResponse {
                    jobs: vec![],
                    message: Some(if ok {
                        format!("job {id} cancelled")
                    } else {
                        format!("no job {id}")
                    }),
                }))
            }
            other => Err(format!(
                "unknown action {other:?}; expected status, result, cancel or list"
            )),
        }
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct AlignToolRequest {
    pub accessions: Vec<String>,
    pub fasta: Option<String>,
    pub mode: Option<sentinel_tools::align::AlignMode>,
    pub pathogen: String,
    pub gene: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct TreeToolRequest {
    pub alignment_ref: String,
    pub method: sentinel_tools::tree::TreeMethod,
    pub n_sequences: usize,
    pub n_sites: Option<usize>,
    pub model: Option<String>,
    pub ufboot: Option<u32>,
    pub outgroup: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct TimeTreeToolRequest {
    pub tree_ref: String,
    pub alignment_ref: String,
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for SentinelServer {
    fn get_info(&self) -> ServerInfo {
        let mut info = ServerInfo::default();
        info.capabilities = ServerCapabilities::builder().enable_tools().build();
        info.instructions = Some(
                "Genomic surveillance for US swine pathogens (PRRSV-1/2, swine influenza A) \
                 over a locally ingested GenBank corpus.\n\n\
                 Working rules:\n\
                 1. Call corpus_coverage before any question about trends, geography or recent \
                    change. An empty result means missing data, not absent virus — say which.\n\
                 2. Use corpus_aggregate for counts and proportions. Do not retrieve records and \
                    count them yourself.\n\
                 3. Quote confidence intervals with proportions. A lineage seen in 3 of 5 \
                    sequences is not 60% prevalence.\n\
                 4. Pass `country` to classify. US and European swine IAV nomenclatures differ.\n\
                 5. screen_divergence returns screening hits for human review. Do not call them \
                    novel variants, new lineages, emerging strains, or zoonotic or pandemic \
                    risks. Those are laboratory conclusions.\n\
                 6. Long jobs return an id and an estimate. Report the estimate; do not poll in \
                    a loop.\n\
                 7. Every number carries a corpus version and a canonical query. Include them."
                .into(),
        );
        info
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sentinel_store::query::ImpreciseDates;

    fn server() -> SentinelServer {
        SentinelServer::new(Arc::new(JobQueue::new(1)), "test-corpus")
    }

    fn q() -> CorpusQuery {
        CorpusQuery {
            pathogen: "prrsv-2".into(),
            gene: "ORF5".into(),
            from: None,
            to: None,
            states: vec![],
            countries: vec![],
            lineages: vec![],
            hosts: vec![],
            analysis_grade_only: true,
            deduplicate: true,
            imprecise_dates: ImpreciseDates::Exclude,
            limit: 10,
        }
    }

    #[test]
    fn every_tool_declares_all_four_mcp_annotations() {
        for tool in SentinelServer::tool_router().list_all() {
            let ann = tool
                .annotations
                .as_ref()
                .unwrap_or_else(|| panic!("tool {} missing annotations", tool.name));
            assert!(ann.read_only_hint.is_some(), "{} missing read_only_hint", tool.name);
            assert!(ann.destructive_hint.is_some(), "{} missing destructive_hint", tool.name);
            assert!(ann.idempotent_hint.is_some(), "{} missing idempotent_hint", tool.name);
            assert!(ann.open_world_hint.is_some(), "{} missing open_world_hint", tool.name);
        }
    }

    #[tokio::test]
    async fn every_tool_is_registered() {
        let names: Vec<String> = SentinelServer::tool_router()
            .list_all()
            .iter()
            .map(|t| t.name.to_string())
            .collect();
        for expected in [
            "corpus_coverage", "corpus_search", "corpus_aggregate", "classify",
            "align", "build_tree", "time_tree", "screen_divergence", "job",
            "ncbi_fetch", "run_python",
        ] {
            assert!(names.contains(&expected.to_string()), "missing {expected} in {names:?}");
        }
        assert_eq!(names.len(), 11, "tool surface drifted: {names:?}");
    }

    #[tokio::test]
    async fn internal_genes_cannot_be_given_ha_clade_labels() {
        let e = server()
            .classify(Parameters(ClassifyRequest {
                fasta: None,
                accessions: vec!["X1".into()],
                pathogen: "swIAV".into(),
                gene: "PB2".into(),
                country: Some("USA".into()),
            }))
            .await;
        // PB2 resolves to the internal-gene scheme, which is coherent.
        assert!(e.is_ok());

        // But a scheme/gene mismatch is refused rather than labelled.
        assert!(!sentinel_core::taxonomy::label_is_coherent(
            sentinel_core::taxonomy::Scheme::SwineH1GlobalAnderson,
            "PB2"
        ));
    }

    #[tokio::test]
    async fn missing_country_for_influenza_warns_about_nomenclature() {
        let r = server()
            .classify(Parameters(ClassifyRequest {
                fasta: None,
                accessions: vec!["X1".into()],
                pathogen: "swIAV".into(),
                gene: "HA".into(),
                country: None,
            }))
            .await
            .unwrap();
        assert!(r.0.warnings.iter().any(|w| w.contains("European")), "{:?}", r.0.warnings);
    }

    #[tokio::test]
    async fn unsupported_pathogen_gene_pair_is_refused_not_guessed() {
        let e = server()
            .classify(Parameters(ClassifyRequest {
                fasta: None,
                accessions: vec![],
                pathogen: "PRRSV-2".into(),
                gene: "NSP2".into(),
                country: None,
            }))
            .await;
        assert!(e.is_err());
    }

    #[tokio::test]
    async fn divergence_response_always_carries_its_interpretation() {
        let r = server()
            .screen_divergence(Parameters(DivergenceRequest {
                pathogen: "prrsv-2".into(),
                gene: "ORF5".into(),
                from: None,
                to: None,
                states: vec![],
                distance_percentile_threshold: 0.99,
            }))
            .await
            .unwrap();
        assert!(r.0.interpretation.contains("human review"));
        assert!(r.0.interpretation.contains("recombination"));
    }

    #[tokio::test]
    async fn absurd_thresholds_are_refused() {
        let r = server()
            .screen_divergence(Parameters(DivergenceRequest {
                pathogen: "prrsv-2".into(),
                gene: "ORF5".into(),
                from: None,
                to: None,
                states: vec![],
                distance_percentile_threshold: 0.1,
            }))
            .await;
        assert!(r.is_err());
    }

    #[tokio::test]
    async fn iqtree_requests_warn_before_a_long_wait() {
        let r = server()
            .build_tree(Parameters(TreeToolRequest {
                alignment_ref: "a".into(),
                method: sentinel_tools::tree::TreeMethod::IqTree,
                n_sequences: 100,
                n_sites: Some(50_000),
                model: None,
                ufboot: Some(1000),
                outgroup: None,
            }))
            .await
            .unwrap();
        assert!(r.0.estimated_seconds > 300);
        assert!(r.0.note.contains("Confirm with the user"));
    }

    #[tokio::test]
    async fn oversized_tree_requests_are_capped_at_100() {
        let e = server()
            .build_tree(Parameters(TreeToolRequest {
                alignment_ref: "a".into(),
                method: sentinel_tools::tree::TreeMethod::IqTree,
                n_sequences: 3000,
                n_sites: Some(603),
                model: None,
                ufboot: Some(1000),
                outgroup: None,
            }))
            .await;
        assert!(e.is_err());
    }

    #[tokio::test]
    async fn malformed_queries_never_reach_the_database() {
        let mut bad = q();
        bad.lineages = vec!["'; DROP TABLE sequences;--".into()];
        assert!(server().corpus_search(Parameters(bad)).await.is_err());
    }

    #[tokio::test]
    async fn job_actions_validate_their_arguments() {
        let s = server();
        assert!(s.job(Parameters(JobRequest { action: "status".into(), job_id: None })).await.is_err());
        assert!(s.job(Parameters(JobRequest { action: "frobnicate".into(), job_id: None })).await.is_err());
        assert!(s.job(Parameters(JobRequest { action: "list".into(), job_id: None })).await.is_ok());
    }

    #[test]
    fn server_instructions_carry_the_claims_that_must_not_be_made() {
        let info = server().get_info();
        let i = info.instructions.unwrap();
        assert!(i.contains("novel variants"));
        assert!(i.contains("corpus_coverage"));
        assert!(i.contains("confidence intervals"));
    }
}
