//! DuckDB binding.
//!
//! One connection, one writer. DuckDB permits exactly one read-write process
//! against a database file, which is why ingest runs inside the API process
//! rather than as its own container.

use crate::query::{CompiledQuery, Param};
use crate::{Result, StoreError};
use anyhow::Context;
use duckdb::{params_from_iter, Connection, ToSql};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::{Arc, Mutex};

pub struct Corpus {
    conn: Arc<Mutex<Connection>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CoverageRow {
    pub pathogen: String,
    pub gene: String,
    pub records: i64,
    pub unique_sequences: i64,
    pub analysis_grade: i64,
    pub earliest: Option<String>,
    pub latest: Option<String>,
    pub day_precision: i64,
    pub year_precision: i64,
    pub no_state: i64,
    pub unclassified: i64,
    pub last_ingest: Option<String>,
}

/// A row ready to insert. Flat on purpose: this is the boundary where the
/// normalised domain types become columns.
#[derive(Debug, Clone)]
pub struct InsertRow {
    pub accession: String,
    pub pathogen: String,
    pub segment_name: String,
    pub strain_name: Option<String>,
    pub collected_lower: Option<String>,
    pub collected_upper: Option<String>,
    pub date_precision: Option<String>,
    pub released: Option<String>,
    pub country: Option<String>,
    pub admin1_code: Option<String>,
    pub admin1_name: Option<String>,
    pub geo_confidence: String,
    pub geo_raw: String,
    pub host: String,
    pub host_raw: String,
    pub length: i64,
    pub sequence_hash: String,
    pub sequence: Vec<u8>,
    pub analysis_grade: bool,
    pub qc_ambiguous: f64,
    pub qc_coverage: f64,
    pub corpus_version: String,
}

impl Corpus {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let conn = Connection::open(path.as_ref())
            .context("opening corpus")
            .map_err(StoreError::Other)?;
        conn.execute_batch(crate::schema::SCHEMA)
            .context("applying schema")
            .map_err(StoreError::Other)?;
        Ok(Self { conn: Arc::new(Mutex::new(conn)) })
    }

