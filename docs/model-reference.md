# Calculation model reference

[Home](../README.md) · [Architecture](design/optimizer-overview.md) ·
[Mathematics](design/optimizer-math.md) · [Extraction](../tools/phase1/README.md)

Use this page to interpret results, check supported mechanics, and understand
known limits. For how to use each workspace, see the [interface guide](../README.md#interface).
Version-specific changes and measurement results belong in the
[release notes](release-notes/README.md).

## Reading results

| Value | Meaning |
| --- | --- |
| AR / physical AR | Modeled weapon attack rating before enemy defenses |
| Status | Buildup, not status-proc damage or resistance growth |
| Raw skill first hit / sequence | Damage from the selected supported PvE route, before enemy defenses |
| Stance / poise | Raw PvE stance damage from supported weapon moves or skill hits, independent of AR |
| Stamina | Route action cost; reported, not optimized |

Enemy defense, negation, resistance growth, and proc explosions are outside the
model. Temporary effects are modeled only where explicitly supported; there is no
general buff-stacking simulation. An unavailable value is not zero damage:
skill metrics require a calculated route for that specific build, even when the
profile supports skill damage. Missing routes export blank values and display as
unavailable; when no shown result has a route, the skill metric is left out
instead. A calculated route whose damage is zero retains that zero.

### Numerical contract and identity

Damage ranking evaluates loaded binary coefficients exactly. Status scaling uses
the existing `f32` operation sequence and gameplay floors; its completed value is
then represented exactly in ranking. Display values are rounded afterward. This prevents
intermediate floating-point rounding from changing close winners; it does not
recover original decimal precision or establish in-game accuracy. The
[mathematical contract](design/optimizer-math.md#numerical-contract) defines the
arithmetic, tie order, and proof obligations.

The current snapshot model is `aow-routes-effects-v9`; runtime results and caches
use `aow-routes-effects-v9/exact-v3`. The bundled datasets are `vanilla-1.17.2-r2` and
`convergence-3.0.3.0-r5`, written by extractor `phase1-python-v15-f32-shortest-floats`.
Every snapshot float is the shortest decimal that parses to the `f32` nearest the
extracted value, so loaded coefficients are exactly those `f32` values.
The loader rejects a manifest recording any other model or extractor version.
Storage schema and calculation semantics are
separate versions. The [extraction guide](../tools/phase1/README.md#snapshot-contract)
owns the storage format and regeneration requirements. Incompatible saved results
must be recalculated; reusable saved inputs are retained.

The former floating-point canonical-tie counterexample is now checked by
`exact_dp_matches_exhaustive_on_the_former_f32_counterexample`, which requires
agreement on both the complete exact key and combat stats.
`exact_completion_preserves_sub_ulp_order` checks ordering across completion;
the separate all-five-stat oracle checks active-stat relevance. These regressions
live in the [optimizer tests](../core/er_optimizer_core/src/optimizer/tests.rs).
They establish implementation agreement for their fixtures, not gameplay fidelity.

### Search requirements

A ranked search can require a minimum for each loadout. Each requirement is exact
under the scoring contract above, or the search is rejected; none changes the
ranking key, tie order or model identity, and a search without requirements returns
exactly the rows it returned before they existed.

| Requirement | How it applies |
| --- | --- |
| Minimum bleed buildup | Compared with the exact modeled buildup, before display rounding. Bleed reads stats only through ARC, so each weapon, upgrade and skill gets the lowest ARC that reaches the minimum; that ARC becomes a stat minimum for the loadout before ranking and top-K. Each row is therefore its loadout's best allocation with enough bleed, and a loadout that cannot reach it within the budget is left out. Where bleed could fall as ARC rises, the search is rejected rather than approximated. Needs a profile with status-buildup data. |
| Minimum total AR | Accepted with **Max AR** only, where rows are ranked by total AR, so rows below the minimum are exactly the tail of the ranking. Any other objective is rejected with "Minimum AR is available with Max AR". |
| Minimum stance | One move (light, heavy, charged heavy, jumping light or jumping heavy) held one- or two-handed. Filters weapons before the search by their listed stance damage; a weapon that lists no value for that move fails. |

Listed stance damage comes from the stance display text in the snapshot's
`weapons.csv` and is the total with every contact landing: `"5 + 5"` is 10, a parenthesized note after a
number (`"8 (12 Far)"`) is ignored, and a contact written wholly in parentheses
(`"(10 Bullet)"`) counts its number. It is stored in thousandths, does not depend on
stats or upgrade, and is reported per move and handedness on every ranked row. A
requirement allows at most three decimal places.

Requirements choose which loadouts rank. Compare, Paths, Affinity Watch and other
views that analyze one chosen loadout do not apply them.

## Vanilla

The bundled snapshot targets **Elden Ring 1.17.2** (regulation 1.17.3). That patch's
Piquebone arrow changes touch only projectile attack links, which no extracted table
holds, so every extracted table is byte-identical to 1.17; motion data still comes from the
App Ver. 1.17 workbook. Objectives are **Max AR**,
**Max Physical AR**, **Max bleed buildup** (most bleed buildup; AR breaks ties), **AoW First Hit**, and
**AoW Sequence**. The two skill objectives model PvE damage.

- Starting class, current stats, level, minimums, exact locks, and weapon
  requirements constrain the stat budget. Requirements are hard limits: the game
  lets a weapon be used below them with a scaling penalty, but the optimizer never
  ranks such a build. Idus Knight and Heavy Knight are offered from game version
  1.17 and marked "(Tarnished Pack)", since they come with that paid pack.
- Upgrade searches use either exact caps or every available level from `+0` to
  the caps. Standard and Somber paths have separate caps; a weapon's actual
  reinforcement series can end earlier.
- Resolved handling controls the Strength bonus for AR and requirements, including
  paired-weapon exceptions. Each skill attack independently determines whether it
  uses that bonus for scaling.
- Selecting a weapon starts with its native skill. Changeable weapons also offer
  **Automatic (best legal skill)**. Transferable Ashes must satisfy mounting,
  weapon-type, and affinity permissions. Native skills use their separate rules;
  an absent localized name does not discard a known native ID.
- Supported Scadutree Blessing scaling is optional. Frostbite, Scarlet Rot, and
  Death Blight do not scale with attributes; reinforcement and explicit supported
  skill additions still apply.

### Skill damage and effects

Routes resolve weapon-motion and fixed/projectile components, per-hit scaling,
status motion values, supported weapon-buff timing, action stamina, and attack
attributes. Unique-weapon attacks are kept separate from transferable versions.
A transferable skill restricted to a weapon family still owns its attacks;
Wing Stance on Milady is not an Impaling Thrust variant. Routes with explicit
one-handed and two-handed alternatives must match the weapon's resolved handling.
Skills with a single forced animation keep that animation's scaling rules.
Repeated contacts explicitly marked in the source workbook, plus Glintblade
Phalanx's four independently hitting blades, count once per contact. First-hit
damage stays one contact, and stamina is charged once per action. Charge variants,
including Carian Grandeur's two charged levels, and the one-to-three Thundercloud
Form loops are separate routes. Glintstone Dart's thrust can follow either charge
state. Near and far projectile phases are alternatives, not extra contacts in one
route. These sequence totals assume all modeled contacts land; overlapping bullet
hitboxes are not automatically multiplied by their raw spawn count.
Stance damage includes both `weapon base poise * poise MV / 100` and the attack's
fixed `atkSuperArmor` term, for each contact.
Stamina retains the source action maximum; repeated contact counts alone do not
establish whether held loops consume stamina per tick. Those loop costs are not
independently verified.
Weapon-specific attack-element overrides and influence rates apply to each
component. Negative influence corrections select the strongest penalty instead
of adding positive contributions to it.

The following special cases depend on raw attack provenance:

| Skill | Current interpretation |
| --- | --- |
| Carian Retaliation | Vanilla sword bullets `300000682` and `300000683` use fixed base 270, independent of stats and upgrades |
| Ice Lightning Sword | Bullet attacks retain the 149 lightning and 69 Water AoE bases even without `is_add_base_atk` |
| Lifesteal Fist | Grab rows marked by raw throw flag `2` receive the weapon's critical multiplier; initial contact rows do not |

Carian Retaliation's numeric 270 comes from the raw parameters. The
[official Patch 1.04 notes](https://en.bandainamcoent.eu/elden-ring/news/elden-ring-patch-notes-104)
support removal of weapon/status scaling, not that numeric value, and whether the
270 stays fixed at every upgrade is not confirmed. The Ice Lightning Sword bases are
raw parameter values; that the game applies them to the player's bullets rests on the
community motion workbook. Katar, Pata and Raptor Talons carry a 110% critical
multiplier in the data, and the app applies it to Lifesteal Fist's grab rows; no
primary source confirms the game does. None of these cases is measured in game.

One weapon exception applies to status: the Vanilla Occult Fingerprint Stone
Shield (weapon `32131200`) gets no Madness buildup, although its passive parameters
list 70, as the Standard version's do. This follows the pinned 1.17 reference
calculator, whose only support for it is a comment in its source.

Chilling Mist and Poisonous Mist retain separate weapon/on-hit effect records,
but their overlapping status increments remain unmodeled: available sources
conflict on engine correction and stacking. They show warnings in AR results and
are excluded from skill-damage objectives. No combined +90 status buff is claimed.

Unsupported conditional effects present in the extracted effect graph carry
explicit warnings. Skills with unsupported effects on evaluated attack rows cannot
compete in skill-damage objectives. Choosing an exhaustive evaluator does not implement a missing effect;
`PerHitAttackPower` remains unsupported. It is the one exception to that rule:
Ash choices whose rows carry it are skipped for every objective, Max AR included,
because each objective scores the chosen Ash's route.

The effect graph is not exhaustive: War Cry and Barbaric Roar's attack-power
self-buffs are not currently modeled or individually flagged. Their altered
heavy-attack routes do not establish fully buffed in-game damage; the buff amount
and its engine application still require verification.

## Convergence

The **Convergence 3.0.3.0** profile is experimental and independent of Vanilla.
The mod is built on game version 1.17.1. Its snapshot, `convergence-3.0.3.0-r5`, is
extracted from the mod's own regulation. A version-bound reference checks weapon availability, base attack,
requirements, raw scaling, affinities, base status, and the attack-element and
correction-curve IDs each weapon uses. The pinned
[T. Clark calculator](#checking-model-coverage), run on data its own build script
produces from the same mod files, agrees with every sampled weapon AR and status
value. Neither check is an
in-game measurement.

| Capability | Behavior |
| --- | --- |
| Character | The mod's 29 starting classes and Rune Levels, from `CharaInitParam` rows listed by the character-creation menu, plus exact **Custom stats** |
| Upgrades | One reinforcement path, `+0` through `+15`; a weapon counts as Somber when its first upgrade costs a Somber Smithing Stone, since the mod puts some Smithing Stone weapons on Somber upgrade types |
| Scaling | Extended `S+`/`S++` grades; optional Scadutree Blessing, as in Vanilla |
| Status | Fixed across stats and upgrades, as the data defines it |
| AoW damage | **AoW First Hit** and **AoW Sequence** from the mod's skill animations; 94 of 122 Ashes of War resolve damage (21 are utility-only and 7 have no skill-animation rows: No Skill plus 6 bow skills) |
| Attack poise | Up to ten normal moves from the mod's animations: all ten on most weapons, fewer on bows, seals and staves, none on crossbows, greatbows and ballistae |
| Ammunition AR | Unavailable: the regulation alone does not define it |
| Class optimization / Compare / Paths / Affinity Watch | Available with a class; unavailable with Custom stats |

**Custom stats** evaluates the entered stats exactly: its level is the
eight-stat total, up to `8 × 99`, not a Rune Level, and every combat stat is
locked to its entered value. Builds saved with it keep that budget. With a class,
the level is a Rune Level, capped at 713 in both profiles. Vanilla offers only its
own classes.

What the regulation shows, and how the profile uses it:

- **Attack elements.** Almost every Convergence weapon omits
  `attackElementCorrectId` and takes the param default, row `16000` ("Universal
  Scaling"), in which every attribute can scale every damage type. One uses row
  `10000`. Row `0` is not used by any player weapon and is kept as raw data.
- **Status.** The status correction curves default to curve `28`, which is zero
  at every attribute value, so Arcane adds nothing to bleed, poison, sleep, or
  madness even on affinities with Arcane scaling. No player reinforcement type
  carries status upgrade offsets. Release validation fails if the profile's
  fixed-status rule ever disagrees with these tables.
- **Scaling grades.** `MenuValueTableParam` adds `S++` from a 225% and `S+` from a
  200% scaling value above the Vanilla grades, which keep their thresholds.
- **Classes.** Each class's level equals its attribute total minus 79, the same
  Rune Level rule as Vanilla. Class names are the mod's own menu text, as the
  character-creation screen shows them, such as **Stormcaller** and **Retainer (Alt)**.
  Builds saved under the earlier data names, such as Storm Caller, load with the new names.
- **Level sync.** `levelSyncCorrectId` has the same values and distribution as in
  Vanilla, where it only applies to multiplayer level sync, so it is not applied
  as a player AR multiplier.
- **Ash legality** follows the raw mounting, weapon-type, and affinity permissions;
  the exhaustive raw-data check below covers every pair.
- **Scadutree Blessing.** SpEffects `20000100` through `20000120` and the fragment
  items match Vanilla's, so the blessing stays an option with the same multipliers.
- **AoW damage** needs the attacks each skill performs. `SwordArtsParam` holds no
  attack IDs; skills reach `BehaviorParam_PC` and `AtkParam_Pc` only through
  animation events (TAE) in the mod's character files and the skill category logic
  in its hks script. The Vanilla routes come from a workbook keyed to Vanilla attack
  IDs and cannot be reused. The
  [skill animation extractor](../tools/phase1/README.md#skill-animations) reads
  the mod's own files instead; the table above gives its coverage. Routes follow the
  hks combo chains, R1/R2 exits, charge cancels, and bounded one-loop hold routes.
  Homing-phalanx volleys whose blades spawn independently without a shared hit list
  count each blade (`hit_count`), while overlapping or timed bullet chains count once
  per animation. Weapons whose AoW hits differ from their weapon type's majority keep
  their exact hits through `aow_weapon_overrides.csv` instead of falling back to the
  type's rows. Transferable persistent weapon buffs resolve from
  [`aow_persistent_effect_roots_convergence.csv`](../tools/phase1/aow_persistent_effect_roots_convergence.csv),
  with Chilling Mist and Poisonous Mist keeping the same overlapping-status exclusion as
  Vanilla. Bow skills, which resolve
  through the equipped arrow, and remaining unmatched events stay unmodeled and are
  listed in `skill_animation_exclusions.csv`.
- **War Cry, Barbaric Roar, and weapon-buffed heavies** score the buffed heavy attacks
  the hks selects, as in Vanilla. Routes start at the first heavy, and self-buff
  attack multipliers are not applied.
- **Attack poise** is `saWeaponDamage` and each move's first contacts, read from the same
  animations. Weapon base poise now also counts toward skill hits' stance damage.
- **Checking against Vanilla.** Vanilla's animation files sit in the game's encrypted
  archives, but [`compare_skill_animations.py`](../tools/phase1/compare_skill_animations.py)
  can run the extractor on Vanilla's regulation through the mod's animations and compare
  with the independent Vanilla workbook. 72 of 87 Ashes have identical damaging attacks
  and 941 of 956 workbook attacks are found; the missing attacks that were traced by hand
  are no longer reached by the mod's animations. 300 of 359 workbook routes have the same
  hits as a route here, and every workbook skill has at least one extracted route; the rest
  differ partly because the workbook joins alternatives into one route. First-contact poise
  agrees for 97.9-99.9% of weapons on each of the ten moves. That covers what the mod left
  unchanged, not the mod's own new skills, and none of it is an in-game measurement.
- **Ammunition.** Convergence bows list the same base attack for all five damage
  types, and each arrow's `AtkParam_Pc` row keeps only its own element. A bow-only
  AR would add damage the bow never deals, and combining bow and arrow needs the
  shot animation's attack and the engine's combination rule, neither of which the
  regulation defines.

Missing tables or class rules are never filled with Vanilla data.

## Known reference differences

The pinned [T. Clark 1.17 calculator](https://github.com/ThomasJClark/elden-ring-weapon-calculator/tree/b8a1cf8847fe67aacc7f8fcb038a9cfd6725f19a)
uses JavaScript floating-point arithmetic and a small offset before truncating
display values. Its live 1.17 calculator and [Tarnished.dev](https://www.tarnished.dev/weapon-calculator)
both display the reference values below. The Bloodfiend's Fork (Keen) boundary
disagreements in both handling modes were fixed in `exact-v2`, and the current
`exact-v3` scoring still matches:

| Upgrade / Arcane | Current production floor | Reference floor |
| --- | ---: | ---: |
| `+7` / 45 | 62 | 62 |
| `+25` / 50 | 68 | 68 |

These are reference-backed arithmetic checks, not live in-game measurements.
The two sites' implementation and data independence is unverified. The corrected
status operation sequence needs no epsilon; damage and optimizer accumulation
remain exact. Complex skill comparisons still have limits in source coverage and
engine semantics; see the dated
[verification results](release-notes/v0.14.0.md#verification).

In particular, raw attack-point status corrections and overlapping SpEffect
payloads do not yet have an independent engine oracle. Their correction flag
alone does not justify multiplying all hit effects by the point MV: some frost
and bleed bullet effects have a zero point MV. Per-hit status totals are modeled
estimates; no current check certifies those stacking/rounding mechanics.

## Checking model coverage

Profile capabilities describe which calculations a dataset offers; they do not
certify every weapon or skill. **Model coverage and assumptions**, under Build
Detail's **More details**, explains these limits next to the selected build's
model assumptions; for Convergence, the **Experimental model** label in
the header opens the same notes. Older saved capability filters remain active
until removed using **Remove saved profile filters** under **More options**;
excluding a supported capability excludes all results in that profile.

Run a seeded weapon AR/base-status comparison from the repository root:

```powershell
python tools/phase4/validate_external_calculator.py --count 100 --seed 20260918
python tools/phase4/validate_external_calculator.py --profile convergence --count 100 --seed 20260918
```

The runner uses pinned T. Clark source/data, the installed frontend TypeScript
compiler, and the current Rust evaluator. The pinned commit publishes
no Convergence data past 3.0.0.1, so its own `src/buildData.ts` was run on the
3.0.3.0 mod files; the output is tracked, hash-pinned, in `data/reference/tclark/`.
Its calculator has no Convergence-specific AR or status branch. Bows are left out of the Convergence comparison with the rest of
the ammunition model. Each sampled configuration covers zero,
random, and maximum upgrades in both handling modes. Use another seed for new
cases. To cover every named weapon, pass a `--count` equal to the number of usable
upstream weapon names (487 at the pinned commit); a larger count fails and reports
how many are available. Every Vanilla run also includes the
32 known Bloodfiend's Fork boundary cases across eight affinities. Optional `--report` and `--csv`
paths retain results. AR tolerance is 0.001 per component; status is compared
after integer flooring. This also checks selected-skill identity, not complex
projectile formulas, buff stacking, or damage after enemy defenses.

To check every candidate weapon/Ash pair against raw permissions and evaluate
all legal transferable/native configurations at upgrade endpoints in both
handling modes:

```powershell
python tools/phase4/validate_external_calculator.py --exhaustive `
  --vanilla-raw-dir <vanilla-regulation-directory> `
  --convergence-raw-dir <convergence-regulation-directory> `
  --paramdex-dir <paramdex-definitions-directory>
```

Replace the angle-bracket arguments with local raw-input directories from the
[extraction workflow](../tools/phase1/README.md). This checks legal and rejected
pairs from raw Gem permissions and finite production evaluation. It does not
independently verify the numeric formulas. Raw inputs remain local, and
unsupported profile capabilities remain explicit exclusions.
