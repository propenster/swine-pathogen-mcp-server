<script lang="ts">
  // The footer under every result. Deliberately not collapsible: the exclusions
  // are part of the answer, and hiding them behind a disclosure triangle is how
  // a denominator quietly goes missing.
  import type { ResultContext } from '$lib/types';
  let { ctx }: { ctx: ResultContext } = $props();
</script>

<div class="context-foot">
  <span>corpus <code>{ctx.corpus_version}</code></span>
  <span><code>{ctx.query}</code></span>
  <span>n = {ctx.n.toLocaleString()}</span>
  {#if ctx.excluded_qc > 0}
    <span>· {ctx.excluded_qc.toLocaleString()} excluded (QC)</span>
  {/if}
  {#if ctx.excluded_imprecise_date > 0}
    <span>· {ctx.excluded_imprecise_date.toLocaleString()} excluded (date precision)</span>
  {/if}
  {#if ctx.collapsed_duplicates > 0}
    <span>· {ctx.collapsed_duplicates.toLocaleString()} duplicates collapsed</span>
  {/if}
</div>

{#each ctx.caveats as caveat}
  <div class="callout warn" style="margin-top:11px">
    <span class="ico">△</span><span>{caveat}</span>
  </div>
{/each}