    pub fn open_read_only(path: impl AsRef<Path>) -> Result<Self> {
        let cfg = duckdb::Config::default()
            .access_mode(duckdb::AccessMode::ReadOnly)
            .context("configuring read-only duckdb")
            .map_err(StoreError::Other)?;
        let conn = Connection::open_with_flags(path.as_ref(), cfg)
            .context("opening corpus read-only")
            .map_err(StoreError::Other)?;
        Ok(Self { conn: Arc::new(Mutex::new(conn)) })
    }

    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()
            .context("opening in-memory corpus")
            .map_err(StoreError::Other)?;
        conn.execute_batch(crate::schema::SCHEMA)
            .context("applying schema")
            .map_err(StoreError::Other)?;
        Ok(Self { conn: Arc::new(Mutex::new(conn)) })
    }

    /// Insert or replace a batch. Replace rather than ignore, because GenBank
    /// records are revised and a re-ingest should pick the revision up.
    pub fn upsert(&self, rows: &[InsertRow]) -> Result<usize> {
        if rows.is_empty() {
            return Ok(0);
        }
        let mut conn = self.conn.lock().expect("corpus mutex");
        let tx = conn.transaction().map_err(|e| StoreError::Other(e.into()))?;
        {
            let mut stmt = tx
                .prepare(
                    "INSERT OR REPLACE INTO sequences (
                        accession, pathogen, segment_name, strain_name,
                        collected_lower, collected_upper, date_precision, released,
                        country, admin1_code, admin1_name, geo_confidence, geo_raw,
                        host, host_raw, length, sequence_hash, sequence,
                        analysis_grade, qc_ambiguous, qc_coverage,
                        ingested_at, corpus_version)
                     VALUES (?,?,?,?, ?,?,?,?, ?,?,?,?,?, ?,?,?,?,?, ?,?,?, now(), ?)",
                )
                .map_err(|e| StoreError::Other(e.into()))?;
            for r in rows {
                stmt.execute(duckdb::params![
                    r.accession, r.pathogen, r.segment_name, r.strain_name,
                    r.collected_lower, r.collected_upper, r.date_precision, r.released,
                    r.country, r.admin1_code, r.admin1_name, r.geo_confidence, r.geo_raw,
                    r.host, r.host_raw, r.length, r.sequence_hash, r.sequence,
                    r.analysis_grade, r.qc_ambiguous, r.qc_coverage,
                    r.corpus_version,
                ])
                .map_err(|e| StoreError::Other(e.into()))?;
            }
        }
        tx.commit().map_err(|e| StoreError::Other(e.into()))?;
        Ok(rows.len())
    }

    /// Run a compiled query and return rows as JSON objects, so the tool layer
    /// does not need a struct per query shape.
    pub fn query_json(&self, q: &CompiledQuery) -> Result<Vec<serde_json::Value>> {
        let conn = self.conn.lock().expect("corpus mutex");
        let mut stmt = conn.prepare(&q.sql).map_err(|e| StoreError::Other(e.into()))?;

        let boxed: Vec<Box<dyn ToSql>> = q
            .params
            .iter()
            .map(|p| -> Box<dyn ToSql> {
                match p {
                    Param::Text(s) => Box::new(s.clone()),
                    Param::Int(i) => Box::new(*i),
                    // DuckDB takes an ISO string and casts; this avoids a
                    // chrono<->duckdb type dependency in the query layer.
                    Param::Date(d) => Box::new(d.to_string()),
                }
            })
            .collect();

        let mut rows = stmt
            .query(params_from_iter(boxed.iter().map(|b| b.as_ref())))
            .map_err(|e| StoreError::Other(e.into()))?;

        // Column names are only available once the statement has executed;
        // reading them from the prepared statement beforehand panics.
        let names: Vec<String> = rows
            .as_ref()
            .map(|s| s.column_names().iter().map(|n| n.to_string()).collect())
            .unwrap_or_default();

        let mut out = Vec::new();
        while let Some(row) = rows.next().map_err(|e| StoreError::Other(e.into()))? {
            let mut obj = serde_json::Map::new();
            for (i, name) in names.iter().enumerate() {
                obj.insert(name.clone(), value_to_json(row, i));
            }
            out.push(serde_json::Value::Object(obj));
        }
        Ok(out)
    }

    pub fn coverage(&self) -> Result<Vec<CoverageRow>> {
        let conn = self.conn.lock().expect("corpus mutex");
        let mut stmt = conn
            .prepare(crate::schema::COVERAGE_SQL)
            .map_err(|e| StoreError::Other(e.into()))?;
        let rows = stmt
            .query_map([], |r| {
                Ok(CoverageRow {
                    pathogen: r.get(0)?,
                    gene: r.get(1)?,
                    records: r.get(2)?,
                    unique_sequences: r.get(3)?,
                    analysis_grade: r.get::<_, Option<i64>>(4)?.unwrap_or(0),
                    earliest: r.get::<_, Option<String>>(5).ok().flatten(),
                    latest: r.get::<_, Option<String>>(6).ok().flatten(),
                    day_precision: r.get::<_, Option<i64>>(7)?.unwrap_or(0),
                    year_precision: r.get::<_, Option<i64>>(8)?.unwrap_or(0),
                    no_state: r.get::<_, Option<i64>>(9)?.unwrap_or(0),
                    unclassified: r.get::<_, Option<i64>>(10)?.unwrap_or(0),
                    last_ingest: r.get::<_, Option<String>>(11).ok().flatten(),
                })
            })
            .map_err(|e| StoreError::Other(e.into()))?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|e| StoreError::Other(e.into()))
    }

    /// Accessions already held, so an incremental sync does not refetch them.
    pub fn known_accessions(&self, pathogen: &str, gene: &str) -> Result<Vec<String>> {
        let conn = self.conn.lock().expect("corpus mutex");
        let mut stmt = conn
            .prepare("SELECT accession FROM sequences WHERE pathogen = ? AND segment_name = ?")
            .map_err(|e| StoreError::Other(e.into()))?;
        let rows = stmt
            .query_map([pathogen, gene], |r| r.get::<_, String>(0))
            .map_err(|e| StoreError::Other(e.into()))?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|e| StoreError::Other(e.into()))
    }

    /// Raw rows for eyeballing what actually landed. The *raw* qualifier
    /// strings are what matter here: normalised nulls tell you a field was
    /// missing, not why.
    pub fn sample(&self, n: usize) -> Result<Vec<(String, String, String, String, String, i64, bool)>> {
        let conn = self.conn.lock().expect("corpus mutex");
        let mut stmt = conn
            .prepare(
                "SELECT accession, COALESCE(strain_name,''), geo_raw, host_raw,
                        COALESCE(CAST(collected_lower AS VARCHAR),''), length, analysis_grade
                 FROM sequences ORDER BY random() LIMIT ?",
            )
            .map_err(|e| StoreError::Other(e.into()))?;
        let rows = stmt
            .query_map([n as i64], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?))
            })
            .map_err(|e| StoreError::Other(e.into()))?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|e| StoreError::Other(e.into()))
    }

    /// Accession prefixes with counts. GenBank divisions are visible in the
    /// prefix, which is the quickest way to spot a corpus full of patent or
    /// bulk-submitted sequences rather than field isolates.
    pub fn accession_prefixes(&self) -> Result<Vec<(String, i64)>> {
        let conn = self.conn.lock().expect("corpus mutex");
        let mut stmt = conn
            .prepare(
                "SELECT regexp_extract(accession, '^([A-Z]+)', 1) AS prefix, count(*) AS n
                 FROM sequences GROUP BY 1 ORDER BY n DESC",
            )
            .map_err(|e| StoreError::Other(e.into()))?;
        let rows = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(|e| StoreError::Other(e.into()))?;
        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|e| StoreError::Other(e.into()))
    }

    pub fn record_count(&self) -> Result<i64> {
        let conn = self.conn.lock().expect("corpus mutex");
        conn.query_row("SELECT count(*) FROM sequences", [], |r| r.get(0))
            .map_err(|e| StoreError::Other(e.into()))
    }

    /// Fetches sequences as `(accession, sequence_bytes)` for alignment or tree building.
    pub fn fetch_sequences(
        &self,
        pathogen: &str,
        gene: &str,
        accessions: &[String],
        limit: usize,
    ) -> Result<Vec<(String, Vec<u8>)>> {
        let conn = self.conn.lock().expect("corpus mutex");
        if accessions.is_empty() {
            let mut stmt = conn
                .prepare(
                    "SELECT accession, sequence FROM sequences
                     WHERE pathogen = ? AND segment_name = ? AND analysis_grade = TRUE
                     ORDER BY collected_lower DESC NULLS LAST
                     LIMIT ?",
                )
                .map_err(|e| StoreError::Other(e.into()))?;
            let rows = stmt
                .query_map(duckdb::params![pathogen, gene, limit as i64], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?))
                })
                .map_err(|e| StoreError::Other(e.into()))?;
            rows.collect::<std::result::Result<Vec<_>, _>>()
                .map_err(|e| StoreError::Other(e.into()))
        } else {
            let placeholders = vec!["?"; accessions.len()].join(", ");
            let sql = format!(
                "SELECT accession, sequence FROM sequences WHERE accession IN ({placeholders}) LIMIT ?"
            );
            let mut stmt = conn.prepare(&sql).map_err(|e| StoreError::Other(e.into()))?;
            let mut params: Vec<Box<dyn ToSql>> = accessions
                .iter()
                .map(|a| Box::new(a.clone()) as Box<dyn ToSql>)
                .collect();
            params.push(Box::new(limit as i64));
            let mut rows = stmt
                .query(params_from_iter(params.iter().map(|b| b.as_ref())))
                .map_err(|e| StoreError::Other(e.into()))?;
            let mut out = Vec::new();
            while let Some(r) = rows.next().map_err(|e| StoreError::Other(e.into()))? {
                out.push((
                    r.get::<_, String>(0).map_err(|e| StoreError::Other(e.into()))?,
                    r.get::<_, Vec<u8>>(1).map_err(|e| StoreError::Other(e.into()))?,
                ));
            }
            Ok(out)
        }
    }

    /// Writes classification results back after a Nextclade run.
    pub fn set_classification(
        &self,
        calls: &[(String, String, Option<String>, f64, String, String)],
    ) -> Result<usize> {
        let mut conn = self.conn.lock().expect("corpus mutex");
        let tx = conn.transaction().map_err(|e| StoreError::Other(e.into()))?;
        {
            let mut stmt = tx
                .prepare(
                    "UPDATE sequences SET classification_label = ?, classification_parent = ?,
                     classification_support = ?, classification_scheme = ?,
                     classification_version = ? WHERE accession = ?",
                )
                .map_err(|e| StoreError::Other(e.into()))?;
            for (acc, label, parent, support, scheme, version) in calls {
                stmt.execute(duckdb::params![label, parent, support, scheme, version, acc])
                    .map_err(|e| StoreError::Other(e.into()))?;
            }
        }
        tx.commit().map_err(|e| StoreError::Other(e.into()))?;
        Ok(calls.len())
    }
}

