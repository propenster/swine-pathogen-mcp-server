<script lang="ts">
  import '../app.css';
  import CorpusBar from '$lib/components/CorpusBar.svelte';
  let { children, data } = $props();
</script>

<div class="app">
  <CorpusBar corpus={data.corpus} />
  {@render children()}
</div>
