# SwinePathogen Sentinel

Genomic surveillance for US swine pathogens — PRRSV-1/2 and swine influenza A —
over a locally ingested GenBank corpus, exposed as an MCP server and a web
console.

Rust MCP server + DuckDB corpus + SvelteKit frontend. Phylogenetics via MAFFT,
IQ-TREE 2, FastTree and TreeTime, all behind a bounded job queue.

The interface is one screen: a corpus strip saying what the system holds, and a
conversation. There are no dashboards and no tabs — a phylogeny appears because
someone asked for one, inline, next to the question that prompted it.

> **Start with [`docs/DESIGN-REVIEW.md`](docs/DESIGN-REVIEW.md)** if you are
> coming from the v0.1 spec. It explains what changed and why, including three
> domain errors in the original that would have produced confidently wrong
> output.

---

## What it does

Ask in plain language; get an answer with its denominator attached.

```
> Which PRRSV-2 sublineages gained ground in Iowa and Minnesota this year?

  ✓ corpus_coverage    IA + MN, 2025–2026 · 0.1 s
  ✓ corpus_aggregate   group_by lineage, year · 0.3 s

  L1C.5   21.4% → 33.8%   +12.4 pp   95% CI 30.1–37.7
  L1H     34.9% → 28.2%    −6.7 pp   95% CI 24.8–31.9
  L1A     17.2% → 16.4%    −0.8 pp   95% CI 13.5–19.7

  L1C.5 is the one change the data supports — its intervals do not overlap.
  L1H's decline is consistent with displacement but the intervals touch.

  corpus 2026-12-08T06:00Z · n = 1,284 · 412 excluded (date precision)
  pathogen=prrsv-2 gene=ORF5 from=2025-01-01 to=2026-12-08 states=IA|MN …
```

Three properties that are load-bearing rather than cosmetic:

- **Every number carries its conditions.** Corpus version, canonical query,
  denominator, and what was excluded and why.
- **Proportions come with intervals.** A sublineage in 3 of 5 sequences is not
  60% prevalence, and the UI will not let it read that way.
- **Missing data is reported as missing data**, never as absence of virus.

## Architecture

```
  Browser
     │  SSE, authenticated at the edge (Cloudflare Access)
     ▼
  SvelteKit  ──────────────────────────────┐
     │  HTTP, internal network only        │  server-rendered shell
     ▼                                     │  + SSE relay
  sentinel-api  (Rust, axum)               │
     │  MCP client · deterministic pipelines
     ▼
  sentinel-mcp  (Rust, rmcp)  ◄──── stdio ──── Claude Desktop, Cursor, …
     │
     ├── sentinel-store   DuckDB corpus, validated query DSL
     └── sentinel-tools   MAFFT · IQ-TREE 2 · FastTree · TreeTime · Nextclade
                          bounded subprocesses, job queue, content-addressed cache
```

The MCP server binds loopback and is never exposed to the browser. It speaks
stdio as well as HTTP, so the same binary that backs the web app plugs into
Claude Desktop with no second code path — which is the part of "infrastructure,
not a chatbot" that actually pays off.

## MCP tools

Eleven, split by kind of work rather than by pathogen:

| Tool | Purpose |
|---|---|
| `corpus_coverage` | What the corpus holds. Call first. |
| `corpus_search` | Individual records matching a filter. |
| `corpus_aggregate` | Counts and proportions over 1–2 dimensions. Covers distribution, geography and period comparison. |
| `classify` | Lineage/clade assignment, scheme chosen by pathogen + gene + country. |
| `align` | MAFFT. |
| `build_tree` | FastTree (seconds) or IQ-TREE 2 (minutes). |
| `time_tree` | TreeTime. |
| `screen_divergence` | Ranked review candidates — see [`docs/NOVELTY.md`](docs/NOVELTY.md). |
| `ncbi_fetch` | Live E-utilities, for material not in the corpus. Not for counts or trends. |
| `run_python` | Sandboxed conda environment (biopython, pandas, scipy, dendropy) for analysis the other tools do not cover. |
| `job` | status / result / cancel / list. |

Why both a corpus *and* live NCBI, when MCP already lets the model pick tools:
[`docs/WHY-A-CORPUS.md`](docs/WHY-A-CORPUS.md). Whether it scales to all of
PRRSV and swine IAV, with measurements: [`docs/SCALE.md`](docs/SCALE.md).

`surveillance_report` is an API endpoint, not a tool: a fixed five-step pipeline
belongs in Rust where it is deterministic, cached and testable.

## Quick start

Full walkthrough: [`QUICKSTART.md`](QUICKSTART.md).

## Quick start (WSL)

```bash
# 1. External binaries. Conda is the least painful route on WSL.
micromamba create -n sentinel -c conda-forge -c bioconda \
    mafft iqtree fasttree treetime nextclade seqkit
micromamba activate sentinel

./scripts/preflight.sh          # reports what is present and what is missing

# 2. Build
cargo build --release --workspace

# 3. Ingest. Start with one pathogen and one gene; this takes a while the
#    first time and is incremental afterwards.
export NCBI_API_KEY=...         # 10 req/s instead of 3
./target/release/sentinel ingest --pathogen prrsv-2 --gene ORF5 --from 1991-01-01

# 4. Classify the corpus
./target/release/sentinel classify --pathogen prrsv-2 --gene ORF5

# 5. Serve
./target/release/sentinel-mcp stdio      # for Claude Desktop
./target/release/sentinel-api            # for the web app
cd web && npm install && npm run dev
```

### Claude Desktop

```json
{
  "mcpServers": {
    "swine-sentinel": {
      "command": "/path/to/swine-sentinel/target/release/sentinel-mcp",
      "args": ["stdio"],
      "env": { "SENTINEL_DB": "/path/to/corpus.duckdb" }
    }
  }
}
```

## Tests

```bash
cargo test --workspace
```

The tests that matter are the ones encoding domain rules rather than mechanics:
US and European swine IAV resolve to different schemes; an HA clade label is
refused on an internal gene; a year-precision record returns "cannot tell" for a
quarterly window rather than being assigned to Q1; no caller text reaches SQL;
IQ-TREE is budgeted an order of magnitude above FastTree.

## Deployment

See [`deploy/`](deploy/). One Docker Compose stack, Cloudflare Tunnel for TLS
and **Cloudflare Access for authentication** — the tunnel alone authenticates
nobody.

Default configuration uses a hosted model API. Local inference via Ollama is
supported and is the right choice for an air-gapped lab deployment, but it is
not the default: it costs about 6 GB of RAM, which is two instance tiers, and
more than the API spend it saves at demo volume. See
[`docs/DESIGN-REVIEW.md`](docs/DESIGN-REVIEW.md) §C1.

## Status

Pre-alpha. The domain model, query compiler, tool wrappers, job queue and MCP
surface are implemented and tested. The DuckDB binding, ingest pipeline and
classification backends are scaffolded. Nothing here has been validated against
a known-answer historical window yet — see `docs/NOVELTY.md` for why that has to
happen before the divergence screen is worth anyone's attention.

## Licence

MIT. Classification nomenclatures are the work of their authors; cite the
original publications, not this tool.
