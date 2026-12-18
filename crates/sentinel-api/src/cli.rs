//! `sentinel` — the operator CLI.
//!
//! Subcommands that are not yet implemented say so and exit non-zero. They are
//! listed rather than hidden because the deployment docs reference them, and a
//! command that silently does nothing is worse than one that refuses.

mod ingest;

use anyhow::{bail, Context, Result};
use ingest::{Ingester, Target};
use sentinel_store::db::Corpus;
use std::io::Read;

const USAGE: &str = "\
sentinel — swine pathogen surveillance

USAGE
    sentinel <command> [options]

COMMANDS
    version             Build stamp and the commands this binary has
    doctor              Check external tools, Ollama and the corpus
    coverage            What the corpus currently holds
    sample [--n 8]      Show raw records — the fastest way to see what you
                        actually ingested, including unparsed metadata
    ask \"<question>\"  Ask through the running API and print every event with
                        timings. Use this when the web UI appears to hang.
    ingest              Sync GenBank into the local corpus
    digest <file>       Content hash of a FASTA, as used in reproduce.sh
    tools               List the MCP tool surface

INGEST
    sentinel ingest --pathogen prrsv-2 --gene ORF5 [options]

    --pathogen <id>     prrsv-2 | prrsv-1 | prrsv-any | swiav   (required)
                        prrsv-any is the undifferentiated parent taxon, where
                        many older submissions still sit.
    --gene <name>       ORF5 | HA | NA                     (required)
    --limit <n>         Stop after n records. Start here: --limit 200 gives a
                        working corpus in under a minute.
    --from <YYYY/MM/DD> Only records released on or after this date
    --to <YYYY/MM/DD>   Only records released on or before this date
    --batch <n>         Records per efetch call (default 200)
    --query <entrez>    Override the preset Entrez expression
    --dry-run           Report how many records the query matches, then stop.
                        One request; use it to compare queries before fetching.
    --from-file <xml>   Load a saved efetch INSDSeq XML dump instead of
                        calling NCBI. Useful offline, behind a firewall, or to
                        replay the exact bytes an earlier run used.
    --db <path>         Corpus file (default $SENTINEL_DB or ./corpus.duckdb)

    An NCBI_API_KEY raises the rate limit from 3 to 10 requests a second.
    Free at https://account.ncbi.nlm.nih.gov/settings/

NOT YET IMPLEMENTED
    classify            Backfill lineage calls across the corpus
    snapshot            Freeze a corpus version
";

fn flag(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned()
}

fn db_path(args: &[String]) -> String {
    flag(args, "--db")
        .or_else(|| std::env::var("SENTINEL_DB").ok())
        .unwrap_or_else(|| "corpus.duckdb".into())
}

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("doctor") => doctor().await,
        Some("digest") => digest(args.get(1).map(String::as_str)),
        Some("tools") => tools().await,
        Some("ingest") => do_ingest(&args).await,
        Some("coverage") => do_coverage(&args),
        Some("sample") => do_sample(&args),
        Some("ask") => do_ask(&args).await,
        Some("version") => {
            println!("sentinel {}", env!("CARGO_PKG_VERSION"));
            println!("built   {}", env!("SENTINEL_BUILD_TIME"));
            println!("commands doctor coverage sample ingest ask digest tools version");
            Ok(())
        }
        Some("classify") => do_classify(&args).await,
        Some(cmd @ "snapshot") => bail!(
            "`sentinel {cmd}` is not implemented yet.\n\n\
             Ingest works — run `sentinel ingest` first. Classification \
             against the Nextclade PRRSV-2 dataset is the next piece; until \
             then records land unclassified and lineage questions return \
             nothing, which coverage reports honestly."
        ),
        Some("-h" | "--help") | None => {
            print!("{USAGE}");
            Ok(())
        }
        Some(other) => {
            eprintln!("unknown command {other:?}\n");
            // A command that exists in the docs but not in the binary almost
            // always means two source trees: the archive was extracted inside
            // the project directory rather than beside it.
            eprintln!("If this command is in the documentation, you are running an older");
            eprintln!("build. Check with `sentinel version`, and make sure there is no");
            eprintln!("nested copy:   find . -maxdepth 2 -name Cargo.toml\n");
            print!("{USAGE}");
            std::process::exit(2);
        }
    }
}

