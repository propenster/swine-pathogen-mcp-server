<script lang="ts">
  import '../app.css';
  import CorpusBar from '$lib/components/CorpusBar.svelte';
  let { children, data } = $props();
  let sidebarOpen = $state(true);
</script>

<div class="app">
  <CorpusBar corpus={data.corpus} />
  <div class="shell">
    <aside class="sidebar" class:collapsed={!sidebarOpen}>
      <div class="sidebar-top">
        <button class="btn sidebar-new" onclick={() => location.assign('/')}>
          <span>+</span> New chat
        </button>
        <button
          class="btn btn-icon sidebar-toggle"
          onclick={() => (sidebarOpen = !sidebarOpen)}
          aria-label="Toggle sidebar"
          title={sidebarOpen ? 'Collapse sidebar' : 'Expand sidebar'}
        >
          {sidebarOpen ? '◂' : '▸'}
        </button>
      </div>

      {#if sidebarOpen}
        <div class="sidebar-section">
          <div class="sidebar-label">Corpus</div>
          {#if data.corpus?.strata?.length}
            {#each data.corpus.strata as s}
              <div class="sidebar-item">
                <span class="mono">{s.pathogen}</span>
                <span class="muted">{s.gene} · {s.records.toLocaleString()}</span>
              </div>
            {/each}
          {:else}
            <div class="sidebar-empty">No sequences ingested</div>
          {/if}
        </div>

        <div class="sidebar-section">
          <div class="sidebar-label">Capabilities</div>
          <div class="sidebar-cap">Corpus coverage & search</div>
          <div class="sidebar-cap">Counts & 95% Wilson CIs</div>
          <div class="sidebar-cap">MAFFT sequence alignment</div>
          <div class="sidebar-cap">FastTree / IQ-TREE 2</div>
          <div class="sidebar-cap">Nextclade &amp; octoFLU (BLAST)</div>
        </div>
      {/if}
    </aside>

    <main class="main-pane">
      {@render children()}
    </main>
  </div>
</div>
