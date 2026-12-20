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

      <div class="sidebar-footer">
        <a
          class="maintainer-link"
          href="https://github.com/propenster"
          target="_blank"
          rel="noopener noreferrer"
          title="Maintained by propenster on GitHub"
        >
          <svg
            class="gh-icon"
            viewBox="0 0 16 16"
            width="16"
            height="16"
            fill="currentColor"
            aria-hidden="true"
          >
            <path d="M8 0C3.58 0 0 3.58 0 8c0 3.54 2.29 6.53 5.47 7.59.4.07.55-.17.55-.38 0-.19-.01-.82-.01-1.49-2.01.37-2.53-.49-2.69-.94-.09-.23-.48-.94-.82-1.13-.28-.15-.68-.52-.01-.53.63-.01 1.08.58 1.23.82.72 1.21 1.87.87 2.33.66.07-.52.28-.87.51-1.07-1.78-.2-3.64-.89-3.64-3.95 0-.87.31-1.59.82-2.15-.08-.2-.36-1.02.08-2.12 0 0 .67-.21 2.2.82.64-.18 1.32-.27 2-.27.68 0 1.36.09 2 .27 1.53-1.04 2.2-.82 2.2-.82.44 1.1.16 1.92.08 2.12.51.56.82 1.27.82 2.15 0 3.07-1.87 3.75-3.65 3.95.29.25.54.73.54 1.48 0 1.07-.01 1.93-.01 2.2 0 .21.15.46.55.38A8.013 8.013 0 0016 8c0-4.42-3.58-8-8-8z" />
          </svg>
          {#if sidebarOpen}
            <span>Maintained by <strong>propenster</strong></span>
          {/if}
        </a>
      </div>
    </aside>

    <main class="main-pane">
      {@render children()}
    </main>
  </div>
</div>
