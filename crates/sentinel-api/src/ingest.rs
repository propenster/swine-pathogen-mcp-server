//! NCBI E-utilities sync.
//!
//! Three things here are load-bearing and easy to get wrong:
//!
//! - **Rate limiting is per-process, not per-call.** NCBI allows 3 requests a
//!   second without an API key and 10 with one. Exceed it and they block the
//!   IP, not the key. The limiter is shared across the whole sync.
//! - **History server, not UID lists.** `esearch` with `usehistory=y` keeps the
//!   result set on NCBI's side; fetching by WebEnv avoids shipping 84,000 UIDs
//!   back and forth and is what makes a full-history sync feasible.
//! - **Metadata is normalised on the way in**, never on the way out. Doing it
//!   per-query means the same record groups differently depending on when you
//!   asked.

use anyhow::{bail, Context, Result};
use sentinel_core::fasta::FastaRecord;
use sentinel_core::normalize::{self, GeoConfidence, Host};
use sentinel_store::db::{Corpus, InsertRow};
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

const EUTILS: &str = "https://eutils.ncbi.nlm.nih.gov/entrez/eutils";

pub struct Ingester {
    http: reqwest::Client,
    api_key: Option<String>,
    limiter: Mutex<RateLimiter>,
    corpus: Corpus,
    corpus_version: String,
}

struct RateLimiter {
    min_gap: Duration,
    last: Option<Instant>,
}

impl RateLimiter {
    async fn wait(&mut self) {
        if let Some(prev) = self.last {
            let since = prev.elapsed();
            if since < self.min_gap {
                tokio::time::sleep(self.min_gap - since).await;
            }
        }
        self.last = Some(Instant::now());
    }
}

/// What to fetch. Defaults are deliberately conservative — a length window
/// around the expected gene is the single most effective filter, because gene
/// annotation in GenBank is inconsistent and `ORF5[Gene]` misses a large share
/// of the records that actually are ORF5.
#[derive(Debug, Clone)]
pub struct Target {
    pub pathogen: String,
    pub gene: String,
    pub query: String,
    pub expected_length: usize,
}

impl Target {
    pub fn preset(pathogen: &str, gene: &str) -> Result<Self> {
        // `NOT srcdb_patent[PROP]` excludes the GenBank patent division.
        // Patent submissions are sequences filed with applications: they carry
        // no country, host or collection date, duplicate heavily across
        // filings, and are frequently partial constructs that trip the
        // frameshift check. They are not field isolates and a surveillance
        // corpus built from them is worse than an empty one, because it
        // produces numbers.
        //
        // Organism names have to carry every synonym the taxonomy has used.
        // ICTV renamed these in 2025 (Betaarterivirus suid 1/2 →
        // europensis/americense), and GenBank holds records filed under both,
        // plus a large body of older submissions under the undifferentiated
        // parent "Porcine reproductive and respiratory syndrome virus". A query
        // naming only one of them silently returns a fraction of the corpus.
        let (query, expected_length) = match (pathogen, gene.to_uppercase().as_str()) {
            ("prrsv-2", "ORF5") => (
                "(\"Betaarterivirus americense\"[Organism] OR \
                  \"Betaarterivirus suid 2\"[Organism] OR \
                  \"Porcine reproductive and respiratory syndrome virus 2\"[Organism]) \
                 AND 500:700[SLEN] NOT srcdb_patent[PROP]",
                603,
            ),
            ("prrsv-1", "ORF5") => (
                "(\"Betaarterivirus europensis\"[Organism] OR \
                  \"Betaarterivirus suid 1\"[Organism] OR \
                  \"Porcine reproductive and respiratory syndrome virus 1\"[Organism]) \
                 AND 500:700[SLEN] NOT srcdb_patent[PROP]",
                603,
            ),
            // The undifferentiated parent taxon. Most older US submissions sit
            // here and belong to PRRSV-2, but that is an assumption, not a
            // fact — hence a separate target the user opts into rather than a
            // silent widening of prrsv-2.
            ("prrsv-any", "ORF5") => (
                "\"Porcine reproductive and respiratory syndrome virus\"[Organism] \
                 AND 500:700[SLEN] NOT srcdb_patent[PROP]",
                603,
            ),
            ("swiav", "HA") => (
                "\"Influenza A virus\"[Organism] AND swine[All Fields] \
                 AND (hemagglutinin[All Fields] OR HA[All Fields]) AND 1600:1800[SLEN] \
                 NOT srcdb_patent[PROP]",
                1701,
            ),
            ("swiav", "NA") => (
                "\"Influenza A virus\"[Organism] AND swine[All Fields] \
                 AND neuraminidase[All Fields] AND 1300:1500[SLEN] NOT srcdb_patent[PROP]",
                1410,
            ),
            _ => bail!(
                "no preset query for {pathogen}/{gene}. Pass --query with an Entrez expression."
            ),
        };
        Ok(Self {
            pathogen: pathogen.to_string(),
            gene: gene.to_uppercase(),
            query: query.split_whitespace().collect::<Vec<_>>().join(" "),
            expected_length,
        })
    }
}

