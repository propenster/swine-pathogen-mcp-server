/**
 * File type detection for attachments.
 *
 * The chat accepts anything. What matters is that the system knows what it
 * received before the model does, because "here is a file" is a much worse
 * prompt than "here is a 46-sequence FASTA of ORF5". Detection is by content
 * first and extension second — GenBank flatfiles and FASTA both turn up as
 * .txt often enough that trusting the extension misroutes them.
 */

export type FileKind =
  | 'fasta' | 'alignment' | 'tree' | 'genbank' | 'table'
  | 'vcf' | 'json' | 'document' | 'image' | 'archive' | 'unknown';

export interface Detected {
  kind: FileKind;
  /** One-line description for the chip, e.g. "46 sequences" or "328 rows". */
  detail: string;
  /** Which tools can act on this, surfaced so the user is not guessing. */
  handledBy: string[];
  /** Set when the file is accepted but something about it will cause trouble. */
  warning?: string;
}

const EXT = (name: string) => name.toLowerCase().split('.').pop() ?? '';

const BY_EXT: Record<string, FileKind> = {
  fasta: 'fasta', fa: 'fasta', fna: 'fasta', faa: 'fasta', fas: 'fasta', ffn: 'fasta',
  aln: 'alignment', phy: 'alignment', phylip: 'alignment', sto: 'alignment', stk: 'alignment',
  nwk: 'tree', newick: 'tree', tre: 'tree', tree: 'tree', nexus: 'tree', nex: 'tree',
  gb: 'genbank', gbk: 'genbank', genbank: 'genbank', gbff: 'genbank',
  csv: 'table', tsv: 'table', xlsx: 'table', xls: 'table',
  vcf: 'vcf',
  json: 'json', geojson: 'json',
  pdf: 'document', docx: 'document', doc: 'document', txt: 'document',
  md: 'document', rtf: 'document',
  png: 'image', jpg: 'image', jpeg: 'image', gif: 'image', svg: 'image', webp: 'image',
  zip: 'archive', gz: 'archive', tgz: 'archive', tar: 'archive', bz2: 'archive', xz: 'archive'
};

const BINARY_KINDS = new Set<FileKind>(['image', 'archive', 'document']);

export function isBinaryKind(k: FileKind): boolean {
  return BINARY_KINDS.has(k);
}

/** `head` is the first ~64 KB as text; empty for binary files. */
export function detect(name: string, head: string, bytes: number): Detected {
  const ext = EXT(name);
  const sniffed = sniff(head);
  const kind = sniffed ?? BY_EXT[ext] ?? 'unknown';

  switch (kind) {
    case 'fasta': {
      const n = count(head, /^>/gm);
      const gapped = /^[^>\n]*-{3,}/m.test(head);
      // A gapped FASTA is an alignment. Feeding it to MAFFT as if it were raw
      // sequence re-aligns already-aligned data, which is slow and wrong.
      if (gapped) {
        return {
          kind: 'alignment',
          detail: `${n} aligned sequences`,
          handledBy: ['build_tree', 'time_tree', 'run_python']
        };
      }
      return {
        kind, detail: `${n} sequence${n === 1 ? '' : 's'}`,
        handledBy: ['classify', 'align', 'screen_divergence'],
        warning: n > 5000
          ? `${n} sequences — alignment and tree building will be slow. Consider subsampling.`
          : undefined
      };
    }
    case 'alignment':
      return { kind, detail: `${count(head, /^>/gm) || '?'} aligned sequences`,
               handledBy: ['build_tree', 'time_tree', 'run_python'] };
    case 'tree':
      return { kind, detail: `${count(head, /[(,]/g)} nodes`,
               handledBy: ['time_tree', 'run_python'] };
    case 'genbank': {
      const n = count(head, /^LOCUS /gm);
      return { kind, detail: `${n} record${n === 1 ? '' : 's'}`,
               handledBy: ['classify', 'align', 'run_python'] };
    }
    case 'table': {
      if (ext === 'xlsx' || ext === 'xls') {
        return { kind, detail: 'spreadsheet', handledBy: ['run_python'] };
      }
      const lines = head.split('\n').filter((l) => l.trim());
      const delim = (head.match(/\t/g) ?? []).length > (head.match(/,/g) ?? []).length ? 'TSV' : 'CSV';
      const cols = (lines[0]?.split(delim === 'TSV' ? '\t' : ',').length) ?? 0;
      return { kind, detail: `${delim}, ${cols} columns, ~${lines.length - 1} rows`,
               handledBy: ['run_python', 'time_tree'] };
    }
    case 'vcf':
      return { kind, detail: `${count(head, /^(?!#)/gm)} variants`, handledBy: ['run_python'] };
    case 'json':
      return { kind, detail: `${(bytes / 1024).toFixed(0)} KB`, handledBy: ['run_python'] };
    case 'image':
      return { kind, detail: `${(bytes / 1024).toFixed(0)} KB`, handledBy: [],
               warning: 'Images are attached as context only; no tool reads them.' };
    case 'archive':
      return { kind, detail: `${(bytes / 1048576).toFixed(1)} MB`, handledBy: ['run_python'],
               warning: 'Archives are unpacked inside the sandbox, not inspected here.' };
    case 'document':
      return { kind, detail: `${(bytes / 1024).toFixed(0)} KB`, handledBy: ['run_python'] };
    default:
      return { kind: 'unknown', detail: `${(bytes / 1024).toFixed(0)} KB`, handledBy: ['run_python'],
               warning: 'Type not recognised — passed through to the sandbox as a raw file.' };
  }
}

function sniff(head: string): FileKind | null {
  const t = head.trimStart();
  if (!t) return null;
  if (t.startsWith('LOCUS ')) return 'genbank';
  if (t.startsWith('##fileformat=VCF')) return 'vcf';
  if (t.startsWith('#NEXUS')) return 'tree';
  if (t.startsWith('>')) return 'fasta';
  if (t.startsWith('CLUSTAL') || t.startsWith('# STOCKHOLM')) return 'alignment';
  if (/^\(.*[,:].*\)\s*;/s.test(t.slice(0, 4000))) return 'tree';
  if (t.startsWith('{') || t.startsWith('[')) return 'json';
  return null;
}

const count = (s: string, re: RegExp) => (s.match(re) ?? []).length;

export const ICON: Record<FileKind, string> = {
  fasta: '🧬', alignment: '▤', tree: '⑂', genbank: '🧬', table: '▦',
  vcf: '◈', json: '{}', document: '📄', image: '▣', archive: '🗜', unknown: '📎'
};