impl Clone for Corpus {
    fn clone(&self) -> Self {
        Self { conn: Arc::clone(&self.conn) }
    }
}

/// Converts a cell to JSON by inspecting its actual type.
///
/// Probing types in sequence does not work: DuckDB will happily coerce a
/// DOUBLE to an integer, so trying `i64` first silently truncates every
/// proportion to zero. The tag has to be read.
fn value_to_json(row: &duckdb::Row<'_>, i: usize) -> serde_json::Value {
    use duckdb::types::ValueRef;
    use serde_json::Value as J;

    let Ok(v) = row.get_ref(i) else { return J::Null };
    match v {
        ValueRef::Null => J::Null,
        ValueRef::Boolean(b) => J::Bool(b),
        ValueRef::TinyInt(n) => J::from(n),
        ValueRef::SmallInt(n) => J::from(n),
        ValueRef::Int(n) => J::from(n),
        ValueRef::BigInt(n) => J::from(n),
        ValueRef::HugeInt(n) => J::from(n as i64),
        ValueRef::UTinyInt(n) => J::from(n),
        ValueRef::USmallInt(n) => J::from(n),
        ValueRef::UInt(n) => J::from(n),
        ValueRef::UBigInt(n) => J::from(n),
        ValueRef::Float(f) => J::from(f),
        ValueRef::Double(f) => J::from(f),
        ValueRef::Decimal(d) => d.to_string().parse::<f64>().map(J::from).unwrap_or(J::Null),
        ValueRef::Text(t) => J::String(String::from_utf8_lossy(t).into_owned()),
        ValueRef::Blob(_) => J::Null,
        other => J::String(format!("{other:?}")),
    }
}