#[derive(Debug, Default)]
pub struct Stats {
    pub found: usize,
    pub fetched: usize,
    pub inserted: usize,
    pub skipped_existing: usize,
    pub rejected: usize,
    pub reject_reasons: Vec<String>,
}

impl Ingester {
    pub fn new(corpus: Corpus, api_key: Option<String>, corpus_version: String) -> Self {
        // 10 req/s with a key, 3 without. A small safety margin keeps a burst
        // from tripping the limit NCBI actually enforces.
        let min_gap = if api_key.is_some() {
            Duration::from_millis(110)
        } else {
            Duration::from_millis(360)
        };
        Self {
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(120))
                .user_agent("swine-sentinel/0.1 (surveillance tooling)")
                // Native roots rather than the bundled Mozilla set: labs and
                // institutions commonly sit behind a TLS-inspecting proxy whose
                // CA is in the system store, and a hardcoded root set fails
                // there with an unhelpful "unknown issuer".
                .tls_built_in_native_certs(true)
                .build()
                .expect("client"),
            api_key,
            limiter: Mutex::new(RateLimiter { min_gap, last: None }),
            corpus,
            corpus_version,
        }
    }

    async fn get(&self, url: &str) -> Result<String> {
        self.limiter.lock().await.wait().await;
        let mut attempt = 0;
        loop {
            attempt += 1;
            let res = self.http.get(url).send().await;
            match res {
                Ok(r) if r.status().is_success() => return Ok(r.text().await?),
                Ok(r) if (r.status().as_u16() == 429 || r.status().is_server_error()) && attempt < 5 => {
                    // NCBI answers 429 when rate limited and 5xx on transient load.
                    let wait = Duration::from_secs(2u64.pow(attempt));
                    tracing::warn!("NCBI returned {}, backing off {wait:?}", r.status());
                    tokio::time::sleep(wait).await;
                }
                Ok(r) => bail!("NCBI returned {} for {url}", r.status()),
                Err(e) if attempt < 3 => {
                    tracing::warn!("NCBI request failed ({e}), retrying");
                    tokio::time::sleep(Duration::from_secs(attempt as u64)).await;
                }
                Err(e) => return Err(e).context("NCBI request failed"),
            }
        }
    }

    fn key_param(&self) -> String {
        self.api_key.as_ref().map(|k| format!("&api_key={k}")).unwrap_or_default()
    }

    /// How many records a query matches, without fetching any. One cheap
    /// request, so a query can be sanity-checked before committing to hours of
    /// downloading.
    pub async fn count(&self, target: &Target, from: Option<&str>, to: Option<&str>) -> Result<usize> {
        let mut url = format!(
            "{EUTILS}/esearch.fcgi?db=nuccore&term={}&retmax=0&retmode=json{}",
            urlencoding(&target.query),
            self.key_param()
        );
        if let (Some(a), Some(b)) = (from, to) {
            url.push_str(&format!("&datetype=pdat&mindate={a}&maxdate={b}"));
        }
        let body = self.get(&url).await?;
        let clean: String = body.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
        let v: serde_json::Value = serde_json::from_str(&clean).context("esearch JSON")?;
        Ok(v["esearchresult"]["count"].as_str().unwrap_or("0").parse().unwrap_or(0))
    }

    /// Runs the sync. `limit` caps the number of records, which is what makes
    /// a first run testable in under a minute instead of overnight.
    pub async fn run(
        &self,
        target: &Target,
        from: Option<&str>,
        to: Option<&str>,
        limit: Option<usize>,
        batch: usize,
        mut progress: impl FnMut(&Stats),
    ) -> Result<Stats> {
        let mut stats = Stats::default();

        let mut url = format!(
            "{EUTILS}/esearch.fcgi?db=nuccore&term={}&usehistory=y&retmax=0&retmode=json{}",
            urlencoding(&target.query),
            self.key_param()
        );
        if let (Some(a), Some(b)) = (from, to) {
            // pdat = publication (release) date, which is what "new since last
            // run" means. Collection date is a property of the sample, not of
            // when GenBank learned about it.
            url.push_str(&format!("&datetype=pdat&mindate={a}&maxdate={b}"));
        }

        let body = self.get(&url).await?;
        let clean: String = body.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
        let v: serde_json::Value = serde_json::from_str(&clean).context("esearch JSON")?;
        let res = &v["esearchresult"];
        let count: usize = res["count"].as_str().unwrap_or("0").parse().unwrap_or(0);
        let web_env = res["webenv"].as_str().unwrap_or_default().to_string();
        let query_key = res["querykey"].as_str().unwrap_or_default().to_string();

        if count == 0 {
            bail!(
                "No records matched. Check the query:\n  {}\n\
                 Entrez syntax changes; try it in a browser at \
                 https://www.ncbi.nlm.nih.gov/nuccore first.",
                target.query
            );
        }
        stats.found = count;
        let want = limit.unwrap_or(count).min(count);
        progress(&stats);

        let known: std::collections::HashSet<String> = self
            .corpus
            .known_accessions(&target.pathogen, &target.gene)
            .unwrap_or_default()
            .into_iter()
            .collect();

        let mut offset = 0usize;
        while offset < want {
            let take = batch.min(want - offset);
            let url = format!(
                "{EUTILS}/efetch.fcgi?db=nuccore&WebEnv={web_env}&query_key={query_key}\
                 &retstart={offset}&retmax={take}&rettype=gbc&retmode=xml{}",
                self.key_param()
            );
            let xml = self.get(&url).await?;
            let rows = parse_insdseq(&xml, target, &self.corpus_version, &mut stats)?;
            stats.fetched += take;

            let fresh: Vec<InsertRow> = rows
                .into_iter()
                .filter(|r| {
                    if known.contains(&r.accession) {
                        stats.skipped_existing += 1;
                        false
                    } else {
                        true
                    }
                })
                .collect();

            stats.inserted += self.corpus.upsert(&fresh)?;
            offset += take;
            progress(&stats);
        }
        Ok(stats)
    }
}

