# Divergence screening

The original spec defines novelty detection as: sequences that "don't match any
known lineage, or match a lineage with >X% divergence from centroid."

This document explains why that produces mostly noise, and what replaces it.

## Why a fixed percentage does not work

**Lineages differ in how diverse they are.** Within-sublineage genetic distance
in PRRSV-2 lineage 1 is not uniform — (cite index="6-1">L1A sits near 3.95% intra-sublineage distance, while others in lineage 1 range from about 5.09% to 10.32%</cite>. A 4% threshold is unremarkable in one and striking in another. One number cannot serve both.

**Divergence from a centroid is the wrong statistic.** Sublineages are not
spheres around a mean. A sequence can sit far from the centroid while falling
comfortably inside the clade, and sit near the centroid while attaching to a long
branch that no reference occupies. Distance to *nearest reference*, interpreted
against the distribution of such distances, says more.

**Most outliers are not biology.** In practice the ranking is roughly:

1. Partial or ambiguity-heavy sequence — by a wide margin the most common.
2. Recombination. PRRSV recombines readily, and a recombinant will not place
   cleanly anywhere.
3. Metadata error (wrong gene, wrong organism, wrong date).
4. Vaccine-derived strain misidentified as field virus.
5. Genuinely divergent field virus.

A screen that does not rule out 1–4 reports 1–4.

## What this system computes instead

Five independent signals per sequence, each separately reportable:

### 1. Distance percentile

Distance to the nearest curated reference, expressed as its percentile within
the empirical distribution of nearest-reference distances for that sublineage,
recomputed per corpus version and cached in `lineage_distance_stats`.

This makes the signal comparable across sublineages of very different diversity,
which a percentage cannot be.

### 2. Placement support

Likelihood weight ratio of the best phylogenetic placement. Low support means
the sequence does not have a confident home — which is informative in a way that
raw distance is not.

### 3. Monophyly

Whether inserting the query breaks the monophyly of the clade it was assigned
to. A sequence that splits an otherwise well-supported clade is more interesting
than one that merely sits at its edge.

### 4. Recombination screen

A breakpoint test (3SEQ or equivalent) with the putative parents identified.
**This is the signal that removes most false positives.** A recombinant between
two known lineages is not a new lineage, and the system should say so rather
than leaving a diagnostician to work it out.

### 5. Temporal consistency

Whether the sequence's divergence is consistent with its collection date under
the fitted molecular clock. Inconsistency usually indicates a metadata error —
which is worth knowing, and is not novelty.

## Scoring

The composite score is a weighted combination, with recombination and QC acting
as **suppressors** rather than contributors:

```
base      = 0.45·percentile_rank + 0.30·(1 − placement_support) + 0.25·monophyly_break
suppress  = (1 − recombination_confidence) · qc_factor
composite = base · suppress
```

where `qc_factor` falls toward zero as coverage drops or ambiguity rises. A
sequence with 78% coverage cannot score highly no matter how divergent it looks,
because at that coverage the distance is not measuring what it appears to.

The weights are a starting point. They should be calibrated against your own
reviewed history — once a few hundred findings have been adjudicated, fit them
to the labels rather than keeping these.

## What the output is

A **ranked review queue**, with per-finding evidence and an explicit list of
alternative explanations. Every response carries fixed interpretation text and
the tool description instructs the model not to call a hit a novel variant.

The states a finding can be in are `pending`, `confirmed`, `rejected` and
`artefact`. Nothing leaves the queue without a human moving it.

## Language

This matters more than it looks, because the output of this system is text that
other people will quote.

| Do not write | Write |
|---|---|
| Novel variant detected | Sequence flagged for review |
| New lineage identified | Divergence above the 99th percentile for L1C.5 |
| Emerging strain | Does not place confidently against current references |
| Potential pandemic risk | — (this system cannot assess this) |
| Zoonotic threat | — (this system cannot assess this) |

A lineage is established by a laboratory and a publication, not by a distance
threshold. Pandemic and zoonotic risk assessment requires receptor binding,
antigenic characterisation and animal data — none of which is sequence analysis.

This is not only a safety position, it is an accuracy one: given the base rates
above, a tool that announces novel variants will be wrong most of the time and
will be ignored within a month. A tool that surfaces ranked candidates with their
likeliest mundane explanation is one a diagnostician keeps open.

## Calibration before you trust any of it

Before the queue is worth anyone's attention, run the screen over a historical
window where the answer is known:

1. Take the corpus as of some past date.
2. Run the screen.
3. Check the hits against what was subsequently published — the L1C.5 1-4-4
   emergence is a good test case, since it is well documented.
4. Report sensitivity and the false-positive rate **in the README**.

A screening tool without a measured false-positive rate is not a screening tool.
Publishing yours — even if it is unflattering — is a far stronger credibility
signal than any feature list.
