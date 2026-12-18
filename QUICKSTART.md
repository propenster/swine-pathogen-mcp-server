# Running it on WSL Ubuntu

## What is actually implemented

Be clear on this before you start, so nothing surprises you:

| Part | State |
|---|---|
| Domain model — taxonomy, metadata normalisation, FASTA, QC, provenance | **Done**, tested |
| Query compiler — validated DSL → parameterised SQL | **Done**, tested |
| Tool wrappers — MAFFT, IQ-TREE 2, FastTree, TreeTime, job queue, cache | **Done**, tested |
| MCP server — 11 tools over stdio and HTTP (`align` & `build_tree` wired, 100-seq cap) | **Done**, runs |
| API — SSE, Gemini 2.5 Flash + Ollama router, per-user daily rate limit, MCP host | **Done**, runs |
| Frontend — SPMS sidebar, chat, tool traces, file upload, model picker, `.nwk` download | **Done**, runs |
| Corpus ingest from NCBI (with `5xx` retry & JSON sanitization) | **Done**, runs |
| DuckDB binding (read-write MCP + read-only CLI inspection) | **Done**, wired into all three corpus tools |
| **PRRSV-1/2 ORF5 classification** (`sentinel classify` via Nextclade) | **Done**, runs |
| **swIAV classification (octoFLU)**, `time_tree`, `ncbi_fetch`, `screen_divergence` | **Next** |

So: the whole loop runs today. You can ingest real GenBank records, classify PRRSV-1/2 ORF5 sequences with Nextclade, ask questions in plain English, run MAFFT alignments and FastTree phylogenies (with `.nwk` download), and get real counts back with 95% Wilson confidence intervals.

---

## Layout

```
swine-sentinel/
├── crates/
│   ├── sentinel-core/     Domain model. No I/O.
│   │   ├── taxonomy.rs      Lineage/clade schemes. Picks the scheme from
│   │   │                    pathogen + gene + country, and refuses an HA clade
│   │   │                    label on an internal gene.
│   │   ├── normalize.rs     GenBank free text → groupable fields. Dates as
│   │   │                    intervals with a precision flag.
│   │   ├── fasta.rs         Parser + QC gate.
│   │   ├── record.rs        The corpus row.
│   │   └── provenance.rs    Input manifests and reproduce.sh generation.
│   │
│   ├── sentinel-tools/    External binaries, bounded.
│   │   ├── proc.rs          Subprocess with wall-clock + RLIMIT_AS caps.
│   │   ├── align.rs         MAFFT.
│   │   ├── tree.rs          FastTree, IQ-TREE 2, TreeTime + cost estimates.
│   │   ├── job.rs           Async job queue, one heavy job at a time.
│   │   └── cache.rs         Content-addressed result cache.
│   │
│   ├── sentinel-store/    The corpus.
│   │   ├── query.rs         Validated query DSL → parameterised SQL.
│   │   └── schema.rs        DuckDB DDL.
│   │
│   ├── sentinel-mcp/      The MCP server.      → bin: sentinel-mcp
│   │   ├── server.rs        The 11 tools and their descriptions.
│   │   └── types.rs         Request/response shapes, Wilson intervals.
│   │
│   └── sentinel-api/      The web API.          → bins: sentinel-api, sentinel
│       ├── main.rs          axum + SSE. Spawns sentinel-mcp as an MCP client.
│       ├── llm.rs           Ollama streaming client.
│       └── cli.rs           doctor / digest / tools / (ingest: stub)
│
├── web/                   SvelteKit frontend
│   ├── src/routes/+page.svelte       The conversation
│   ├── src/lib/components/           Composer, Thinking, ToolTrace, …
│   ├── src/lib/files.ts              Attachment type detection
│   ├── src/lib/models.ts             Model catalogue
│   └── preview.src.html              Standalone design preview
│
├── docs/                  DESIGN-REVIEW · WHY-A-CORPUS · SCALE · NOVELTY
├── deploy/                compose.yaml, Dockerfiles (for later)
└── scripts/               setup-wsl.sh, preflight.sh
```

