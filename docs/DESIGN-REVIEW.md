# Review of SwinePathogen Sentinel v0.1.0

What follows is a review of the spec as written, ordered by how much damage each
item does. The architecture is sound in outline — local classification, public
data, MCP as the integration surface, a weekly watcher — and the parts that are
wrong are mostly wrong in ways that are cheap to fix now and expensive to fix
after someone has cited a number.

Three of the errors are domain errors rather than engineering ones. Those are
the ones that would cost you credibility in the room you are trying to get into.

---

## A. Will not work as specified

### A1. On-demand NCBI cannot answer the questions you are asking

Every data tool in the spec is backed by E-utilities at query time. The headline
capability is "several decades of data" and "what changed since last quarter".
These are incompatible.

PRRSV-2 ORF5 alone is north of 80,000 public sequences. Answering "sublineage
distribution by state by quarter, 2005–2026" means retrieving and classifying
essentially all of them. At E-utilities' 10 requests/second with an API key, in
batches of 200, that is a best case of around a minute of pure network for one
question — before Nextclade runs — and it repeats for the next question. Add
rate-limit backoff and it is minutes.

It also is not reproducible. GenBank records are revised, re-annotated and
suppressed. The same query run twice returns different sets, so no number in a
report can be checked later.

**Fix:** ingest once, normalise on the way in, version the result, query
locally. `crates/sentinel-store/src/schema.rs` has the schema; a columnar store
turns the twenty-year query into a single scan. NCBI then appears only in a
scheduled incremental sync keyed on release date, where rate limits are a
background concern rather than a per-question tax.

This is the single highest-value change in the document.

### A2. Long-running tools inside request handlers

MAFFT on a few thousand sequences, IQ-TREE with 1,000 UFBoot replicates and
TreeTime are minutes-to-hours processes with unbounded memory appetite on a bad
input. The spec has them as synchronous MCP tool calls on an 8 GB box that is
also running Ollama and Next.js.

Two failure modes, both certain rather than likely: the MCP call times out with
the work orphaned, and a single pathological alignment drives the box into swap
and takes the whole app down with it.

**Fix:** `crates/sentinel-tools/src/job.rs` and `proc.rs`. Every external binary
gets a wall-clock limit, an `RLIMIT_AS` cap, cancellation and captured progress;
long work returns a job id and an estimate. A semaphore holds heavy jobs to one
at a time, which on 2–4 vCPU is *faster* end to end than three competing runs,
and keeps the API responsive while they run.

### A3. The frontend talks MCP directly

The diagram has the Next.js app calling the MCP server over SSE. MCP is a
model-facing protocol whose tool surface assumes a trusted caller. Exposed to a
browser it is an unauthenticated remote-execution surface: anyone who can reach
it can queue phylogenetics jobs on your hardware.

**Fix:** three tiers. Browser → application API → MCP server. The API is the MCP
*client*; the MCP server binds loopback. This also makes the MCP server reusable
from Claude Desktop over stdio without a second code path, which is the part of
your "infrastructure, not a chatbot" framing that actually pays off.

### A4. `surveillance_report` should not be an MCP tool

It is described as chaining 4–5 other tools. A fixed pipeline executed by a
model is slower, non-deterministic, costs tokens per step, and compounds the
per-call failure rate. A fixed pipeline belongs in code.

**Fix:** keep it as an API endpoint backed by Rust. The model's job is deciding
*that* a report is wanted and with what parameters — not performing the steps.

---

## B. Domain errors

These produce confidently wrong output. Each one is the kind of thing a VDL
director or a USDA reviewer notices in the first thirty seconds.

### B1. The ANSES Nextclade dataset is European, not US

The spec specifies `community/anses/swIAV` for swine IAV genotyping. That
dataset is <cite index="33-1">a full-genome genotyping tool built on Nextclade alongside a global nomenclature system, developed from European swIAV data from 2013 to 2022, which identified 150 genotypes</cite>. It encodes European lineages — avian-like 1C, European human-like 1B — in a nomenclature designed around that population.

US swine influenza is a different viral population with different enzootic
lineages, and US surveillance classifies it under the Anderson global H1
nomenclature, as implemented by **octoFLU** (USDA-ARS). Pointing the European
dataset at Iowa sequences will return clade calls, and they will be the wrong
ones in a way that looks plausible.

**Fix:** octoFLU or an octoFLU-equivalent BLAST-scaffold classifier for US
material; reserve the ANSES datasets for European isolates. The code makes this
structural rather than advisory: `taxonomy::scheme_for()` takes the country and
returns a different scheme, and `classify` warns loudly when country is omitted.