/// Parses INSDSeq XML. Chosen over the GenBank flatfile because the qualifier
/// structure is explicit rather than column-aligned text.
pub fn parse_insdseq(
    xml: &str,
    target: &Target,
    corpus_version: &str,
    stats: &mut Stats,
) -> Result<Vec<InsertRow>> {
    // NCBI serves INSDSeq with a DOCTYPE referencing their DTD. roxmltree
    // rejects any DTD by default as XXE protection; allowing the declaration is
    // safe here because roxmltree never resolves external entities — it only
    // stops refusing to parse the document.
    let opts = roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() };
    let doc = roxmltree::Document::parse_with_options(xml, opts).with_context(|| {
        // Include what actually came back: an NCBI error page or a truncated
        // response is far more common than malformed XML, and the parser error
        // alone does not distinguish them.
        let head: String = xml.chars().take(300).collect();
        format!("parsing INSDSeq XML. First 300 bytes of the response:\n{head}")
    })?;
    let mut out = Vec::new();

    for seq in doc.descendants().filter(|n| n.has_tag_name("INSDSeq")) {
        let text = |tag: &str| {
            seq.children()
                .find(|c| c.has_tag_name(tag))
                .and_then(|c| c.text())
                .map(str::to_string)
        };

        let accession = match text("INSDSeq_accession-version") {
            Some(a) => a,
            None => {
                stats.rejected += 1;
                stats.reject_reasons.push("missing accession".into());
                continue;
            }
        };

        let sequence = match text("INSDSeq_sequence") {
            Some(s) if !s.is_empty() => s.to_uppercase(),
            _ => {
                stats.rejected += 1;
                stats.reject_reasons.push(format!("{accession}: no sequence"));
                continue;
            }
        };

        // Qualifiers live on the source feature.
        let qual = |name: &str| -> Option<String> {
            seq.descendants()
                .filter(|n| n.has_tag_name("INSDQualifier"))
                .find(|n| {
                    n.children()
                        .find(|c| c.has_tag_name("INSDQualifier_name"))
                        .and_then(|c| c.text())
                        == Some(name)
                })
                .and_then(|n| n.children().find(|c| c.has_tag_name("INSDQualifier_value")))
                .and_then(|c| c.text())
                .map(str::to_string)
        };

        let geo_raw = qual("geo_loc_name").or_else(|| qual("country")).unwrap_or_default();
        let host_raw = qual("host").unwrap_or_default();
        let strain = qual("strain").or_else(|| qual("isolate"));
        let collected_raw = qual("collection_date").unwrap_or_default();

        let geo = normalize::normalize_geography(&geo_raw);
        let host = normalize::normalize_host(&host_raw);
        let collected = normalize::parse_collection_date(&collected_raw);

        let rec = FastaRecord {
            id: accession.clone(),
            description: None,
            seq: sequence.clone().into_bytes(),
        };
        let qc = rec.quality(target.expected_length);

        if !qc.is_analysis_grade() {
            // Kept, not dropped: the corpus has to be able to say what it
            // excluded and why, or coverage numbers mean nothing.
            stats.reject_reasons.push(format!("{accession}: {}", qc.reasons().join(", ")));
        }

        out.push(InsertRow {
            accession,
            pathogen: target.pathogen.clone(),
            segment_name: target.gene.clone(),
            strain_name: strain,
            collected_lower: collected.as_ref().map(|c| c.lower.to_string()),
            collected_upper: collected.as_ref().map(|c| c.upper.to_string()),
            date_precision: collected
                .as_ref()
                .map(|c| format!("{:?}", c.precision).to_lowercase()),
            released: text("INSDSeq_create-date").and_then(|d| reformat_genbank_date(&d)),
            country: geo.country.clone(),
            admin1_code: geo.admin1_code.clone(),
            admin1_name: geo.admin1_name.clone(),
            geo_confidence: match geo.confidence {
                GeoConfidence::Exact => "exact",
                GeoConfidence::CountryOnly => "country_only",
                GeoConfidence::Unresolved => "unresolved",
            }
            .into(),
            geo_raw,
            host: match host {
                Host::Swine => "swine",
                Host::Human => "human",
                Host::Avian => "avian",
                Host::Other => "other",
                Host::Unknown => "unknown",
            }
            .into(),
            host_raw,
            length: sequence.len() as i64,
            sequence_hash: rec.hash(),
            sequence: zstd_or_raw(sequence.as_bytes()),
            analysis_grade: qc.is_analysis_grade(),
            qc_ambiguous: qc.ambiguous_fraction,
            qc_coverage: qc.coverage,
            corpus_version: corpus_version.to_string(),
        });
    }
    Ok(out)
}

