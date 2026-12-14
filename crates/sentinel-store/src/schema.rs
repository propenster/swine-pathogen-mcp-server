//! The corpus schema, as DuckDB DDL.

/// Applied at startup; every statement is idempotent so this doubles as the
/// migration path for a fresh install.
pub const SCHEMA: &str = r#"
-- One row per GenBank record. Normalised on ingest: see sentinel_core::normalize.
CREATE TABLE IF NOT EXISTS sequences (
    accession            VARCHAR PRIMARY KEY,  -- versioned, e.g. OQ123456.1
    pathogen             VARCHAR NOT NULL,
    segment_name         VARCHAR NOT NULL,
    segment_number       UTINYINT,
    strain_name          VARCHAR,

    -- Dates are stored as the interval the record is consistent with, never as
    -- a point. A year-precision record spans Jan 1 to Dec 31 and is excluded
    -- from quarterly questions rather than being assigned to Q1.
    collected_lower      DATE,
    collected_upper      DATE,
    date_precision       VARCHAR,              -- day | month | year
    released             DATE,                 -- GenBank visibility date

    country              VARCHAR,
    admin1_code          VARCHAR,              -- two-letter USPS code where resolved
    admin1_name          VARCHAR,
    geo_confidence       VARCHAR,
    geo_raw              VARCHAR,              -- the original string, always kept

    host                 VARCHAR,
    host_raw             VARCHAR,

    length               INTEGER NOT NULL,
    sequence_hash        VARCHAR NOT NULL,     -- blake3 of ungapped uppercase seq
    sequence             BLOB,                 -- zstd-compressed

    classification_label   VARCHAR,
    classification_parent  VARCHAR,
    classification_support DOUBLE,
    classification_scheme  VARCHAR,
    classification_version VARCHAR,
    rflp                 VARCHAR,

    analysis_grade       BOOLEAN NOT NULL DEFAULT FALSE,
    qc_ambiguous         DOUBLE,
    qc_coverage          DOUBLE,

    ingested_at          TIMESTAMP NOT NULL,
    corpus_version       VARCHAR NOT NULL
);

-- The access patterns that matter: filter by pathogen+gene+date, then group.
CREATE INDEX IF NOT EXISTS idx_seq_main ON sequences (pathogen, segment_name, collected_lower);
CREATE INDEX IF NOT EXISTS idx_seq_state ON sequences (admin1_code, collected_lower);
CREATE INDEX IF NOT EXISTS idx_seq_lineage ON sequences (classification_label);
CREATE INDEX IF NOT EXISTS idx_seq_hash ON sequences (sequence_hash);
CREATE INDEX IF NOT EXISTS idx_seq_released ON sequences (released);

-- Snapshots. Every answer cites one, so a number can be reproduced later even
-- though GenBank itself has moved on.
CREATE TABLE IF NOT EXISTS corpus_versions (
    version        VARCHAR PRIMARY KEY,
    created_at     TIMESTAMP NOT NULL,
    record_count   BIGINT NOT NULL,
    earliest       DATE,
    latest         DATE,
    source_query   VARCHAR,
    notes          VARCHAR
);

-- What the ingester has and has not managed to fetch. Without this the system
-- cannot distinguish "no L1C.5 in Nebraska" from "Nebraska has not been synced".
CREATE TABLE IF NOT EXISTS ingest_log (
    id             BIGINT PRIMARY KEY,
    started_at     TIMESTAMP NOT NULL,
    finished_at    TIMESTAMP,
    pathogen       VARCHAR,
    segment_name   VARCHAR,
    window_from    DATE,
    window_to      DATE,
    fetched        INTEGER NOT NULL DEFAULT 0,
    inserted       INTEGER NOT NULL DEFAULT 0,
    updated        INTEGER NOT NULL DEFAULT 0,
    rejected       INTEGER NOT NULL DEFAULT 0,
    reject_reasons VARCHAR,
    status         VARCHAR NOT NULL,
    error          VARCHAR
);

-- Divergence screening results. Kept as evidence rows with scores, never as a
-- boolean "novel" column: see docs/NOVELTY.md for why that distinction is the
-- whole point.
CREATE TABLE IF NOT EXISTS divergence_findings (
    id                  BIGINT PRIMARY KEY,
    accession           VARCHAR NOT NULL REFERENCES sequences(accession),
    detected_at         TIMESTAMP NOT NULL,
    corpus_version      VARCHAR NOT NULL,

    nearest_reference   VARCHAR,
    nearest_distance    DOUBLE,
    -- Where nearest_distance falls in the empirical within-lineage distance
    -- distribution. This, not a fixed percentage, is what makes the signal
    -- comparable across lineages with very different diversity.
    distance_percentile DOUBLE,
    placement_support   DOUBLE,
    breaks_monophyly    BOOLEAN,
    recombination_p     DOUBLE,
    temporal_outlier    BOOLEAN,

    composite_score     DOUBLE NOT NULL,
    review_state        VARCHAR NOT NULL DEFAULT 'pending',  -- pending|confirmed|rejected|artefact
    reviewer            VARCHAR,
    reviewed_at         TIMESTAMP,
    review_note         VARCHAR
);

CREATE INDEX IF NOT EXISTS idx_div_state ON divergence_findings (review_state, composite_score);

-- Cached reference distance distributions, recomputed per corpus version.
CREATE TABLE IF NOT EXISTS lineage_distance_stats (
    corpus_version  VARCHAR NOT NULL,
    pathogen        VARCHAR NOT NULL,
    segment_name    VARCHAR NOT NULL,
    lineage         VARCHAR NOT NULL,
    n               INTEGER NOT NULL,
    p50             DOUBLE,
    p95             DOUBLE,
    p99             DOUBLE,
    max_observed    DOUBLE,
    PRIMARY KEY (corpus_version, pathogen, segment_name, lineage)
);
"#;

/// Corpus coverage, so an answer can say what it is an answer *about*.
/// Reporting "0 sequences from Nebraska" without this is how a surveillance
/// system tells a confident lie.
pub const COVERAGE_SQL: &str = r#"
SELECT
    pathogen,
    segment_name,
    COUNT(*)                                       AS records,
    COUNT(DISTINCT sequence_hash)                  AS unique_sequences,
    SUM(CASE WHEN analysis_grade THEN 1 ELSE 0 END) AS analysis_grade,
    CAST(MIN(collected_lower) AS VARCHAR)          AS earliest,
    CAST(MAX(collected_upper) AS VARCHAR)          AS latest,
    SUM(CASE WHEN date_precision = 'day' THEN 1 ELSE 0 END)   AS day_precision,
    SUM(CASE WHEN date_precision = 'year' THEN 1 ELSE 0 END)  AS year_precision,
    SUM(CASE WHEN admin1_code IS NULL THEN 1 ELSE 0 END)      AS no_state,
    SUM(CASE WHEN classification_label IS NULL THEN 1 ELSE 0 END) AS unclassified,
    CAST(MAX(ingested_at) AS VARCHAR)              AS last_ingest
FROM sequences
GROUP BY 1, 2
ORDER BY 1, 2
"#;
