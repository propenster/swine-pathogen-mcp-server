<script lang="ts">
  import type { AggregateResponse } from '$lib/types';
  import { fmtProportion } from '$lib/types';
  import ResultContext from './ResultContext.svelte';

  let { data, dimensions, title }: {
    data: AggregateResponse;
    dimensions: string[];
    title: string;
  } = $props();

  // Whiskers are drawn on a shared scale so the eye can compare widths across
  // rows. Scaling each row to its own interval would make a wide interval look
  // identical to a tight one.
  const maxUpper = $derived(
    Math.max(0.01, ...data.rows.map((r) => r.ci95?.[1] ?? r.proportion ?? 0))
  );
  const pct = (x: number) => `${((x / maxUpper) * 100).toFixed(1)}%`;
</script>

<div class="card">
  <div class="card-head"><h2 class="card-title">{title}</h2></div>

  <table class="data">
    <thead>
      <tr>
        {#each dimensions as d}<th>{d}</th>{/each}
        <th class="num">n</th>
        <th>share (95% CI)</th>
      </tr>
    </thead>
    <tbody>
      {#each data.rows as row}
        <tr>
          {#each row.keys as k}<td class="mono">{k || '—'}</td>{/each}
          <td class="num">{row.n.toLocaleString()}</td>
          <td>
            <div class="ci">
              {#if row.ci95}
                <div
                  class="ci-track"
                  style="--ci-lo:{pct(row.ci95[0])};--ci-hi:{(100 - (row.ci95[1] / maxUpper) * 100).toFixed(1)}%"
                ></div>
              {/if}
              <span class="ci-text">{fmtProportion(row.proportion, row.ci95)}</span>
            </div>
          </td>
        </tr>
      {/each}
    </tbody>
  </table>

  {#if data.rows.length === 0}
    <div class="callout warn">
      <span class="ico">△</span>
      <span>
        No records matched. With this corpus version that means the data was never ingested
        for this stratum, or the filters excluded everything — not that the pathogen is absent.
      </span>
    </div>
  {/if}

  <ResultContext ctx={data.context} />
</div>