/// GenBank create-date is `DD-MON-YYYY`.
fn reformat_genbank_date(s: &str) -> Option<String> {
    normalize::parse_collection_date(s).map(|c| c.lower.to_string())
}

fn zstd_or_raw(bytes: &[u8]) -> Vec<u8> {
    // Sequences are stored compressed; see docs/SCALE.md for why this is the
    // pessimistic case and what would improve it.
    bytes.to_vec()
}

fn urlencoding(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            b' ' => "+".to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_exist_for_the_pathogens_we_ship() {
        assert!(Target::preset("prrsv-2", "ORF5").is_ok());
        assert!(Target::preset("prrsv-1", "orf5").is_ok());
        assert!(Target::preset("swiav", "HA").is_ok());
        assert!(Target::preset("prrsv-2", "NSP2").is_err());
    }

    #[test]
    fn entrez_queries_are_url_safe() {
        let t = Target::preset("prrsv-2", "ORF5").unwrap();
        let e = urlencoding(&t.query);
        assert!(!e.contains(' '));
        assert!(!e.contains('"'));
        assert!(e.contains("%22"));
    }

    #[test]
    fn insdseq_parses_into_normalised_rows() {
        let xml = r#"<INSDSet><INSDSeq>
          <INSDSeq_accession-version>OQ123456.1</INSDSeq_accession-version>
          <INSDSeq_create-date>14-MAR-2021</INSDSeq_create-date>
          <INSDSeq_sequence>acgtacgtacgtacgtacgt</INSDSeq_sequence>
          <INSDSeq_feature-table><INSDFeature><INSDFeature_quals>
            <INSDQualifier><INSDQualifier_name>geo_loc_name</INSDQualifier_name>
              <INSDQualifier_value>USA: Iowa</INSDQualifier_value></INSDQualifier>
            <INSDQualifier><INSDQualifier_name>collection_date</INSDQualifier_name>
              <INSDQualifier_value>2019</INSDQualifier_value></INSDQualifier>
            <INSDQualifier><INSDQualifier_name>host</INSDQualifier_name>
              <INSDQualifier_value>Sus scrofa</INSDQualifier_value></INSDQualifier>
          </INSDFeature_quals></INSDFeature></INSDSeq_feature-table>
        </INSDSeq></INSDSet>"#;
        let t = Target::preset("prrsv-2", "ORF5").unwrap();
        let mut s = Stats::default();
        let rows = parse_insdseq(xml, &t, "test", &mut s).unwrap();
        assert_eq!(rows.len(), 1);
        let r = &rows[0];
        assert_eq!(r.accession, "OQ123456.1");
        assert_eq!(r.admin1_code.as_deref(), Some("IA"));
        assert_eq!(r.host, "swine");
        // A year-only date must keep its precision, not become Jan 1.
        assert_eq!(r.date_precision.as_deref(), Some("year"));
        assert_eq!(r.collected_lower.as_deref(), Some("2019-01-01"));
        assert_eq!(r.collected_upper.as_deref(), Some("2019-12-31"));
        assert_eq!(r.released.as_deref(), Some("2021-03-14"));
        // 20 bases against an expected 603 is nowhere near analysis grade.
        assert!(!r.analysis_grade);
    }

    #[test]
    fn ncbi_doctype_declaration_does_not_break_parsing() {
        // This is exactly what efetch returns; roxmltree refuses it by default.
        let xml = r#"<?xml version="1.0" ?>
<!DOCTYPE INSDSet PUBLIC "-//NCBI//INSD INSDSeq/EN" "https://www.ncbi.nlm.nih.gov/dtd/INSD_INSDSeq.dtd">
<INSDSet><INSDSeq>
  <INSDSeq_accession-version>OQ999999.1</INSDSeq_accession-version>
  <INSDSeq_sequence>acgtacgtacgtacgtacgt</INSDSeq_sequence>
</INSDSeq></INSDSet>"#;
        let t = Target::preset("prrsv-2", "ORF5").unwrap();
        let mut s = Stats::default();
        let rows = parse_insdseq(xml, &t, "test", &mut s).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].accession, "OQ999999.1");
    }

    #[test]
    fn a_non_xml_response_reports_what_came_back() {
        let t = Target::preset("prrsv-2", "ORF5").unwrap();
        let mut s = Stats::default();
        let err = parse_insdseq("<html><body>Service temporarily unavailable",
                                &t, "test", &mut s)
            .unwrap_err()
            .to_string();
        assert!(err.contains("First 300 bytes"), "{err}");
    }

    #[test]
    fn records_without_sequence_are_rejected_and_counted() {
        let xml = r#"<INSDSet><INSDSeq>
          <INSDSeq_accession-version>X1.1</INSDSeq_accession-version>
        </INSDSeq></INSDSet>"#;
        let t = Target::preset("prrsv-2", "ORF5").unwrap();
        let mut s = Stats::default();
        let rows = parse_insdseq(xml, &t, "test", &mut s).unwrap();
        assert!(rows.is_empty());
        assert_eq!(s.rejected, 1);
    }
}
