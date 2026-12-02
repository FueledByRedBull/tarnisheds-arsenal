# Decisions

Each entry records a decision, the alternatives considered and the reason. An entry is
replaced when its decision changes.

## Search requirements are exact or rejected

**Decision.** Ranked searches accept a minimum bleed buildup, a minimum total AR and a
minimum listed stance for one move. The bleed minimum becomes a per-loadout ARC floor
before ranking. The AR minimum is accepted with Max AR only. The stance minimum is a
weapon prefilter.

**Alternatives.** Filtering ranked rows after top-K, which would return fewer rows than
asked and miss allocations that trade score for bleed. Allowing a minimum AR with every
objective by filtering rows, which would drop a loadout whose best-scoring allocation
falls short even when another allocation meets the minimum.

**Reason.** The scoring contract promises each row is its loadout's best allocation
under the stated constraints. Bleed depends on stats only through ARC, so a floor on
ARC is an exact constraint; AR equals the ranking key only under Max AR. Where
exactness cannot be shown, the request is rejected with a message rather than
approximated. See the [model reference](model-reference.md#search-requirements).

## Stance is the listed total with every contact landing

**Decision.** Each move's stance damage is the sum of the `" + "`-separated contacts
in the snapshot's display text, stored in thousandths. A parenthesized note after a
number is ignored; a contact written wholly in parentheses counts its number.

**Alternatives.** The first contact only, which understates multi-hit moves; keeping
the text and comparing in the UI, which the core could not filter on.

**Reason.** The text is what players read in the app, and summing contacts matches how
a multi-hit move breaks stance when it connects. Thousandths keep the comparison in
integers. The parse rule for `"(N Bullet)"` and similar contacts is an interpretation
of display text, not extracted motion data.

## Requirements apply to discovery only

**Decision.** Requirements choose which loadouts rank. Commands that analyze one chosen
loadout clear them; the core's reusable evaluators reject a request that carries them.

**Alternatives.** Applying them in Compare, Paths and Affinity Watch, which would make a
chosen build disappear from its own analysis when a level or upgrade change drops it
below a minimum.

**Reason.** Those views explain a build the player already picked. Clearing at the pin
keeps their results identical to before, and rejecting in the evaluators means a
missed pin fails loudly instead of being silently ignored.