Three binaries, and it is worth knowing why:

- **`sentinel-mcp`** — the MCP server. Plugs into Claude Desktop directly.
- **`sentinel-api`** — the web API. Spawns `sentinel-mcp` as a child and speaks
  MCP to it. One tool implementation, two front doors; a bug in the tool surface
  shows up in development rather than in someone else's client.
- **`sentinel`** — operator CLI.

---

## Setup

**Extract beside the project, not inside it.** The archive contains a
top-level `swine-sentinel/` directory, so extracting from within an existing
`~/swine-sentinel` gives you `~/swine-sentinel/swine-sentinel/` — two source
trees, and `cargo build` in the outer one silently rebuilds the old code.

```bash
cd ~                       # not ~/swine-sentinel
tar -xzf swine-sentinel.tar.gz
cd swine-sentinel
./scripts/setup-wsl.sh
```

Confirm which build you are running at any time:

```bash
./target/release/sentinel version
```

If a command in this document is missing from that list, you are on an older
binary. Check for a nested copy with `find ~ -maxdepth 3 -name Cargo.toml`.

Installs Rust, Node 22, micromamba with the bioconda toolchain (MAFFT, IQ-TREE,
FastTree, TreeTime, Nextclade, seqkit), Ollama, and pulls `qwen3:4b`. Takes
15–30 minutes, mostly compiling and downloading. Safe to re-run.

Doing it by hand instead: see the script — it is short and does nothing clever.

Every new shell needs:

```bash
micromamba activate sentinel
```

---

## Step 1 — tests (no external tools needed)

```bash
cargo test --workspace
```

56 tests. First build takes a few minutes; the DuckDB binding is feature-gated
precisely so this stays fast.

The interesting ones encode domain rules rather than mechanics:

```bash
cargo test --workspace -- --nocapture \
  us_and_european_swine_iav_use_different_schemes \
  ha_clade_scheme_rejected_for_internal_genes \
  straddling_records_report_uncertainty_rather_than_guessing \
  no_user_text_is_interpolated_into_sql
```

## Step 2 — build

```bash
cargo build --release
./scripts/preflight.sh
```

`preflight.sh` reports what is installed and what each missing piece costs you.
Exits non-zero only if something genuinely required is absent.

## Step 3 — the MCP server on its own

```bash
./target/release/sentinel tools
```

Lists the 11 tools by starting the server, completing an MCP handshake, and
querying it. If that works, the protocol layer is sound.

Raw protocol, if you want to see it:

```bash
printf '%s\n' \
'{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"probe","version":"1"}}}' \
'{"jsonrpc":"2.0","method":"notifications/initialized"}' \
'{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"classify","arguments":{"pathogen":"swIAV","gene":"HA","accessions":["CY123456.1"]}}}' \
| ./target/release/sentinel-mcp stdio 2>/dev/null | tail -1 | python3 -m json.tool
```

That call deliberately omits `country`. The response warns that it defaulted to
US nomenclature and that European isolates would be labelled wrongly — the
check that exists because the original spec had the European dataset pointed at
Iowa sequences.

## Step 4 — environment check

```bash
./target/release/sentinel doctor
```

Reports external tools, Ollama reachability, which models are pulled, and
whether a corpus exists. **It flags any `gemma3` tag as unusable** — Gemma 3 has
no tool section in its chat template, so it cannot drive this application at any
size.

## Step 4b — load data

This is the step that makes every number real.

```bash
export SENTINEL_DB=$PWD/corpus.duckdb

# Start small. 200 records takes under a minute and is enough to see the
# whole system work.
./target/release/sentinel ingest --pathogen prrsv-2 --gene ORF5 --limit 200
```

Output:

```
corpus   /home/you/swine-sentinel/corpus.duckdb
query    ("Betaarterivirus suid 2"[Organism] OR "Porcine reproductive and …
rate     3 req/s (no NCBI_API_KEY — set one for 10 req/s)

84112 records match in GenBank
fetched    200  inserted    200  skipped     0  rejected    0

inserted 200 records in 24s
corpus now holds 200 records
```

