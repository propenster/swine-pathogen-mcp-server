<script lang="ts">
  // The tool trace is not a loading spinner. It is the audit trail: which tool
  // ran, against what, and how long it took. Users who distrust a number look
  // here first, so it stays visible after the answer arrives.
  import type { StreamEvent } from '$lib/types';
  let { events }: { events: StreamEvent[] } = $props();

  type Step = { tool: string; summary: string; ms?: number; ok?: boolean };

  const steps = $derived.by(() => {
    const out: Step[] = [];
    for (const e of events) {
      if (e.type === 'tool_start') out.push({ tool: e.tool, summary: e.summary });
      else if (e.type === 'tool_end') {
        const s = [...out].reverse().find((x) => x.tool === e.tool && x.ms === undefined);
        if (s) { s.ms = e.ms; s.ok = e.ok; }
      }
    }
    return out;
  });

  const jobs = $derived(events.filter((e) => e.type === 'job') as Extract<StreamEvent, { type: 'job' }>[]);
</script>

<div class="trace">
  {#each steps as s}
    <div class="trace-step">
      {#if s.ok === true}<span class="trace-ok">✓</span>
      {:else if s.ok === false}<span style="color:var(--sev-high)">✗</span>
      {:else}<span style="color:var(--ink-4)">○</span>{/if}
      <code>{s.tool}</code>
      <span>{s.summary}</span>
      {#if s.ms !== undefined}<span>· {(s.ms / 1000).toFixed(1)} s</span>{/if}
    </div>
  {/each}

  {#each jobs as j}
    <div class="trace-step">
      <span style="color:var(--ink-4)">⧗</span>
      <code>{j.job_id.slice(0, 8)}</code>
      <span>{j.state}</span>
      {#if j.progress !== null}<span>· {Math.round(j.progress * 100)}%</span>{/if}
      <!-- An estimate shown up front is what stops someone abandoning a job
           that was always going to take six minutes. -->
      {#if j.eta_s !== null}<span>· about {Math.ceil(j.eta_s / 60)} min left</span>{/if}
    </div>
  {/each}
</div>
