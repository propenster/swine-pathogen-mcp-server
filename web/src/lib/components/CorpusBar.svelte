<script lang="ts">
  // The only persistent chrome. It exists to answer one question before it is
  // asked: what does this system actually have? An empty answer downstream is
  // then readable as missing data rather than absent virus.
  let { corpus }: {
    corpus: {
      version: string;
      last_ingest: string | null;
      degraded?: boolean;
      earliest: string | null;
      latest: string | null;
      strata: { pathogen: string; gene: string; records: number }[];
    };
  } = $props();

  const fmt = new Intl.NumberFormat();

  // Stale ingest is shown in alarm colour: a silently failing sync looks
  // exactly like a quiet week in the data, which is the most dangerous
  // failure this system has.
  const stale = $derived.by(() => {
    if (!corpus.last_ingest) return true;
    const age = Date.now() - new Date(corpus.last_ingest).getTime();
    return age > 7 * 864e5;
  });

  function toggleTheme() {
    const r = document.documentElement;
    const next = r.dataset.theme === 'dark' ? 'light' : 'dark';
    r.dataset.theme = next;
    try { localStorage.setItem('sentinel-theme', next); } catch { /* private mode */ }
  }
</script>

<header class="app-bar">
  <div class="app-brand"><span class="brand-mark">◆</span>SPMS <span class="brand-sub">Swine Pathogen MCP Server</span></div>

  <div class="corpus-strip">
    {#each corpus.strata as s}
      <div class="corpus-stat">
        <span class="n">{fmt.format(s.records)}</span>
        <span class="what">{s.pathogen} {s.gene}</span>
      </div>
    {/each}
    {#if corpus.earliest && corpus.latest}
      <div class="corpus-span">{corpus.earliest} — {corpus.latest}</div>
    {/if}
  </div>

  <div class="topbar-right" style="margin-left:auto">
    {#if corpus.degraded}
      <span class="corpus-sync stale">corpus unreachable</span>
    {:else if stale}
      <span class="corpus-sync stale">last sync {corpus.last_ingest ?? 'never'}</span>
    {:else}
      <span class="corpus-sync">synced {corpus.last_ingest}</span>
    {/if}
    <button class="btn btn-icon" onclick={toggleTheme} aria-label="Toggle colour theme">☾</button>
  </div>
</header>