### B2. The influenza clade names in the spec are not swine clade names

The spec writes H1 clades as `1a.3a`, `1a.1` and H3 as `3c.2a`.

- The H1 clades circulating in US swine are <cite index="20-1">1A.1.1.3, 1A.3.3.2 (H1N1pdm09), 1A.3.3.3 and the 1B clades 1B.2.1, 1B.2.2.1 and 1B.2.2.2</cite>. There is no `1a.3a`; the capitalisation and the depth are both wrong.
- **`3C.2a` is a human seasonal H3N2 clade.** US swine H3 clades are named on a
  different scheme entirely (1990.4.a, 2010.1, 2010.2 and relatives). Putting a
  human seasonal clade name on a swine H3 sequence in a demo is the error most
  likely to end a meeting early.

### B3. "PB2 from 1a.3a + HA from 1a.1" is a category error

This appears in the mock transcript as the reassortment finding. HA clade
nomenclature classifies the *hemagglutinin* gene. PB2 is an internal segment and
has no HA clade — internal genes in US swine carry their own lineage labels
(TRIG, pdm, and so on), which is exactly what octoFLU reports per segment.

As written, the flagship demo output is not a thing that can be true. The code
rejects it: `taxonomy::label_is_coherent()` refuses an HA-scheme label on an
internal gene, and `classify` returns an error rather than a label.

Worth noting separately: reassortment detection needs **linked segments from the
same isolate**. A cohort of HA-only GenBank submissions cannot show
reassortment at all, and most swine IAV submissions are partial. The tool should
say "this stratum has 19 whole genomes" rather than returning a confident
negative.

### B4. `flag_novel` as ">X% divergence from centroid" will produce mostly noise

Three problems compound:

1. **A fixed percentage is not comparable across lineages.** <cite index="6-1">Within-sublineage diversity varies substantially — L1A sits around 3.95% intra-sublineage distance while others in lineage 1 run from about 5.09% to 10.32%</cite>. A 4% threshold is routine in one sublineage and extraordinary in another.
2. **PRRSV recombines readily.** Recombination is the single most common benign
   cause of a sequence that will not place cleanly. Without a recombination
   screen, recombinants dominate your hit list.
3. **Sequence quality dominates everything.** A partial or ambiguity-laden ORF5
   will look divergent. This is the largest category of false hits in practice.

**Fix:** score against the *empirical* within-lineage distance distribution
(percentile, not percentage), and combine it with placement support, monophyly,
a recombination screen and a temporal-signal check into a ranked finding with
its evidence attached. `docs/NOVELTY.md` sets out the scoring. The output is a
review queue, never a verdict.

### B5. Lineage and RFLP details

- **L1–L11 is correct.** <cite index="3-1">Yim-Im et al. classified PRRSV-2 into eleven genetic lineages and 21 sublineages (L1A–L1F, L1H–L1J, L5A–L5B, L8A–L8E, L9A–L9E) from 82,237 global ORF5 sequences</cite>. Note there is **no L1G** — a validator that accepts an arbitrary `L1[A-Z]` will accept a label that does not exist.
- **The RFLP examples are off.** The mock shows `L1H (1-7-4)` and `L1A (1-0-4)`. `1-0-4` is not a pattern. And RFLP maps many-to-many onto sublineage: <cite index="6-1">sequences with RFLP 1-4-4 fall mostly in L1C and L1A, and 1-8-4 spreads across L1H, L1F, L1A and L1D</cite>. Report RFLP beside a lineage call, never as a proxy for one.

### B6. Metadata is far messier than the schema assumes

`get_prrsv_cohort(state="IA")` assumes a state field exists. GenBank gives you
free text: `USA: Iowa`, `USA:IA`, `Iowa, USA`, `USA: Iowa, Story County`, and
often nothing at all. Group on the raw string and one state becomes four keys.

Collection dates are worse, and matter more. Many records are year-only. Treating
`2019` as `2019-01-01` injects up to a 364-day error and silently assigns a
record to Q1. Your "what changed since last quarter" feature is built directly on
top of this.

**Fix:** `sentinel_core::normalize` stores dates as the *interval* the record is
consistent with, carries a precision flag, and returns `None` — "cannot tell" —
rather than guessing when a record straddles a window boundary. Geography
normalises to USPS codes with a confidence level, and keeps the raw string.

### B7. Duplicate submissions inflate frequencies

