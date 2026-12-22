# SPMS — Swine Pathogen MCP Server

[![CI](https://github.com/propenster/swine-pathogen-mcp-server/actions/workflows/ci.yml/badge.svg)](https://github.com/propenster/swine-pathogen-mcp-server/actions/workflows/ci.yml)
[![DOI](https://zenodo.org/badge/github/1502043622.svg)](https://doi.org/10.5281/zenodo.25438356)
[![License: MIT](https://img.shields.io/badge/License-MIT-blue.svg)](https://opensource.org/licenses/MIT)
[![M8ven Score](https://m8ven.ai/badge/mcp/propenster/swine-pathogen-mcp-server)](https://m8ven.ai/mcp/propenster/swine-pathogen-mcp-server?s=readme)

**An MCP server between you and 24+ years of PRRSV and Swine Influenza A Virus sequence data.**

**Live Demo:** [spms.propenster.me](https://spms.propenster.me/)

SPMS lets you ask questions in plain English over a locally ingested GenBank corpus (~90,000 sequences across **PRRSV-1/2 ORF5** and **swIAV HA/NA**) and have an LLM automatically run validated database queries, compute 95% Wilson confidence intervals, align sequences with **MAFFT**, infer phylogenies with **FastTree / IQ-TREE 2**, and classify clades with **Nextclade**.

- **What is MCP?** The **Model Context Protocol (MCP)** is an open standard that lets AI models discover and call real, structured tools instead of guessing from memory. Here, `sentinel-mcp` exposes 11 bioinformatics and surveillance tools over `stdio` and HTTP so the same server works both behind our web console and directly inside **Claude Desktop** or **Cursor**.
- **Local or Hosted LLMs:** Run **100% locally and air-gapped** with **Ollama** (`qwen2.5:3b` / `qwen2.5:1.5b` — no data leaves your machine), or plug in a **hosted API** like **Google Gemini 2.5 Flash** (`GEMINI_API_KEY`) for sub-second responses with built-in per-user daily rate limits.

The web console is one clean screen: a corpus strip and collapsible sidebar showing what the system holds, and a conversation. Tables, confidence intervals, alignments, and downloadable Newick trees appear inline next to the question that prompted them.

> **Start with [`docs/DESIGN-REVIEW.md`](docs/DESIGN-REVIEW.md)** if you are coming from the v0.1 spec. It explains what changed and why, including three domain errors in the original that would have produced confidently wrong output.

---

## Demo Recordings

Walkthroughs of SPMS querying the local GenBank corpus, computing counts with 95% Wilson confidence intervals, running live MAFFT alignments, and inferring FastTree phylogenies:

### 1. Live Subtype & Clade Classification (Unlabeled swIAV HA → H1N1 in ~2s via BLAST / octoFLU)
![Live Subtype and Clade Classification](docs/demos/spms-demo-classify.gif)

[Full-resolution video: `spms-demo-classify.mp4`](docs/demos/spms-demo-classify.mp4)

### 2. Core Surveillance Queries, MAFFT Alignment & Phylogeny
![Core Surveillance Queries, MAFFT Alignment & Phylogeny](docs/demos/spms-demo-1.gif)

[Full-resolution video: `spms-demo-1.mp4`](docs/demos/spms-demo-1.mp4)

### 3. Corpus Coverage, Filtering & Aggregation
![Corpus Coverage, Filtering & Aggregation](docs/demos/spms-demo-2.gif)

[Full-resolution video: `spms-demo-2.mp4`](docs/demos/spms-demo-2.mp4)

### 4. Multi-Pathogen Queries & End-to-End Tool Execution
![Multi-Pathogen Queries & End-to-End Tool Execution](docs/demos/spms-demo-3.gif)

[Full-resolution video: `spms-demo-3.mp4`](docs/demos/spms-demo-3.mp4)

---

## What it does

Ask in plain language; get an answer with its denominator and tool trace attached.

```text
> Which PRRSV-2 sublineages gained ground in Iowa and Minnesota this year?

  ✓ route             reading the question · 0.6 s
  ✓ corpus_aggregate  group_by lineage, year · 0.1 s

  L1C.5   21.4% → 33.8%   +12.4 pp   95% CI 30.1–37.7
  L1H     34.9% → 28.2%    −6.7 pp   95% CI 24.8–31.9
  L1A     17.2% → 16.4%    −0.8 pp   95% CI 13.5–19.7

  corpus 2026-12-17T14:25Z · n = 1,284 · 412 excluded (date precision)
  pathogen=prrsv-2 gene=ORF5 from=2025-01-01 to=2026-12-17 states=IA|MN …
```

Three properties that are load-bearing rather than cosmetic:

- **Every number carries its conditions.** Corpus version, canonical query, denominator, and what was excluded and why.
- **Proportions come with 95% Wilson confidence intervals.** A sublineage in 3 of 5 sequences is not 60% prevalence, and the UI will not let it read that way.
- **Missing data is reported as missing data**, never as absence of virus.

## Architecture

```text
  Browser
     │  SSE, authenticated at the edge (Cloudflare Access)
     ▼
  SvelteKit  ──────────────────────────────┐
     │  HTTP, internal network only        │  server-rendered shell
     ▼                                     │  + SSE relay
  sentinel-api  (Rust, axum)               │
     │  LLM router (Gemini 2.5 Flash / Ollama) · per-user daily rate limit
     │  MCP client · deterministic pipelines
     ▼
  sentinel-mcp  (Rust, rmcp)  ◄──── stdio ──── Claude Desktop, Cursor, …
     │
     ├── sentinel-store   DuckDB corpus, validated query DSL
     └── sentinel-tools   MAFFT · IQ-TREE 2 · FastTree · TreeTime · Nextclade
                          bounded subprocesses, job queue, content-addressed cache
```

The MCP server binds loopback and is never exposed to the browser. It speaks `stdio` as well as HTTP, so the same binary that backs the web app plugs into Claude Desktop with no second code path.

## MCP tools

Eleven tools, split by kind of work rather than by pathogen:

| Tool | Purpose | Status |
|---|---|---|
| `corpus_coverage` | What the corpus holds (counts, date ranges, metadata completeness). | **Wired (DuckDB)** |
| `corpus_search` | Individual records matching a validated filter. | **Wired (DuckDB)** |
| `corpus_aggregate` | Counts and proportions with 95% Wilson CIs over 1–2 dimensions. | **Wired (DuckDB)** |
| `align` | Multiple sequence alignment via MAFFT (capped at 100 seqs). | **Wired (MAFFT + JobQueue)** |
| `build_tree` | ML phylogeny via FastTree (seconds) or IQ-TREE 2 (minutes), downloadable `.nwk`. | **Wired (FastTree/IQ-TREE + JobQueue)** |
| `job` | `status` / `result` / `cancel` / `list` for deferred compute jobs. | **Wired (JobQueue)** |
| `classify` | Lineage/clade assignment (PRRSV-1/2 ORF5 via Nextclade; swIAV via USDA-ARS octoFLU BLAST). | **Wired (Nextclade + octoFLU BLAST)** |
| `time_tree` | Time-scaled phylogeny & clock-rate estimation via TreeTime. | **Wrapper ready; MCP stub** |
| `screen_divergence` | Ranked review candidates — see [`docs/NOVELTY.md`](docs/NOVELTY.md). | **Schema ready; MCP stub** |
| `ncbi_fetch` | Live E-utilities fetch for records not yet in the corpus. | **Ingest engine ready; MCP stub** |
| `run_python` | Sandboxed Python (`biopython`, `pandas`, `scipy`, `dendropy`). | **Gated on `SENTINEL_PYTHON_SANDBOX`** |

Why both a local corpus *and* live NCBI: [`docs/WHY-A-CORPUS.md`](docs/WHY-A-CORPUS.md). Scaling measurements: [`docs/SCALE.md`](docs/SCALE.md).

## Quick start (WSL / Linux)

Full walkthrough: [`QUICKSTART.md`](QUICKSTART.md).

```bash
# 1. External bioinformatics binaries (mamba / micromamba)
micromamba create -n sentinel -c conda-forge -c bioconda \
    mafft iqtree fasttree treetime nextclade seqkit
micromamba activate sentinel

./scripts/preflight.sh          # reports what is present and what is missing

# 2. Build release binaries
cargo build --release --workspace

# 3. Ingest GenBank records into DuckDB (resumable; skips known accessions)
export SENTINEL_DB=$PWD/corpus.duckdb
export NCBI_API_KEY=...         # 10 req/s instead of 3
./target/release/sentinel ingest --pathogen prrsv-2 --gene ORF5 --from 2024/01/01 --to 2026/12/31
./target/release/sentinel ingest --pathogen swiav   --gene HA   --from 2024/01/01 --to 2026/12/31
./target/release/sentinel ingest --pathogen swiav   --gene NA   --from 2024/01/01 --to 2026/12/31

# 4. Classify PRRSV-1/2 ORF5 sequences with Nextclade
nextclade dataset get --name community/isuvdl/mazeller/prrsv2/orf5/yimim2023 --output-dir data/refs/prrsv2_orf5
./target/release/sentinel classify --pathogen prrsv-2 --gene ORF5
./target/release/sentinel coverage

# 5. Serve (uses Gemini 2.5 Flash when GEMINI_API_KEY is set, or local Ollama qwen2.5:3b)
export GEMINI_API_KEY=...       # optional; omit to use local Ollama
export SENTINEL_DAILY_LIMIT=20  # per-user daily cap (0 to disable locally)
./target/release/sentinel-api   # Terminal 1 (spawns sentinel-mcp over stdio)
cd web && npm install && npm run dev  # Terminal 2 -> http://localhost:5173
```

### Claude Desktop (MCP stdio)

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

The tests encode domain and safety rules rather than just mechanics: US and European swine IAV resolve to different schemes; an HA clade label is refused on an internal gene; year-precision records return "cannot tell" for a quarterly window rather than being assigned to Q1; no caller text reaches SQL; `swiav` defaults to `HA` rather than `ORF5`; per-user daily rate limits are enforced; and IQ-TREE is budgeted an order of magnitude above FastTree.

## Deployment

See [`deploy/`](deploy/). Supports Docker Compose behind **Cloudflare Tunnel + Cloudflare Access** (free up to 50 users), or a single container on Render.

Default production configuration uses **Gemini 2.5 Flash** (`GEMINI_API_KEY`) with a per-user daily cap (`SENTINEL_DAILY_LIMIT=20`). Local inference via Ollama (`qwen2.5:3b` / `qwen2.5:1.5b`) is supported out of the box for air-gapped lab deployments.

## Status

Working alpha. The DuckDB corpus (tested with ~90,000 GenBank records across PRRSV-1/2 ORF5 and swIAV HA/NA), NCBI E-utilities ingester, Nextclade PRRSV-1/2 lineage classifier, validated query DSL with Wilson 95% CIs, MAFFT alignment, FastTree/IQ-TREE 2 phylogeny inference with `.nwk` download, Gemini 2.5 Flash + Ollama routing, per-user rate limiting, and SvelteKit web console are implemented and running end-to-end. Remaining work: wiring `time_tree`, `ncbi_fetch`, `screen_divergence`, and octoFLU swIAV classification.

## Citation

If you use SPMS in your research or surveillance workflow, please cite it via Zenodo:

```bibtex
@software{Olusegun_spms_2026,
  author       = {Olusegun, Faith Emmanuel},
  title        = {SPMS: Swine Pathogen MCP Server},
  year         = 2026,
  publisher    = {Zenodo},
  version      = {v0.1.0},
  doi          = {10.5281/zenodo.25438356},
  url          = {https://doi.org/10.5281/zenodo.25438356}
}
```

## Licence

MIT. Classification nomenclatures are the work of their authors; cite the original publications, not this tool.
