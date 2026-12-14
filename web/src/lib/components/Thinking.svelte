<script lang="ts">
  let { text, streaming, seconds }: {
    text: string;
    streaming: boolean;
    seconds: number | null;
  } = $props();

  // Open while streaming, collapsed once done. Reasoning is worth seeing as it
  // happens and worth getting out of the way afterwards — the answer is what
  // the user came for.
  let open = $state(true);
  $effect(() => { if (!streaming) open = false; });
</script>

<details class="thinking" bind:open>
  <summary class="thinking-head">
    <span class="chev">▶</span>
    {#if streaming}
      <span class="spinner"></span><span class="live-label">Thinking</span>
    {:else}
      <span>Thought for {seconds ?? 0}s</span>
    {/if}
  </summary>
  <div class="thinking-body">{text}</div>
</details>
