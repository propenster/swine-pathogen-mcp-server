<script lang="ts">
  import Thinking from '$lib/components/Thinking.svelte';
  import ToolTrace from '$lib/components/ToolTrace.svelte';
  import AggregateTable from '$lib/components/AggregateTable.svelte';
  import ResultContext from '$lib/components/ResultContext.svelte';
  import Composer, { type Attachment } from '$lib/components/Composer.svelte';
  import type { StreamEvent, AggregateResponse, SearchResponse, TreeResult, ClassifyResponse } from '$lib/types';

  let { data } = $props();

  type Turn = {
    question: string;
    files: Attachment[];
    thinking: string;
    thinkingDone: boolean;
    thinkingSeconds: number | null;
    status: string | null;
    events: StreamEvent[];
    answer: string;
    results: { kind: string; payload: unknown }[];
    error: string | null;
  };

  let turns = $state<Turn[]>([]);
  let busy = $state(false);
  let controller: AbortController | null = null;
  let scroller: HTMLDivElement;
  let sticky = true;

  const SUGGESTIONS = [
    'Which PRRSV-2 sublineages gained ground in Iowa this year?',
    'Build an ML tree of L1C.5 from Iowa, 2026',
    'What changed in Minnesota since last quarter?'
  ];

  function onScroll() {
    sticky = scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight < 120;
  }
  function stick() {
    if (sticky) queueMicrotask(() => (scroller.scrollTop = scroller.scrollHeight));
  }

  function stop() {
    controller?.abort();
  }

  function downloadText(filename: string, text: string) {
    const blob = new Blob([text], { type: 'text/plain;charset=utf-8' });
    const url = URL.createObjectURL(blob);
    const a = document.createElement('a');
    a.href = url;
    a.download = filename;
    a.click();
    URL.revokeObjectURL(url);
  }

  async function ask(question: string, files: Attachment[], model = data.models?.default ?? 'qwen3:4b') {
    if (busy) return;
    busy = true;

    const idx = turns.length;
    turns.push({
      question, files,
      thinking: '', thinkingDone: false, thinkingSeconds: null,
      status: null,
      events: [], answer: '', results: [], error: null
    });
    stick();

    const startedAt = performance.now();
    controller = new AbortController();

    try {
      const res = await fetch('/api/ask', {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({
          question,
          model,
          // Sequences travel as text, not as a multipart upload: they are small,
          // and this keeps the whole turn in one request the server can log as
          // a single unit of provenance.
          sequences: files
            .filter((f) => f.detected.kind === 'fasta' || f.detected.kind === 'alignment')
            .map((f) => ({ name: f.name, fasta: f.content }))
        }),
        signal: controller.signal
      });
      if (!res.ok || !res.body) {
        const detail = await res.text().catch(() => '');
        throw new Error(`server returned ${res.status}${detail ? `: ${detail}` : ''}`);
      }

      // Manual SSE parse: EventSource cannot POST, and a question does not
      // belong in a query string where it lands in proxy logs.
      const reader = res.body.pipeThrough(new TextDecoderStream()).getReader();
      let buf = '';
      for (;;) {
        const { value, done } = await reader.read();
        if (done) break;
        buf += value;
        let i: number;
        while ((i = buf.indexOf('\n\n')) !== -1) {
          const frame = buf.slice(0, i);
          buf = buf.slice(i + 2);
          const line = frame.split('\n').find((l) => l.startsWith('data:'));
          if (!line) continue;
          apply(turns[idx], JSON.parse(line.slice(5).trim()) as StreamEvent, startedAt);
          stick();
        }
      }
    } catch (e) {
      if ((e as Error).name !== 'AbortError') turns[idx].error = (e as Error).message;
    } finally {
      turns[idx].thinkingDone = true;
      busy = false;
      controller = null;
    }
  }

  function apply(turn: Turn, ev: StreamEvent, startedAt: number) {
    turn.events.push(ev);
    switch (ev.type) {
      case 'status':
        turn.status = ev.text;
        break;
      case 'thinking':
        turn.thinking += ev.text;
        break;
      case 'token':
        // The first answer token is the signal that reasoning is over; the
        // server does not send a separate end-of-thinking event.
        if (!turn.thinkingDone) {
          turn.thinkingDone = true;
          turn.thinkingSeconds = Math.round((performance.now() - startedAt) / 1000);
        }
        turn.answer += ev.text;
        break;
      case 'result':
        turn.results.push({ kind: ev.kind, payload: ev.payload });
        break;
      case 'error':
        turn.error = ev.message;
        break;
    }
  }
</script>