The same virus is frequently deposited more than once. Counting accessions makes
whichever lineage is sequenced most heavily look dominant. Deduplicate by
sequence hash *before* aggregating — and note that heavy sequencing of one
outbreak still skews the result, which is why the UI labels these panels
"sequencing effort, not prevalence".

---

## C. Operations and cost

### C1. The 8B-on-CPU plan is the wrong trade

`llama3.1:8b-q4_K_M` at 10–15 tok/s on shared vCPU, routing across twelve tools,
chaining four or five calls per question. Each hop is a prompt reprocessing plus
generation. Expect tens of seconds per question before any bioinformatics runs,
and 8B tool-calling reliability across a twelve-tool schema is poor — exactly the
failure the demo cannot survive.

The RAM arithmetic is also tight: ~6 GB model + Next.js + the MCP server +
Nextclade in 8 GB leaves no headroom, and the OOM killer takes whichever process
is largest.

**Fix, and this is where the cost saving is:** make the model a config switch,
and default to an API. At demo volume this is cents per report. Dropping Ollama
from the box frees ~6 GB, which drops you two instance tiers — the API spend is
*less* than the difference in hosting. Keep local inference as the documented
air-gapped deployment, which is the version a VDL with a data policy will want,
and run it there on their hardware.

Then shrink the model's job: nine tools instead of twelve, deterministic chaining
in Rust, and a validated query DSL instead of free-form tool improvisation. A
small model does far better at filling in one struct than at planning five calls.

### C2. Hosting numbers

Hetzner at ~$10/mo is EU pricing. US locations (Ashburn, Hillsboro) price
higher, and the 4 vCPU / 8 GB tier is closer to $15–18. Not a big deal — but once
the LLM moves off the box, the whole thing fits comfortably in a 2 vCPU / 4 GB
instance in the €4–6 range, because the workload is then a Rust binary, an
embedded database and occasional bursts of phylogenetics.

Worth adding to the compose file: `mem_limit` per service. A single container is
otherwise free to take the host down.

### C3. `npm install -g nextclade` is the wrong install path

Nextclade's CLI is a static Rust binary distributed via GitHub releases and
bioconda. The Dockerfile installs the whole Node 20 toolchain to get it, which
adds a few hundred MB and a package ecosystem you otherwise do not need in that
image. Fetch the binary, or use the bioconda package.

### C4. Published ports defeat the tunnel

```yaml
ports:
  - "3000:3000"
```

`ports:` binds `0.0.0.0` on the host, so the app is reachable on the public IP
directly, bypassing the tunnel entirely. Use `expose:` for inter-container
traffic, or bind `127.0.0.1:3000:3000` where the host needs it.

### C5. Fludb is retired

The spec lists "Fludb API (USDA-ARS H1 clade)" as a backend. <cite index="46-1">BV-BRC was formed in 2019 through a merger of PATRIC, IRD and ViPR</cite> — fludb.org is IRD, and that endpoint is not a current integration target. Use BV-BRC, or octoFLU locally.

### C6. ISU PRRSView / FLUture "scrape or API if available"

Do not ship a scraper against an institution you are simultaneously asking for a
support letter. Those are not open APIs, and SDRS data is access-controlled. Mark
this as "requires a data-use agreement" and build the public-data path first. It
is also a better story: a tool that works on public data and *can* ingest SDRS
under an MOU is more adoptable than one that depends on access you do not have.

---

## D. Security

### D1. A Cloudflare Tunnel is not authentication

The tunnel gives you TLS and hides the origin IP. It authenticates nobody.
Anyone with the hostname gets the full application, including the ability to
queue compute on your box and read every query in the session store.

**Fix:** Cloudflare Access in front — free up to 50 users, which is more than a
pilot needs. `web/src/hooks.server.ts` verifies the Access JWT against the team
JWKS, and refuses to boot in production when the auth mode is unset, so a missing
env var cannot silently ship an open instance.

### D2. The model should not write SQL

Not primarily for injection reasons, though that matters. The deeper problem is
auditability: a surveillance number a lab director acts on has to be explicable
and identical next week. Generated SQL gives a different string every time.

`sentinel_store::query` is a closed DSL that compiles to parameterised SQL and
emits a canonical one-line description of exactly what was asked. That string is
printed under every number in the UI, used as the cache key, and diffable between
runs.

---

## E. The "Outbreak Radar" alerting path needs a human gate

The GitHub Action as specified detects a putative novel lineage or a geographic
jump and **opens a public GitHub issue**.

