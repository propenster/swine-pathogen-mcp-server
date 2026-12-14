# Does the database hold all of PRRSV and swine IAV?

Yes, with roughly two orders of magnitude of headroom. Measured, not estimated.

## The corpus, at real volume

Every stratum worth ingesting, sized at or above current GenBank holdings.
swIAV dominates on record count because influenza has eight segments.

| Pathogen | Gene/segment | Records | Length |
|---|---|---:|---:|
| PRRSV-2 | ORF5 | 84,000 | 603 bp |
| PRRSV-2 | ORF7 | 14,000 | 372 bp |
| PRRSV-2 | NSP2 | 11,000 | 2,800 bp |
| PRRSV-2 | complete genome | 12,000 | 15,000 bp |
| PRRSV-1 | ORF5 | 9,500 | 603 bp |
| swIAV | HA, NA, PB2, PB1, PA, NP, MP, NS | 305,000 | 890–2,341 bp |
| | **Total** | **429,500** | |

**On disk: 0.52 GB**, sequences included, at 1,201 bytes per record.

## Query timings

Two vCPU, no GPU, cold = first execution, warm = repeat.

| Query | Cold | Warm | Rows |
|---|---:|---:|---:|
| Coverage across all 13 strata | 67 ms | 46 ms | 13 |
| 35-year lineage × year, PRRSV-2 ORF5, national | 6 ms | 3 ms | 756 |
| Lineage × quarter, IA+MN, 2 years, deduplicated | 6 ms | 4 ms | 168 |
| State × lineage, whole corpus, all pathogens | 6 ms | 5 ms | 525 |
| swIAV segment × clade × year, all 8 segments | 5 ms | 5 ms | 1,872 |
| Corpus-wide duplicate detection | 32 ms | 27 ms | 1 |
| Cohort retrieval, 500 sequences with blobs | 4 ms | 2 ms | 500 |

The 35-year national aggregate — the question the original design could not
answer at all without minutes of NCBI traffic — resolves in **6 milliseconds**.

## Ten times the corpus

Scaled to 4,295,000 records / 3.26 GB, which is roughly ten times everything
public that exists for these pathogens:

| Query | Cold | Warm |
|---|---:|---:|
| Coverage across all strata | 603 ms | 461 ms |
| 35-year lineage × year | 13 ms | 11 ms |
| Lineage × quarter, 2 states, deduplicated | 17 ms | 14 ms |
| State × lineage, whole corpus | 41 ms | 31 ms |
| swIAV segment × clade × year | 25 ms | 23 ms |
| Corpus-wide duplicate detection | 421 ms | 435 ms |
| Cohort retrieval with blobs | 6 ms | 2 ms |

A tenfold corpus costs roughly twofold on the grouped aggregates. That is what
columnar storage buys: `GROUP BY lineage, year` reads two columns, not four
million rows, and the sequence BLOBs sitting in the same table are never
touched.

Note the shape of the two slow rows. Coverage and duplicate detection are the
only queries that scan the whole table, and both are background work — coverage
is cached per corpus version, deduplication runs at ingest. The interactive
queries stay in the tens of milliseconds.

## Where the storage actually goes

1,201 bytes per record is the **pessimistic** figure: each sequence is
compressed independently, so the compressor cannot exploit the fact that
sequences within a sublineage are 95–98% identical. Two cheap improvements if it
ever matters:

- A zstd dictionary trained per lineage, which typically halves this.
- 2-bit packing before compression, since unambiguous DNA is four symbols.

Neither is worth doing at 0.5 GB. Both are there if the corpus grows an order of
magnitude.

## The real constraints, which are not the database

The database was never going to be the bottleneck. These are:

**Classification throughput.** Nextclade over 400,000 sequences is hours, not
milliseconds. It is a one-off at ingest plus an incremental per sync, and it is
cached — but a full reclassification after a dataset upgrade is an overnight
job. Budget for it.

**Tree size.** You cannot build a maximum-likelihood tree of 84,000 sequences.
IQ-TREE on more than a few thousand tips is impractical on any hardware you will
have. Every tree in this system is built from a *cohort* — a state, a quarter, a
sublineage — and anything corpus-wide needs a subsampling strategy
(per-lineage-per-year stratified samples). That is a product decision, not a
performance one, and the tool wrappers already refuse oversized cohorts rather
than starting a job that will not finish.

**Memory during alignment.** MAFFT on a large cohort is the one thing that can
take the host down; hence the `RLIMIT_AS` cap in `sentinel-tools/src/proc.rs`.

## One bug this exercise found

DuckDB permits exactly one read-write process per database file. The deployment
had `api` and `ingest` as separate containers both mounting `/data`, which is an
intermittent lock error under load — the worst kind.

Fixed: ingest runs as a scheduled task inside the api process, which is the
single writer. If ingest ever needs its own machine, the answer is to split the
file (a read-mostly `corpus.duckdb` rebuilt offline and swapped atomically, plus
a `state.duckdb` owned by the api for review state and jobs), never to share one
file between two writers.

## Reproducing this

`bench/` is not in the repo; the generator is ~80 lines of numpy and DuckDB.
Worth re-running against your real corpus once ingest works, because synthetic
sequences compress differently from real ones and the storage figure will move.
The query timings will not.