fn digest(path: Option<&str>) -> Result<()> {
    let mut buf = Vec::new();
    match path {
        Some(p) => buf = std::fs::read(p)?,
        None => {
            std::io::stdin().read_to_end(&mut buf)?;
        }
    }
    let text = String::from_utf8_lossy(&buf);
    let records = sentinel_core::fasta::parse(&text)?;
    // Hash the sequences, not the file: reformatting a FASTA (line width,
    // header whitespace) must not change the digest, or reproduce.sh would
    // warn about drift that did not happen.
    let mut hashes: Vec<String> = records.iter().map(|r| r.hash()).collect();
    hashes.sort();
    println!("{}", sentinel_core::provenance::digest_inputs(&hashes));
    Ok(())
}

async fn tools() -> Result<()> {
    let bin = std::env::var("SENTINEL_MCP_BIN").unwrap_or_else(|_| {
        std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.join("sentinel-mcp")))
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "sentinel-mcp".into())
    });
    let mut cmd = tokio::process::Command::new(&bin);
    cmd.arg("stdio");
    // The child logs to stderr; for a listing that is noise on the terminal.
    cmd.env("RUST_LOG", "error");
    let svc = rmcp::ServiceExt::serve(
        (),
        rmcp::transport::TokioChildProcess::new(cmd)?,
    )
    .await?;
    for t in svc.list_all_tools().await? {
        // One line each: the full descriptions are long by design (they are
        // the model's instructions), but a terminal listing wants the gist.
        let d = t.description.as_deref().unwrap_or("");
        let first = d.split_once(". ").map(|(a, _)| a).unwrap_or(d);
        println!("{:<20} {}", t.name, &first[..first.len().min(96)]);
    }
    svc.cancel().await?;
    Ok(())
}

async fn doctor() -> Result<()> {
    println!("External tools");
    for (bin, flag, need) in [
        ("mafft", "--version", "required"),
        ("iqtree2", "--version", "optional"),
        ("FastTree", "-expert", "optional"),
        ("treetime", "--version", "optional"),
        ("nextclade", "--version", "optional"),
    ] {
        let found = tokio::process::Command::new(bin)
            .arg(flag)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .await
            .is_ok();
        println!("  {bin:<12} {}", if found { "ok".to_string() } else { format!("missing ({need})") });
    }

    let base = std::env::var("SENTINEL_LLM_BASE").unwrap_or_else(|_| "http://127.0.0.1:11434".into());
    println!("\nOllama at {base}");
    match reqwest::get(format!("{base}/api/tags")).await {
        Ok(r) if r.status().is_success() => {
            let v: serde_json::Value = r.json().await.unwrap_or_default();
            let names: Vec<&str> = v["models"].as_array().map(|a| {
                a.iter().filter_map(|m| m["name"].as_str()).collect()
            }).unwrap_or_default();
            if names.is_empty() {
                println!("  reachable, but no models pulled — run: ollama pull qwen3:4b");
            } else {
                for n in names {
                    // gemma3 has no tool section in its chat template, so it
                    // cannot drive this application at any size.
                    let note = if n.starts_with("gemma3") { "  (no tool calling — cannot be used)" } else { "" };
                    println!("  {n}{note}");
                }
            }
        }
        _ => println!("  not reachable — start it with: ollama serve"),
    }

    println!("\nCorpus");
    match std::env::var("SENTINEL_DB") {
        Ok(p) if std::path::Path::new(&p).exists() => println!("  {p}"),
        Ok(p) => println!("  {p} does not exist yet (ingest is not implemented)"),
        Err(_) => println!("  SENTINEL_DB unset; corpus queries will return empty"),
    }
    Ok(())
}


