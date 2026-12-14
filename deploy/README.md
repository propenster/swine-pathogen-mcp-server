# Deployment

One Docker Compose stack on one host. Cloudflare Tunnel for TLS, **Cloudflare
Access for authentication**.

## The authentication point

A Cloudflare Tunnel gives you TLS and hides your origin IP. It authenticates
nobody. Without Access in front, anyone who learns the hostname gets the whole
application: your queries, your session history, and the ability to queue
phylogenetics jobs on your hardware.

Access is free for up to 50 users. Set it up before the first demo link goes
out, not after.

```bash
# In the Cloudflare dashboard: Zero Trust → Access → Applications → Add
#   type          Self-hosted
#   domain        sentinel.yourdomain.com
#   policy        Emails ending in @iastate.edu  (or an explicit list)
# Then copy the Application Audience (AUD) tag.

export CF_ACCESS_AUD=<aud-tag>
export CF_ACCESS_TEAM=<your-team-name>     # <team>.cloudflareaccess.com
```

`web/src/hooks.server.ts` verifies the Access JWT against the team's rotating
JWKS. It refuses to start in production when `SENTINEL_AUTH_MODE` is unset, so
a missing environment variable cannot silently ship an open instance.

## First run

```bash
cp .env.example .env    # fill in TUNNEL_TOKEN, CF_ACCESS_*, NCBI_API_KEY, SENTINEL_LLM_KEY
docker compose up -d --build

# Reference datasets (one-off, ~50 MB)
docker compose exec api nextclade dataset get \
  --name community/isuvdl/mazeller/prrsv2/orf5/yimim2023 --output-dir /refs/prrsv2_orf5

# First ingest. Hours for the full PRRSV-2 ORF5 history; incremental after.
docker compose exec api sentinel ingest --pathogen prrsv-2 --gene ORF5 --from 1991-01-01
docker compose exec api sentinel classify --pathogen prrsv-2 --gene ORF5
```

For an air-gapped lab deployment, add `--profile local-llm` and point
`SENTINEL_LLM_BASE` at `http://ollama:11434`.

## Sizing and cost

The workload splits cleanly into a small always-on part and occasional bursts.

| Component | Steady RAM | Notes |
|---|---:|---|
| `api` (Rust + DuckDB) | 150–400 MB | up to 2.5 GB during an IQ-TREE run |
| `web` (SvelteKit) | ~120 MB | |
| `ingest` | ~200 MB | idle between runs |
| `cloudflared` | ~40 MB | |
| **Subtotal** | **~700 MB** | bursting to ~3 GB |
| `ollama` (8B Q4) | +6 GB | only with `--profile local-llm` |

Which is the whole argument for not running the model on the box:

| Configuration | Instance | Monthly |
|---|---|---:|
| Hosted model API | 2 vCPU / 4 GB (Hetzner CX22, EU) | **~€4** |
| Hosted model API, US region | 2 vCPU / 4 GB (Hetzner CPX11 US) | ~$8 |
| Local 8B on CPU | 4 vCPU / 16 GB | ~$30 |
| Local 8B on GPU | RTX-class box or on-prem | $$ |

Model API cost at pilot volume is roughly $0.01–0.05 per surveillance report —
call it a few dollars a month for a demo, less than the difference between the
tiers above. The local option is a *deployment mode for labs with data
policies*, not the economical default. Note the original spec's ~$10/mo Hetzner
figure is EU pricing; US regions run higher.

### Where the money is not

Phylogenetics on public data is cheap if you cache. Content-addressed caching
keyed on (tool, version, args, input hash) means the weekly radar run over an
unchanged cohort costs nothing, and a re-asked question is instant. This is the
largest single performance win in the system and it is about forty lines of
code.

### When you outgrow one box

Not soon — DuckDB handles the full PRRSV-2 corpus comfortably on a laptop. The
first thing to move is heavy compute, not the database: keep the API and corpus
on the small instance and burst IQ-TREE to a scale-to-zero worker (Fly Machines,
Modal, or a spot instance). Splitting the database first would be solving a
problem you do not have.

## Backups

`corpus.duckdb` is the only thing that is expensive to rebuild — not because the
data is irreplaceable, but because re-ingesting it from NCBI takes hours and
**will not reproduce the same corpus**, since GenBank records change.

```bash
docker compose exec api sentinel snapshot --out /data/snapshots/$(date +%F).duckdb
```

Keep snapshots. A report that cites `corpus_version 2026-12-08T06:00Z` is only
checkable if that snapshot still exists.

## Monitoring

- `GET /v1/health` — liveness, corpus reachable, external binaries present.
- `GET /v1/coverage` — record counts and last ingest. Alert if the newest
  `released` date falls more than a week behind: a silently failing ingest looks
  exactly like a quiet week in the data, which is the most dangerous failure
  mode this system has.
