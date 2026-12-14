# Why there is a database at all

> *"I thought the whole idea of MCP is that we ask the model a question, and
> from the NLP it knows which of our tools to call to achieve giving an accurate
> enough result?"*

That is right, and it is the part the design keeps. The question MCP answers is
**which tool to call and with what arguments**. It does not answer **where that
tool gets its data**, and those are separate problems.

When the model decides to call:

```
corpus_aggregate(pathogen="prrsv-2", gene="ORF5", states=["IA"],
                 from=2005-01-01, group_by=["lineage","year"])
```

something still has to produce the numbers. There are two candidates: NCBI over
the wire, or a local copy. The model's language ability is identical either way.
What differs is how long it takes, whether the answer is the same tomorrow, and
whether a zero means anything.

---

## The same question, both ways

**"Lineage distribution in Iowa, 2005 to today."** Roughly 18,000 Iowa ORF5
records.

| | Live NCBI per question | Local corpus |
|---|---|---|
| Retrieval | ~90 `efetch` calls at 200 records each | one table scan |
| Rate limit | 10 req/s with a key, 3 without | none |
| Classification | Nextclade on ~18,000 sequences | already stored |
| Metadata cleanup | re-parse every record, every time | done at ingest |
| Realistic wall clock | **2–6 minutes** | **~50 ms** |
| Same answer next week? | no | yes, by corpus version |
| Cost of the follow-up question | the same again | ~50 ms |

The follow-up row is the one that decides it. Surveillance is not one question;
it is six in a row, each a refinement of the last. "Now split that by quarter."
"Now just L1C.5." "Now compare with Minnesota." Against live NCBI every one of
those re-downloads and re-classifies the same eighteen thousand sequences.

## Classification is the expensive part, and it never changes

Nextclade on a given sequence with a given dataset version returns the same
lineage every time. It is a pure function. Running it live per question means
recomputing a deterministic result over and over — which is the definition of
work that should be cached.

So that is most of what the database is: **the stored output of expensive
deterministic computation**, keyed to the dataset version that produced it.
Change the dataset version and the stored calls are invalidated and recomputed
once, not per question.

## Three things live fetching cannot do at all

**Reproducibility.** GenBank records get revised, re-annotated and suppressed. A
report citing "34% L1C.5 in Q3" is only checkable if the exact input set still
exists. `corpus_version` is what makes that possible; a live query has no
version.

**Telling absence from ignorance.** If a live query for Nebraska returns
nothing, is Nebraska clean, or did the request fail, or has nobody submitted?
The three are indistinguishable. With a corpus, `corpus_coverage` says "Nebraska
has 3,180 records, most recent Nov 2026" or "Nebraska has 61 records" and the
model can say which situation it is in. **This is the failure mode most likely
to put a wrong number in front of someone who acts on it.**

**Normalisation.** `USA: Iowa`, `USA:IA`, `Iowa, USA` and `USA: Iowa, Story
County` have to collapse to one key, and year-only dates have to be excluded
from quarterly questions rather than silently landed in Q1. Doing that work at
ingest means it is done once, consistently, and is auditable. Doing it inside
every query means it is done differently depending on what came back.

## What is actually stored

| Table | Contents | Why not recompute |
|---|---|---|
| `sequences` | normalised metadata + compressed sequence | the normalisation is the work |
| ↳ classification columns | lineage, support, scheme version | deterministic and expensive |
| `corpus_versions` | snapshot manifests | GenBank is mutable |
| `ingest_log` | what synced, what failed | distinguishes absence from ignorance |
| `divergence_findings` | screening hits **plus human review state** | a reviewer's verdict exists nowhere else |
| `lineage_distance_stats` | per-lineage distance distributions | needs the whole corpus to compute |

The last two cannot come from NCBI at any speed, because they do not exist
there. A reviewer marking a finding as "recombinant, not novel" is information
your system created.

## Why DuckDB specifically

Columnar, so `GROUP BY lineage, quarter` over 84,000 rows is a scan of two
columns rather than 84,000 row reads. Embedded, so there is no database server
to run, secure or back up separately — it is a file. Reads Parquet directly, so
snapshots are portable. For a single-writer analytical workload this is close to
the ideal shape, and it is why the whole thing fits on a €4 instance.

## Where you were right: live NCBI still belongs in the tool set

There is a real role for live fetching, and the current build has it as
`ncbi_fetch`:

- an accession published this morning that the nightly sync has not seen
- a reference or outgroup the user names explicitly
- a non-swine sequence outside the corpus's scope entirely

What it does **not** do is answer questions about counts, trends or
distributions. The tool description says so, and results from it are marked as
not belonging to any corpus version — because a number derived from them is not
reproducible until the records are ingested.

So the split is:

```
"How much L1C.5 in Iowa this year?"      → corpus      (fast, versioned, reproducible)
"Pull PV883102.1, I just saw it"         → ncbi_fetch  (live, slow, unversioned)
"Classify this FASTA I'm uploading"      → classify    (no corpus needed at all)
"Build me a tree of those"               → align + build_tree
```

The model picks between these from the question. That is exactly the MCP story
you described — the corpus just makes the first line of that table possible to
answer at all.

## The one case where you would not need it

If the tool were purely *"here are my sequences, classify them and draw a
tree"*, there would be no corpus and no DuckDB. Everything would be `classify`,
`align`, `build_tree` on user-supplied input, and live NCBI for the occasional
reference.

That is a coherent, smaller product. But it is not the one the spec described.
"Several decades of data", "what changed since last quarter" and "geographic
spread" are aggregate questions over history, and aggregate questions need the
history to be somewhere you can aggregate it.