async fn do_ingest(args: &[String]) -> Result<()> {
    let pathogen = flag(args, "--pathogen")
        .context("--pathogen is required (prrsv-2 | prrsv-1 | swiav)")?;
    let gene = flag(args, "--gene").context("--gene is required (ORF5 | HA | NA)")?;
    let limit = flag(args, "--limit").and_then(|v| v.parse::<usize>().ok());
    let batch = flag(args, "--batch").and_then(|v| v.parse::<usize>().ok()).unwrap_or(200);
    let from = flag(args, "--from");
    let to = flag(args, "--to");

    let mut target = Target::preset(&pathogen, &gene)?;
    if let Some(q) = flag(args, "--query") {
        target.query = q;
    }

    let path = db_path(args);
    let corpus = Corpus::open(&path)?;
    let version = chrono::Utc::now().format("%Y-%m-%dT%H:%MZ").to_string();
    let key = std::env::var("NCBI_API_KEY").ok();

    // Offline path: parse a saved efetch dump. Same parser, same
    // normalisation, same inserts — only the transport differs.
    if let Some(file) = flag(args, "--from-file") {
        let xml = std::fs::read_to_string(&file)
            .with_context(|| format!("reading {file}"))?;
        let mut stats = ingest::Stats::default();
        let rows = ingest::parse_insdseq(&xml, &target, &version, &mut stats)?;
        let n = corpus.upsert(&rows)?;
        println!("parsed {} records from {file}", rows.len());
        println!("inserted {n}");
        if stats.rejected > 0 {
            println!("rejected {} ({})", stats.rejected,
                     stats.reject_reasons.first().map(String::as_str).unwrap_or(""));
        }
        let below = rows.iter().filter(|r| !r.analysis_grade).count();
        if below > 0 {
            println!("{below} stored but below analysis grade (excluded from statistics)");
        }
        println!("\ncorpus now holds {} records", corpus.record_count()?);
        println!("Check it with: sentinel coverage --db {path}");
        return Ok(());
    }

    println!("corpus   {path}");
    println!("query    {}", target.query);
    if key.is_none() {
        println!("rate     3 req/s (no NCBI_API_KEY — set one for 10 req/s)");
    } else {
        println!("rate     10 req/s");
    }
    if limit.is_none() {
        println!("limit    none — this fetches the full history and will take a while.");
        println!("         Try --limit 200 first.");
    } else if from.is_none() {
        // --limit takes whatever esearch returns first, which is not a random
        // or recent sample. Bulk submissions cluster, so a small unwindowed
        // limit can return 200 records from a single depositor.
        println!("limit    {} — note this is the FIRST n esearch returns, not a",
                 limit.unwrap());
        println!("         representative sample. Add --from/--to for a date window.");
    }
    println!();

    let ing = Ingester::new(corpus.clone(), key, version);

    if args.iter().any(|a| a == "--dry-run") {
        let n = ing.count(&target, from.as_deref(), to.as_deref()).await?;
        println!("{n} records match.");
        println!("\nSanity-check this before a full fetch. If it looks low, the organism");
        println!("names may be the problem — GenBank holds PRRSV under several, and ICTV");
        println!("renamed the species in 2025. Compare:");
        println!("  sentinel ingest --pathogen prrsv-any --gene ORF5 --dry-run");
        return Ok(());
    }

    let started = std::time::Instant::now();
    let mut last_line = 0usize;

    let stats = ing
        .run(&target, from.as_deref(), to.as_deref(), limit, batch, |s| {
            if s.fetched == 0 {
                println!("{} records match in GenBank", s.found);
                return;
            }
            // Rewrite one line rather than scrolling; a long sync otherwise
            // buries everything that came before it.
            if s.fetched > last_line {
                print!(
                    "\rfetched {:>6}  inserted {:>6}  skipped {:>5}  rejected {:>4}",
                    s.fetched, s.inserted, s.skipped_existing, s.rejected
                );
                use std::io::Write;
                let _ = std::io::stdout().flush();
                last_line = s.fetched;
            }
        })
        .await?;

    println!("\n");
    println!("inserted {} records in {:.0}s", stats.inserted, started.elapsed().as_secs_f64());
    if stats.skipped_existing > 0 {
        println!("skipped  {} already held", stats.skipped_existing);
    }
    if !stats.reject_reasons.is_empty() {
        // Shown rather than summarised away: these are the records that will
        // be missing from every later answer.
        println!("\n{} records failed QC and are stored but excluded from statistics.", 
                 stats.reject_reasons.len());
        for r in stats.reject_reasons.iter().take(5) {
            println!("  {r}");
        }
        if stats.reject_reasons.len() > 5 {
            println!("  … and {} more", stats.reject_reasons.len() - 5);
        }
    }
    println!("\ncorpus now holds {} records", corpus.record_count()?);
    println!("Check it with: sentinel coverage   (and `sentinel sample` to see the records)");

    // A quality warning here is worth more than one found later: these three
    // numbers together mean the records are not field isolates, and every
    // downstream statistic would be built on them.
    let cov = corpus.coverage()?;
    if let Some(c) = cov.iter().max_by_key(|c| c.records) {
        let dup = 1.0 - c.unique_sequences as f64 / c.records.max(1) as f64;
        let no_state = c.no_state as f64 / c.records.max(1) as f64;
        if dup > 0.25 || no_state > 0.8 {
            println!("\n⚠  {:.0}% duplicate sequences and {:.0}% with no resolvable state.",
                     dup * 100.0, no_state * 100.0);
            println!("   That pattern means bulk or patent submissions rather than field");
            println!("   isolates. Run `sentinel sample` to look, and consider starting a");
            println!("   fresh corpus file once the query is right.");
        }
    }
    Ok(())
}

