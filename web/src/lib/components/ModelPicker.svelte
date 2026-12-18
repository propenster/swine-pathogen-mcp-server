<script lang="ts">
  import { catalogue, type ModelOption } from '$lib/models';

  let { value = $bindable(), installed = [] }: {
    value: string;
    /** Chat models Ollama reports as pulled. */
    installed?: string[];
  } = $props();

  let open = $state(false);
  const options = $derived(catalogue(installed));
  const current = $derived(options.find((m) => m.id === value));

  function choose(m: ModelOption) {
    value = m.id;
    open = false;
  }
</script>

<svelte:window onclick={(e) => {
  if (open && !(e.target as HTMLElement).closest('.model-picker')) open = false;
}} />

<div class="model-picker">
  <button class="model-btn" onclick={(e) => { e.stopPropagation(); open = !open; }}>
    <span class="model-dot"></span>
    {current?.label ?? (value || 'no model')}
    <span class="chev-sm">▾</span>
  </button>

  {#if open}
    <div class="model-menu" role="listbox">
      <div class="model-group">Local · Ollama</div>
      {#if options.length === 0}
        <div class="model-opt-note" style="padding:8px 12px">
          Ollama reports no chat models. Run <code>ollama pull qwen2.5:1.5b</code>.
        </div>
      {/if}
      {#each options as m}
        <button
          class="model-opt"
          role="option"
          aria-selected={m.id === value}
          onclick={() => choose(m)}
        >
          <div class="model-opt-top">
            <span class="model-opt-name">{m.label}</span>
            {#if m.speed === 'fast'}<span class="pill accent">fast on CPU</span>
            {:else if m.speed === 'slow'}<span class="pill low">slow on CPU</span>{/if}
            <span class="model-opt-size">{m.id}</span>
          </div>
          {#if m.note}<div class="model-opt-note">{m.note}</div>{/if}
        </button>
      {/each}
    </div>
  {/if}
</div>
