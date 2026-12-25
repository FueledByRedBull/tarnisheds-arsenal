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

## Browser edition runs client-side WebAssembly on an isolated origin

**Decision.** `core/er_optimizer_wasm` compiles `er_optimizer_core` to `wasm32` and
reuses the desktop DTO and error types directly, running inside dedicated Web Workers
with terminate-and-respawn cancellation. The static bundle deploys to its own Cloudflare
Pages project (`tarnisheds-arsenal.pages.dev`) with `COOP`, `COEP`, `CORP`, and a strict
CSP. Desktop builds, CI, and release packaging stay isolated and never require `wasm-pkg`
or WebAssembly build tools.

**Alternatives.** Hosting on GitHub Pages, which shares the `github.io` origin and local
storage across repositories and cannot set custom isolation or CSP headers; running a
server API, which adds hosting cost and sends player builds off-device; or wiring WASM
packaging into the Tauri release workflow, which couples desktop releases to extra web
toolchains.

**Reason.** Keeping computation client-side on a dedicated origin preserves zero-backend
privacy, exact parity with the desktop engine, and independent desktop release
reproducibility.

## Status commands wake on completion with a Condvar instead of Tauri events

**Decision.** Native job handles pair their mutex with a `Condvar` so `get_*_status`
wakes immediately when a job progresses or finishes (bounded at 45 ms), and the analysis
registry allows up to four concurrent jobs.

**Alternatives.** Pushing completion events through Tauri's event system, which requires
adding `core:event:allow-listen` to the app capability and widening the command/ACL
contract.

**Reason.** Waiting on a condition variable eliminates polling backoff latency on fast
searches without expanding desktop permissions or breaking the wire contract.