async fn do_classify(args: &[String]) -> Result<()> {
    let pathogen = flag(args, "--pathogen").unwrap_or_else(|| "prrsv-2".into());
    let gene = flag(args, "--gene").unwrap_or_else(|| "ORF5".into()).to_uppercase();
    let ds = match (pathogen.as_str(), gene.as_str()) {
        ("prrsv-2", "ORF5") => "data/refs/prrsv2_orf5",
        ("prrsv-1", "ORF5") => "data/refs/prrsv1_orf5",
        _ => bail!("no Nextclade dataset configured for {pathogen}/{gene}"),
    };
    if !std::path::Path::new(ds).exists() {
        bail!("dataset directory {ds} not found");
    }
    let path = db_path(args);
    let corpus = Corpus::open(&path)?;
    let rows = corpus.fetch_sequences(&pathogen, &gene, &[], 50_000)?;
    if rows.is_empty() {
        println!("No analysis-grade {pathogen}/{gene} records to classify.");
        return Ok(());
    }
    let fasta_path = "/tmp/sentinel-classify.fasta";
    let tsv_path = "/tmp/sentinel-classify.tsv";
    let mut fasta = String::new();
    for (acc, seq) in &rows {
        fasta.push('>');
        fasta.push_str(acc);
        fasta.push('\n');
        fasta.push_str(&String::from_utf8_lossy(seq));
        fasta.push('\n');
    }
    std::fs::write(fasta_path, fasta)?;

    let mut path_env = std::env::var("PATH").unwrap_or_default();
    if let Ok(home) = std::env::var("HOME") {
        path_env = format!("{home}/miniforge3/envs/bio/bin:{home}/miniforge3/envs/sentinel/bin:{path_env}");
    }
    println!("Classifying {} {pathogen}/{gene} sequences with Nextclade…", rows.len());
    let status = tokio::process::Command::new("nextclade")
        .args(["run", "--input-dataset", ds, "--output-tsv", tsv_path, fasta_path])
        .env("PATH", path_env)
        .status()
        .await
        .context("running nextclade")?;
    if !status.success() {
        bail!("nextclade exited with {status}");
    }

    let tsv = std::fs::read_to_string(tsv_path)?;
    let mut lines = tsv.lines();
    let header: Vec<&str> = lines.next().unwrap_or("").split('\t').collect();
    let idx_name = header.iter().position(|&h| h == "seqName").context("missing seqName column")?;
    let idx_clade = header.iter().position(|&h| h == "clade").context("missing clade column")?;

    let mut calls = Vec::new();
    for line in lines {
        let cols: Vec<&str> = line.split('\t').collect();
        let Some(&acc) = cols.get(idx_name) else { continue };
        let Some(&clade) = cols.get(idx_clade) else { continue };
        if clade.is_empty() || clade == "unassigned" {
            continue;
        }
        let parent = clade.split('.').next().filter(|p| *p != clade).map(str::to_string);
        calls.push((
            acc.to_string(),
            clade.to_string(),
            parent,
            1.0,
            "nextclade".to_string(),
            ds.to_string(),
        ));
    }
    let updated = corpus.set_classification(&calls)?;
    println!("Classified {updated} / {} sequences.", rows.len());
    Ok(())
}

