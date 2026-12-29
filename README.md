<div align="center">

<img src="docs/images/tarnisheds-arsenal-logo.png" alt="Tarnished's Arsenal emblem" width="168" height="168">

# Tarnished's Arsenal

**Find your weapon. Compare your options. Plan your next levels.**

An exact Elden Ring build optimizer for the browser, Windows, and Linux (x64). Search
weapons, affinities, Ashes of War, upgrades, and combat stats, then carry a selected
build into comparisons and level-by-level progression plans.

[**Open in browser**](https://tarnisheds-arsenal.pages.dev)
· [**Download desktop app**](https://github.com/FueledByRedBull/tarnisheds-arsenal/releases/latest)
· [What's new in v0.27.0](docs/release-notes/v0.27.0.md)

[![CI](https://img.shields.io/github/actions/workflow/status/FueledByRedBull/tarnisheds-arsenal/ci.yml?branch=main&style=flat-square&label=CI&labelColor=101315&logo=githubactions&logoColor=white)](https://github.com/FueledByRedBull/tarnisheds-arsenal/actions/workflows/ci.yml)
[![Latest release](https://img.shields.io/github/v/release/FueledByRedBull/tarnisheds-arsenal?style=flat-square&label=release&labelColor=101315&color=c9a45c)](https://github.com/FueledByRedBull/tarnisheds-arsenal/releases/latest)
[![License](https://img.shields.io/github/license/FueledByRedBull/tarnisheds-arsenal?style=flat-square&labelColor=101315&color=c9a45c)](LICENSE)
[![Platforms: Web, Windows, Linux](https://img.shields.io/badge/platform-Web_%7C_Windows_%7C_Linux-c9a45c?style=flat-square&labelColor=101315)](#use-in-the-browser-or-download)
[![Data: Elden Ring 1.17.2 and Convergence 3.0.3.0 beta](https://img.shields.io/badge/data-ER_1.17.2_%7C_Convergence_3.0.3.0_beta-c9a45c?style=flat-square&labelColor=101315)](docs/model-reference.md)

[Your first build](#your-first-build)
· [Interface](#interface)
· [Convergence beta](#convergence-beta)
· [Documentation](#documentation)

</div>

Each Rankings row shows the loadout, weapon scaling, combat stats, AR, and skill
damage, with the selected build's full breakdown on the right. **Column guide** explains
each column.

![Rankings with weapon setups, combat stats, scaling, and the selected build's damage breakdown](docs/images/tarnisheds-arsenal-rankings.png)

## Use in the browser or download

### Browser edition

Open [tarnisheds-arsenal.pages.dev](https://tarnisheds-arsenal.pages.dev) to use
Tarnished's Arsenal directly in your browser. It compiles the same Rust optimizer and
embedded Vanilla and Convergence snapshots to WebAssembly and runs locally inside Web
Workers with no backend server and no external network requests after load.

The site runs on its own isolated Cloudflare Pages origin with cross-origin isolation
(`COOP`, `COEP`, `CORP`) and a strict content security policy. Saved builds stay in
browser local storage for that origin, separate from the desktop app's library (use
**Backup and recovery** to move builds between them). Because browser searches run on a
single WebAssembly worker thread, heavy all-upgrade or Ash of War searches finish faster
in the multi-threaded desktop app.

### Desktop app

Choose an asset from the
[latest published release](https://github.com/FueledByRedBull/tarnisheds-arsenal/releases/latest).
The [v0.27.0 release notes](docs/release-notes/v0.27.0.md) list versioned downloads,
calculation changes, and verification limits.

| Choose | Best for |
| --- | --- |
| **Installer** (`.msi`) | Normal Windows installation, with WebView2 setup if needed |
| **Portable app** (`.exe`) | Run directly on Windows with WebView2 already installed |
| **Archive** (`.zip`) | Keep or transfer the Windows portable app and release docs |
| **Debian/Ubuntu** (`.deb`) | Install on Debian-based Linux; the package manager installs WebKitGTK |
| **Fedora/openSUSE** (`.rpm`) | Install on RPM-based Linux; the package manager installs WebKitGTK |
| **AppImage** (`.AppImage`) | Run on other x64 Linux distributions without installing |

> [!TIP]
> No game files needed. Both the browser edition and every desktop package include the
> verified Vanilla and Convergence snapshots, so no game installation, `regulation.bin`,
> or source workbook is required.

Linux packages are tested on a virtual display (Ubuntu 24.04 for `.deb` and AppImage,
Fedora for `.rpm`). Each release includes SHA-256 checksums for the Windows and Linux
packages and a build report identifying its source commit and data snapshots. Release
packages are not code-signed. The MSI's WebView2 bootstrapper needs internet access if
that runtime is missing.

## Your first build

1. Choose **Vanilla**. The query line at the top reads as one sentence: click your
   starting class to change it, and type your stats or level into the boxed fields of the
   ribbon below. Search optimizes STR-ARC within your level while VIG, MND, and END stay
   as entered.
2. Click the objective (such as **Max AR**), the loadout, upgrades, or any other part of
   the query to edit it; open fields allow all legal choices. **+ More options** holds
   DLC scaling, result count, grouping, and stat locks or minimums. Press **Ctrl+K** to
   type a change instead, such as `str 40`, `uchigatana`, `+20`, `top 10`, or `level 60`.
3. Press **Search**, then select a row to inspect its damage, scaling, and stats. Build
   Detail shows how far the top result leads the next one, how many scored setups the
   search compared, and which of your entered stats the build changes. **More details**
   adds weapon data, the stat budget, and the model's coverage notes.
4. Pin another result for **Compare** (or press **P** on a focused row), trace future
   levels in **Paths**, or check affinity crossover points in **Affinity Watch**. Those
   workspaces unlock once a current result is selected; the tab bar says what is missing.

Save builds from **Saved Builds**, folded under Build Detail, or export rankings with
**Export CSV** (25, 100, 500, or 2,000 rows). Each game profile remembers its own query
across sessions. Changed inputs mark older results as stale, **Ctrl+Z** undoes up to 50
recent query edits outside text fields, and **Update Results** shows how each rank and
score moved. Click **AR**, **Skill damage**, or the objective column to sort without
losing rank numbers, and press **?** for all shortcuts. Convergence has its own classes
and [coverage limits](#convergence-beta).

### Saved builds and recovery

Saved Builds includes **Backup and recovery**. **Export all builds** backs up readable
builds across profiles. Select a backup file to preview its contents, then restore as new
copies while keeping existing builds. A backup file holds up to 500 builds and 10 MiB,
and a restore stops if your existing and restored builds together would exceed 500.
Existing schema 1 and 2 builds remain readable.

If the saved-build list is damaged or incomplete, scan it and review the recovery count
and issues. Recovery rebuilds the list from readable records, keeps the original index on
that device, and leaves unreadable records untouched. Exported backups skip unreadable
records. When storage access or space is unavailable, the app reports the failure instead
of replacing your library with an empty one.

**Why this build?** summarizes the selected result's objective, damage split, and active
constraints, plus the lead over the next result for rank 1. **Stat changes** lists each
combat stat the build sets differently from your entered stats. These are calculation
summaries, not estimates of each stat's causal damage contribution.

## Interface

| Workspace | The question it answers |
| --- | --- |
| **Rankings** | What wins within my level, upgrade caps, stat locks, and filters? |
| **Compare** | How does another loadout compare with the selected baseline? |
| **Paths** | Which stat comes next on a no-respec path, or what wins with a respec? |
| **Affinity Watch** | When does one affinity overtake another at future levels? |

Compare, Paths, and Affinity Watch each explain their method under **How it works** below
their title.

<details>
<summary><strong>Compare: see differences against your baseline</strong></summary>

Pinned loadouts keep their weapon, affinity, and skill while their stats and upgrades
reoptimize for the current budget. Compare holds up to eight pins and refuses a ninth;
loading a saved build replaces them only if that build carries its own. Active filters
appear as removable chips, **Filters** holds every option, and **Use ranked rivals**
returns to the default list. Open **Build details** for full cards or **Upgrade matrix**
to see how each loadout develops across upgrade levels.

**AR / Bleed tradeoffs** keeps the selected weapon, affinity, skill, upgrade, level
budget, stat floors/locks, and handling fixed. Press **Compute trade-offs** for the full
frontier, then inspect maximum AR, maximum bleed, or the most bleed within a 1%, 3%, or
5% AR loss measured against that fixed loadout's maximum AR. Use **Use exact allocation**
to lock its equipment, upgrade, and combat stats back in Rankings.

Compare needs fresh Rankings results. If you change search inputs, update Rankings before
comparing again.

![Compare showing aligned differences between the selected baseline and another loadout](docs/images/tarnisheds-arsenal-compare.png)

</details>

<details>
<summary><strong>Paths: follow both builds level by level</strong></summary>

No-respec paths optimize a terminal allocation, then add each level's point where it
helps most toward that target. **Best per level** finds the best allocation at each level
and marks levels that require a respec. Two lanes share one paginated level table, and
the chart supports hovering or stepping with the **Character level** slider.

![Paths showing selected and comparison builds across future levels](docs/images/tarnisheds-arsenal-paths.png)

</details>

<details>
<summary><strong>Affinity Watch: find affinity crossover points</strong></summary>

Keep the weapon, skill, and upgrade fixed while each legal affinity optimizes its combat
stats at each future level. Exact stat locks are ignored; minimums remain.

![Affinity Watch showing damage curves and rankings for legal affinities](docs/images/tarnisheds-arsenal-affinity-watch.png)

</details>

## What the numbers mean

Rankings compare modeled attack rating, status buildup, or raw skill damage under your
chosen constraints.

> [!IMPORTANT]
> Enemy defenses and status-proc damage are not modeled. Status values describe buildup,
> not the damage from triggering a proc.

Some skill interactions remain unsupported; warnings in Build Detail flag those limits.

Results use exact rational arithmetic for ranking and rounded numbers for display, so
intermediate rounding never decides close winners. Passing data integrity checks does not
certify every formula against the game; **Model coverage and assumptions** under Build
Detail's **More details** lists what the numbers omit.

See the [model reference](docs/model-reference.md) for supported objectives, skill
effects, profile rules, and known differences from other calculators.

### Convergence beta

> [!NOTE]
> Convergence support is experimental. Its AR and status match the mod's regulation and a
> pinned external calculator, and its Ash legality matches the regulation's raw
> permissions. AoW damage and attack poise are read from the mod's animations and checked
> against Vanilla's workbook where unchanged. None of it is measured in game.

The header marks it **Experimental model**; open that label for its coverage notes.
Choose one of the mod's 29 starting classes, such as **Stormcaller** or
**Retainer (Alt)**, and plan by Rune Level across Rankings, Compare, Paths, and Affinity
Watch. **Custom stats** stays available in the class list: it evaluates the exact stats
you enter, their total is not a Rune Level, and the analysis workspaces stay locked while
it is selected.

The profile supports melee weapon AR and upgrades through `+15`. Status buildup is fixed
because the mod assigns weapons a flat status correction curve, so Arcane and upgrades do
not raise it. AoW damage and routes come from the mod's animations, including per-weapon
Ash overrides, transferable weapon-buff roots, and one-loop hold routes; bow skills stay
unmodeled, and the [coverage table](docs/model-reference.md#convergence) lists which
Ashes resolve damage. Attack poise comes from those animations, and Scadutree Blessing
works as in Vanilla. Ammunition AR is unavailable.

Vanilla rules, classes, and missing damage tables are never substituted into Convergence.
See [Convergence coverage](docs/model-reference.md#convergence).

## Documentation

| I want to... | Read |
| --- | --- |
| See what changed in the current release | [v0.27.0 notes](docs/release-notes/v0.27.0.md) · [All versions](docs/release-notes/README.md) |
| Understand supported mechanics and limitations | [Model reference](docs/model-reference.md) |
| Find components and trace a calculation | [Optimizer overview](docs/design/optimizer-overview.md) |
| Inspect the exact ranking contract and proof | [Optimizer mathematics](docs/design/optimizer-math.md) |
| Work on jobs, caches, profiles, or saved builds | [Runtime invariants](docs/architecture/runtime-invariants.md) |
| Read recorded architecture decisions | [Decisions](docs/decisions.md) |
| Measure performance or native responsiveness | [Performance guide](docs/performance.md) |
| Refresh a game-data snapshot | [Extraction guide](tools/phase1/README.md) |
| Prepare and publish a release | [Release guide](docs/releasing.md) |

## For contributors

[Report a bug](https://github.com/FueledByRedBull/tarnisheds-arsenal/issues) with the app
version, game profile, reproduction steps, and expected versus actual results. Use
[private vulnerability reporting](SECURITY.md) for security issues.

Open **Report a problem** at the bottom of Build Detail and use
**Preview reproduction report** to review and download a report; the
[security policy](SECURITY.md#reproduction-reports) lists what it includes and strips.

Submit focused pull requests against `main`, explain the problem and checks run, and add
a regression test for behavior changes. Keep raw game files, credentials, build output,
and local working notes out of commits.

<details>
<summary><strong>Build and validate locally</strong></summary>

Use the pinned toolchains: **Rust 1.97.0**, **Node.js 22.23.1**, and **Python 3.12.10**.
Windows desktop development needs the
[Tauri prerequisites](https://v2.tauri.app/start/prerequisites/#windows) (Microsoft C++
Build Tools and WebView2); Linux needs the
[Linux prerequisites](https://v2.tauri.app/start/prerequisites/#linux). Rust's `clippy`
and `rustfmt` components are declared in `rust-toolchain.toml`.

Start the desktop app from the repository root:

```powershell
cd apps/desktop
npm ci
npm run tauri dev
```

Tauri starts Vite automatically. `npm run dev` runs only the frontend against preview
data in the browser.

Run core, backend, and data checks from the repository root:

```powershell
python -m pip install --require-hashes -r requirements-validation.txt
cargo test --locked --manifest-path core/er_optimizer_core/Cargo.toml
cargo test --locked --manifest-path apps/desktop/src-tauri/Cargo.toml
python tools/phase4/validate_phase4.py
```

Run frontend checks from `apps/desktop`:

```powershell
npm run lint
npm run test:contracts
npm test
npm run build
npx playwright install chromium
npm run test:e2e
```

Desktop checks do not require prebuilt `wasm-pkg` bindings, while CI still verifies
`core/er_optimizer_wasm` formatting, Clippy, and `wasm32-unknown-unknown` compilation.
To build and smoke-test the standalone browser bundle locally (with
`wasm32-unknown-unknown` and the pinned `wasm-bindgen` CLI installed):

```powershell
cd apps/desktop
npm run build:web
npm run test:web
```

`npm run build:web` writes `apps/desktop/dist-web` together with the isolation headers
and `robots.txt` from `scripts/prepare-web-dist.mjs`.

The full checks and setup live in [CI](.github/workflows/ci.yml). The core is in
`core/er_optimizer_core`, the optional WASM wrapper in `core/er_optimizer_wasm`, and the
app in `apps/desktop`. Historical phase names remain for extraction (`tools/phase1`) and
validation/packaging (`tools/phase4`).

</details>

## License

Code is available under the [MIT License](LICENSE). Fan-made tooling, unaffiliated with
FromSoftware or Bandai Namco Entertainment; it does not distribute Elden Ring.
Third-party data and software credits are in [NOTICE](NOTICE).