<div class="transcript" bind:this={scroller} onscroll={onScroll}>
  <div class="thread">
    {#if turns.length === 0}
      <div class="empty">
        <h1>Ask about 24+ years of swine pathogen sequence data</h1>
        <p>
          Trends and distributions come from the local corpus. Alignments, trees and
          classification run on demand. Attach sequences, trees, alignments or tables.
        </p>
        <div class="suggestions">
          {#each SUGGESTIONS as s}
            <button class="suggestion" onclick={() => ask(s, [])}>{s}</button>
          {/each}
        </div>
      </div>
    {/if}

    {#each turns as turn}
      <div class="turn-q">
        <div class="avatar">You</div>
        <div>
          <div class="text">{turn.question}</div>
          {#if turn.files.length}
            <div class="attachments" style="margin-top:8px">
              {#each turn.files as f}
                <span class="attachment">
                  <span>🧬</span>{f.name}
                  {#if f.detected.detail}<span class="meta">{f.detected.detail}</span>{/if}
                </span>
              {/each}
            </div>
          {/if}
        </div>
      </div>

      <div class="turn-a">
        <!-- Shown the instant a turn starts. Without it, a slow model on CPU
             is indistinguishable from a hang, which is the single most common
             "it's broken" report. -->
        {#if turn.events.length === 0 && !turn.answer && !turn.error}
          <div class="trace-step" style="margin-bottom:12px">
            <span class="spinner"></span>
            <span class="live-label">Waiting for the model…</span>
            <span style="color:var(--ink-4)">first token can take 30s+ on a small CPU model</span>
          </div>
        {/if}

        {#if turn.thinking}
          <Thinking
            text={turn.thinking}
            streaming={!turn.thinkingDone}
            seconds={turn.thinkingSeconds}
          />
        {/if}

        <ToolTrace events={turn.events} />

        {#if turn.answer}<div class="answer">{turn.answer}</div>{/if}

        {#each turn.results as r}
          {#if r.kind === 'aggregate'}
            <div style="margin-top:16px">
              <AggregateTable
                data={r.payload as AggregateResponse}
                dimensions={['group']}
                title="Result"
              />
            </div>
          {:else if r.kind === 'search'}
            {@const sr = r.payload as SearchResponse}
            <div class="card" style="margin-top:16px">
              <div class="card-head"><h2 class="card-title">Matching records ({sr.records.length}{sr.truncated ? '+' : ''})</h2></div>
              <table class="data">
                <thead>
                  <tr><th>Accession</th><th>Strain</th><th>Collected</th><th>State</th><th>Host</th><th>Lineage</th><th class="num">Len</th></tr>
                </thead>
                <tbody>
                  {#each sr.records as rec}
                    <tr>
                      <td class="mono">{rec.accession}</td>
                      <td>{rec.strain_name ?? '—'}</td>
                      <td class="mono">{rec.collected ?? '—'}</td>
                      <td>{rec.state ?? rec.country ?? '—'}</td>
                      <td>{rec.host ?? '—'}</td>
                      <td class="mono">{rec.lineage ?? 'unclassified'}</td>
                      <td class="num">{rec.length}</td>
                    </tr>
                  {/each}
                </tbody>
              </table>
              <ResultContext ctx={sr.context} />
            </div>
          {:else if r.kind === 'classify'}
            {@const cr = r.payload as ClassifyResponse}
            <div class="card" style="margin-top:16px">
              <div class="card-head">
                <h2 class="card-title">Classification ({cr.calls.length} sequences · {cr.scheme})</h2>
              </div>
              <table class="data">
                <thead>
                  <tr><th>Sequence</th><th>Subtype / Clade</th><th class="num">Support</th><th>Method</th><th>Notes</th></tr>
                </thead>
                <tbody>
                  {#each cr.calls as c}
                    <tr>
                      <td class="mono">{c.id}</td>
                      <td class="mono">{c.label ?? 'unclassified'}</td>
                      <td class="num">{c.label ? `${(c.support * 100).toFixed(1)}%` : '—'}</td>
                      <td>{c.method}</td>
                      <td>{c.unclassified_reason ?? '—'}</td>
                    </tr>
                  {/each}
                </tbody>
              </table>
              {#if cr.warnings?.length}
                {#each cr.warnings as w}
                  <div class="callout warn" style="margin-top:8px"><span class="ico">△</span><span>{w}</span></div>
                {/each}
              {/if}
            </div>
          {:else if r.kind === 'tree'}
            {@const tr = r.payload as TreeResult}
            <div class="card" style="margin-top:16px">
              <div class="card-head">
                <h2 class="card-title">Phylogeny ({tr.method}, {tr.n_tips} tips · {(tr.duration_ms / 1000).toFixed(1)} s)</h2>
                <button class="btn" style="margin-left:auto;font-size:13px" onclick={() => downloadText(`tree-${tr.n_tips}tips.nwk`, tr.newick)}>
                  ↓ Download .nwk
                </button>
              </div>
              <pre class="mono" style="white-space:pre-wrap;word-break:break-all;font-size:12px;max-height:220px;overflow:auto;padding:8px;background:var(--bg-2);border-radius:6px">{tr.newick}</pre>
              {#if tr.warnings?.length}
                {#each tr.warnings as w}
                  <div class="callout warn" style="margin-top:8px"><span class="ico">△</span><span>{w}</span></div>
                {/each}
              {/if}
              {#if tr.context}<ResultContext ctx={tr.context} />{/if}
            </div>
          {/if}
        {/each}

        {#if turn.error}
          <div class="callout warn" style="margin-top:14px">
            <span class="ico">△</span>
            <span><b>That query did not complete.</b> {turn.error}</span>
          </div>
        {/if}
      </div>
    {/each}
  </div>
</div>

<Composer
  onsubmit={ask}
  onstop={stop}
  {busy}
  installedModels={data.models?.installed ?? []}
  defaultModel={data.models?.default ?? null}
/>