fn do_coverage(args: &[String]) -> Result<()> {
    let path = db_path(args);
    if !std::path::Path::new(&path).exists() {
        bail!("no corpus at {path}. Run `sentinel ingest --pathogen prrsv-2 --gene ORF5 --limit 200` first.");
    }
    let corpus = Corpus::open_read_only(&path)?;
    let rows = corpus.coverage()?;
    if rows.is_empty() {
        println!("Corpus exists but is empty.");
        return Ok(());
    }
    println!("{:<10} {:<6} {:>8} {:>8} {:>8}  {:<22} {:>6} {:>6}",
             "pathogen", "gene", "records", "unique", "usable", "span", "day%", "state%");
    for r in &rows {
        let pct = |n: i64| if r.records == 0 { 0.0 } else { n as f64 / r.records as f64 * 100.0 };
        println!("{:<10} {:<6} {:>8} {:>8} {:>8}  {:<22} {:>5.0}% {:>5.0}%",
                 r.pathogen, r.gene, r.records, r.unique_sequences, r.analysis_grade,
                 format!("{} – {}",
                         r.earliest.as_deref().unwrap_or("?"),
                         r.latest.as_deref().unwrap_or("?")),
                 pct(r.day_precision),
                 100.0 - pct(r.no_state));
    }
    let unclassified: i64 = rows.iter().map(|r| r.unclassified).sum();
    let total: i64 = rows.iter().map(|r| r.records).sum();
    if unclassified == total && total > 0 {
        println!("\nAll {total} records are unclassified — `sentinel classify` is not implemented yet,");
        println!("so lineage questions will return nothing. Date and geography questions work.");
    }
    Ok(())
}


fn do_sample(args: &[String]) -> Result<()> {
    let path = db_path(args);
    if !std::path::Path::new(&path).exists() {
        bail!("no corpus at {path}");
    }
    let corpus = Corpus::open_read_only(&path)?;
    let n = flag(args, "--n").and_then(|v| v.parse().ok()).unwrap_or(8usize);

    println!("Accession prefixes");
    let prefixes = corpus.accession_prefixes()?;
    let total: i64 = prefixes.iter().map(|(_, n)| n).sum();
    for (p, c) in prefixes.iter().take(8) {
        println!("  {p:<6} {c:>6}  {:>5.1}%", *c as f64 / total.max(1) as f64 * 100.0);
    }

    println!("\n{n} random records (raw metadata as GenBank gave it)");
    println!("{:<14} {:<20} {:<24} {:<16} {:<11} {:>5} {}",
             "accession", "strain", "geo_loc_name/country", "host", "collected", "len", "qc");
    let trunc = |s: &str, w: usize| {
        if s.is_empty() { "—".to_string() }
        else if s.len() > w { format!("{}…", &s[..w - 1]) }
        else { s.to_string() }
    };
    for (acc, strain, geo, host, date, len, grade) in corpus.sample(n)? {
        println!("{:<14} {:<20} {:<24} {:<16} {:<11} {:>5} {}",
                 acc, trunc(&strain, 20), trunc(&geo, 24), trunc(&host, 16),
                 trunc(&date, 11), len, if grade { "ok" } else { "fail" });
    }

    println!("\nIf geo and host are mostly blank, these are not field isolates.");
    println!("Patent and bulk-construct submissions carry no source metadata and");
    println!("duplicate heavily. Re-ingest with the patent filter (it is on by");
    println!("default now) into a fresh corpus file.");
    Ok(())
}


