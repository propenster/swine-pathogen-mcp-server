<script lang="ts" module>
  import type { Detected } from '$lib/files';

  // Exported from the module script: Svelte 5 does not allow exports from the
  // instance script, and the page imports this type.
  export type Attachment = {
    name: string;
    bytes: number;
    detected: Detected;
    /** Text content for text formats; a data URL for binary ones. */
    content: string;
  };
</script>

<script lang="ts">
  import { detect, isBinaryKind, ICON } from '$lib/files';
  import ModelPicker from './ModelPicker.svelte';
  import { loadModel, saveModel } from '$lib/models';

  let { onsubmit, onstop, busy, installedModels = [], defaultModel = null }: {
    onsubmit: (q: string, files: Attachment[], model: string) => void;
    onstop?: () => void;
    busy: boolean;
    installedModels?: string[];
    defaultModel?: string | null;
  } = $props();

  let draft = $state('');
  let files = $state<Attachment[]>([]);
  let dragging = $state(false);
  let model = $state(loadModel(installedModels, defaultModel));
  let box: HTMLTextAreaElement;

  $effect(() => saveModel(model));

  const canSend = $derived(!busy && (draft.trim().length > 0 || files.length > 0));

  function grow() {
    if (!box) return;
    box.style.height = 'auto';
    box.style.height = Math.min(box.scrollHeight, 180) + 'px';
  }

  function submit() {
    if (!canSend) return;
    onsubmit(draft.trim(), files, model);
    draft = ''; files = [];
    queueMicrotask(grow);
  }

  function onKey(e: KeyboardEvent) {
    // Enter sends, Shift+Enter is a newline. Pasted accession lists are common
    // here, so the modifier goes on the newline rather than on send.
    if (e.key === 'Enter' && !e.shiftKey) { e.preventDefault(); submit(); }
  }

  const MAX_BYTES = 64 * 1024 * 1024;

  async function take(list: FileList | null) {
    for (const f of Array.from(list ?? [])) {
      if (f.size > MAX_BYTES) {
        files = [...files, {
          name: f.name, bytes: f.size, content: '',
          detected: {
            kind: 'unknown',
            detail: `${(f.size / 1048576).toFixed(0)} MB`,
            handledBy: [],
            warning: `Over the ${MAX_BYTES / 1048576} MB limit. Split it, or point the ingest job at it instead.`
          }
        }];
        continue;
      }

      // Sniff on a prefix: detection never needs the whole file, and a large
      // multi-FASTA should not be held in the tab twice.
      const head = await f.slice(0, 65_536).text().catch(() => '');
      const detected = detect(f.name, head, f.size);

      const content = isBinaryKind(detected.kind) && detected.kind !== 'document'
        ? await asDataUrl(f)
        : await f.text().catch(() => head);

      files = [...files, { name: f.name, bytes: f.size, detected, content }];
    }
  }

  function asDataUrl(f: File): Promise<string> {
    return new Promise((res) => {
      const r = new FileReader();
      r.onload = () => res(String(r.result));
      r.onerror = () => res('');
      r.readAsDataURL(f);
    });
  }

  function pick() {
    const i = document.createElement('input');
    i.type = 'file';
    i.multiple = true;
    i.onchange = () => take(i.files);
    i.click();
  }

  // Pasting a FASTA or a tree straight into the box is common; treat a large
  // paste as an attachment so it does not swamp the composer.
  function onPaste(e: ClipboardEvent) {
    const t = e.clipboardData?.getData('text') ?? '';
    if (t.length < 4000) return;
    e.preventDefault();
    const d = detect('pasted.txt', t.slice(0, 65_536), t.length);
    if (d.kind === 'unknown') { draft += t; grow(); return; }
    files = [...files, { name: `pasted ${d.kind}`, bytes: t.length, detected: d, content: t }];
  }
</script>

<div class="composer-wrap">
  <div class="composer">
    <div
      class="dropzone"
      class:over={dragging}
      role="group"
      ondragenter={(e) => { e.preventDefault(); dragging = true; }}
      ondragover={(e) => e.preventDefault()}
      ondragleave={() => (dragging = false)}
      ondrop={(e) => { e.preventDefault(); dragging = false; take(e.dataTransfer?.files ?? null); }}
    >
      <div class="composer-box">
        {#if files.length}
          <div class="attachments">
            {#each files as f, i}
              <span class="attachment" class:warn={!!f.detected.warning}>
                <span>{ICON[f.detected.kind]}</span>
                <span class="att-name">{f.name}</span>
                <span class="meta">{f.detected.detail}</span>
                <button onclick={() => (files = files.filter((_, j) => j !== i))}
                        aria-label="Remove {f.name}">×</button>
              </span>
            {/each}
          </div>
          {#each files.filter((f) => f.detected.warning) as f}
            <div class="att-warning">△ {f.detected.warning}</div>
          {/each}
        {/if}

        <textarea
          bind:this={box}
          bind:value={draft}
          oninput={grow}
          onkeydown={onKey}
          onpaste={onPaste}
          rows="1"
          placeholder="Ask about lineages, trends, or attach sequences, trees, tables…"
        ></textarea>

        <div class="composer-row">
          <button class="attach-btn" onclick={pick} title="Attach any file"><span>📎</span></button>
          <ModelPicker bind:value={model} installed={installedModels} />
          <span class="composer-hint">Enter to send</span>
          {#if busy && onstop}
            <button class="send-btn" onclick={onstop} aria-label="Stop" title="Stop this turn">■</button>
          {:else}
            <button class="send-btn" onclick={submit} disabled={!canSend} aria-label="Send">↑</button>
          {/if}
        </div>
      </div>
    </div>
  </div>
</div>