Then look at what you got — **both** commands, not just coverage:

```bash
./target/release/sentinel coverage
./target/release/sentinel sample
```

```
pathogen   gene    records   unique   usable  span                     day% state%
prrsv-2    ORF5        200      198      187  2003-05-12 – 2026-11-02    44%    71%
```

Those last two columns are the point. **44% day-precision** means over half the
records cannot be placed in a specific quarter, so quarterly trends are
unreliable on this sample. **71% state** means geographic claims rest on
seven records in ten. Both numbers travel with every answer the system gives.

### Check that you got field isolates

`sentinel sample` prints accession prefixes and raw metadata. What you want to
see is varied prefixes, populated `geo_loc_name`, and real host strings. What
you do not want:

```
accession      strain      geo_loc_name/country   host    collected   len  qc
QB180290.1     —           —                      —       —           603  fail
QB180289.1     —           —                      —       —           603  fail
```

Blank source metadata, one accession prefix, heavy duplication and frameshift
failures together mean **patent or bulk-construct submissions**, not field
sequences. They carry no country, host or collection date, duplicate across
filings, and are often partial constructs.

The presets exclude the patent division (`NOT srcdb_patent[PROP]`). If you
ingested before that was added, start a fresh corpus file rather than trying to
clean it:

```bash
rm corpus.duckdb
./target/release/sentinel ingest --pathogen prrsv-2 --gene ORF5 --limit 200
```

A corpus of non-isolates is worse than an empty one, because it produces
numbers.

### `--limit` is not a sample

`--limit n` takes whatever `esearch` returns first, which is neither random nor
recent. Bulk depositors cluster, so a small unwindowed limit can return 200
records from one submission. For something representative, use a date window:

```bash
./target/release/sentinel ingest --pathogen prrsv-2 --gene ORF5 \
    --from 2024/01/01 --to 2024/12/31
```

### An NCBI API key

Free, and it raises the rate limit from 3 to 10 requests a second — roughly
three times faster:

```bash
# https://account.ncbi.nlm.nih.gov/settings/  → API Key Management
export NCBI_API_KEY=your_key_here
```

### Going bigger

```bash
# The full PRRSV-2 ORF5 history. Hours with a key; run it overnight.
./target/release/sentinel ingest --pathogen prrsv-2 --gene ORF5

# Incremental afterwards — only records released in a window
./target/release/sentinel ingest --pathogen prrsv-2 --gene ORF5 \
    --from 2026/01/01 --to 2026/12/31

# Other targets
./target/release/sentinel ingest --pathogen prrsv-1 --gene ORF5 --limit 200
./target/release/sentinel ingest --pathogen swiav   --gene HA   --limit 200
```

Re-running is safe: accessions already held are skipped, not refetched.

### Without network access

`examples/efetch_sample.xml` is a 60-record INSDSeq dump with the metadata mess
real GenBank has — mixed `USA: Iowa` / `USA:IA` / `Iowa, USA` spellings, dates
at day, month and year precision, a human-host record, and four truncated
sequences. Same parser, same normalisation, no network:

```bash
./target/release/sentinel ingest --pathogen prrsv-2 --gene ORF5 \
    --from-file examples/efetch_sample.xml
./target/release/sentinel coverage
```

This is also how you replay a saved `efetch` dump to reproduce an old run
exactly.

## Step 5 — the API

`sentinel-api` runs in the foreground and holds the terminal. **From here on you
need three shells.** Do not paste these as one block.

First, check whether Ollama is already running — the installer often registers
it as a service, and starting a second copy just fails to bind the port:

```bash
curl -sf localhost:11434/api/tags >/dev/null && echo "already running" || ollama serve &
```

If you see `address already in use`, that is the duplicate failing, not a
problem. Ollama is fine.

**Shell 1 — the API:**

```bash
export SENTINEL_DB=$PWD/corpus.duckdb
# Optional: use Gemini 2.5 Flash (fast, sub-second) instead of local Ollama
export GEMINI_API_KEY=...
export SENTINEL_DAILY_LIMIT=20   # per-user daily cap (0 to disable locally)
./target/release/sentinel-api
```