/// Runs a question through the real API and prints the raw SSE stream.
///
/// When the browser shows nothing, the question is always: is the model slow,
/// is a tool failing, or is the UI not rendering? This separates them.
async fn do_ask(args: &[String]) -> Result<()> {
    let q = args.get(1).cloned().context("usage: sentinel ask \"your question\"")?;
    let api = std::env::var("SENTINEL_API").unwrap_or_else(|_| "http://127.0.0.1:8080".into());

    let started = std::time::Instant::now();
    let res = reqwest::Client::new()
        .post(format!("{api}/v1/ask"))
        .json(&serde_json::json!({ "question": q }))
        .send()
        .await
        .with_context(|| format!("could not reach {api}. Is sentinel-api running?"))?;

    if !res.status().is_success() {
        bail!("API returned {}: {}", res.status(), res.text().await.unwrap_or_default());
    }

    use futures::StreamExt;
    let mut stream = res.bytes_stream();
    let mut buf = String::new();
    let mut answer = String::new();
    let mut first_token: Option<f64> = None;

    while let Some(chunk) = stream.next().await {
        buf.push_str(&String::from_utf8_lossy(&chunk?));
        while let Some(i) = buf.find("\n\n") {
            let frame = buf[..i].to_string();
            buf.drain(..i + 2);
            let Some(line) = frame.lines().find(|l| l.starts_with("data:")) else { continue };
            let v: serde_json::Value = match serde_json::from_str(line[5..].trim()) {
                Ok(v) => v,
                Err(_) => continue,
            };
            let t = started.elapsed().as_secs_f64();
            match v["type"].as_str().unwrap_or("") {
                "thinking" => print!("{}", v["text"].as_str().unwrap_or("")),
                "token" => {
                    if first_token.is_none() {
                        first_token = Some(t);
                        println!("\n[{t:>6.1}s] first answer token");
                    }
                    answer.push_str(v["text"].as_str().unwrap_or(""));
                }
                "tool_start" => println!("[{t:>6.1}s] → {} {}",
                    v["tool"].as_str().unwrap_or(""), v["summary"].as_str().unwrap_or("")),
                "tool_end" => println!("[{t:>6.1}s] ← {} {} in {} ms",
                    v["tool"].as_str().unwrap_or(""),
                    if v["ok"].as_bool() == Some(true) { "ok" } else { "FAILED" },
                    v["ms"].as_u64().unwrap_or(0)),
                "result" => println!("[{t:>6.1}s] result ({})", v["kind"].as_str().unwrap_or("")),
                "error" => println!("[{t:>6.1}s] ERROR: {}", v["message"].as_str().unwrap_or("")),
                "done" => println!("[{t:>6.1}s] done"),
                _ => {}
            }
        }
    }

    if !answer.is_empty() {
        println!("\n--- answer ---\n{answer}");
    } else {
        println!("\nNo answer text was produced.");
        println!("If no tool_start lines appeared either, the model never emitted a tool call —");
        println!("try a larger model (qwen3:8b) or check `sentinel doctor`.");
    }
    Ok(())
}