Given B4, most of what it opens will be sequencing artefacts and recombinants.
But the consequence is asymmetric: a public, machine-generated notice that a
novel swine influenza variant has appeared in a named state is the kind of claim
that moves markets and attracts trade attention, and it is very hard to retract.
Doing that from an unreviewed automated pipeline would damage exactly the
relationships you are building the tool to establish.

The surveillance function is still worth having. Change three things:

1. **Private notification, not a public issue.** Email or webhook to a named
   recipient list.
2. **A human confirmation step before anything is published.** The queue in
   `docs/NOVELTY.md` exists for this.
3. **Language discipline.** "Sequences flagged for review", with the score and
   the alternative explanations attached — not "novel variant detected".

This is a stronger demo, not a weaker one. "It flags candidates and routes them
to a diagnostician with the evidence attached" is what a VDL director recognises
as how surveillance actually works. "It tweets about new variants" is what makes
them close the tab.

---

## F. Petition and résumé framing

### F1. Your headline number is a decade out of date

The spec cites $660M/year for PRRSV. That is <cite index="12-1">the Holtkamp et al. 2013 estimate of US $664 million annually, itself an increase from the $560 million estimated in 2005</cite>.

The current figure is much larger. <cite index="17-1">PRRSV caused annual losses of $380.82 million in the breeding phase and $819.41 million in the growing phase — $1.2 billion in total, a significant increase from the $663.91 million reported in 2013</cite>, measured over 2016–2020. <cite index="15-1">The increase is not explained by market prices, production costs or herd size, which together account for only about $108 million of the $536 million rise</cite>.

Use the $1.2 billion figure. It is nearly double, it is current, and the fact
that the rise is *not* attributable to prices or herd size is itself the argument
for better surveillance.

### F2. "First open-source tool to enable natural-language queries" — check before claiming it

A first-of-its-kind claim is checkable and attracts scrutiny. The defensible
version is narrower and still strong: an MCP-native surveillance layer that puts
classification, cohort retrieval and divergence screening behind one interface,
with reproducible provenance. Let the letter writer make the "nobody else does
this" claim — it carries far more weight from them than from you.

### F3. Make the reproducibility claim true

"Pin Nextclade version, pin NCBI query, pin reference set" does not pin the
result, because GenBank is mutable. What reproduces is a manifest: versioned
accessions, a content hash over the actual bytes, and the tool versions and
arguments. `sentinel_core::provenance` emits that, and the generated
`reproduce.sh` warns when the re-fetched records no longer hash to the original.

That distinction is itself a credibility signal to a bioinformatics reviewer —
it shows you know GenBank is a moving target.

---

## G. Build order, revised

Your three-week plan front-loads the demo and leaves the data layer implicit.
Invert it: the corpus is the hard part and everything else is thin on top.

| Week | Deliverable |
|---|---|
| 1 | Ingest + normalisation + schema. PRRSV-2 ORF5 only, full history. Coverage report that honestly states what is missing. **No UI.** |
| 2 | Classification against the Yim-Im Nextclade dataset, backfilled over the corpus. Query DSL + aggregation. MCP server over stdio — testable from Claude Desktop with no frontend at all. |
| 3 | MAFFT + FastTree + IQ-TREE + TreeTime behind the job queue. Content-addressed cache. |
| 4 | Divergence screening with calibrated distributions and the recombination screen. Review queue. |
| 5 | Frontend, auth, deploy. |
| 6 | swIAV via octoFLU. Radar with private alerting. |

Week 2 is the one that matters for adoption: a working MCP server with no UI is
already demonstrable to anyone running Claude Desktop, and it is the artefact
that makes the "infrastructure, not a chatbot" framing land. It also means that
if you run out of time, you ship the valuable half.

---

## What was already right

Worth saying, because most of this review is corrections:

- **MCP as the integration surface** is a genuinely good call and the part of
  the design that is most defensible as infrastructure.
- **Local classification on public data** is the right deployment story for
  veterinary diagnostic labs with data policies.
- **The Nextclade PRRSV dataset exists and is the right choice.** <cite index="4-1">Scaffold sequences, including historical and contemporary vaccines, were synthesised into a dataset designed for Nextclade v3.0</cite> to support the Yim-Im nomenclature — so for PRRSV-2 ORF5 the spec's backend is correct.
- **Period comparison as a first-class feature** is the right instinct. It is
  the question surveillance programmes actually ask, and it is why the rewrite
  folds four of your tools into one `corpus_aggregate` with a time dimension.
- **The watcher concept** is the right product idea. It needs a human gate, not
  removal.
