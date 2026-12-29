# Extracting game data

Use the profile-aware dump command to regenerate a runtime snapshot from local
game inputs. This guide covers the inputs, storage contract, normalization, and
staging rules. Bundled WitchyBND binaries stay out of this folder so the
repository remains lean and publishable.

**Navigation:** [Home](../../README.md) · [Optimizer overview](../../docs/design/optimizer-overview.md) ·
[Optimizer math](../../docs/design/optimizer-math.md) · [Runtime invariants](../../docs/architecture/runtime-invariants.md) ·
[Model reference](../../docs/model-reference.md)

**Find a task:** [Regenerate a snapshot](#example) · [Check the storage contract](#snapshot-contract) ·
[Understand normalized fields](#normalization-and-indexing) · [Read skill animations](#skill-animations) ·
[Inspect staging](#extraction-work-directories)

`phase1_dump.py` is the supported profile-aware snapshot entry point. It extracts numeric
PARAM relationships, profile-supported attacks and routes, effects, passives, and
coverage diagnostics into a sibling staging directory; validates hashes and file
sets; then promotes files with `manifest.json` last. A runtime loader can never
accept a partially promoted snapshot.

## Snapshot contract

The current storage schema is **7**. It adds `aow_weapon_overrides.csv` for exact
per-weapon AoW variant selection (header-only in Vanilla, populated for Convergence
weapons whose resolved skill hits differ from their weapon type's majority), requires
fixed attack stance damage in `aow_attack_data.csv.poise_base` and
`native_skill_attack_data.csv.poise_base`, and requires positive integer contact counts
in `aow_route_assignments.csv.hit_count`.
It retains explicit Ash mounting permission
in `weapons.csv.can_change_aow` and compatible affinity/type lists in `aow.csv`.
The extractor no longer emits `aow_weapon_compat.csv`; legality is derived from
those compact fields. Runtime manifests list 13 shared tables. A profile other
than Vanilla that declares class budgets also lists `classes.csv`, its
character-creation class catalog; Vanilla's classes are built into the runtime.

The table list, schema, model and extractor versions, the class catalog file and level
offset, and each profile's id and folder are written once, in
[`data/profile-facts.json`](../../data/profile-facts.json). The core's build script and
the Python tools both read it. A new profile needs an entry there and a
`ProfileDefinition` in `profiles.py`.

The manifest records the snapshot model identity; the runtime adds the numerical
contract to scoring and cache identities. Current identities and coverage are
listed in the [model reference](../../docs/model-reference.md).
The extractor records `phase1-python-v15-f32-shortest-floats` for its current
output. When the extracted content changes for the same game or mod version, the
dataset version gains a revision suffix (`-r2`, `-r3`, …); never relabel an existing
snapshot instead.

Regenerate older snapshots with this extractor. Both runtime and Python validation
reject schema 6 and earlier before attempting to use their incompatible tables. Do not merely
edit an old manifest's version number. Dataset/game versions do not change when
only the storage contract changes; source hashes remain tied to the original inputs.

## Required inputs

- A profile-specific `regulation.bin` whose SHA-256 matches the hash pinned in
  `profiles.py`; any other file fails extraction.
- A local WitchyBND executable. Without `--witchybnd`, extraction looks for
  exactly one `data/raw/WitchyBND-*/WitchyBND.exe` and fails on none or several.
- The Paramdex files shipped with that WitchyBND (`Assets/Paramdex/ER/`): `Defs`
  layouts, `Meta/EquipParamWeapon.xml` and, unless FMG XML overrides are given,
  `Names/EquipParamWeapon.txt` and `Names/SwordArtsParam.txt`.
- For profiles with skill routes or workbook weapon data (Vanilla), the tracked
  motion workbook `ER - Motion Values and Attack Data (App Ver. 1.17).xlsx` in
  the output folder or `data/phase1/`.
- Convergence: base and DLC1 `WeaponName`/`ArtsName` FMG XML tables, serialized with
  WitchyBND from the mod's `msg/engus/item_dlc02.msgbnd.dcx`. The file name says which
  is which: `<table>.fmg.xml` is the base table and `<table>_dlc01.fmg.xml` the DLC1
  table, recorded as the `…Base` and `…Dlc01` manifest sources; any other name fails
  extraction. Authoritative FMG names are merged by ID; conflicts fail extraction. A
  table may list an ID twice only with the same text (Convergence 3.0.3.0's
  `WeaponName.fmg.xml` does once). Guarded PARAM labels fill only mod-added player
  rows that have no FMG entry, including alternate forms.
- Convergence: `data/raw/Conv/version.txt`, the mod's own version file. Its version
  must equal the profile's mod version, and it is recorded as the `modVersion` source.
- Convergence: `data/raw/Conv/GR_MenuText.fmg.xml`, the class names the game shows,
  serialized with WitchyBND from `GR_MenuText.fmg` in the mod's
  `msg/engus/menu_dlc02.msgbnd.dcx`. The path is fixed in `profiles.py`.
- Convergence: the tracked `data/reference/convergence-3.0.3.0-weapons.json`
  availability/model reference. Normal extraction fails closed if it is absent or
  bound to a different profile version.
- Convergence AoW damage and routes: the mod's
  `chr/c0000.anibnd.dcx`, `action/script/c0000.hks` and
  `action/script/modules/vanilla/CommonIncludes.hks`, copied into `data/raw/Conv/`.
  They replace the Vanilla workbook; see [Skill animations](#skill-animations).

## Example

```powershell
python tools/phase1/phase1_dump.py `
  --profile vanilla `
  --regulation data/raw/Vanilla/regulation.bin `
  --witchybnd data/raw/WitchyBND-3.0.1.0-win-x64/WitchyBND.exe `
  --output data/phase1
```

```powershell
python tools/phase1/phase1_dump.py `
  --profile convergence `
  --regulation data/raw/Conv/regulation.bin `
  --weapon-name-xml data/raw/Conv/WeaponName.fmg.xml `
  --weapon-name-xml data/raw/Conv/WeaponName_dlc01.fmg.xml `
  --arts-name-xml data/raw/Conv/ArtsName.fmg.xml `
  --arts-name-xml data/raw/Conv/ArtsName_dlc01.fmg.xml `
  --profile-version-file data/raw/Conv/version.txt `
  --witchybnd data/raw/WitchyBND-3.0.1.0-win-x64/WitchyBND.exe `
  --output data/profiles/convergence
```

Raw regulation, WitchyBND, and FMG inputs stay under ignored `data/raw/`. Only the
derived CSV snapshots and their source hashes are committed. The manifest records
the regulation, the WitchyBND executable and every Paramdex file used (`witchybnd`
and `paramdex*` sources), plus the workbook and FMG tables when used; manifest
validation fails for any profile whose manifest lacks the regulation, WitchyBND, the
Paramdex layouts or a weapon and skill name source. Profile
capabilities may leave unsupported tables schema-only; extraction never copies rows
from another profile.

The extractor trusts its inputs: they are the owner's own game files, the WitchyBND
build they chose, and tracked repository files. Python's XML parser does not resolve
external entities, and the extractor refuses any XML file over 128 MiB and any
workbook part over 64 MiB before reading it. These caps only stop a wrong or hostile
file from exhausting memory; they do not make untrusted inputs safe to extract.

The selected profile definition owns gameplay rules that cannot be inferred safely from
Vanilla defaults. Extraction materializes those rules explicitly, filters exact legal
configuration IDs where a profile supplies an availability reference, and validates all
common modeled fields and status families against the offline version-bound reference.
See the [model reference](../../docs/model-reference.md) for current profile rules and
coverage.

Without `--refresh`, `python tools/phase4/convergence_reference.py` validates a
snapshot against the tracked reference; release validation requires the exact match.

### New Convergence version

The reference comes from T. Clark's calculator data. That project publishes nothing
past Convergence 3.0.0.1, so its own data build is run on the mod files at the commit
pinned in `tools/phase4/validate_external_calculator.py`:

1. Check out that commit, install its `debug`, `dotenv` and `fast-xml-parser`
   versions from its `yarn.lock`, point `buildData.env` at WitchyBND and the mod's
   `mod/` folder, and run
   `node src/buildData.ts convergence <out>/regulation-convergence-v<version>.js`
   (the output name selects the mod). Copy the file to `data/reference/tclark/` and
   set its path and SHA-256 in the Convergence entry of `REFERENCE_PROFILES`.
2. Update the Convergence profile in `profiles.py` (versions, regulation hash,
   reference path), then extract an unfiltered candidate, which keeps every player
   weapon row and never replaces the runtime snapshot:
   `python tools/phase1/phase1_dump.py --profile convergence --availability-candidate --output <scratch>`.
3. Build the reference from it:
   `python tools/phase4/convergence_reference.py --refresh --snapshot <scratch>`.
   Every row of the calculator data except `Unarmed` must match exactly one candidate
   row by its modeled stats; names and our slot affinity only break ties.
4. Run the normal extraction, then
   `python tools/phase4/validate_external_calculator.py --profile convergence --count 100 --seed 20260918`.
5. Run `python tools/phase4/validate_phase4.py`. It hard-codes checks tied to this mod
   version, which a new version can legitimately break: player weapon 10200000
   (Galvanic Culling Blade [Twinblade], scaling with STR, DEX and INT), the absent
   internal form 10205000, the Dueling Shield's full infusion set, the fixed Standard
   Carian Thrusting Shield, and the exact Ash of War coverage counts in
   `SKILL_ANIMATION_AOW_COVERAGE`. Confirm each change in the mod's own data before
   updating these checks; update the coverage count in the
   [model reference](../../docs/model-reference.md) with them.

Run against 3.0.0.1 inputs, steps 2 and 3 reproduce the 3.0.0.1 reference exactly,
and the data build reproduces the published 3.0.0.1 file except for display names.

## Normalization and indexing

- Integer fields must be integral, and numeric fields must be finite. Every weapon
  model field is required: an omitted value takes its declared XML default, and a
  field with neither fails extraction. Intentional optional-field defaults remain
  explicit in the extractor. In Convergence this sets `attackElementCorrectId` to
  `16000` for all but one weapon and the four status correction curves to `28` for
  every weapon.
- `classes.csv` lists the character-creation classes in menu order:
  `BaseChrSelectMenuParam` rows outside the network test, each pointing at its
  `CharaInitParam` class row. Each name is the profile's menu text for the row's
  `textId`, never a Paramdex label, which describes Vanilla.
  Extraction fails if a menu preview row disagrees with its class, an attribute
  is outside 1..99, a name is missing or repeated, or `soulLv` is not the eight-
  attribute total minus 79.
- PARAM label fallbacks drop the mod author's `[Conv]` and `NEW - ` markers.
- Runtime CSV loading rejects duplicate trimmed headers and duplicate keys in every
  keyed table, including weapon, Ash, reinforcement, curve, attack-element, passive,
  skill attack and route assignment tables, rather than overwriting or
  double-counting rows.
- `weapons.csv` scaling columns (`str_scaling`, `dex_scaling`, `int_scaling`, `fai_scaling`, `arc_scaling`) are normalized to `0.0..1.0` by dividing raw weapon param values by `100.0`.
- `weapons.csv` includes AoW-filtering type fields:
  - `weapon_type_id`: raw `wepType` numeric value from `EquipParamWeapon`.
  - `weapon_type_name`: display name from Paramdex `WEP_TYPE` enum.
  - `weapon_type_keys`: pipe-delimited keys that directly match `aow.csv.valid_weapon_types` tokens.
  - `can_change_aow`: true only when raw `gemMountType` is 2, resolving the XML field default when omitted. Independent of `disable_gem_attr`, which restricts infusion, not Ash mounting.
- `calc_correct.csv` multipliers are normalized to `0.0..1.0` (`growth / 100.0`).
- `reinforce.csv` damage/scaling multipliers are emitted as raw multipliers from `ReinforceParamWeapon` (for example `1.058`), with no additional normalization.
- `weapons.csv` `is_somber` follows the profile. Vanilla keeps its list of Somber reinforce types. Convergence mixes Smithing and Somber weapons inside one reinforce type, so it decides `is_somber` from the stone the first upgrade costs: `EquipParamWeapon.materialSetId` plus `ReinforceParamWeapon[type+1].materialSetId` selects the `EquipMtrlSetParam` row, and the weapon is Somber when that row's first material is goods 10160 (Somber Smithing Stone [1]). Weapons with no level-1 reinforce row are unupgradeable and stay Standard; a missing material row fails extraction. The manifest records the `EquipMtrlSetParam` Paramdex definition.
- `calc_correct.csv` holds only the curves the emitted weapons reference, pre-expanded through each curve's final stage point and at least effective Strength 148 (`floor(99 * 1.5)`):
  - `stat_value=0` is always written as `multiplier=0.0` and is reserved.
  - Runtime lookup convention is direct indexing: stat values map to matching indices.
  - No `-1` offset is used for curve lookup.
  - Authored curves that extend farther (currently through `150`) retain that full range.
  - Missing curve ids and missing stat cells remain missing at runtime; the loader rejects duplicate `(curve_id, stat_value)` rows rather than silently filling or overwriting them.
  - Expansion uses segmented exponent handling:
    - if `adjPt > 0`: `ratio_curve = ratio ** adjPt`
    - if `adjPt < 0`: `ratio_curve = 1 - (1 - ratio) ** (-adjPt)`
    - if `adjPt == 0`: `ratio_curve = ratio`
- `aow.csv` status extraction uses only passive effect fields (`spEffectId0`, `spEffectId1`).
  - `spEffectId_forAtk*` fields are ignored (they are attack-hit effects for active skill execution).
  - Native-only placeholder gems (missing real sort ID or icon) are excluded before collapsing duplicate rows per `swordArtsParamId`. Native weapon skills remain available separately.
  - Gem XML rows inherit their declared field defaults before compatibility extraction; defaults are profile-specific.
  - `valid_affinities` lists profile affinity names permitted by the gem's `configurableWepAttrNN` flags. Together with mounting permission and weapon types, this is the sole runtime compatibility rule; no per-pair matrix is generated or loaded.
  - Infused weapons may retain their native skill only when the skill is a compatible transferable Ash; native-only skills remain available on Standard weapons.
  - `valid_weapon_types` is pipe-delimited and intended to be matched against `weapon_type_keys`.
- `aow_attack_data.csv` and `native_skill_attack_data.csv` include the required
  `is_bullet_attack` and `is_throw_attack` fields. The former is derived from raw
  `Bullet.param.atkId_Bullet` IDs; the latter is derived from raw throw flag `2`.
  Fixed projectile/raw components remain distinct from `is_add_base_atk` rows, and
  throw-only weapon critical multipliers remain distinct from initial contact rows.
- `poise_base` preserves the workbook's raw `AtkSuperArmor` fixed stance term;
  `poise_mv` preserves `atkSuperArmorCorrection`. Both contribute per contact.
  Route counts preserve explicit workbook `(Nx)` annotations. Glintblade Phalanx's
  four contacts are separately bound to attack `300200867` / Bullet `2300`, and
  extraction checks its source spawn count. Raw `numShoot` is not a universal
  damage multiplier: overlapping/fan-shaped hitboxes may share one hit event.
- Numbered charge levels remain mutually exclusive routes. Glintstone Dart's
  shared follow-up is bound to its skill/attack IDs and checked against the
  workbook name before inclusion after either charge. Near/far projectile
  alternatives use numeric Bullet provenance rather than the presence of
  `Bullet` in a display name.
- The `weapons.csv` `critical_damage_percent` field preserves the source weapon
  critical multiplier used by throw rows. Row-specific application and current
  corrections are documented in the [model reference](../../docs/model-reference.md).
- The workbook's `Unique Skill Weapon` column also names restricted transferable
  Ash hosts. Rows with a known Ash name on a changeable weapon whose native skill
  is transferable keep that Ash's identity and use the transferable attack table.
  Native-only versions retain their weapon-bound IDs and remain separate even
  when their displayed skill names overlap with transferable Ashes.
- Persistent weapon and linked on-hit effects remain separate records. Unsupported
  overlapping status increments must not be added together as an ordinary buff; current
  coverage and correction notes are documented in the [model reference](../../docs/model-reference.md).
- Compatibility validation uses the same permission fields rather than a retained
  pair table.
- Every float column is written as the shortest positional decimal that parses to the
  `f32` nearest the extracted value (at most nine significant digits, `-0` as `0`,
  non-finite values rejected). The runtime reads floats as `f32`, so this text carries
  exactly the loaded value.
- Generated CSV and manifest JSON files use canonical LF line endings so snapshots hash identically across supported hosts.

## Skill animations

`extract_skill_animations.py` builds the AoW attack, route and coverage tables for a
profile that names skill animation sources instead of using the workbook. Each skill
follows the chain the game uses:

1. `SwordArtsParam.swordArtsTypeNew` selects TAE section `a(600 + type)` in the
   anibnd, which WitchyBND unpacks; the extractor reads the 64-bit TAE files itself.
2. The hks `GetSwordArtsDiffCategory` and the right-hand request choose an animation
   group, `40000 + 100 * group`, from the weapon's `wepmotionCategory`,
   `wepmotionOneHandId`, and resident `SpEffect` overrides. The extractor ports that
   function and parses its `SwordArtsCategory` table; it stops if the script loses a
   ported branch. Branches keyed only on a weapon ID, such as Godwyn's Cragblades,
   apply in script order; an index past the known groups is excluded as
   `unmapped_arts_index`.
3. Each AttackBehavior (type 1), BulletBehavior (type 2), or eligible PC behavior
   event (type 307 attack sub-kinds) names a judge ID.
   Judge `J` reads `BehaviorParam_PC` row
   `max(J / 1000, 1) * 100000000 + variation * 1000 + J % 1000`, trying the weapon's
   `behaviorVariationId`, then its hundreds base, then `0`.
4. That row's `refType` 0 names an `AtkParam_Pc` row; `refType` 1 names a bullet,
   whose `atkId_Bullet` adds a hit, as does each distinct attack along its
   `HitBulletID` and `intervalCreateBulletId` successors. Bullet effect joins stay
   scoped to the specific bullet IDs each hit spawns so shared `atkId_Bullet` rows do
   not pull in unrelated SpEffects.

Slots 5-9 of each ten are Lacking FP versions. TAE SpEffect combo flags (`100050`
through `100055`, `100287`, and charge cancels `100285`/`100286`) drive follow-up
chains and R1/R2 exits, and hold/stance loops emit bounded one-loop routes; every
other full-FP animation with a payload is its own route. Independent homing-phalanx
bullets (multiple shoots, zero angle interval, follow mode, infinite life, positive
homing angle, and no shared hit list) record `hit_count = numShoot`; every other hit
counts once per animation.

The hits most mountable weapons resolve become the untyped AoW rows, and a weapon type
whose own majority differs gets rows named after it. Any mountable weapon whose hits
still differ from its type's majority reuses an identical registered variant when one
exists, or receives a deterministic `override:...` variant mapped in
`aow_weapon_overrides.csv` rather than falling back to its type's rows. A native skill
gets per-weapon rows only when no AoW or weapon-override entry already supplies its
exact hits. `skill_animation_exclusions.csv` lists every hit left out: behaviors with
no row (bow skills resolve through the equipped arrow's variation), missing attack
rows, and skills with no behavior or SpEffect events.

Transferable persistent weapon-buff roots for Convergence live in
`aow_persistent_effect_roots_convergence.csv`, with `SpEffectParam.txt` supplying
effect display names. Acyclic link chains whose root is either a timed HP-burn
effect (`isHpBurnEffect` with positive duration and interval and no
`replaceSpEffectId`) or a plain marker, and whose link children carry no HP change,
direct damage, status buildup, `behaviorId`, or stat/damage/defense/guard/poise/resistance
modifiers, classify as `visual_or_non_gameplay` instead of blocking skill ranking.

Three kinds of hit come from outside the skill's own animations. Bullets spawned by
`intervalCreateBulletId` count once, and an overlapping volley counts once per
animation, as the Vanilla workbook lists them. War Cry, Barbaric Roar, Shield Strike,
and weapon-buffed heavy skills play moves from the weapon's own section
`a(wepmotionCategory)` (or `a852` for Golden Tempering), which also supplies each
weapon's ten normal moves for the `weapons.csv` poise columns; `base_poise` is
`saWeaponDamage`. Carian Retaliation's parry fires behavior 2140 from an SpEffect. A
skill of type 255 ("No Skill") has no hits.

`compare_skill_animations.py` compares damaging attacks, route hit counts and normal-move
poise with the Vanilla workbook, running the extractor on Vanilla's regulation through the
mod's animations. The workbook has no way to check what only the mod changed.

Coverage is written to `aow_damage_coverage.csv` and
`native_skill_damage_coverage.csv`. Vanilla's native coverage file is keyed by
workbook `sheet_row`; this one is keyed by `weapon_id` and records the TAE section,
animation group and row counts. The three animation and script inputs are pinned by
SHA-256 in `profiles.py`, like the regulation. To inspect the output without writing a snapshot,
run the extractor on a copy of a snapshot folder. It checks the regulation's pinned
SHA-256 and refuses to write into a tracked snapshot folder:

```powershell
python tools/phase1/extract_skill_animations.py <copy-of-snapshot> --raw-dir data/raw/Conv
```

## Extraction work directories

Each invocation unpacks the supplied regulation and serializes its parameters with
the supplied WitchyBND into a fresh child of `--workdir`. Existing XML is never
reused: its presence does not establish source or tool provenance. `--keep-workdir`
retains that child for inspection; otherwise only that invocation's child is removed
after successful snapshot validation. Existing work files are left intact.
Manifest provenance hashes the copied regulation used by that invocation.