Healthy output looks like this, and then it sits there:

```
INFO sentinel_mcp: sentinel-mcp on stdio
INFO sentinel_api: mcp server ready tools=11
INFO sentinel_api: ollama reachable count=5
INFO sentinel_api: sentinel-api listening addr=127.0.0.1:8080 model=gemini-2.5-flash
```

*(Without `GEMINI_API_KEY`, it defaults to local Ollama `qwen2.5:3b` — faster on CPU than `qwen3:4b` because it has no `<think>` scratchpad overhead.)*

`tools=11` means the MCP handshake worked. `ollama reachable count=N` means
Ollama answered and has N models. Leave this running.

**Shell 2 — check it:**

```bash
curl -s localhost:8080/v1/health | python3 -m json.tool
```

Expect `"tools": 11` and `ollama.reachable: true`. If `installed` is empty,
`ollama pull qwen3:4b`.

## Step 6 — the frontend

**Shell 3:**

```bash
cd web
npm install
npm run dev
```

`npm install` reports a handful of audit warnings. They are all in build-time
dev dependencies (vite, svelte-check), nothing is shipped to a browser, and
`npm audit fix --force` will downgrade SvelteKit and break the build. Leave
them.

Open <http://localhost:5173>. Auth is off in development — `hooks.server.ts`
refuses to start in production without it, so this cannot ship open by accident.

Ask something. With data ingested the corpus strip shows real counts and the
date span, and a question like *"how many Iowa sequences per year?"* comes back
with real numbers, confidence intervals, and the canonical query underneath.

Ask a lineage question and you will get nothing — classification is the next
piece. The model is instructed to say that rather than imply the lineage is
absent.

### The design preview, without running anything

```bash
python3 scripts/build_preview.py
# open web/preview.html in a browser
```

Scripted playback with synthetic data. Useful for showing someone the interface
without a model running.

## Step 7 — Claude Desktop (optional, and the best demo today)

`%APPDATA%\Claude\claude_desktop_config.json` on the Windows side:

```json
{
  "mcpServers": {
    "swine-sentinel": {
      "command": "wsl.exe",
      "args": ["-e", "/home/YOU/swine-sentinel/target/release/sentinel-mcp", "stdio"]
    }
  }
}
```

Restart Claude Desktop. The tools appear under the connector icon. This is worth
doing early: it demonstrates the MCP surface to anyone with Claude Desktop, with
no frontend and no local model, which is the "infrastructure, not a chatbot"
framing made concrete.

---

## Troubleshooting

**`could not start sentinel-mcp`** — `cargo build --release` first, or set
`SENTINEL_MCP_BIN` to the binary path.

**`<model> cannot call tools`** — you selected a Gemma 3 tag or another model
without native tool support. `ollama pull qwen3:4b`.

**`Error: listen tcp 127.0.0.1:11434: bind: address already in use`** — Ollama
is already running and your second copy could not bind. Harmless. Confirm with
`curl -s localhost:11434/api/tags`; if that returns JSON, you are fine.

**Ollama genuinely unreachable** — `ollama serve &`. Depending on how it was
installed it may or may not start on boot under WSL.

**The terminal is stuck after `sentinel-api`** — that is correct; it runs in the
foreground. Open another shell. To background it instead:
`./target/release/sentinel-api > /tmp/api.log 2>&1 &` and then
`tail -f /tmp/api.log`.

**The chat sits there doing nothing** — first, confirm it is reaching the
model at all:

```bash
./target/release/sentinel ask "how many Iowa sequences do we have?"
```

That prints every event with a timestamp. It separates the three causes a blank
screen could have:

A healthy turn looks like this, and the timings are the point:

```
[   0.0s] → route reading the question
[   3.1s] ← route ok in 3100 ms
[   3.1s] → corpus_coverage pathogen=prrsv-2
[   3.2s] ← corpus_coverage ok in 90 ms
[   8.4s] first answer token
```

