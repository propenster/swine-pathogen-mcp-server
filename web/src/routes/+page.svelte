<script lang="ts">
  import Thinking from '$lib/components/Thinking.svelte';
  import ToolTrace from '$lib/components/ToolTrace.svelte';
  import AggregateTable from '$lib/components/AggregateTable.svelte';
  import Composer, { type Attachment } from '$lib/components/Composer.svelte';
  import type { StreamEvent, AggregateResponse } from '$lib/types';

  type Turn = {
    question: string;
    files: Attachment[];
    thinking: string;
    thinkingDone: boolean;
    thinkingSeconds: number | null;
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

  async function ask(question: string, files: Attachment[], model = 'qwen3:4b') {
    if (busy) return;
    busy = true;

    const turn: Turn = {
      question, files,
      thinking: '', thinkingDone: false, thinkingSeconds: null,
      events: [], answer: '', results: [], error: null
    };
    turns = [...turns, turn];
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
          sequences: files.filter((f) => f.seqCount > 0).map((f) => ({ name: f.name, fasta: f.text }))
        }),
        signal: controller.signal
      });
      if (!res.ok || !res.body) throw new Error(`server returned ${res.status}`);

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
          apply(turn, JSON.parse(line.slice(5).trim()) as StreamEvent, startedAt);
          turns = [...turns];
          stick();
        }
      }
    } catch (e) {
      if ((e as Error).name !== 'AbortError') turn.error = (e as Error).message;
    } finally {
      turn.thinkingDone = true;
      turns = [...turns];
      busy = false;
      controller = null;
    }
  }

  function apply(turn: Turn, ev: StreamEvent, startedAt: number) {
    turn.events.push(ev);
    switch (ev.type) {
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
        <h1>Ask about 35 years of swine pathogen sequence data</h1>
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
                  {#if f.seqCount}<span class="meta">{f.seqCount} seqs</span>{/if}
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

<Composer onsubmit={ask} {busy} />
