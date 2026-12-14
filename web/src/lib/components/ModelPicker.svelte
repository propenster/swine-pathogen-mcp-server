<script lang="ts">
  import { MODELS, usable, type ModelOption } from '$lib/models';

  let { value = $bindable(), installed = [] }: {
    value: string;
    /** Tags Ollama reports as pulled. Anything else is shown as needing a pull. */
    installed?: string[];
  } = $props();

  let open = $state(false);
  const current = $derived(MODELS.find((m) => m.id === value) ?? MODELS[0]);
  const local = $derived(MODELS.filter((m) => m.provider === 'ollama'));
  const api = $derived(MODELS.filter((m) => m.provider === 'api'));

  function choose(m: ModelOption) {
    if (!usable(m)) return;
    value = m.id;
    open = false;
  }

  const isInstalled = (m: ModelOption) =>
    m.provider !== 'ollama' || installed.length === 0 || installed.includes(m.id);
</script>

<svelte:window onclick={(e) => {
  if (open && !(e.target as HTMLElement).closest('.model-picker')) open = false;
}} />

<div class="model-picker">
  <button class="model-btn" onclick={(e) => { e.stopPropagation(); open = !open; }}>
    <span class="model-dot" class:api={current.provider === 'api'}></span>
    {current.label}
    <span class="chev-sm">▾</span>
  </button>

  {#if open}
    <div class="model-menu" role="listbox">
      <div class="model-group">Local · Ollama</div>
      {#each local as m}
        <button
          class="model-opt"
          class:disabled={!usable(m)}
          aria-selected={m.id === value}
          onclick={() => choose(m)}
        >
          <div class="model-opt-top">
            <span class="model-opt-name">{m.label}</span>
            {#if m.recommended}<span class="pill accent">suggested</span>{/if}
            {#if m.tools === 'none'}<span class="pill high">no tool calling</span>
            {:else if !isInstalled(m)}<span class="pill low">not pulled</span>{/if}
            <span class="model-opt-size">{m.size}</span>
          </div>
          <div class="model-opt-note">{m.note}</div>
          {#if m.tools !== 'none' && !isInstalled(m)}
            <code class="model-pull">ollama pull {m.id}</code>
          {/if}
        </button>
      {/each}

      <div class="model-group">Hosted API</div>
      {#each api as m}
        <button class="model-opt" aria-selected={m.id === value} onclick={() => choose(m)}>
          <div class="model-opt-top"><span class="model-opt-name">{m.label}</span></div>
          <div class="model-opt-note">{m.note}</div>
        </button>
      {/each}
    </div>
  {/if}
</div>