| What you see | Cause |
|---|---|
| `route` takes 3–15 s, then everything follows | Normal on a 4B CPU model. |
| `route` never completes | Model not loaded. `ollama ps`, then `ollama run qwen3:4b` once. |
| `← route ok` then a refusal | The router classed it as `advanced` or `unsupported`. |
| `← corpus_search FAILED` | A tool is erroring; the message says which. |

**Why routing instead of tool calling.** An earlier version handed the model
all eleven tools and let it plan. A 4B model on CPU responded by reasoning
about the tool list for 300+ seconds and never emitting a call — it narrated
what it would do, then hit the token limit mid-sentence.

Open-ended planning is the hardest thing you can ask of a small model, and it
is work this application does not need: the chaining is deterministic and
belongs in Rust. So the model now does two small jobs instead:

1. **Route** — fill in one struct under a JSON schema that constrains decoding,
   so it *cannot* emit prose. Fast and hard to get wrong.
2. **Narrate** — write two sentences from the result. No tools, no schema.

Everything between is Rust. See `crates/sentinel-api/src/plan.rs`.

If you want the old free-planning behaviour with a larger model, the
tool-calling path is still in `llm.rs::chat`.

**Reasoning output appearing as the answer** — some builds emit `<think>` spans
inline in content rather than in the `thinking` field, and `think: false` does
not always suppress them. They are stripped before display.

**Seeing what the model is actually handed:**

```bash
./target/release/sentinel-api --dump-tools
```

**`mafft: command not found`** — `micromamba activate sentinel`.

**`No records matched. Check the query`** — Entrez syntax drifts. Paste the
printed query into https://www.ncbi.nlm.nih.gov/nuccore to see what it returns,
then pass a corrected one with `--query`.

**`NCBI returned 429`** — rate limited. The ingester backs off and retries, but
set `NCBI_API_KEY` to avoid it.

**`invalid peer certificate: UnknownIssuer`** — you are behind a TLS-inspecting
proxy. The client uses the system trust store, so install your organisation's CA
(`sudo update-ca-certificates`) or point `SSL_CERT_FILE` at it.

**Corpus strip still says "corpus unreachable"** — `SENTINEL_DB` is unset or
points at a file that does not exist. It must be set for *both* `sentinel-api`
and `sentinel ingest`, and the API needs a restart after the first ingest.

**Slow first build** — the dependency tree is large, and DuckDB bundles a C++
amalgamation that takes several minutes on its own. `cargo build` reuses it;
only the first is slow.

**`unknown command` for something in these docs** — you have two source trees.
`sentinel version` prints the build time; `find ~ -maxdepth 3 -name Cargo.toml`
finds the nested copy. Delete the stale one and rebuild.

**`does not provide an export named 'sveltekit'`** — you have a build from
before this was fixed. `vite.config.ts` must import from `@sveltejs/kit/vite`,
not `@sveltejs/vite-plugin-svelte`.

**`Cannot find base config file ./.svelte-kit/tsconfig.json`** — that directory
is generated by `svelte-kit sync`, which runs from the `prepare` script on
`npm install`. If it is missing, run `npx svelte-kit sync`.

**Page loads but nothing is clickable** — a Content-Security-Policy is blocking
SvelteKit's hydration scripts. CSP is configured in `svelte.config.js` under
`kit.csp` so SvelteKit can nonce its own inline scripts; do not also set the
header in `hooks.server.ts`.

---

## What to build next

In order of what unblocks the most:

1. **octoFLU for swIAV** — classify the ingested swIAV HA/NA records under the US Anderson nomenclature (see `docs/DESIGN-REVIEW.md` §B1–B3).
2. **Divergence screening (`screen_divergence`)** — the scoring in `docs/NOVELTY.md`, now unblocked for PRRSV-2 because Nextclade lineages are populated.
3. **`time_tree` & `ncbi_fetch` MCP wiring** — connect the existing TreeTime wrapper and live E-utilities client into `sentinel-mcp` and `plan.rs`.
4. **Render / Cloudflare deployment** — ship the compressed `corpus.duckdb.zst` via R2 / GitHub Release with `CORPUS_URL` boot download and Cloudflare Access.
