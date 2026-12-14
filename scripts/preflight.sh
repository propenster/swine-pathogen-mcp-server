#!/usr/bin/env bash
# Reports what is installed and what the missing pieces would cost you.
# Exits non-zero only if something required for a minimal run is absent.
set -uo pipefail

ok=0; warn=0; fail=0
line() { printf '  %-14s %-10s %s\n' "$1" "$2" "$3"; }

check() { # name  required|optional  version-flag  note
  local bin=$1 req=$2 flag=$3 note=$4 v
  if command -v "$bin" >/dev/null 2>&1; then
    v=$("$bin" $flag 2>&1 | head -1 | cut -c1-38)
    line "$bin" "ok" "$v"; ok=$((ok+1))
  elif [ "$req" = required ]; then
    line "$bin" "MISSING" "$note"; fail=$((fail+1))
  else
    line "$bin" "absent" "$note"; warn=$((warn+1))
  fi
}

echo "Toolchain"
check cargo    required --version ""
check node     optional --version "frontend only"

echo
echo "Alignment and phylogenetics"
check mafft     required --version  "required for every tree"
check iqtree2   optional --version  "falls back to iqtree; no ML trees without one"
check iqtree    optional --version  ""
check FastTree  optional -expert    "no fast interactive trees; everything routes to IQ-TREE"
check treetime  optional --version  "no time-scaled trees or date-outlier detection"

echo
echo "Classification and utilities"
check nextclade optional --version "required for PRRSV-2 ORF5 lineage calls"
check seqkit    optional version   "convenience only"

echo
echo "Reference data"
for d in data/refs/prrsv2_orf5 data/refs/swiav_h1; do
  if [ -d "$d" ]; then line "$(basename $d)" "ok" "$d"; ok=$((ok+1))
  else line "$(basename $d)" "absent" "nextclade dataset get --name ... --output-dir $d"; warn=$((warn+1)); fi
done

echo
echo "Resources"
cores=$(nproc 2>/dev/null || echo "?")
mem=$(awk '/MemTotal/ {printf "%.1f", $2/1048576}' /proc/meminfo 2>/dev/null || echo "?")
line "cores" "$cores" "$([ "${cores:-0}" -lt 4 ] 2>/dev/null && echo 'IQ-TREE will be slow; prefer FastTree interactively' || echo '')"
line "memory" "${mem}G" "$(awk -v m="$mem" 'BEGIN{print (m<4)?"tight for large alignments":""}')"

echo
echo "  $ok ok, $warn optional missing, $fail required missing"
[ "$fail" -eq 0 ] || { echo "  Install the required tools before running."; exit 1; }
