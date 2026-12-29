# Performance regression workflow

Use this page to reproduce and interpret optimizer, native workflow, and
release-mode responsiveness measurements. A timing comparison is meaningful only
when the requests, profile, data/model identity, upgrade policy, build profile,
and Rayon thread count match.

**Navigation:** [Home](../README.md) · [Optimizer overview](design/optimizer-overview.md) ·
[Optimizer math](design/optimizer-math.md) · [Runtime invariants](architecture/runtime-invariants.md)

**Find a task:** [Run scoring measurements](#exact-scoring-measurements) ·
[Run workflow probes](#analysis-workflows) ·
[Compare level-range evaluators](#independent-versus-shared-level-range-evaluation) ·
[Review a result](#review-policy)

For an independent Vanilla AR and base-status comparison, see the [model coverage
guide](model-reference.md#checking-model-coverage). It documents the supported
scope and known discrepancies.

## Analysis workflows

Run release-mode measurements with one Rayon thread unless a comparison requires
another fixed count. From the repository root:

```powershell
New-Item -ItemType Directory -Force dist/benchmarks | Out-Null
$env:RAYON_NUM_THREADS = "1"

python tools/phase4/benchmark_optimizer_phases.py --warmups 1 --repeats 5 --output dist/benchmarks/optimizer-phases.json
python tools/phase4/benchmark_optimizer_phases.py --profile convergence --case open-ranking-max-ar-high-level --warmups 1 --repeats 5 --output dist/benchmarks/convergence-ar.json
python tools/phase4/benchmark_workflows.py --repeats 5 --output dist/benchmarks/workflows.json
cargo run --release --locked --manifest-path core/er_optimizer_core/Cargo.toml --example benchmark_level_range -- --repeats=5 --horizons=0,10,50,200 > dist/benchmarks/level-range.json
cargo run --release --locked --manifest-path core/er_optimizer_core/Cargo.toml --example benchmark_range_fingerprint -- convergence first Uchigatana - 50 5
cargo run --release --locked --manifest-path core/er_optimizer_core/Cargo.toml --example benchmark_profile_load -- 15
```

`benchmark_range_fingerprint` times one weapon's level range across its affinities and
prints a SHA-256 of the complete ranked rows, for comparing builds at the same thread
count. `benchmark_profile_load` times loading both embedded profiles one after the other
and side by side; with `RAYON_NUM_THREADS=1` the side-by-side load shares one pool
thread and is slower than the default pool.

The phase and workflow runners also accept `--baseline <report>`. They refuse a
baseline recorded with a different profile, dataset, model, build profile or thread
count, and a baseline that did not record one of those settings. Otherwise comparisons are
advisory unless a stable dedicated runner opts into `--fail-on-regression`.

The phase runner accepts `--threads=1`, `--threads=2`, or another positive count;
`--threads=default` explicitly clears `RAYON_NUM_THREADS`. Without that option it
preserves an existing environment setting and otherwise selects one thread. The
report records the actual Rayon pool size, and the harness checks complete ordered
results for every warmup as well as every measured repeat.

From `apps/desktop/`, with the same thread setting, probe a packaged executable:

```powershell
node scripts/native-responsiveness.mjs src-tauri/target/release/tarnisheds-arsenal-desktop.exe --warmups=1 --repeats=3 --output=../../dist/benchmarks/native-responsiveness.json
node scripts/native-responsiveness.mjs src-tauri/target/release/tarnisheds-arsenal-desktop.exe --suite=production --threads=1 --warmups=1 --repeats=3 --output=../../dist/benchmarks/native-production-one.json
node scripts/native-responsiveness.mjs src-tauri/target/release/tarnisheds-arsenal-desktop.exe --suite=production --threads=default --warmups=1 --repeats=3 --output=../../dist/benchmarks/native-production-default.json
```

The native probe requires an existing local release executable and an output
directory. It launches through the packaged smoke harness with an isolated WebView2
profile, then measures eight uncached sequential build solves, an upgrade series,
concurrent manifest access, and asynchronous cancellation. `startupMs` runs from
the launch attempt that succeeded, so a retried WebView2 start does not inflate it,
until the model and manifest are ready; it is outside measured work. A local EXE
does not need to be a published or signed MSI.

`--suite=production` uses native asynchronous jobs for a locked, non-additive
Lifesteal Fist solve, a 500-row search, both 50-level Paths modes with two distinct
loadouts, and cancellation of Search, Solve and both Paths modes. Fixtures are
prepared before timing. `--threads=default` unsets `RAYON_NUM_THREADS`; the report
does not claim an instrumented native pool size. `--case=<name>` selects one case.
Reports retain warmups, all samples, complete request/result fingerprints and
count/min/median/max. Cancellation contributes a timing only when accepted and
observed terminally cancelled without errors or partial output.

These are job-start-to-observed-terminal IPC timings, including scheduling,
serialization and 25 ms status polling. They are not core calculation timings,
frame latency or exact worker-termination timestamps. Keep builds, tests and other
native probes out of measured runs. Production binaries built directly with Cargo
need `--features tauri/custom-protocol` to embed assets and select production CSP.

Historical native timings, including sample ranges, cancellation coverage and
measurement limits, remain in the [September 21 record](https://github.com/FueledByRedBull/tarnisheds-arsenal/blob/f1cdefd913caad2ea960194129d44a7de85054bf/docs/performance.md#analysis-workflows).
They describe that executable and workload, not a current performance baseline.

### Rayon policy investigation

The [September 22 investigation](https://github.com/FueledByRedBull/tarnisheds-arsenal/blob/f1cdefd913caad2ea960194129d44a7de85054bf/docs/performance.md#rayon-policy-investigation) retains
the one/two/four/default-thread matrix, complete-result parity, the censored
timeout and local evidence paths. Its workload-dependent results do not justify
a universal thread cap; the runtime policy remains unchanged.

### Cross-worker exact top-K cutoff

The [optimizer overview](design/optimizer-overview.md#exact-scoring) describes
the shared exact cutoff and tie-preserving pruning. The
[September 23 record](https://github.com/FueledByRedBull/tarnisheds-arsenal/blob/f1cdefd913caad2ea960194129d44a7de85054bf/docs/performance.md#cross-worker-exact-top-k-cutoff) preserves
before/after core and native measurements, outliers, result fingerprints,
calculation-check scope and the packaged-check boundaries.

## Correctness follow-up (2026-09-26)

The [archived correction record](https://github.com/FueledByRedBull/tarnisheds-arsenal/blob/f1cdefd913caad2ea960194129d44a7de85054bf/docs/performance.md#correctness-follow-up-2026-09-26)
retains the original external comparisons, raw-data checks, failing-case
coverage and evidence paths. Current calculation semantics and known limits
live in the [model reference](model-reference.md#known-reference-differences).
Timings made before a model correction are not same-contract comparisons.

## Desktop responsiveness records

The v0.16.0 and v0.17.0 measurements, with their tables, machines and limits, stay
in the tagged guide: the [review follow-up](https://github.com/FueledByRedBull/tarnisheds-arsenal/blob/v0.17.2/docs/performance.md#review-follow-up-measurements-2026-09-29)
(Affinity Watch payloads, catalog build, Compare first result), the
[responsiveness work](https://github.com/FueledByRedBull/tarnisheds-arsenal/blob/v0.17.2/docs/performance.md#responsiveness-work-2026-10-01) (optimizer
preparation, bleed searches, cancellation and polling), the
[motion budget](https://github.com/FueledByRedBull/tarnisheds-arsenal/blob/v0.17.2/docs/performance.md#motion-budget), [click hitches](https://github.com/FueledByRedBull/tarnisheds-arsenal/blob/v0.17.2/docs/performance.md#click-hitches) and
[memory](https://github.com/FueledByRedBull/tarnisheds-arsenal/blob/v0.17.2/docs/performance.md#memory).

These rendering rules came out of that work and still apply:

- No per-row motion. A re-rank animates the rows group as one layer.
- Keep the rows group composited (`will-change: opacity`), so starting an
  animation neither re-lays out the rows nor turns sticky rank cells into layers.
- Read layout in the next animation frame, never inside a React commit.
- Animate transform and opacity only.
- No motion on keyboard-summoned surfaces such as the Ctrl+K palette and the
  shortcut list.
- A closing popover fades with discrete `display` and `overlay` transitions and
  `pointer-events: none`. Give reduced motion the whole transition list: overriding
  only `transition-property` shifts `allow-discrete` onto the wrong properties.
- Fade `<details>` content by opacity; never transition its visibility.
- Reserve scrollbar gutters (`scrollbar-gutter: stable`) on scroll containers.
- Sort ranking rows with flex `order` in a `reading-flow: flex-visual` group. Moving
  their DOM nodes restyles and lays out every row (~15 ms), and rendering each place's
  row into it rewrites every row's contents (3 ms of script and 5 ms of layout for 50
  rows); `order` costs what measured offsets did (about 2.5 ms before paint) without
  measuring any row.
- Hide an offstage workspace with non-inherited properties. Toggling inherited
  `visibility` on Rankings restyled its ~1,500 rows' elements on every tab switch.
- Reveal workspaces in a deferred render (`useDeferredValue`), so a tab key press
  is not followed by an 11-13 ms task.
- Do not put `content-visibility: auto` on ranking rows or groups of them: rendering
  rows as they scroll in raised wheel-scroll p95 from 4.3 ms to 12.5-16.7 ms. WebView2
  renders `auto` content within about 1.5 viewports, which is 43 of 50 rows at the top
  of the board, so little is skipped; and its paint containment inside a composited
  ancestor (the rows group, or Rankings while its entrance holds) splits the rows into
  about 45 layers, which every row entering or leaving that margin re-layerizes (7-11 ms).
- Rest ranking rows well outside the board's view (`content-visibility: hidden` with a
  remembered `contain-intrinsic-height`) while the window is resized, while Rankings
  is hidden and as new results land, and wake them twelve per frame afterwards. A width
  step, a return to the tab and a landing then render about 15 rows instead of 50, and
  nothing on screen moves.
- Render new results in a deferred render (`useDeferredValue`), with everything the rows
  show beside them, so React splits the work instead of one 7-10 ms task.
- Keep width media queries in their own sheet (`breakpoints.css`, adopted after the
  others). Crossing one inside the main sheet restyled the whole page (5-6 ms traced).
- Open keyboard-summoned modal lists as popovers, not with `showModal()`: making the page
  inert restyles every element as the list opens and again as it closes. Keep the modal
  semantics by hand (focus trap, focus return, `aria-hidden` on the app shell once focus
  is inside; for `aria-modal` alone, WebView2 still exposes the page).
- No overflow clip on values that always fit: each clip is a paint property node, and the
  board's 500 token clips cost about 15% of every resize and repaint of it.
- Never run an animation inside an element that is itself animating or transitioning:
  Chromium then ticks the inner one on the main thread every vsync.
- No explicit `inherit` on the cells of rows that move: one inherited child makes every
  change to the row restyle all of its children.

Measure interactions with GPU compositing on. The packaged smoke harness sets
`TARNISHEDS_ARSENAL_SMOKE_DEBUG_PORT`, with which the app adds `--disable-gpu` and
`--no-first-run` to its WebView2 arguments. Instead, launch the release exe without that variable, with
`WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS` set to a remote-debugging port and
`WEBVIEW2_USER_DATA_FOLDER` set to a scratch folder.

The v0.18.0 records of [frame pacing](https://github.com/FueledByRedBull/tarnisheds-arsenal/blob/v0.18.0/docs/performance.md#frame-pacing-2026-10-17), the
[resize, shortcut list and Rankings return](https://github.com/FueledByRedBull/tarnisheds-arsenal/blob/v0.18.0/docs/performance.md#resize-shortcut-list-and-rankings-return-2026-10-17)
and the [visual refinement pass](https://github.com/FueledByRedBull/tarnisheds-arsenal/blob/v0.18.0/docs/performance.md#visual-refinement-pass-2026-10-18) keep their
scenarios, traces and per-run results; the rendering rules above are what still applies.

### Result landing (2026-10-21)

Scenario: Vanilla Samurai at level 192 (VIG60 MND20 END40 STR40 DEX40 INT9 FAI8 ARC54),
open weapon and Ash, all upgrades, 50 rows, 1650x950 window. Each landing changes DEX
between 40 and 41 through the palette, waits 1.2 s, presses Ctrl+Enter and records
`requestAnimationFrame` intervals from 50 ms before until 600 ms after the commit that
ends the search look. Release exes (`npm run tauri -- build --no-bundle`) of `bcb1574`
and of this pass were launched normally over CDP as above, untraced, alternating builds
per launch; the first landing of each launch, which mounts the rows, is reported apart.

Traced, a landing was two tasks: React's render and commit of the new rows, Build
Detail and the query strip (7-10 ms; 7.4 ms rendering and 4.2 ms committing in a sampled
profile of an unminified build, mostly reconciling and updating the 50 rows' elements),
then one frame of style, layout, pre-paint and paint for all 50 rows (13-16 ms, half of
it paint).

Frame intervals on a 240 Hz display (4.2 ms frames), 10 landings per launch after the
first; the Max AR rows pool three launches per build:

| Scenario | Landing worst frame, before | After | First landing, before | After |
| --- | --- | --- | --- | --- |
| Max AR (30 landings) | 12.4-16.8 ms | 8.2-8.5 ms | 37.5-41.7 ms | 12.5-16.7 ms |
| AoW First Hit | 8.2-12.6 ms | 4.3-8.4 ms | 33.4 ms | 16.7 ms |
| Max AR sorted by AR | 12.4-16.7 ms | 8.2-8.4 ms | 33.3 ms | 16.8 ms |
| Max AR, reduced motion | 8.2-12.6 ms | 4.3-8.4 ms | 41.6 ms | 16.6 ms |

Median frame intervals stayed at 4.2 ms in both builds. A landing now spans at most two
240 Hz frames, against three or four before.

What changed:

- Rankings renders new results through `useDeferredValue`, so React splits their render
  into short tasks; the board keeps its searching look, selection and movement baseline
  until the rows commit, and the commit then carries everything as before.
- In that commit, rows outside the view rest as they do during a resize: with the same
  row count, the rows that will be drawn where the board shows rows now stay awake
  (a sort can reorder them); otherwise as many rows as the measured view can hold. The
  others wake twelve per frame from the frame after the landing, or when a resize
  settles. A landing then lays out and paints about 15 rows.

Every board and window screenshot after a landing (Max AR, AoW First Hit, sorted by AR,
reduced motion) matched the before build pixel for pixel. Reduced motion keeps its
plain fade.

### Frame survey and Convergence revision 3 (2026-11-02)

Release exe launched normally over CDP at 1650x950 on a 240 Hz display, untraced:
`requestAnimationFrame` intervals across idle, 4-6 result landings per objective, wheel
scrolling, row selection, three cycles through the tabs, eight palette opens and profile
switches, in both profiles. Medians stayed at 4.2 ms, and p99 at 4.3 ms in every scenario.

| Scenario | v0.21.0 worst frame | After | Cause of the worst frame |
| --- | ---: | ---: | --- |
| Wheel scroll, row selection | 4.3-9.9 ms | 4.3-10.5 ms | Single isolated frames; no main-thread task |
| Result landings | 8.3-12.5 ms | 8.3-12.4 ms | Layout and paint of the rows (7-11 ms traced) |
| Tabs | 12.5-12.6 ms | 4.3-12.2 ms | First visit to a workspace lays it out (7 ms traced) |
| First palette open of a launch | 29.1 ms | 25.0 ms | Under 10 ms of it is main-thread work |

The palette now renders its list while hidden, which removes most of its script from the
first open. A landing can still miss one or two frames at 240 Hz, which is 120 fps at one
missed frame and 80 fps at two, for that frame only. These are single frames at discrete
events; continuous scrolling and animation held the display rate.

Search timings in release mode with default threads on 16 logical CPUs: one warmup and
three repeats on `convergence-3.0.3.0-r2`, one warmup and five on r3. Vanilla's unchanged
data and code moved within about 11% between these runs, so smaller differences are noise.
Open bleed's increase is larger than that, and its cause was not isolated:

| Convergence search, all threads | r2 | r3 |
| --- | ---: | ---: |
| Max AR, high level | 31 ms | 32 ms |
| All upgrades, high level | 50 ms | 51 ms |
| Open bleed, level 93 | 64 ms | 81 ms |
| AoW First Hit, high level | 178 ms | 179 ms |
| AoW Full Sequence, high level | 163 ms | 126 ms |

### Main-thread tasks (2026-11-04)

At 144 Hz a frame has 6.9 ms. The remaining long tasks came from the first use of each
font weight and size, Build Detail rendering every section on row selection, scroll
reveals measured on the main thread, and the forge flare repainting a gradient.

- Fonts used by the interface (weights 400-800 at the sizes the UI uses) are warmed in
  idle slices of at most 3 ms after startup.
- Build Detail renders its summary at once and its secondary sections in a deferred
  React pass (`useDeferredValue`). The saved-build panel takes the selected build as a prop, so it renders in that
  deferred pass instead of the urgent one.
- Landing reveals use an `IntersectionObserver`, and the forge flare animates the
  opacity of a pre-painted layer.

Production frontend build in headless Chromium with software raster, longest
main-thread task per interaction, median (worst) of repeated runs. Software raster
inflates paint compared with WebView2 on a GPU, so these numbers are relative and are
not frame times of the packaged app:

| Interaction | Before | After |
| --- | ---: | ---: |
| First Ctrl+K | 5.1 (6.5) ms | 3.5 (4.2) ms |
| First result landing | 16.2 (27.3) ms | 14.9 (18.2) ms |
| Second result landing | 8.2 ms | 7.3 ms |
| Row selection | 6.3 ms | 4.6 ms |
| First Compare visit | 9.8 ms | 7.4 ms |

Forge flare paint over 900 ms fell from 10.7 ms to 5.0 ms. The first result landing
still exceeds one 144 Hz frame in this environment; most of it is row layout and paint.

## Release compiler settings

Both Cargo packages set `lto = "thin"` and `codegen-units = 1` for release builds.
The desktop package needs its own settings because Cargo does not inherit a
dependency's build profile. Local development builds and the baseline CPU target
are unchanged. CI selects test-profile optimization level 1 for core tests through
workflow environment variables, retaining debug assertions and overflow checks.
Backend tests keep the default test profile. These settings do not alter the
shipping release profile.

CI job selection and test profiles are described in the
[release guide](releasing.md#package-and-signing-checks). Cargo timing reports are
retained as CI artifacts; compare compilation, execution, cache transfer and total
job time separately, on matching commits and runner images. A fresh cache and a
warm cache are distinct baselines.

The [compiler experiment record](https://github.com/FueledByRedBull/tarnisheds-arsenal/blob/f1cdefd913caad2ea960194129d44a7de85054bf/docs/performance.md#release-compiler-settings) preserves
the local test-profile, ThinLTO/codegen-unit and PGO comparisons, compiler/CPU
identity, full-result parity and limitations. PGO is not enabled for releases;
those single-machine measurements do not establish hosted-CI or whole-app gains.

See [Cargo profiles](https://doc.rust-lang.org/cargo/reference/profiles.html) and
the [Rust PGO workflow](https://doc.rust-lang.org/rustc/profile-guided-optimization.html).

## Exact scoring measurements

The [numerical contract and identity](model-reference.md#numerical-contract-and-identity)
defines the loaded data and ranking semantics. The bounded exact DP may skip
unreachable destinations and additions, but must retain sparse allowed choices,
unused budget, the full feasible stat-spend interval, and the complete tie order.

Recorded bounded-DP and range improvements, with their matching-contract limits,
are in the [v0.14.0 verification record](release-notes/v0.14.0.md#verification)
and the [original scoring measurements](https://github.com/FueledByRedBull/tarnisheds-arsenal/blob/f1cdefd913caad2ea960194129d44a7de85054bf/docs/performance.md#exact-scoring-measurements).

### Fixed-loadout reuse and frontier experiments

Current reuse eligibility and frontier construction are described in the
[optimizer overview](design/optimizer-overview.md#reuse-across-workspaces). The
[experiment record](https://github.com/FueledByRedBull/tarnisheds-arsenal/blob/f1cdefd913caad2ea960194129d44a7de85054bf/docs/performance.md#fixed-loadout-reuse-and-frontier-experiments) retains
all timing tables, parity checks, rejected alternatives, storage bounds and
local evidence paths; these are selected-workload results, not gameplay proof.

### Full-route coefficient aggregation

See the [current aggregation rules](design/optimizer-overview.md#exact-scoring)
and the [recorded formula/table comparison](https://github.com/FueledByRedBull/tarnisheds-arsenal/blob/f1cdefd913caad2ea960194129d44a7de85054bf/docs/performance.md#full-route-coefficient-aggregation),
which preserves exact-value parity, compilation cost and timing variability.

### Workloads

| Harness | Workload |
| --- | --- |
| `benchmark_optimizer_phases` | Twenty-six release-mode optimizer cases spanning Max AR, Max Physical AR, Bleed then AR, AoW first hit, and AoW full sequence, including weapon/loadout grouping at K=25 and K=500, locked-stat route cases, two-handing, levels 9 and 713, open-weapon skill objectives, the locked non-additive Lifesteal Fist solve, and Convergence's all-locked Custom stats ranking. It reports preparation, scoring, materialization, medians, samples, row counts, equivalent combinations, profile/model identity, and complete request/result fingerprints. |
| `benchmark_workflows` | Vanilla Paths in No-respec and Best per level (`optimum_envelope`) modes at 10, 50, and 200 levels with one and two distinct lanes; Affinity Watch at the same horizons; the standard 26-point upgrade series; and the catalog index build for both profiles. The Rust tests perform one warmup and retain best, median, worst, and every sample. |
| `benchmark_level_range` | The documented command measures Uchigatana at level 80 plus offsets 0, 10, 50, and 200 for Keen, Blood, and Occult. The CLI defaults to 10, 50, and 200. It compares independent per-level optimization with shared range evaluation and rejects any difference in complete ordered results. Use `--all-affinities` for every available Uchigatana affinity. |
| `native_command_benchmark` | Ignored release test in the desktop backend: Vanilla open searches (RL46 K=25 and loadout K=500, all upgrades RL93, bleed RL93, AoW full sequence RL150), Convergence Custom stats, two solves and an AR/bleed frontier, each through DTO normalization, the job worker and JSON encoding of the terminal status. Reports samples, payload bytes and the complete payload. Run `cargo test --release --locked --manifest-path apps/desktop/src-tauri/Cargo.toml native_command_benchmark -- --ignored --nocapture --test-threads=1` with `ER_BENCH_REPEATS` and optionally `ER_BENCH_CASE`; the `workflow_benchmark` runner does not select it. |
| `native-responsiveness.mjs` | Analysis suite: packaged solves, upgrade series, AR/bleed frontier and cancellation. Production suite: locks/non-additive routes, K=500, both Paths modes and cancellation. Both include a concurrent manifest probe and retain executable/manifest identity, requests, complete fingerprints, warmups, samples and timing ranges. |

Phase cases use profile rules for upgrade caps: Vanilla standard +25/Somber +10;
Convergence standard and Somber +15. Exact-upgrade and all-upgrades searches are
different workloads; `all-upgrades-max-ar-high-level` uses the broader level-93,
25-row case. Convergence damage-objective cases are skipped when the profile does
not declare AoW damage support and fail when selected explicitly. The other
Convergence cases run as Custom stats at the Vanilla case's level plus 79, without
extra locks, so they keep the Vanilla budget independent of the mod's classes.
`custom-stats-open-ranking-25` runs only on Convergence and locks every combat stat,
as the desktop does for Custom stats.

### Ordered result materialization

The [materialization design](design/optimizer-overview.md#ranking-and-materialization)
preserves rank order and cancellation. Its
[September 21 comparison](https://github.com/FueledByRedBull/tarnisheds-arsenal/blob/f1cdefd913caad2ea960194129d44a7de85054bf/docs/performance.md#ordered-result-materialization) retains
K/grouping-specific measurements and complete-output checks.

### Selected route details

The [selected-route contract](design/optimizer-overview.md#ranking-and-materialization)
preserves errors from unselected routes while limiting detailed output. The
[measurement record](https://github.com/FueledByRedBull/tarnisheds-arsenal/blob/f1cdefd913caad2ea960194129d44a7de85054bf/docs/performance.md#selected-route-details) retains both the
inconclusive initial samples and the larger confirmation, with full-output
parity and whole-search limits.

### Comparable inputs and result checks

Record the release/debug profile, source revision and dirty state, executable hash
when available, snapshot manifest schema/dataset/model identity, profile, Rust and
runner versions, host/CPU, Rayon thread count, normalized requests, and upgrade
policy. When comparing locally built binaries, use separate `CARGO_TARGET_DIR`
values so one build cannot overwrite the other. Keep warmups and repeated samples
consistent, reverse build order, and do not run builds or tests during timed samples.

The phase and workflow reports retain build provenance under `metadata.build`.
`source.fingerprint` identifies the commit and scoped working-tree file bytes,
including relevant untracked inputs and deleted tracked files. `source.dirty`
describes that scope; untracked files outside the source locations, generated
output and secret-like paths are excluded.
`compiler_variant_fingerprint` separately identifies the compiler inputs: `cargo -vV`
and `rustc -vV` output, the manifest's `[profile]` tables, the bytes of every Cargo
configuration file Cargo would read (`config` or `config.toml` in Cargo home and in
the working directory and its ancestors), compiler-affecting `CARGO_PROFILE_*`,
`CARGO_BUILD_*`, `CARGO_TARGET_*`, `CARGO_ENCODED_*` and `CARGO_INCREMENTAL`
variables, `RUSTFLAGS`-style and native compiler variables, and the Cargo arguments.
Changing LTO, codegen units or Rust flags at the same commit therefore produces a
different compiler identity. The collector hashes these inputs and leaves profile
resolution and precedence to Cargo, so it does not report an effective profile.
Configuration files are hashed, never copied, and other environment variables
(including registry tokens and proxies) are never recorded.
The invocation retains the command and the output-location variables
(`CARGO_TARGET_DIR`, `CARGO_BUILD_TARGET_DIR`, `CARGO_BUILD_BUILD_DIR`,
`CARGO_BUILD_JOBS`); changing the repeat count or target directory alone does not
define a new compiler variant. Raw samples and complete result fingerprints remain
in their existing case records.
Both drivers recheck source and compiler fingerprints after execution and discard
measurements if those inputs changed during the run.

Compare medians only after checking the full ordered result fingerprint. Include
secondary metrics, stat allocations, and extra rows; a changed winner or fingerprint
requires a correctness review before accepting a faster timing. Range comparisons
must check independent and shared results for every sample. Historical f32 results
are context only because exact-v1 and earlier floating-point builds do not share a
gameplay and ranking contract. Paths reports retain the complete ordered path DTOs,
including solved-build routes and every step's level, stats, metric and requirement
gap. Every warmup and measured repeat must match. Baseline comparisons require
matching requests and complete results; older Paths reports without these fields
cannot establish parity. Affinity Watch reports retain the complete payload;
upgrade-series timings still need their separate equivalence and smoke checks.

The Paths timer accepts already-solved requests. Fixture searches, request cloning,
serialization and repeat comparisons are outside the measured interval. The
level-80 Samurai fixtures use exact upgrades: Keen Uchigatana/Unsheathe at +25,
and Standard Bloodhound's Fang/Bloodhound's Finesse at +10. One lane uses Uchigatana;
two lanes calculate these different loadouts sequentially. Reports retain the full
input requests and original sample order. This measures native path calculation,
not job scheduling, IPC, rendering or cancellation responsiveness; use the separate
native probe for those observations.

The v0.18.0 [search pruning pass](https://github.com/FueledByRedBull/tarnisheds-arsenal/blob/v0.18.0/docs/performance.md#search-pruning-pass-2026-10-17) and
[coupled routes and upgrade dominance](https://github.com/FueledByRedBull/tarnisheds-arsenal/blob/v0.18.0/docs/performance.md#coupled-routes-and-upgrade-dominance-2026-10-17)
records keep their workloads, sweeps and parity runs.

### Shared level ranges (2026-10-21)

Workload: the 51-level range from the v0.18.0 records (Samurai, levels 80 to 130, VIG40 MND11 END20 STR12
DEX15 INT9 FAI8 ARC20, open weapon and Ash, AoW first hit, all upgrades to +25 and
Somber +10, K=25) through `optimize_level_range_with_progress`. Timer probes around the
phases of one-thread runs located the cost: each level rebuilt its plan (about 110 ms of
Ash grouping), evaluated about 68,000 exact route bounds (3.5 million for the range,
12.6 s of 21.4 s) to prune 99% of routes, and repeated the upgrade-dominance test in
every work unit (about 270,000 calls a level with one thread, 1.5 million with the
pool's per-Ash units). Only about 470 routes a level reached the exact DP.

What changed ([level ranges](design/optimizer-math.md#level-ranges)):

- The highest level runs first and records its route bounds, and for skill objectives
  each Ash's largest bound. Lower levels prune with them before computing their own, and
  skip a work unit whose Ashes all bound below its cutoff.
- Lower levels reuse the highest level's Ash groups with their own budget.
- Without the fixed-loadout DP cache, lower levels run in parallel batches of the pool's
  width; results and progress keep level order. Since 2026-11-04 they also do so with
  the cache, which is now shared ([below](#search-and-startup-speedups-2026-11-04)).
- The upgrade-dependent half of the dominance test runs once per prepared weapon, and
  its ARC half once per work unit, in every search.

Release builds of `bbf225b` and of this pass, 16 threads alternating builds (6 runs
each) and one thread (2 runs each):

| Threads | Before (median) | After (median) |
| --- | --- | --- |
| 16 | 3,370 ms (3,261-3,457) | 283 ms (271-323) |
| 1 | 20,597 ms (20,374-20,820) | 1,308 ms (1,296-1,320) |

The complete ranked rows of the range are identical at both thread counts and in both
builds (SHA-256 of their Debug output `0b7a8bab…7226`).

Parity: 1,400 seeded random requests (982 Vanilla, 418 Convergence; every objective,
classes, levels, locks, floors, two-handing, Scadutree blessing, weapon, affinity and Ash
pins, grouping and K, with 643 level ranges of 1 to 51 levels in steps of up to 4)
returned the same complete results as `bbf225b` at the default thread count, the 165
refused requests included. Run one build at a time, the sweep's single searches took
11.5 s in both builds and its level ranges 120.4 s before and 44.1 s after. The core tests compare derived plans with plans built for
each level, and skill-objective ranges with independent searches at one thread and at
the pool's width.

### Search and startup speedups (2026-11-04)

Baseline `d26df91`; model and datasets unchanged. What changed:

- A fixed-loadout level range checks the DP cache before it builds a stat's delta
  tables, so a hit skips both. The cache is shared and locked, so lower levels and their
  workers run in parallel against it, and it now also serves AoW first hit and full
  sequence, with each skill route's first-stage table cached by route.
- Each Ash converts its flat attack-power buff to an exact rational once.
- Skill terms that depend only on the weapon, upgrade and damage type are computed once
  per upgrade; route bounds reuse them.
- `normalize_small` polls for cancellation every 64 entries instead of every entry, and
  its gcd and division skip the full algorithm once the divisor is settled or a power of
  two.
- A native skill's rows are selected once per skill and weapon type for weapons with no
  rows of their own.
- Both embedded profiles load on two threads, and each profile parses its tables in
  parallel. Errors are read in table order, so a bad snapshot reports the same first
  error as before.

Results are unchanged. The phase harness compared ranked rows and combination counts in
every case, in both profiles at 1 and 16 threads. Range fingerprints (Uchigatana, 50
levels, all affinities, four objectives, both profiles, 1 and 16 threads) matched the
baseline, as did 320 random-weapon cases per thread count at 1, 4 and 16 threads. Other
work was running on the machine during these runs, so the tables report the best of
several runs; interleaved A/B runs reproduced within about 2-3%.

Phase bench, total including preparation (best of 3 rounds of 5 repeats at 1 thread,
7 at 16):

| Case | Threads | Convergence before / after | Vanilla before / after |
| --- | ---: | ---: | ---: |
| open-ranking-max-ar | 1 | 166.4 / 87.9 ms | 116.1 / 64.3 ms |
| open-ranking-max-ar | 16 | 26.2 / 16.6 ms | 18.8 / 12.6 ms |
| open-ranking-max-ar-export-500 | 1 | 399.0 / 257.3 ms | 183.2 / 122.1 ms |
| open-ranking-max-ar-export-500 | 16 | 70.7 / 53.8 ms | 39.0 / 33.8 ms |
| open-aow-first-hit-high-level | 1 | 1,725 / 995 ms | 310 / 183 ms |
| open-aow-first-hit-high-level | 16 | 162 / 113 ms | 39.4 / 30.9 ms |
| open-aow-full-sequence-high-level | 1 | 1,171 / 660 ms | 348 / 220 ms |
| open-aow-full-sequence-high-level | 16 | 116 / 80 ms | 41.7 / 33.9 ms |

Level range (`benchmark_range_fingerprint`, Uchigatana, open Ash, all affinities,
50 levels, median of 5):

| Objective | Profile | 1 thread before / after | 16 threads before / after |
| --- | --- | ---: | ---: |
| Max AR | Convergence | 1,251 / 567 ms | 154 / 69 ms |
| Max AR | Vanilla | 108 / 89 ms | 23.1 / 11.2 ms |
| Bleed | Convergence | 1,207 / 480 ms | 144 / 60 ms |
| Bleed | Vanilla | 98 / 86 ms | 18.2 / 11.4 ms |
| AoW first hit | Convergence | 3,152 / 431 ms | 352 / 78 ms |
| AoW first hit | Vanilla | 158 / 58 ms | 21.7 / 10.6 ms |
| AoW full sequence | Convergence | 3,417 / 584 ms | 343 / 82 ms |
| AoW full sequence | Vanilla | 398 / 158 ms | 48.5 / 23.3 ms |

Startup (`benchmark_profile_load`, 15 repeats): both embedded profiles one after the
other took 98.5 ms before and 59.3 ms after, and side by side 57 ms before and 33 ms
after.

Two cases got slower: `locked-wild-strikes-export-500` and `locked-war-cry-export-500`,
by 3-5% (0.1-0.7 ms). A locked weapon with 26 upgrades gets little reuse from the new
per-upgrade caches.

Sharing the cache is what made skill ranges faster. Reusing it serially, as the AR
objectives did before, made Vanilla Caestus first hit at 16 threads slower (79 ms to
125-163 ms), because the serial path gave up the pool and coupled routes got no hits.
Measure cache changes at 16 threads as well as at 1. An early per-unit allocation of
about 58 KB looked free at 1 thread and cost 1.3-1.9x at 16.

### Integer UCH bounds and compact DP (v0.26.0 to v0.27.0, 2026-12-29)

Compared clean release builds of `v0.26.0` (`24025fa`) and `v0.27.0` (`34d728d`)
using pre-built binaries in separate `CARGO_TARGET_DIR` folders, run sequentially
(`v0.26.0` before `v0.27.0`, not interleaved) without competing builds or tests.
Host: AMD Ryzen 7 7800X3D (8 cores, 16 logical CPUs), 30.9 GiB RAM, Windows
(`Windows-11-10.0.26300-SP0`), `rustc 1.97.0 (2d8144b78 2026-07-07)`,
`--release --locked` (`lto = "thin"`, `codegen-units = 1`, matching compiler variant
fingerprint `e4d7b7c9157c...`).

Vanilla kept its 12 prior runtime CSVs byte-identical (schema 7 added an empty
header-only `aow_weapon_overrides.csv`) and kept the `vanilla-1.17.2-r2` /
`aow-routes-effects-v9/exact-v3` contract across both tags. Convergence moved from
`r4` to `convergence-3.0.3.0-r5`, changing modeled skills and effects, so
Convergence is recorded below as a fresh `v0.27.0` baseline only.

Parity checks passed on every compared Vanilla workload:

- `benchmark_optimizer_phases`: 25/25 cases matched complete ordered result
  fingerprints at 1, 2, and 16 threads (2 warmups, 7 repeats).
- `benchmark_range_fingerprint` (Uchigatana, open Ash, 13 affinities, 50 levels):
  8/8 SHA-256 fingerprints matched (4 objectives at 1 and 16 threads; 1 warmup, 5 repeats).
- `benchmark_level_range` (`h=10, 50, 200`): 6/6 horizon and thread combinations
  matched result fingerprints across both builds (1 warmup, 5 repeats).

Vanilla phase benchmark, total median with sample min-max, speedup, and
preparation/scoring medians (2 warmups, 7 repeats):

#### 1 thread

| Case | Total before / after (ms) | Before / after range (ms) | Speedup | Prep before / after (share after) | Scoring before / after (speedup) |
| --- | ---: | ---: | ---: | ---: | ---: |
| open-ranking-max-ar | 51.08 / 39.85 | 49.65-58.71 / 38.86-42.57 | 1.28x | 37.44 / 34.64 (86.9%) | 14.32 / 5.27 (2.72x) |
| open-ranking-max-ar-high-level | 51.97 / 39.69 | 49.76-53.91 / 38.65-52.49 | 1.31x | 36.58 / 33.90 (85.4%) | 15.32 / 5.74 (2.67x) |
| all-upgrades-max-ar-high-level | 73.46 / 52.25 | 71.24-77.80 / 49.50-58.07 | 1.41x | 43.01 / 41.44 (79.3%) | 30.14 / 10.34 (2.91x) |
| open-ranking-max-ar-export-500 | 100.31 / 80.40 | 99.14-118.97 / 78.06-84.80 | 1.25x | 36.28 / 35.69 (44.4%) | 60.47 / 40.40 (1.50x) |
| open-bleed-level-93-25 | 52.65 / 54.50 | 52.03-55.08 / 51.86-55.74 | 0.97x | 36.59 / 36.86 (67.6%) | 15.97 / 17.32 (0.92x) |
| all-upgrades-bleed-level-93-25 | 60.60 / 62.77 | 59.10-61.63 / 59.32-64.17 | 0.97x | 41.60 / 43.58 (69.4%) | 18.86 / 19.83 (0.95x) |
| open-aow-first-hit-high-level | 165.69 / 77.59 | 162.87-183.58 / 75.95-78.32 | 2.14x | 43.85 / 42.01 (54.1%) | 122.94 / 35.46 (3.47x) |
| open-aow-full-sequence-high-level | 179.55 / 84.52 | 176.73-205.97 / 82.88-87.79 | 2.12x | 42.65 / 41.79 (49.4%) | 136.57 / 42.86 (3.19x) |
| weapon-open-aow-full-sequence | 4.71 / 3.57 | 4.54-5.07 / 3.41-3.79 | 1.32x | 0.91 / 0.75 (21.0%) | 3.65 / 2.50 (1.46x) |
| locked-lifesteal-fist-solve | 1.42 / 0.74 | 1.37-1.60 / 0.62-0.97 | 1.92x | 0.26 / 0.28 (37.7%) | 1.11 / 0.41 (2.71x) |

#### 2 threads

| Case | Total before / after (ms) | Before / after range (ms) | Speedup | Prep before / after (share after) | Scoring before / after (speedup) |
| --- | ---: | ---: | ---: | ---: | ---: |
| open-ranking-max-ar | 37.74 / 31.82 | 36.73-41.01 / 30.40-33.48 | 1.19x | 27.95 / 26.50 (83.3%) | 11.82 / 4.78 (2.47x) |
| open-ranking-max-ar-high-level | 38.55 / 31.46 | 36.97-40.01 / 29.93-34.58 | 1.23x | 25.54 / 26.15 (83.1%) | 12.61 / 5.38 (2.34x) |
| all-upgrades-max-ar-high-level | 55.54 / 39.63 | 52.34-58.04 / 36.40-43.04 | 1.40x | 28.46 / 29.90 (75.4%) | 26.33 / 9.15 (2.88x) |
| open-ranking-max-ar-export-500 | 90.09 / 73.07 | 83.76-94.49 / 70.88-77.93 | 1.23x | 28.38 / 26.48 (36.2%) | 59.05 / 43.75 (1.35x) |
| open-bleed-level-93-25 | 44.73 / 46.20 | 43.44-48.05 / 42.49-48.84 | 0.97x | 28.56 / 27.95 (60.5%) | 16.24 / 18.28 (0.89x) |
| all-upgrades-bleed-level-93-25 | 51.09 / 50.94 | 45.71-51.92 / 50.14-52.99 | 1.00x | 31.49 / 30.94 (60.7%) | 19.06 / 20.81 (0.92x) |
| open-aow-first-hit-high-level | 130.88 / 74.45 | 126.05-134.41 / 71.02-77.71 | 1.76x | 31.72 / 31.22 (41.9%) | 100.25 / 42.62 (2.35x) |
| open-aow-full-sequence-high-level | 143.01 / 78.33 | 126.84-146.37 / 73.99-85.60 | 1.83x | 33.48 / 31.53 (40.3%) | 110.87 / 47.22 (2.35x) |
| weapon-open-aow-full-sequence | 4.51 / 4.29 | 4.41-4.76 / 3.23-4.59 | 1.05x | 0.79 / 0.91 (21.3%) | 3.45 / 3.14 (1.10x) |
| locked-lifesteal-fist-solve | 1.47 / 0.75 | 1.39-2.13 / 0.66-0.87 | 1.97x | 0.31 / 0.32 (43.0%) | 1.14 / 0.40 (2.86x) |

#### 16 threads

| Case | Total before / after (ms) | Before / after range (ms) | Speedup | Prep before / after (share after) | Scoring before / after (speedup) |
| --- | ---: | ---: | ---: | ---: | ---: |
| open-ranking-max-ar | 11.45 / 9.90 | 10.75-12.54 / 9.54-10.86 | 1.16x | 9.31 / 8.60 (86.9%) | 2.17 / 1.26 (1.72x) |
| open-ranking-max-ar-high-level | 11.16 / 10.07 | 10.54-13.40 / 9.24-10.92 | 1.11x | 8.43 / 8.63 (85.8%) | 2.58 / 1.39 (1.86x) |
| all-upgrades-max-ar-high-level | 22.97 / 12.64 | 17.84-32.58 / 11.65-15.11 | 1.82x | 14.08 / 8.90 (70.4%) | 8.46 / 3.37 (2.51x) |
| open-ranking-max-ar-export-500 | 27.20 / 27.32 | 26.41-28.00 / 26.02-31.16 | 1.00x | 7.77 / 7.89 (28.9%) | 18.51 / 18.84 (0.98x) |
| open-bleed-level-93-25 | 16.36 / 14.50 | 15.95-18.27 / 13.46-15.04 | 1.13x | 9.17 / 7.60 (52.4%) | 6.99 / 6.85 (1.02x) |
| all-upgrades-bleed-level-93-25 | 18.97 / 16.35 | 17.83-21.04 / 15.26-16.64 | 1.16x | 10.03 / 8.00 (49.0%) | 8.72 / 7.90 (1.10x) |
| open-aow-first-hit-high-level | 29.17 / 16.31 | 27.20-34.96 / 15.93-17.08 | 1.79x | 12.55 / 9.29 (57.0%) | 15.08 / 6.95 (2.17x) |
| open-aow-full-sequence-high-level | 29.65 / 16.70 | 28.99-30.88 / 16.30-17.80 | 1.78x | 12.37 / 8.89 (53.2%) | 17.08 / 7.66 (2.23x) |
| weapon-open-aow-full-sequence | 2.00 / 1.70 | 1.60-2.23 / 1.59-1.86 | 1.18x | 0.70 / 0.64 (37.8%) | 1.08 / 0.80 (1.34x) |
| locked-lifesteal-fist-solve | 1.59 / 0.75 | 1.42-1.72 / 0.73-1.11 | 2.12x | 0.33 / 0.32 (42.5%) | 1.12 / 0.42 (2.66x) |

Open AoW scoring sped up 3.19x-3.47x at 1 thread, cutting total search time by
~53% at 1 thread and ~44% at 16 threads. Open Max AR scoring sped up 2.67x-2.91x
at 1 thread, but preparation stayed near 79.3-86.9% of total time at 1 thread
(83.6-93.1% in Convergence at 1 thread for the same three cases), which limits
end-to-end gains.
`all-upgrades-max-ar-high-level` at 16 threads also had wide baseline spread
(17.84-32.58 ms before vs 11.65-15.11 ms after).

Of the remaining 15 Vanilla cases, the other open Max AR searches (`open-ranking-max-ar-25`,
`open-ranking-physical`, `open-loadouts-max-ar-25`, `open-loadouts-max-ar-export-500`,
`open-ranking-max-ar-two-handed`, `open-ranking-max-ar-level-9`, and
`open-ranking-max-ar-level-713`) improved 1.13x-1.28x at 1 thread, 1.09x-1.37x at 2
threads, and stayed between 0.96x and 1.19x at 16 threads. Small locked and katana
cases (`katana-bleed*`, `locked-wild-strikes-*`, `locked-war-cry-export-500`,
`locked-flame-skewer-control`, and `fixed-aow-*`) stayed within 0.36 ms
across thread counts; `fixed-aow-first-hit` at 16 threads moved from 0.24 ms
(0.20-0.35) to 0.36 ms (0.21-0.50), inside sub-millisecond jitter.

#### Vanilla 50-level range fingerprints

`benchmark_range_fingerprint`, Uchigatana, open Ash, all 13 affinities, 50 levels
(1 warmup, 5 repeats). All 8/8 SHA-256 digests matched across `v0.26.0` and `v0.27.0`:

| Objective | Threads | Before / after (ms) | Before / after range (ms) | Speedup (change) | SHA-256 prefix |
| --- | ---: | ---: | ---: | ---: | --- |
| Max AR | 1 | 70.0 / 82.3 | 68.3-71.9 / 81.9-87.3 | 0.85x (+17.6%) | `154cc9e3f7fd` |
| Bleed | 1 | 64.6 / 80.2 | 63.2-64.8 / 79.3-81.5 | 0.81x (+24.1%) | `3921481f8543` |
| AoW first hit | 1 | 50.8 / 34.5 | 49.4-53.1 / 34.2-34.6 | 1.47x (-32.1%) | `b51cd84eb440` |
| AoW full sequence | 1 | 129.6 / 134.6 | 129.1-131.9 / 134.1-135.6 | 0.96x (+3.9%) | `dba8bcd12ef5` |
| Max AR | 16 | 10.5 / 13.0 | 10.2-11.1 / 11.9-13.3 | 0.81x (+23.8%) | `154cc9e3f7fd` |
| Bleed | 16 | 10.9 / 13.9 | 10.6-11.7 / 12.7-14.6 | 0.78x (+27.5%) | `3921481f8543` |
| AoW first hit | 16 | 10.6 / 7.4 | 10.3-11.2 / 6.2-7.7 | 1.43x (-30.2%) | `b51cd84eb440` |
| AoW full sequence | 16 | 18.2 / 19.3 | 17.6-19.8 / 18.2-20.1 | 0.94x (+6.0%) | `dba8bcd12ef5` |

Single-weapon 50-level `Max AR` regressed by 17.6% at 1 thread and 23.8% at 16
threads, and `Bleed` regressed by 24.1% at 1 thread and 27.5% at 16 threads. Both
exceed the 20% review threshold at 16 threads (and `Bleed` does at 1 thread).
`AoW first hit` improved 1.47x at 1 thread and 1.43x at 16 threads, while
`AoW full sequence` slowed slightly by 3.9% at 1 thread and 6.0% at 16 threads.

#### Shared level range, startup, and peak memory

`benchmark_level_range` (`--repeats=5 --horizons=10,50,200`, 3 Uchigatana affinities,
1 warmup, 5 repeats; identical result fingerprints across builds):

| Threads | Horizon | Independent v0.26 / v0.27 (ms) | Shared v0.26 / v0.27 (ms) | Shared-vs-indep v0.26 / v0.27 |
| --- | ---: | ---: | ---: | ---: |
| 1 | 10 | 11.90 / 11.62 | 1.15 / 1.09 | 10.33x / 10.66x |
| 1 | 50 | 60.27 / 55.67 | 2.27 / 1.73 | 26.51x / 32.16x |
| 1 | 200 | 291.38 / 252.67 | 5.17 / 4.79 | 56.31x / 52.80x |
| 16 | 10 | 13.89 / 12.92 | 1.54 / 1.46 | 9.02x / 8.85x |
| 16 | 50 | 64.84 / 64.64 | 2.03 / 2.08 | 31.99x / 31.15x |
| 16 | 200 | 313.78 / 281.38 | 3.19 / 2.95 | 98.31x / 95.52x |

Startup (`benchmark_profile_load 15`) stayed unchanged within noise:

- 1 thread: sequential 78.5 ms (min 70.9) vs 77.4 ms (min 67.5); side by side
  70.1 ms (min 60.7) vs 69.9 ms (min 62.7).
- 16 threads: sequential 56.5 ms (min 51.9) vs 57.6 ms (min 50.3); side by side
  34.5 ms (min 30.2) vs 34.0 ms (min 28.8).

OS peak memory for six heavy Vanilla phase cases (`--warmups=0 --repeats=1`,
Windows `GetProcessMemoryInfo`):

| Case | 1T working set before / after (MiB) | Delta | 16T working set before / after (MiB) | Delta |
| --- | ---: | ---: | ---: | ---: |
| open-ranking-max-ar-high-level | 27.02 / 26.51 | -0.51 | 33.21 / 31.48 | -1.73 |
| all-upgrades-max-ar-high-level | 27.43 / 26.70 | -0.73 | 34.82 / 33.54 | -1.28 |
| open-ranking-max-ar-export-500 | 28.80 / 29.04 | +0.24 | 37.38 / 35.82 | -1.56 |
| open-aow-first-hit-high-level | 28.12 / 27.19 | -0.93 | 31.96 / 30.50 | -1.46 |
| open-aow-full-sequence-high-level | 27.94 / 27.66 | -0.28 | 31.38 / 31.79 | +0.41 |
| all-upgrades-bleed-level-93-25 | 27.04 / 26.72 | -0.32 | 34.36 / 34.84 | +0.48 |

Peak working set stayed within -1.73 MiB to +0.48 MiB (peak pagefile usage
-2.27 MiB to +0.40 MiB) across these six single-sample core runs.

#### Convergence v0.27.0 baseline (r5)

Fresh baseline for `convergence-3.0.3.0-r5` (`aow-routes-effects-v9/exact-v3`,
22 cases, 2 warmups, 7 repeats). Do not compare these figures directly against
`v0.26.0` (`r4`), because modeled skills and effects changed.

| Case | 1T median ms (range; prep share) | 2T median ms (range; prep share) | 16T median ms (range; prep share) | 1T prep / scoring (ms) |
| --- | ---: | ---: | ---: | ---: |
| open-ranking-max-ar | 75.97 (73.31-81.85; 93.1%) | 58.55 (55.24-63.77; 92.2%) | 17.70 (16.34-18.23; 93.4%) | 70.74 / 5.03 |
| open-ranking-max-ar-high-level | 71.35 (68.66-74.11; 90.9%) | 59.29 (55.92-61.02; 89.3%) | 16.46 (16.20-16.85; 87.2%) | 64.88 / 6.61 |
| all-upgrades-max-ar-high-level | 80.17 (79.25-83.59; 83.6%) | 63.80 (61.03-67.89; 79.9%) | 18.51 (17.79-20.19; 80.0%) | 67.00 / 12.96 |
| open-ranking-max-ar-export-500 | 125.60 (110.06-165.67; 56.3%) | 95.95 (93.64-100.35; 54.2%) | 28.59 (27.85-29.61; 53.2%) | 70.72 / 46.85 |
| open-bleed-level-93-25 | 84.22 (82.12-97.58; 79.7%) | 69.66 (64.30-71.75; 72.5%) | 18.72 (18.01-22.45; 78.8%) | 67.15 / 17.20 |
| all-upgrades-bleed-level-93-25 | 90.36 (82.72-98.11; 76.5%) | 74.26 (68.95-76.80; 73.8%) | 20.10 (18.67-22.65; 73.3%) | 69.09 / 20.67 |
| open-aow-first-hit-high-level | 190.53 (181.11-212.90; 41.9%) | 198.10 (162.82-214.47; 31.3%) | 36.94 (36.02-40.55; 48.1%) | 79.84 / 111.10 |
| open-aow-full-sequence-high-level | 205.72 (202.84-237.43; 40.5%) | 193.65 (170.40-222.75; 32.7%) | 38.44 (36.83-53.29; 46.7%) | 83.23 / 122.32 |
| weapon-open-aow-full-sequence | 8.30 (8.13-8.76; 21.8%) | 4.44 (4.22-4.56; 24.7%) | 2.91 (2.66-3.12; 30.9%) | 1.81 / 6.47 |
| custom-stats-open-ranking-25 | 67.10 (65.61-71.22; 92.4%) | 37.74 (36.13-39.79; 91.2%) | 15.40 (14.86-15.87; 92.0%) | 61.97 / 5.09 |

Convergence 50-level range baseline (`benchmark_range_fingerprint`, Uchigatana,
open Ash, all 22 affinities, 1 warmup, 5 repeats):

| Objective | 1T median (range) | 16T median (range) | SHA-256 prefix |
| --- | ---: | ---: | --- |
| Max AR | 294.4 ms (289.2-309.7) | 46.8 ms (42.7-58.3) | `2d07720ec115` |
| Bleed | 253.6 ms (241.4-261.6) | 43.7 ms (41.5-45.8) | `adcb14d9326f` |
| AoW first hit | 132.6 ms (128.1-135.1) | 30.2 ms (28.4-33.7) | `3e0eda996264` |
| AoW full sequence | 388.4 ms (367.5-415.6) | 57.9 ms (55.3-63.0) | `5e3107bdf3d8` |

### Search index, presorted UCH hulls, and exact preparation (v0.27.0 to f6308c1, 2026-12-29)

Compared clean release builds of `v0.27.0` (`34d728d`) and `main` (`f6308c1`,
combining PRs #151, #152, and #153) using pre-built binaries in separate
`CARGO_TARGET_DIR` folders, run sequentially (`v0.27.0` before `f6308c1`, plus a
reversed-order Vanilla 1-thread check) without competing builds or tests.
Host: AMD Ryzen 7 7800X3D (8 cores, 16 logical CPUs), 30.9 GiB RAM, Windows
(`Windows-11-10.0.26300-SP0`), `rustc 1.97.0 (2d8144b78 2026-07-07)`,
`--release --locked` (`lto = "thin"`, `codegen-units = 1`, matching compiler variant
fingerprint `e4d7b7c9157c...`).

Both profiles kept identical runtime CSVs and scoring contracts across builds:
Vanilla `vanilla-1.17.2-r2` and Convergence `convergence-3.0.3.0-r5`, both under
`aow-routes-effects-v9/exact-v3`. These optimization PRs kept
`er_optimizer_core` free of `unsafe` (`unsafe_code = "forbid"`); the desktop
crate's only `unsafe` code remains its pre-existing Windows `MessageBoxW` FFI
call for startup error dialogs in `apps/desktop/src-tauri/src/lib.rs`.

Parity checks passed on every compared workload:

- `benchmark_optimizer_phases`: 25/25 Vanilla cases and 22/22 Convergence cases
  matched complete ordered result fingerprints at 1, 2, and 16 threads (2 warmups,
  7 repeats), plus 25/25 on the reversed-order Vanilla 1-thread check.
- `benchmark_range_fingerprint` (Uchigatana, open Ash, 50 levels): 24/24 SHA-256
  fingerprints matched across both profiles, all 4 objectives, and 1, 2, and 16
  threads (1 warmup, 5 repeats).
- `benchmark_level_range` (`h=10, 50, 200`): 9/9 horizon and thread combinations
  matched result fingerprints across both builds (1 warmup, 5 repeats).
- Chromium WASM worker A/B check: 12/12 search cases (8 Vanilla + 1 Convergence
  matched against native Rust, plus 3 Convergence custom-stat cases matched across
  both WASM builds) matched exact rows, and 4/4 Vanilla 50-level Affinity Watch
  workloads matched complete `lines` payload SHA-256 digests and metric summaries
  (`3776d7dcccba`, `15780a00d703`, `2104a4ebc509`, `3595c4d63813`).

#### Vanilla phase benchmark (1, 2, and 16 threads)

2 warmups, 7 repeats (`vanilla-1.17.2-r2`, `aow-routes-effects-v9/exact-v3`).

##### 1 thread

| Case | Total before / after (ms) | Before / after range (ms) | Speedup | Prep before / after (share after) | Scoring before / after (speedup) | Mat before / after (ms) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| open-ranking-max-ar | 40.41 / 11.58 | 39.88-47.43 / 10.87-13.28 | 3.49x | 35.13 / 6.36 (54.9%) | 5.27 / 5.19 (1.02x) | 0.04 / 0.04 |
| open-ranking-max-ar-high-level | 37.98 / 10.92 | 36.44-41.19 / 9.80-11.64 | 3.48x | 32.14 / 5.55 (50.8%) | 5.80 / 5.25 (1.11x) | 0.04 / 0.04 |
| all-upgrades-max-ar-high-level | 49.25 / 16.73 | 46.05-60.82 / 14.38-22.29 | 2.94x | 39.09 / 7.17 (42.9%) | 9.88 / 9.43 (1.05x) | 0.14 / 0.16 |
| open-ranking-max-ar-export-500 | 78.26 / 51.92 | 77.20-86.20 / 47.87-54.42 | 1.51x | 34.58 / 6.47 (12.5%) | 40.26 / 41.37 (0.97x) | 3.79 / 4.10 |
| open-bleed-level-93-25 | 54.67 / 19.89 | 52.95-57.67 / 19.19-24.54 | 2.75x | 37.06 / 7.61 (38.2%) | 18.11 / 12.09 (1.50x) | 0.03 / 0.03 |
| all-upgrades-bleed-level-93-25 | 62.17 / 24.96 | 57.01-67.95 / 22.92-27.37 | 2.49x | 42.40 / 8.12 (32.6%) | 19.30 / 16.56 (1.17x) | 0.03 / 0.03 |
| open-aow-first-hit-high-level | 78.05 / 39.03 | 75.16-81.85 / 37.60-42.02 | 2.00x | 40.12 / 5.16 (13.2%) | 36.48 / 33.56 (1.09x) | 0.03 / 0.03 |
| open-aow-full-sequence-high-level | 82.61 / 43.68 | 81.30-86.46 / 41.47-46.51 | 1.89x | 41.10 / 5.44 (12.4%) | 41.00 / 37.92 (1.08x) | 0.14 / 0.14 |
| weapon-open-aow-full-sequence | 3.31 / 2.10 | 3.26-3.74 / 2.06-2.16 | 1.58x | 0.74 / 0.06 (3.0%) | 2.42 / 1.86 (1.30x) | 0.17 / 0.17 |
| locked-lifesteal-fist-solve | 0.69 / 0.37 | 0.62-0.87 / 0.37-0.40 | 1.86x | 0.27 / 0.00 (1.3%) | 0.39 / 0.35 (1.12x) | 0.02 / 0.01 |

##### 2 threads

| Case | Total before / after (ms) | Before / after range (ms) | Speedup | Prep before / after (share after) | Scoring before / after (speedup) | Mat before / after (ms) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| open-ranking-max-ar | 33.97 / 10.80 | 31.48-36.19 / 9.41-11.51 | 3.14x | 29.41 / 5.58 (51.7%) | 5.23 / 4.93 (1.06x) | 0.05 / 0.04 |
| open-ranking-max-ar-high-level | 33.90 / 10.75 | 31.61-35.13 / 9.92-11.40 | 3.15x | 28.25 / 5.48 (51.0%) | 5.59 / 5.19 (1.08x) | 0.05 / 0.04 |
| all-upgrades-max-ar-high-level | 42.29 / 14.84 | 41.07-45.81 / 14.09-16.24 | 2.85x | 31.79 / 5.22 (35.2%) | 10.45 / 9.51 (1.10x) | 0.15 / 0.15 |
| open-ranking-max-ar-export-500 | 73.79 / 50.19 | 69.01-77.72 / 48.50-51.69 | 1.47x | 28.08 / 5.11 (10.2%) | 42.49 / 41.97 (1.01x) | 3.38 / 3.19 |
| open-bleed-level-93-25 | 46.48 / 18.95 | 42.88-47.81 / 16.73-19.38 | 2.45x | 28.43 / 6.77 (35.7%) | 17.74 / 11.99 (1.48x) | 0.04 / 0.04 |
| all-upgrades-bleed-level-93-25 | 51.74 / 23.08 | 46.91-53.21 / 21.49-23.87 | 2.24x | 31.13 / 6.21 (26.9%) | 20.42 / 16.83 (1.21x) | 0.04 / 0.04 |
| open-aow-first-hit-high-level | 76.04 / 44.52 | 66.99-77.57 / 34.84-48.13 | 1.71x | 32.79 / 5.71 (12.8%) | 43.21 / 38.76 (1.11x) | 0.03 / 0.04 |
| open-aow-full-sequence-high-level | 80.76 / 48.31 | 76.25-82.25 / 35.35-52.17 | 1.67x | 33.25 / 5.18 (10.7%) | 47.71 / 43.37 (1.10x) | 0.17 / 0.15 |
| weapon-open-aow-full-sequence | 4.19 / 2.70 | 4.05-4.40 / 2.52-2.92 | 1.55x | 0.80 / 0.08 (3.1%) | 3.23 / 2.36 (1.37x) | 0.18 / 0.19 |
| locked-lifesteal-fist-solve | 0.72 / 0.40 | 0.66-0.81 / 0.40-0.43 | 1.78x | 0.30 / 0.01 (1.3%) | 0.38 / 0.38 (1.00x) | 0.02 / 0.02 |

##### 16 threads

| Case | Total before / after (ms) | Before / after range (ms) | Speedup | Prep before / after (share after) | Scoring before / after (speedup) | Mat before / after (ms) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| open-ranking-max-ar | 10.31 / 5.05 | 9.63-10.68 / 4.90-5.11 | 2.04x | 8.94 / 3.72 (73.7%) | 1.28 / 1.30 (0.98x) | 0.04 / 0.05 |
| open-ranking-max-ar-high-level | 9.04 / 3.83 | 8.80-9.60 / 3.57-4.05 | 2.36x | 7.67 / 2.35 (61.5%) | 1.31 / 1.36 (0.96x) | 0.05 / 0.05 |
| all-upgrades-max-ar-high-level | 10.97 / 4.95 | 10.59-11.53 / 4.69-6.34 | 2.22x | 8.09 / 2.21 (44.7%) | 2.68 / 2.68 (1.00x) | 0.09 / 0.09 |
| open-ranking-max-ar-export-500 | 28.85 / 23.21 | 27.42-30.70 / 21.15-26.67 | 1.24x | 8.52 / 3.05 (13.2%) | 20.90 / 19.51 (1.07x) | 0.60 / 0.62 |
| open-bleed-level-93-25 | 16.58 / 6.34 | 14.72-17.52 / 5.88-6.79 | 2.62x | 8.48 / 2.64 (41.6%) | 7.33 / 3.76 (1.95x) | 0.09 / 0.07 |
| all-upgrades-bleed-level-93-25 | 17.62 / 9.61 | 16.60-18.71 / 8.59-10.56 | 1.83x | 9.39 / 2.65 (27.6%) | 8.48 / 6.85 (1.24x) | 0.11 / 0.06 |
| open-aow-first-hit-high-level | 16.34 / 9.75 | 15.75-18.16 / 9.37-10.40 | 1.67x | 9.51 / 2.65 (27.2%) | 6.64 / 7.07 (0.94x) | 0.04 / 0.04 |
| open-aow-full-sequence-high-level | 17.34 / 10.13 | 16.31-18.08 / 9.65-10.40 | 1.71x | 9.24 / 2.60 (25.7%) | 7.70 / 7.38 (1.04x) | 0.16 / 0.15 |
| weapon-open-aow-full-sequence | 1.67 / 0.92 | 1.53-1.92 / 0.82-1.14 | 1.82x | 0.68 / 0.11 (11.8%) | 0.85 / 0.58 (1.46x) | 0.19 / 0.19 |
| locked-lifesteal-fist-solve | 0.91 / 0.38 | 0.73-1.27 / 0.37-0.60 | 2.36x | 0.34 / 0.01 (1.4%) | 0.53 / 0.36 (1.45x) | 0.03 / 0.02 |

Preparation dropped from 32.1-42.4 ms to 5.2-8.1 ms across the tabulated open
Vanilla workloads at 1 thread (and from 7.7-9.5 ms to 2.2-3.7 ms at 16 threads).
Running `f6308c1` before `v0.27.0` on Vanilla 1 thread produced matching ratios
(for example `open-ranking-max-ar-high-level` 40.00 to 11.51 ms, 3.48x;
`all-upgrades-max-ar-high-level` 51.37 to 16.05 ms, 3.20x;
`open-aow-first-hit-high-level` 76.18 to 36.99 ms, 2.06x).

Of the remaining 15 Vanilla cases, the other open Max AR and katana cases sped
up 2.13x-5.30x at 1 thread, 1.93x-4.72x at 2 threads, and 1.19x-3.46x at 16
threads, `locked-wild-strikes-25` sped up 1.37x-1.58x across 1-16 threads, and
fixed AoW plus `locked-flame-skewer-control` dropped below 0.06 ms
(3.61x-29.54x faster). Two top-500 locked-Ash export cases showed small sub-1 ms
slowdowns of 4.8%-8.8%: `locked-wild-strikes-export-500` moved from 10.92 to
11.88 ms at 1 thread (0.92x) and 7.42 to 7.83 ms at 16 threads (0.95x), and
`locked-war-cry-export-500` moved from 10.02 to 10.80 ms at 1 thread (0.93x) and
5.38 to 5.64 ms at 16 threads (0.95x).

#### Convergence phase benchmark (1, 2, and 16 threads)

2 warmups, 7 repeats (`convergence-3.0.3.0-r5`, `aow-routes-effects-v9/exact-v3`).

##### 1 thread

| Case | Total before / after (ms) | Before / after range (ms) | Speedup | Prep before / after (share after) | Scoring before / after (speedup) | Mat before / after (ms) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| open-ranking-max-ar | 68.17 / 12.40 | 65.91-76.20 / 12.07-12.54 | 5.50x | 63.68 / 7.93 (63.9%) | 4.39 / 4.31 (1.02x) | 0.11 / 0.10 |
| open-ranking-max-ar-high-level | 69.68 / 13.88 | 67.42-77.19 / 12.24-14.27 | 5.02x | 63.03 / 7.32 (52.7%) | 7.10 / 6.22 (1.14x) | 0.11 / 0.10 |
| all-upgrades-max-ar-high-level | 78.03 / 20.10 | 73.62-80.95 / 18.92-21.19 | 3.88x | 64.98 / 8.00 (39.8%) | 12.75 / 12.48 (1.02x) | 0.27 / 0.27 |
| open-ranking-max-ar-export-500 | 108.50 / 49.44 | 107.08-120.15 / 47.30-53.24 | 2.19x | 62.74 / 7.01 (14.2%) | 38.48 / 36.37 (1.06x) | 7.16 / 6.72 |
| open-bleed-level-93-25 | 80.50 / 22.80 | 79.26-84.77 / 21.33-23.62 | 3.53x | 62.60 / 8.88 (38.9%) | 17.22 / 13.77 (1.25x) | 0.01 / 0.01 |
| all-upgrades-bleed-level-93-25 | 85.06 / 25.57 | 83.19-87.07 / 23.91-31.65 | 3.33x | 65.48 / 9.14 (35.8%) | 19.19 / 16.42 (1.17x) | 0.01 / 0.01 |
| open-aow-first-hit-high-level | 185.85 / 110.61 | 183.18-194.87 / 107.40-113.94 | 1.68x | 77.63 / 5.98 (5.4%) | 107.07 / 104.15 (1.03x) | 0.05 / 0.06 |
| open-aow-full-sequence-high-level | 195.51 / 108.07 | 190.69-199.37 / 102.74-111.14 | 1.81x | 76.05 / 6.20 (5.7%) | 115.67 / 101.70 (1.14x) | 0.15 / 0.15 |
| weapon-open-aow-full-sequence | 7.45 / 3.13 | 6.92-9.17 / 3.11-3.16 | 2.38x | 1.60 / 0.08 (2.4%) | 5.78 / 2.99 (1.93x) | 0.07 / 0.06 |
| custom-stats-open-ranking-25 | 64.35 / 9.48 | 61.97-80.76 / 9.38-10.69 | 6.79x | 58.87 / 4.97 (52.4%) | 4.93 / 4.28 (1.15x) | 0.36 / 0.32 |

##### 2 threads and 16 threads (total median ms and speedup)

| Case | 2T before / after (ms) | 2T speedup | 16T before / after (ms) | 16T speedup | 16T prep before / after (ms) |
| --- | ---: | ---: | ---: | ---: | ---: |
| open-ranking-max-ar | 58.35 / 10.50 | 5.56x | 18.04 / 4.72 | 3.82x | 16.84 / 3.65 |
| open-ranking-max-ar-high-level | 60.49 / 12.11 | 5.00x | 18.64 / 4.10 | 4.55x | 16.51 / 2.06 |
| all-upgrades-max-ar-high-level | 66.07 / 18.57 | 3.56x | 20.01 / 5.06 | 3.96x | 15.96 / 2.03 |
| open-ranking-max-ar-export-500 | 97.03 / 45.72 | 2.12x | 32.23 / 18.75 | 1.72x | 15.83 / 2.74 |
| open-bleed-level-93-25 | 68.68 / 19.23 | 3.57x | 19.56 / 5.88 | 3.33x | 15.27 / 2.27 |
| all-upgrades-bleed-level-93-25 | 73.44 / 20.82 | 3.53x | 22.64 / 5.98 | 3.78x | 15.59 / 2.28 |
| open-aow-first-hit-high-level | 203.11 / 128.40 | 1.58x | 39.13 / 23.30 | 1.68x | 19.50 / 3.26 |
| open-aow-full-sequence-high-level | 205.95 / 119.31 | 1.73x | 39.77 / 21.85 | 1.82x | 19.12 / 3.37 |
| weapon-open-aow-full-sequence | 7.02 / 3.14 | 2.23x | 2.95 / 1.41 | 2.09x | 0.90 / 0.13 |
| custom-stats-open-ranking-25 | 55.33 / 9.04 | 6.12x | 15.75 / 3.21 | 4.91x | 14.42 / 1.95 |

The remaining 12 Convergence cases sped up 1.03x-11.76x at 1 thread (with
`open-ranking-max-ar-level-9` dropping from 43.11 to 3.67 ms), 0.99x-9.75x at 2
threads, and 0.96x-9.02x at 16 threads (`locked-war-cry-export-500` moved from
6.06 to 6.33 ms at 16 threads, 0.96x).

#### 50-level range fingerprints (Vanilla and Convergence, 1, 2, and 16 threads)

`benchmark_range_fingerprint`, Uchigatana, open Ash, 50 levels (13 Vanilla
affinities, 22 Convergence affinities; 1 warmup, 5 repeats). All 24/24 SHA-256
digests matched across `v0.27.0` and `f6308c1`:

| Profile | Objective | Threads | Before / after (ms) | Before / after range (ms) | Speedup (change) | SHA-256 prefix |
| --- | --- | ---: | ---: | ---: | ---: | --- |
| Vanilla | Max AR | 1 | 81.0 / 20.6 | 80.6-81.2 / 20.2-21.7 | 3.93x (-74.6%) | `154cc9e3f7fd` |
| Vanilla | Bleed | 1 | 78.3 / 19.6 | 77.8-78.5 / 19.4-19.8 | 3.99x (-75.0%) | `3921481f8543` |
| Vanilla | AoW first hit | 1 | 33.3 / 18.5 | 32.4-34.1 / 18.4-18.8 | 1.80x (-44.4%) | `b51cd84eb440` |
| Vanilla | AoW full sequence | 1 | 131.7 / 78.6 | 130.5-135.0 / 78.1-78.8 | 1.68x (-40.3%) | `dba8bcd12ef5` |
| Vanilla | Max AR | 2 | 69.7 / 24.5 | 57.5-70.5 / 24.3-24.7 | 2.84x (-64.8%) | `154cc9e3f7fd` |
| Vanilla | Bleed | 2 | 68.4 / 24.5 | 59.4-69.2 / 15.4-25.8 | 2.79x (-64.2%) | `3921481f8543` |
| Vanilla | AoW first hit | 2 | 28.5 / 16.2 | 23.6-29.4 / 15.8-17.2 | 1.76x (-43.2%) | `b51cd84eb440` |
| Vanilla | AoW full sequence | 2 | 109.0 / 66.1 | 109.0-109.5 / 60.4-67.0 | 1.65x (-39.4%) | `dba8bcd12ef5` |
| Vanilla | Max AR | 16 | 12.7 / 4.7 | 12.0-13.1 / 4.5-5.4 | 2.70x (-63.0%) | `154cc9e3f7fd` |
| Vanilla | Bleed | 16 | 12.3 / 5.5 | 11.5-12.8 / 5.2-5.7 | 2.24x (-55.3%) | `3921481f8543` |
| Vanilla | AoW first hit | 16 | 6.6 / 4.9 | 6.5-7.3 / 4.5-5.0 | 1.35x (-25.8%) | `b51cd84eb440` |
| Vanilla | AoW full sequence | 16 | 19.9 / 12.9 | 19.1-21.6 / 12.3-13.4 | 1.54x (-35.2%) | `dba8bcd12ef5` |
| Convergence | Max AR | 1 | 297.0 / 50.1 | 297.0-299.6 / 49.8-50.5 | 5.93x (-83.1%) | `2d07720ec115` |
| Convergence | Bleed | 1 | 243.6 / 14.5 | 243.2-243.8 / 14.4-19.9 | 16.80x (-94.0%) | `adcb14d9326f` |
| Convergence | AoW first hit | 1 | 124.3 / 88.3 | 123.8-130.4 / 86.1-94.7 | 1.41x (-29.0%) | `3e0eda996264` |
| Convergence | AoW full sequence | 1 | 370.0 / 159.5 | 367.3-388.0 / 157.8-161.1 | 2.32x (-56.9%) | `5e3107bdf3d8` |
| Convergence | Max AR | 2 | 254.8 / 103.4 | 236.2-255.2 / 102.2-104.2 | 2.46x (-59.4%) | `2d07720ec115` |
| Convergence | Bleed | 2 | 223.7 / 85.1 | 222.9-224.0 / 85.0-85.2 | 2.63x (-62.0%) | `adcb14d9326f` |
| Convergence | AoW first hit | 2 | 106.9 / 77.6 | 78.8-114.5 / 48.2-83.7 | 1.38x (-27.4%) | `3e0eda996264` |
| Convergence | AoW full sequence | 2 | 310.7 / 137.7 | 227.4-317.6 / 112.1-138.4 | 2.26x (-55.7%) | `5e3107bdf3d8` |
| Convergence | Max AR | 16 | 45.7 / 23.5 | 45.0-47.2 / 21.5-26.7 | 1.94x (-48.6%) | `2d07720ec115` |
| Convergence | Bleed | 16 | 41.6 / 19.6 | 39.0-45.8 / 17.7-19.9 | 2.12x (-52.9%) | `adcb14d9326f` |
| Convergence | AoW first hit | 16 | 30.2 / 26.8 | 27.3-33.3 / 23.8-31.6 | 1.13x (-11.3%) | `3e0eda996264` |
| Convergence | AoW full sequence | 16 | 57.2 / 31.1 | 53.1-57.6 / 26.2-35.8 | 1.84x (-45.6%) | `5e3107bdf3d8` |

The 50-level Max AR and Bleed regressions introduced in `v0.27.0` are gone:
Vanilla 50-level Max AR and Bleed run 3.93x and 3.99x faster than `v0.27.0` at
1 thread, and Convergence Bleed dropped from 243.6 ms to 14.5 ms (16.80x) at
1 thread. Because `v0.26.0` and `f6308c1` were timed in separate benchmark
sessions, no cross-run ratio is quoted against `v0.26.0`, though the `f6308c1`
medians are substantially faster than the earlier `v0.26.0` session as well. On
50-level Max AR and Bleed,
2 threads is slower than 1 thread (for example Convergence Bleed 14.5 ms at 1T vs
85.1 ms at 2T) because parallel workers keep thread-local score cutoffs and
DP caches instead of sharing serial pruning state immediately; at 16 threads,
wall time drops back below 1 thread on Vanilla and beats `v0.27.0` by 1.94x-2.12x
on Convergence.

#### Shared level range, startup, peak memory, and browser WASM

`benchmark_level_range` (`--repeats=5 --horizons=10,50,200`, 3 Uchigatana
affinities, 1 warmup, 5 repeats; identical result fingerprints across builds):

| Threads | Horizon | Independent v0.27.0 / after (ms) | Shared v0.27.0 / after (ms) | Shared-vs-indep before / after |
| --- | ---: | ---: | ---: | ---: |
| 1 | 10 | 11.36 / 0.91 (12.46x) | 1.10 / 0.19 (5.66x) | 10.34x / 4.69x |
| 1 | 50 | 57.49 / 6.20 (9.27x) | 1.68 / 0.73 (2.31x) | 34.16x / 8.50x |
| 1 | 200 | 247.58 / 44.48 (5.57x) | 4.78 / 2.79 (1.71x) | 51.85x / 15.96x |
| 2 | 10 | 13.42 / 0.95 (14.15x) | 1.45 / 0.39 (3.75x) | 9.26x / 2.46x |
| 2 | 50 | 64.49 / 6.69 (9.64x) | 2.54 / 1.56 (1.62x) | 25.44x / 4.28x |
| 2 | 200 | 284.21 / 45.15 (6.30x) | 6.43 / 5.28 (1.22x) | 44.20x / 8.55x |
| 16 | 10 | 13.85 / 1.04 (13.34x) | 1.67 / 0.54 (3.08x) | 8.28x / 1.91x |
| 16 | 50 | 67.78 / 6.63 (10.23x) | 2.00 / 0.99 (2.02x) | 33.90x / 6.69x |
| 16 | 200 | 294.29 / 44.37 (6.63x) | 3.26 / 1.94 (1.68x) | 90.15x / 22.82x |

Startup (`benchmark_profile_load 15`) stayed unchanged within noise because
`SearchIndex` initializes lazily on first search (and on desktop after startup):

- 1 thread: sequential 78.1 ms (min 74.1) vs 77.9 ms (min 70.6); side by side
  71.3 ms (min 59.7) vs 70.5 ms (min 63.2).
- 16 threads: sequential 54.3 ms (min 47.1) vs 54.7 ms (min 50.0); side by side
  32.4 ms (min 29.1) vs 33.5 ms (min 27.5).

OS peak memory (`GetProcessMemoryInfo`, `--warmups=0 --repeats=1` for phases,
`repeats=1` for 50-level ranges):

| Workload | Profile | 1T WS before / after (MiB, delta) | 16T WS before / after (MiB, delta) | 16T PF delta (MiB) |
| --- | --- | ---: | ---: | ---: |
| open-ranking-max-ar-high-level | Vanilla | 26.25 / 25.42 (-0.83) | 31.98 / 29.50 (-2.48) | -2.84 |
| all-upgrades-max-ar-high-level | Vanilla | 26.86 / 25.57 (-1.29) | 32.90 / 31.81 (-1.09) | -1.10 |
| open-ranking-max-ar-export-500 | Vanilla | 29.03 / 28.67 (-0.36) | 35.73 / 36.84 (+1.11) | +1.30 |
| open-aow-first-hit-high-level | Vanilla | 27.23 / 25.42 (-1.81) | 31.24 / 28.60 (-2.64) | -2.78 |
| open-aow-full-sequence-high-level | Vanilla | 27.14 / 25.56 (-1.58) | 31.40 / 30.48 (-0.92) | -1.44 |
| open-bleed-level-93-25 | Vanilla | 26.36 / 25.56 (-0.80) | 34.60 / 32.65 (-1.95) | -2.03 |
| all-upgrades-bleed-level-93-25 | Vanilla | 26.79 / 25.48 (-1.31) | 33.29 / 33.24 (-0.05) | -0.10 |
| open-ranking-max-ar-high-level | Convergence | 37.97 / 32.09 (-5.88) | 44.68 / 39.97 (-4.71) | -5.25 |
| all-upgrades-max-ar-high-level | Convergence | 38.19 / 32.14 (-6.05) | 45.07 / 40.16 (-4.91) | -5.18 |
| open-aow-first-hit-high-level | Convergence | 40.90 / 31.61 (-9.29) | 45.84 / 39.43 (-6.41) | -6.71 |
| open-aow-full-sequence-high-level | Convergence | 40.66 / 31.70 (-8.96) | 44.86 / 39.85 (-5.01) | -5.78 |
| open-bleed-level-93-25 | Convergence | 37.96 / 32.18 (-5.78) | 47.26 / 39.98 (-7.28) | -7.59 |
| all-upgrades-bleed-level-93-25 | Convergence | 38.15 / 32.09 (-6.06) | 46.09 / 39.83 (-6.26) | -7.01 |
| 50L range Max AR | Vanilla | 29.36 / 29.54 (+0.18) | 34.99 / 36.49 (+1.50) | +1.02 |
| 50L range Bleed | Vanilla | 25.62 / 25.58 (-0.04) | 32.35 / 32.13 (-0.22) | -0.34 |
| 50L range AoW first hit | Vanilla | 25.62 / 25.46 (-0.16) | 29.45 / 29.78 (+0.33) | +0.01 |
| 50L range AoW full sequence | Vanilla | 43.58 / 44.14 (+0.56) | 49.95 / 52.03 (+2.08) | +2.12 |
| 50L range Max AR | Convergence | 49.30 / 49.78 (+0.48) | 58.41 / 58.18 (-0.23) | -0.07 |
| 50L range Bleed | Convergence | 28.13 / 28.41 (+0.28) | 48.10 / 41.66 (-6.44) | -5.94 |
| 50L range AoW first hit | Convergence | 36.32 / 37.24 (+0.92) | 43.78 / 47.63 (+3.85) | +4.35 |
| 50L range AoW full sequence | Convergence | 47.47 / 48.55 (+1.08) | 55.96 / 59.36 (+3.40) | +3.96 |

Eliminating per-request heap allocations cut peak working set by 0.05-2.64 MiB
across Vanilla open and all-upgrades searches (0.36-2.64 MiB on `open-*`,
0.05-1.31 MiB on `all-upgrades-*`, aside from `export-500` at 16T, +1.11 MiB)
and 4.71-9.29 MiB on Convergence open searches. Retaining presorted range hulls
added at most 2.08 MiB on Vanilla 50-level ranges and 3.85 MiB on Convergence
50-level ranges (all under 60 MiB peak working set).

Browser WASM worker A/B timings in headless Chromium (`wasm32-unknown-unknown`
release builds; `.wasm` asset 3,666.91 kB / 1,379.16 kB gzip level 9 in `v0.27.0`
vs 3,799.25 kB / 1,437.14 kB gzip level 9 in `f6308c1`; cold ready 240.3 vs
226.0 ms, WASM compile 15.3 vs 16.1 ms, lazy Convergence catalog load 103.0 vs
107.7 ms; 1 warmup + 5 repeats for searches, 1 warmup + 3 repeats for 50-level
Affinity Watch):

| Workload | Profile | v0.27.0 median ms (range) | After median ms (range) | Speedup |
| --- | --- | ---: | ---: | ---: |
| open-ranking-max-ar-high-level | Vanilla | 44.3 (44.2-50.6) | 16.7 (16.3-21.7) | 2.65x |
| all-upgrades-max-ar-high-level | Vanilla | 59.3 (58.6-63.7) | 26.8 (24.6-32.5) | 2.21x |
| open-bleed-level-93-25 | Vanilla | 59.0 (58.1-63.4) | 25.2 (24.0-28.6) | 2.34x |
| all-upgrades-bleed-level-93-25 | Vanilla | 86.6 (86.4-87.2) | 49.0 (46.4-54.3) | 1.77x |
| open-aow-first-hit-high-level | Vanilla | 111.4 (109.4-117.7) | 68.4 (67.1-72.1) | 1.63x |
| open-aow-full-sequence-high-level | Vanilla | 127.7 (124.9-129.3) | 77.9 (77.0-87.4) | 1.64x |
| open-ranking-max-ar-export-500 | Vanilla | 132.2 (130.7-135.9) | 102.0 (100.5-107.2) | 1.30x |
| locked-lifesteal-fist-solve | Vanilla | 1.2 (1.1-1.4) | 1.1 (1.0-1.3) | 1.09x |
| custom-stats-open-ranking-25 | Convergence | 71.9 (70.4-73.0) | 15.0 (14.9-15.7) | 4.79x |
| custom-all-upgrades-max-ar | Convergence | 69.1 (68.5-71.5) | 12.3 (12.3-12.8) | 5.62x |
| custom-aow-first-hit | Convergence | 235.5 (233.2-237.7) | 155.1 (152.6-161.9) | 1.52x |
| custom-aow-full-sequence | Convergence | 234.2 (233.1-241.1) | 155.2 (154.0-158.4) | 1.51x |
| 50L Affinity Watch Max AR | Vanilla | 12.3 (10.2-12.4) | 9.1 (7.1-10.2) | 1.35x |
| 50L Affinity Watch Bleed | Vanilla | 6.3 (6.1-6.4) | 3.6 (3.5-3.9) | 1.75x |
| 50L Affinity Watch AoW first hit | Vanilla | 14.2 (13.3-14.8) | 8.2 (7.0-8.3) | 1.73x |
| 50L Affinity Watch AoW full sequence | Vanilla | 97.6 (97.5-97.8) | 72.2 (71.5-72.5) | 1.35x |

## Independent versus shared level-range evaluation

The range command above starts at level 80 and measures independent optimization
for each level against shared range preparation. It is a core evaluator comparison,
not a full desktop latency measurement. The three-affinity workload keeps the
result fingerprint for every horizon; use the same affinity set, horizons, profile,
manifest, and thread count when comparing builds. Output is JSON Lines with
metadata, timed samples, and per-horizon medians; its Rust Debug fingerprints are
diagnostic and should only be compared with the same result types.

## Optimizer phase attribution

The phase runner separates cold request preparation, candidate scoring/top-k
retention, and final result materialization. It covers the five objectives while
retaining exact integer DP coefficients and exact rational terminal ranking keys.
The optimizer proof still requires separability and sound active-stat selection;
performance comparisons do not justify changing those correctness conditions.

## Native cancellation

The reference cancellation target for Broad Search, Paths, and Affinity Watch is
250 ms on the reference development machine. Core enumeration tests check that
every search poll reads the cancellation signal independent of the progress
throttle, including with progress disabled, and that enumeration stops at the
first cancelled poll; wall-clock latency is left to the native probes. Backend
workflow tests check propagation through nested evaluators and fail-closed results
without partial payloads.

In the native report, `cancellationMeasured: false` means the calculation finished
before cancellation took effect, so that sample provides no cancellation latency.
A successful cancel request or a failed status request also does not prove that a
native worker stopped; preserve native ownership and reconcile its status before
starting replacement work. Native probes are not full UI or migration measurements
and do not establish in-game damage accuracy.

## All-Ash compatibility regression

The historical compact-schema/shared-primary compatibility comparison required
identical ranked rows, stats, and numeric metrics, but used a corrected unoptimized
worktree and 16 Rayon threads, so its timings are local diagnostics rather than a
current baseline. The full historical table remains available in the [immutable
source entry](https://github.com/FueledByRedBull/tarnisheds-arsenal/blob/0374693639cb66a835be5b4ac0dacb8970c4c2d7/docs/performance.md#all-ash-compatibility-regression).
Counts and equivalent exhaustive-combination estimates are not latency metrics.

## Review policy

- Compare medians and sample ranges, never a single sample.
- Treat a greater-than-20% median change as an initial review threshold, not an
  automatic product failure. Runners are advisory by default.
- Refresh a baseline only after result-equivalence checks pass and the change is
  understood. Use `--fail-on-regression` only on a stable dedicated runner.
- Local diagnostics are opt-in; the application emits no telemetry or default
  timing logs.
