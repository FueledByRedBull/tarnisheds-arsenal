from __future__ import annotations

import argparse
import csv
import json
import math
import sys
from collections import Counter, defaultdict
from pathlib import Path
from typing import Iterable, Mapping

ROOT = Path(__file__).resolve().parents[2]
if str(ROOT) not in sys.path:
    sys.path.insert(0, str(ROOT))

from tools.phase1.extract_motion_workbook import (  # noqa: E402
    MOTION_WORKBOOK_NAME,
    load_weapon_workbook_data,
    move_poise_for_base,
)
from tools.phase1.extract_skill_animations import (  # noqa: E402
    ROUTE_EFFECT_ROLES,
    WEAPON_OVERRIDE_FIELDS,
)
from tools.phase1.phase1_dump import (  # noqa: E402
    CLASS_CATALOG_FILE,
    CLASS_LEVEL_OFFSET,
    CLASS_STAT_FIELDS,
    MAX_EFFECTIVE_STRENGTH,
    WORKBOOK_POISE_FIELDS,
    read_csv_strict as read_csv,
    weapon_series_id,
)
from tools.phase1.profiles import PROFILE_DIRECTORIES, ProfileDefinition, profile_definition  # noqa: E402
from tools.phase1.snapshot_manifest import (  # noqa: E402
    SKILL_ANIMATION_SOURCE,
    SnapshotManifest,
    sha256_file,
    validate_snapshot_manifest,
)
from tools.phase4.aow_effect_validation import ValidationIssue, validate_aow_effect_graph  # noqa: E402
from tools.phase4.convergence_reference import validate_reference  # noqa: E402


DAMAGE_TYPES = ("physical", "magic", "fire", "lightning", "holy")
CURVE_FIELDS = tuple(
    f"curve_id_{name}" for name in (*DAMAGE_TYPES, "poison", "blood", "sleep", "madness")
)
SKILL_ANIMATION_SOURCE_KINDS = {
    SKILL_ANIMATION_SOURCE,
    "skillRequestScript",
    "skillCategoryScript",
    "paramdexDefsBehaviorParam",
    "paramdexDefsSwordArtsParam",
}
# Convergence 3.0.3.0's Ashes of War by skill-animation damage status (122 in all). A new
# mod version that changes these counts must be reviewed and the counts and the model
# reference updated together.
SKILL_ANIMATION_AOW_COVERAGE = {"direct_damage": 94, "missing": 7, "utility_only": 21}
VALID_PHYSICAL_ATTRIBUTES = {
    "standard",
    "strike",
    "slash",
    "pierce",
    "adaptive_primary",
    "adaptive_secondary",
}


def validate_profile_source_provenance(
    manifest: SnapshotManifest,
    profile: ProfileDefinition,
) -> list[ValidationIssue]:
    issues: list[ValidationIssue] = []
    reference_path = profile.weapon_reference_path
    if reference_path is not None:
        record = next(
            (source for source in manifest["sources"] if source.get("kind") == "weaponAvailability"),
            None,
        )
        if record is None:
            issues.append(ValidationIssue("error", "weaponAvailability manifest provenance is missing"))
        else:
            path = (ROOT / reference_path).resolve()
            if not path.is_file():
                issues.append(ValidationIssue("error", f"tracked weapon reference is missing: {path}"))
            else:
                if record.get("size") != path.stat().st_size or record.get("sha256") != sha256_file(path):
                    issues.append(
                        ValidationIssue(
                            "error",
                            "weaponAvailability manifest provenance does not match the tracked reference",
                        )
                    )

    # Vanilla's workbook is a known tracked input. Do not resolve an arbitrary path
    # from the manifest: a changed path would otherwise let an unrelated workbook
    # satisfy the source contract.
    if profile.id == "vanilla":
        workbook_record = next(
            (source for source in manifest["sources"] if source.get("kind") == "workbook"),
            None,
        )
        expected_relative_path = MOTION_WORKBOOK_NAME
        expected_path = ROOT / PROFILE_DIRECTORIES[profile.id] / expected_relative_path
        if workbook_record is None:
            issues.append(ValidationIssue("error", "workbook manifest provenance is missing"))
        elif (
            workbook_record.get("path") != expected_relative_path
            or workbook_record.get("bundled") is not True
        ):
            issues.append(
                ValidationIssue(
                    "error",
                    "workbook manifest provenance does not identify the tracked Vanilla workbook",
                )
            )
        elif not expected_path.is_file():
            issues.append(ValidationIssue("error", f"tracked Vanilla workbook is missing: {expected_path}"))
        else:
            if (
                workbook_record.get("size") != expected_path.stat().st_size
                or workbook_record.get("sha256") != sha256_file(expected_path)
            ):
                issues.append(
                    ValidationIssue(
                        "error",
                        "workbook manifest provenance does not match the tracked Vanilla workbook",
                    )
                )
    return issues


def missing_columns(
    file_name: str, rows: list[dict[str, str]], columns: Iterable[str]
) -> list[ValidationIssue]:
    """Report required columns a table lacks; the strict reader gives every row the same header."""
    missing = sorted(set(columns).difference(rows[0])) if rows else []
    if not missing:
        return []
    return [ValidationIssue("error", f"{file_name} is missing columns: {', '.join(missing)}")]


# Columns the shared weapon checks read; the runtime reads the rest of the header itself.
REQUIRED_WEAPON_COLUMNS = (
    "affinity",
    "can_change_aow",
    "disable_gem_attr",
    "disable_two_hand_bonus",
    "weapon_type_keys",
    "stamina_consumption_rate",
    "physical_attribute_primary",
    "physical_attribute_secondary",
)


def validate_ash_weapon_type_keys(weapons: list[dict[str, str]]) -> list[ValidationIssue]:
    """Every weapon that takes an Ash or an affinity needs the weapon-type keys Ash permissions match."""
    missing_type_keys = [
        row["weapon_id"]
        for row in weapons
        if (row["can_change_aow"] == "1" or row["disable_gem_attr"] == "0")
        and not row["weapon_type_keys"].strip()
    ]
    if not missing_type_keys:
        return []
    return [ValidationIssue("error", f"ashable weapons missing weapon_type_keys: {missing_type_keys[:10]}")]


def max_reinforce_levels(rows: Iterable[dict[str, str]]) -> dict[int, int]:
    out: dict[int, int] = {}
    for row in rows:
        reinforce_type = int(row["reinforce_type"])
        level = int(row["level"])
        out[reinforce_type] = max(out.get(reinforce_type, -1), level)
    return out


def validate_reinforce_levels(
    weapons: list[dict[str, str]], reinforce: Iterable[dict[str, str]]
) -> list[ValidationIssue]:
    """Each reinforce type a weapon uses lists levels 0..max exactly once."""
    levels: dict[int, list[int]] = defaultdict(list)
    for row in reinforce:
        levels[int(row["reinforce_type"])].append(int(row["level"]))
    issues: list[ValidationIssue] = []
    for reinforce_type in sorted({int(row["reinforce_type"]) for row in weapons} & levels.keys()):
        found = sorted(levels[reinforce_type])
        if found != list(range(found[-1] + 1)):
            repeated = sorted({level for level in found if found.count(level) > 1})
            missing = sorted(set(range(found[-1] + 1)) - set(found))
            issues.append(
                ValidationIssue(
                    "error",
                    f"reinforce type {reinforce_type} levels must be 0..{found[-1]} once each: "
                    f"repeated={repeated[:5]} missing={missing[:5]}",
                )
            )
    return issues


def validate_weapon_upgrade_caps(
    weapons: list[dict[str, str]],
    reinforce_max: dict[int, int],
    rules: Mapping[str, object],
) -> list[ValidationIssue]:
    """Per-weapon upgrade path: Somber and Smithing weapons may share a reinforce type.

    A max level of 0 is an unupgradeable weapon, which may still be flagged Somber.
    """
    issues: list[ValidationIssue] = []
    invalid_flags = [
        (row["weapon_id"], row["is_somber"]) for row in weapons if row["is_somber"] not in {"0", "1"}
    ]
    if invalid_flags:
        issues.append(ValidationIssue("error", f"weapons.csv has invalid is_somber flags: {invalid_flags[:5]}"))
    caps = {"1": int(str(rules["somberMaxUpgrade"])), "0": int(str(rules["standardMaxUpgrade"]))}
    mismatched = [
        (row["weapon_id"], row["is_somber"], reinforce_max[int(row["reinforce_type"])])
        for row in weapons
        if row["is_somber"] in caps
        and int(row["reinforce_type"]) in reinforce_max
        and reinforce_max[int(row["reinforce_type"])] not in {0, caps[row["is_somber"]]}
    ]
    if mismatched:
        issues.append(
            ValidationIssue(
                "error",
                f"weapons upgrade past their path's max level (id, is_somber, max level): {mismatched[:5]}",
            )
        )
    return issues


def validate_used_calc_correct_curves(
    rows: Iterable[dict[str, str]], used_curve_ids: set[int]
) -> list[ValidationIssue]:
    curves: dict[int, dict[int, float]] = defaultdict(dict)
    repeated: list[tuple[int, int]] = []
    for row in rows:
        curve_id, stat_value = int(row["curve_id"]), int(row["stat_value"])
        if stat_value in curves[curve_id]:
            repeated.append((curve_id, stat_value))
        curves[curve_id][stat_value] = float(row["multiplier"])

    issues: list[ValidationIssue] = []
    if repeated:
        issues.append(
            ValidationIssue("error", f"calc_correct.csv repeats curve/stat keys: {repeated[:10]}")
        )
    non_monotonic: list[int] = []
    for curve_id in sorted(used_curve_ids):
        curve = curves.get(curve_id, {})
        missing = [
            stat
            for stat in range(MAX_EFFECTIVE_STRENGTH + 1)
            if stat not in curve
        ]
        if missing:
            issues.append(
                ValidationIssue(
                    "error",
                    f"used curve {curve_id} is missing stat values: {missing[:10]}",
                )
            )
            continue
        series = [curve[stat] for stat in range(MAX_EFFECTIVE_STRENGTH + 1)]
        if any(left > right + 1e-9 for left, right in zip(series, series[1:])):
            non_monotonic.append(curve_id)
    if non_monotonic:
        issues.append(
            ValidationIssue(
                "error",
                f"non-monotonic used curves detected: {non_monotonic[:10]}",
            )
        )
    return issues


def validate_weapon_model(
    weapons: list[dict[str, str]],
    calc_correct: list[dict[str, str]],
    reinforce_max: dict[int, int],
) -> list[ValidationIssue]:
    """Profile-neutral weapon checks: base damage, reinforcement, curves, attributes."""
    issues: list[ValidationIssue] = []
    zero_base = [
        row["weapon_id"]
        for row in weapons
        if sum(float(row[f"base_{damage}"]) for damage in DAMAGE_TYPES) == 0.0
    ]
    if zero_base:
        issues.append(ValidationIssue("error", f"weapons with zero base damage: {zero_base[:10]}"))
    missing_types = sorted(
        {int(row["reinforce_type"]) for row in weapons} - reinforce_max.keys()
    )
    if missing_types:
        issues.append(
            ValidationIssue("error", f"weapons reference missing reinforce types: {missing_types[:10]}")
        )
    invalid_attributes = [
        (row["weapon_id"], field, row.get(field))
        for row in weapons
        for field in ("physical_attribute_primary", "physical_attribute_secondary")
        if row.get(field) not in VALID_PHYSICAL_ATTRIBUTES
    ]
    if invalid_attributes:
        issues.append(
            ValidationIssue(
                "error",
                f"weapons.csv has invalid physical attack attributes: {invalid_attributes[:3]}",
            )
        )
    used_curve_ids = {int(row[field]) for row in weapons for field in CURVE_FIELDS}
    issues.extend(validate_used_calc_correct_curves(calc_correct, used_curve_ids))
    return issues


def validate_aow_compatibility(
    weapons: list[dict[str, str]],
    aows: list[dict[str, str]],
    *,
    expected_affinities: set[str] | None = None,
) -> list[ValidationIssue]:
    if any(weapon.get("can_change_aow") not in {"0", "1"} for weapon in weapons):
        return [
            ValidationIssue("error", "weapons.csv has missing or invalid Ash mounting permissions")
        ]
    if any(not aow.get("valid_affinities") or not aow.get("valid_weapon_types") for aow in aows):
        return [ValidationIssue("error", "aow.csv has missing affinity or weapon-type permissions")]
    for ash in aows:
        for field in ("valid_affinities", "valid_weapon_types"):
            tokens = ash[field].split("|")
            if any(not token.strip() or token != token.strip() for token in tokens) or len(tokens) != len(set(tokens)):
                return [ValidationIssue("error", f"aow.csv has malformed {field} permissions")]
        if expected_affinities is not None:
            unknown = sorted(set(ash["valid_affinities"].split("|")) - expected_affinities)
            if unknown:
                return [
                    ValidationIssue(
                        "error",
                        f"aow.csv has unknown affinity permissions for {ash.get('aow_id', '<unknown>')}: {unknown}",
                    )
                ]
    return []


def validate_class_catalog(rows: list[dict[str, str]]) -> list[ValidationIssue]:
    expected_header = ["class_id", "name", "base_level", *(key for key, _ in CLASS_STAT_FIELDS)]
    if not rows or list(rows[0]) != expected_header:
        return [ValidationIssue("error", f"{CLASS_CATALOG_FILE} must have rows with header {expected_header}")]
    names: set[str] = set()
    for row in rows:
        stats = [int(row[key]) for key, _ in CLASS_STAT_FIELDS]
        name = row["name"]
        if (
            not name.strip()
            or name.casefold() in names
            or name.casefold() == "custom stats"
            or any(not 1 <= value <= 99 for value in stats)
            or int(row["base_level"]) != sum(stats) - CLASS_LEVEL_OFFSET
        ):
            return [ValidationIssue("error", f"{CLASS_CATALOG_FILE} has an invalid class row: {row}")]
        names.add(name.casefold())
    return []


def validate_fixed_status_rule(
    weapons: list[dict[str, str]],
    weapon_passives: list[dict[str, str]],
    calc_correct: list[dict[str, str]],
    overlays: list[dict[str, str]],
) -> list[ValidationIssue]:
    """A profile may declare fixed status only when its data cannot scale status."""
    curves: dict[str, list[float]] = defaultdict(list)
    for row in calc_correct:
        curves[row["curve_id"]].append(float(row["multiplier"]))
    zero_curves = {curve_id for curve_id, values in curves.items() if not any(values)}
    passives = {row["weapon_id"]: row for row in weapon_passives}
    scaling = sorted(
        weapon["weapon_id"]
        for weapon in weapons
        if float(weapon["arc_scaling"]) > 0
        and any(
            float(passives[weapon["weapon_id"]][status]) > 0
            and weapon[f"curve_id_{curve}"] not in zero_curves
            for status, curve in (
                ("bleed", "blood"), ("poison", "poison"), ("sleep", "sleep"), ("madness", "madness")
            )
        )
    )
    issues = []
    if scaling:
        issues.append(ValidationIssue(
            "error", f"fixed-status profile has arcane-scaling status weapons: {scaling[:10]}"
        ))
    if overlays:
        issues.append(ValidationIssue("error", "fixed-status profile has upgrade status overlays"))
    return issues


def _read_csv_header(path: Path) -> list[str]:
    with path.open("r", encoding="utf-8", newline="") as handle:
        return list(csv.DictReader(handle).fieldnames or ())


def validate_weapon_overrides(
    overrides: list[dict[str, str]],
    aows: list[dict[str, str]],
    weapons: list[dict[str, str]],
    aow_attack_data: list[dict[str, str]],
    *,
    aow_damage_supported: bool,
    override_headers: Iterable[str] | None = None,
) -> list[ValidationIssue]:
    """Validate aow_weapon_overrides.csv headers, uniqueness, references, and capability gating."""
    expected_fields = set(WEAPON_OVERRIDE_FIELDS)
    if override_headers is not None:
        header_list = list(override_headers)
        header_issues: list[ValidationIssue] = []
        missing = sorted(expected_fields.difference(header_list))
        extra = sorted(set(header_list).difference(expected_fields))
        if missing:
            header_issues.append(
                ValidationIssue(
                    "error",
                    f"aow_weapon_overrides.csv is missing columns: {', '.join(missing)}",
                )
            )
        if extra:
            header_issues.append(
                ValidationIssue(
                    "error",
                    f"aow_weapon_overrides.csv has unexpected columns: {', '.join(extra)}",
                )
            )
        if header_issues:
            return header_issues
    if overrides and not aow_damage_supported:
        return [
            ValidationIssue(
                "error",
                "AoW damage is declared unsupported but aow_weapon_overrides.csv has rows",
            )
        ]
    if not overrides:
        return []
    column_issues = missing_columns("aow_weapon_overrides.csv", overrides, WEAPON_OVERRIDE_FIELDS)
    if column_issues:
        return column_issues
    extra_row_cols = sorted(set(overrides[0]).difference(expected_fields))
    if extra_row_cols:
        return [
            ValidationIssue(
                "error",
                f"aow_weapon_overrides.csv has unexpected columns: {', '.join(extra_row_cols)}",
            )
        ]
    issues: list[ValidationIssue] = []
    seen_keys: set[tuple[str, str]] = set()
    duplicates: list[tuple[str, str]] = []
    aow_ids = {row["aow_id"] for row in aows}
    weapon_ids = {row["weapon_id"] for row in weapons}
    weapon_types = {row["weapon_type_name"] for row in weapons if row.get("weapon_type_name")}
    attack_variants = {(row["aow_id"], row["variant_weapon_type"]) for row in aow_attack_data}
    missing_aows: list[str] = []
    missing_weapons: list[str] = []
    missing_variants: list[tuple[str, str]] = []
    malformed_variants: list[str] = []
    for row in overrides:
        aow_id = row["aow_id"]
        weapon_id = row["weapon_id"]
        variant = row["variant_weapon_type"]
        key = (aow_id, weapon_id)
        if key in seen_keys:
            duplicates.append(key)
        seen_keys.add(key)
        if aow_id not in aow_ids:
            missing_aows.append(aow_id)
        if weapon_id not in weapon_ids:
            missing_weapons.append(weapon_id)
        if (
            variant != ""
            and variant not in weapon_types
            and not (variant.startswith("override:") and bool(variant.removeprefix("override:").strip()))
        ):
            malformed_variants.append(variant)
        if (aow_id, variant) not in attack_variants:
            missing_variants.append((aow_id, variant))
    if duplicates:
        issues.append(
            ValidationIssue(
                "error",
                f"aow_weapon_overrides.csv repeats (aow_id, weapon_id) pairs: {duplicates[:5]}",
            )
        )
    if missing_aows:
        issues.append(
            ValidationIssue(
                "error",
                f"aow_weapon_overrides.csv references unknown aow_id values: {sorted(set(missing_aows))[:5]}",
            )
        )
    if missing_weapons:
        issues.append(
            ValidationIssue(
                "error",
                f"aow_weapon_overrides.csv references unknown weapon_id values: {sorted(set(missing_weapons))[:5]}",
            )
        )
    if malformed_variants:
        issues.append(
            ValidationIssue(
                "error",
                f"aow_weapon_overrides.csv has malformed variant_weapon_type labels: {sorted(set(malformed_variants))[:5]}",
            )
        )
    if missing_variants:
        issues.append(
            ValidationIssue(
                "error",
                f"aow_weapon_overrides.csv references missing (aow_id, variant_weapon_type) rows: "
                f"{sorted(set(missing_variants))[:5]}",
            )
        )
    return issues


def validate_profile_snapshot(data_dir: Path, profile_id: str) -> list[ValidationIssue]:
    """Validate shared contracts and the selected profile's coverage requirements."""
    issues: list[ValidationIssue] = []
    profile = profile_definition(profile_id)
    try:
        manifest = validate_snapshot_manifest(data_dir, profile)
    except (OSError, ValueError, json.JSONDecodeError) as error:
        return [ValidationIssue("error", f"invalid atomic snapshot manifest: {error}")]
    issues.extend(validate_profile_source_provenance(manifest, profile))

    tables = {
        name: read_csv(data_dir / f"{name}.csv")
        for name in (
            "weapons", "reinforce", "calc_correct", "aow", "aow_attack_data",
            "native_skill_attack_data", "aow_route_assignments", "aow_weapon_overrides",
            "attack_element_correct", "attack_element_correct_ext", "weapon_passives",
        )
    }
    weapons = tables["weapons"]
    reinforce = tables["reinforce"]
    calc_correct = tables["calc_correct"]
    aows = tables["aow"]
    aow_attack_data = tables["aow_attack_data"]
    native_skill_attack_data = tables["native_skill_attack_data"]
    aow_route_assignments = tables["aow_route_assignments"]
    aow_weapon_overrides = tables["aow_weapon_overrides"]
    attack_element_correct = tables["attack_element_correct"]
    attack_element_correct_ext = tables["attack_element_correct_ext"]
    weapon_passives = tables["weapon_passives"]
    weapon_column_issues = missing_columns("weapons.csv", weapons, REQUIRED_WEAPON_COLUMNS)
    if weapon_column_issues:
        return [*issues, *weapon_column_issues]
    issues.extend(validate_ash_weapon_type_keys(weapons))
    issues.extend(
        validate_aow_compatibility(
            weapons,
            aows,
            expected_affinities=set(profile.affinity_by_slot.values()),
        )
    )
    reinforce_caps = max_reinforce_levels(reinforce)
    issues.extend(validate_reinforce_levels(weapons, reinforce))
    issues.extend(validate_weapon_model(weapons, calc_correct, reinforce_caps))
    issues.extend(validate_weapon_upgrade_caps(weapons, reinforce_caps, manifest["rules"]))
    aec_ids = {row["attack_element_correct_id"] for row in attack_element_correct}
    missing_aec = sorted({row["attack_element_correct_id"] for row in weapons} - aec_ids)
    if missing_aec:
        issues.append(ValidationIssue("error", f"weapons reference missing attack-element rows: {missing_aec[:10]}"))
    if any(record["path"] == CLASS_CATALOG_FILE for record in manifest["runtimeFiles"]):
        issues.extend(validate_class_catalog(read_csv(data_dir / CLASS_CATALOG_FILE)))
    if not manifest["rules"]["statusBuildupScales"]:
        issues.extend(validate_fixed_status_rule(
            weapons, weapon_passives, calc_correct, read_csv(data_dir / "weapon_passive_overlays.csv")
        ))

    minimums = [
        ("weapons.csv", len(weapons), 3_000),
        ("reinforce.csv", len(reinforce), 800),
        ("calc_correct.csv", len(calc_correct), 1_500),
        ("aow.csv", len(aows), 100),
        ("attack_element_correct_ext.csv", len(attack_element_correct_ext), 150),
    ]
    for label, actual, minimum in minimums:
        if actual < minimum:
            issues.append(ValidationIssue("error", f"{label} row count too low: {actual} < {minimum}"))

    empty_names = [row for row in weapons if not row.get("name", "").strip()]
    npc_rows = [
        row
        for row in weapons
        if "[npc]" in row.get("name", "").casefold()
        or "(npc)" in row.get("name", "").casefold()
    ]
    duplicate_ids = len({row.get("weapon_id") for row in weapons}) != len(weapons)
    affinity_names = {row.get("affinity", "") for row in weapons}
    expected_affinities = set(profile.affinity_by_slot.values())
    if empty_names:
        issues.append(ValidationIssue("error", "weapons.csv contains unnamed configurations"))
    if npc_rows:
        issues.append(ValidationIssue("error", "weapons.csv contains NPC-only configurations"))
    if duplicate_ids:
        issues.append(ValidationIssue("error", "weapons.csv contains duplicate weapon configuration IDs"))
    if affinity_names != expected_affinities:
        issues.append(
            ValidationIssue(
                "error",
                f"affinity set mismatch: missing={sorted(expected_affinities - affinity_names)}, extra={sorted(affinity_names - expected_affinities)}",
            )
        )
    if manifest["capabilities"]["weaponPassives"] and len(weapon_passives) != len(weapons):
        issues.append(
            ValidationIssue(
                "error",
                f"weapon_passives.csv must align 1:1 with weapons.csv ({len(weapon_passives)} vs {len(weapons)})",
            )
        )
    weapon_caps = {
        reinforce_caps.get(int(row["reinforce_type"]), -1)
        for row in weapons
    }
    allowed_caps = {
        0,
        int(manifest["rules"]["standardMaxUpgrade"]),
        int(manifest["rules"]["somberMaxUpgrade"]),
    }
    if not weapon_caps.issubset(allowed_caps):
        issues.append(
            ValidationIssue(
                "error",
                f"weapon reinforcement caps {sorted(weapon_caps)} exceed profile rules {sorted(allowed_caps)}",
            )
        )
    upgradeable_weapon_caps = weapon_caps - {0}
    if not manifest["rules"]["separateUpgradeCaps"] and len(upgradeable_weapon_caps) != 1:
        issues.append(
            ValidationIssue(
                "error",
                "single-path reinforcement profile contains multiple player-weapon caps",
            )
        )
    if manifest["rules"]["zeroAttackElementUsesWeaponScaling"]:
        zero_aec = next(
            (row for row in attack_element_correct if row["attack_element_correct_id"] == "0"),
            None,
        )
        if zero_aec is None or any(value != "1" for key, value in zero_aec.items() if key != "attack_element_correct_id"):
            issues.append(
                ValidationIssue(
                    "error",
                    "profile requires weapon-scaling fallback but attack-element row 0 is not fully enabled",
                )
            )
    weapons_by_id = {row["weapon_id"]: row for row in weapons}
    source_kinds = {source.get("kind") for source in manifest["sources"]}
    has_motion_source = "workbook" in source_kinds
    if ("motion data" in str(manifest.get("provenance", ""))) != has_motion_source:
        issues.append(
            ValidationIssue(
                "error",
                "snapshot provenance must mention motion data exactly when a workbook source is present",
            )
        )
    if profile_id == "convergence":
        reference = profile_definition(profile_id).weapon_reference_path
        try:
            if reference is None:
                raise ValueError("the Convergence profile names no availability reference")
            validate_reference(data_dir, ROOT / reference)
        except (OSError, ValueError, KeyError, json.JSONDecodeError) as error:
            issues.append(
                ValidationIssue(
                    "error",
                    f"Convergence external-reference differential failed: {error}",
                )
            )
        required_sources = {
            "regulation",
            "weaponNamesBase",
            "weaponNamesDlc01",
            "artsNamesBase",
            "artsNamesDlc01",
            "classNames",
            "modVersion",
            "weaponAvailability",
        }
        if not required_sources.issubset(source_kinds):
            issues.append(
                ValidationIssue(
                    "error",
                    "Convergence provenance is missing base/DLC or class name tables or regulation/version sources",
                )
            )
        expected_variants = {
            "10200000": "Galvanic Culling Blade [Twinblade]",
        }
        for weapon_id, expected_name in expected_variants.items():
            if weapons_by_id.get(weapon_id, {}).get("name") != expected_name:
                issues.append(
                    ValidationIssue(
                        "error",
                        f"Convergence player variant {weapon_id} ({expected_name}) is missing",
                    )
                )
        if "10205000" in weapons_by_id:
            issues.append(
                ValidationIssue(
                    "error",
                    "internal Galvanic Culling Blade transformation form must not be searchable",
                )
            )
        affinities_by_name: dict[str, set[str]] = defaultdict(set)
        for weapon in weapons:
            affinities_by_name[weapon["name"]].add(weapon["affinity"])
        if affinities_by_name["Dueling Shield"] != expected_affinities:
            issues.append(
                ValidationIssue(
                    "error",
                    "Dueling Shield must retain every legal Convergence infusion",
                )
            )
        if affinities_by_name["Carian Thrusting Shield"] != {"Standard"}:
            issues.append(
                ValidationIssue(
                    "error",
                    "Carian Thrusting Shield must remain a fixed Standard configuration",
                )
            )
        galvanic = weapons_by_id.get("10200000")
        galvanic_aec = galvanic and next(
            (
                row
                for row in attack_element_correct
                if row["attack_element_correct_id"] == galvanic["attack_element_correct_id"]
            ),
            None,
        )
        galvanic_stats = galvanic and galvanic_aec and [
            stat
            for stat in ("str", "dex", "int", "fai", "arc")
            if float(galvanic[f"{stat}_scaling"]) > 0.0
            and any(
                float(galvanic[f"base_{damage}"]) > 0.0 and galvanic_aec[f"{stat}_scales_{damage}"] == "1"
                for damage in DAMAGE_TYPES
            )
        ]
        if galvanic_stats != ["str", "dex", "int"]:
            issues.append(
                ValidationIssue(
                    "error",
                    "Galvanic Culling Blade must scale with STR, DEX, and INT",
                )
            )
    if not manifest["capabilities"]["aowDamage"] and (aow_attack_data or native_skill_attack_data):
        issues.append(
            ValidationIssue(
                "error",
                "AoW damage is declared unsupported but damage rows are present and could be consumed silently",
            )
        )
    if not manifest["capabilities"]["aowRoutes"] and aow_route_assignments:
        issues.append(
            ValidationIssue(
                "error",
                "AoW routes are declared unsupported but route rows are present and could be consumed silently",
            )
        )
    issues.extend(
        validate_weapon_overrides(
            aow_weapon_overrides,
            aows,
            weapons,
            aow_attack_data,
            aow_damage_supported=bool(manifest["capabilities"]["aowDamage"]),
            override_headers=_read_csv_header(data_dir / "aow_weapon_overrides.csv"),
        )
    )
    if profile_id == "vanilla":
        issues.extend(_validate_vanilla_snapshot(data_dir, tables))
    elif manifest["capabilities"]["aowDamage"] or manifest["capabilities"]["aowRoutes"]:
        issues.extend(_validate_skill_animation_snapshot(data_dir, tables, source_kinds))

    return issues


def scoped(profile_id: str, issues: Iterable[ValidationIssue]) -> list[ValidationIssue]:
    return [ValidationIssue(issue.level, f"[{profile_id}] {issue.message}") for issue in issues]




def validate_attack_and_route_rows(
    tables: dict[str, list[dict[str, str]]],
    aow_effect_data: list[dict[str, str]],
    aow_route_exclusions: list[dict[str, str]],
) -> list[ValidationIssue]:
    """Attack-row references and route completeness every AoW-capable profile shares."""
    issues: list[ValidationIssue] = []
    aow_attack_data = tables["aow_attack_data"]
    native_skill_attack_data = tables["native_skill_attack_data"]
    aow_route_assignments = tables["aow_route_assignments"]
    attack_element_correct_ext = tables["attack_element_correct_ext"]
    attack_columns = (
        "aow_id", "sheet_row", "overwrite_attack_element_correct_id", "is_lacking_fp",
        "is_damaging", "poise_base", "physical_attack_attribute",
    )
    for file_name, rows, columns in (
        ("aow_attack_data.csv", aow_attack_data, attack_columns),
        ("native_skill_attack_data.csv", native_skill_attack_data, (*attack_columns, "weapon_id")),
        ("aow_effect_data.csv", aow_effect_data, ("aow_id", "sheet_row", "is_supported", "role")),
        ("aow_route_assignments.csv", aow_route_assignments, ("aow_id", "sheet_row", "hit_count")),
        ("aow_route_exclusions.csv", aow_route_exclusions, ("aow_id", "sheet_row")),
    ):
        issues.extend(missing_columns(file_name, rows, columns))
    if issues:
        return issues
    for file_name, rows, owner in (
        ("aow_attack_data.csv", aow_attack_data, "aow_id"),
        ("native_skill_attack_data.csv", native_skill_attack_data, "weapon_id"),
    ):
        keys = [(row[owner], row["sheet_row"]) for row in rows]
        if len(keys) != len(set(keys)):
            issues.append(ValidationIssue("error", f"{file_name} repeats an {owner}/sheet_row pair"))
    attack_element_ext_ids = {
        int(row["attack_element_correct_id"])
        for row in attack_element_correct_ext
    }
    for file_name, rows in (
        ("aow_attack_data.csv", aow_attack_data),
        ("native_skill_attack_data.csv", native_skill_attack_data),
    ):
        for row in rows:
            override_id = int(row["overwrite_attack_element_correct_id"] or 0)
            if override_id > 0 and override_id not in attack_element_ext_ids:
                issues.append(
                    ValidationIssue(
                        "error",
                        (
                            f"{file_name} row {row['sheet_row']} references missing "
                            f"attack_element_correct_ext id {override_id}"
                        ),
                    )
                )
                break

    source_attack_rows = {
        (int(row["aow_id"]), int(row["sheet_row"])): row
        for row in [*aow_attack_data, *native_skill_attack_data]
    }
    assigned_attack_keys = {
        (int(row["aow_id"]), int(row["sheet_row"])) for row in aow_route_assignments
    }
    excluded_attack_keys = {
        (int(row["aow_id"]), int(row["sheet_row"])) for row in aow_route_exclusions
    }
    supported_route_effect_keys = {
        (int(row["aow_id"]), int(row["sheet_row"]))
        for row in aow_effect_data
        if row["is_supported"] == "1" and row["role"] in ROUTE_EFFECT_ROLES
    }
    missing_route_assignments = sorted(
        key
        for key, row in source_attack_rows.items()
        if row["is_lacking_fp"] == "0"
        and (row["is_damaging"] == "1" or key in supported_route_effect_keys)
        and key not in assigned_attack_keys
    )
    if missing_route_assignments:
        issues.append(
            ValidationIssue(
                "error",
                f"damaging/effect-bearing full-FP attack rows lack route assignments: {missing_route_assignments[:10]}",
            )
        )
    undocumented_lacking_fp = sorted(
        key
        for key, row in source_attack_rows.items()
        if row["is_lacking_fp"] == "1" and key not in excluded_attack_keys
    )
    if undocumented_lacking_fp:
        issues.append(
            ValidationIssue(
                "error",
                f"lacking-FP attack rows lack documented exclusions: {undocumented_lacking_fp[:10]}",
            )
        )
    stale_route_references = sorted(
        key for key in assigned_attack_keys | excluded_attack_keys if key not in source_attack_rows
    )
    if stale_route_references:
        issues.append(
            ValidationIssue(
                "error",
                f"route data references missing source rows: {stale_route_references[:10]}",
            )
        )

    for row in aow_route_assignments:
        try:
            valid_count = 1 <= int(row["hit_count"]) <= 65535
        except ValueError:
            valid_count = False
        if not valid_count:
            issues.append(ValidationIssue("error", f"invalid route hit_count at sheet row {row['sheet_row']}"))
    for row in source_attack_rows.values():
        try:
            poise_base = float(row["poise_base"])
            valid_poise = math.isfinite(poise_base) and poise_base >= 0
        except ValueError:
            valid_poise = False
        if not valid_poise:
            issues.append(ValidationIssue("error", f"invalid poise_base at sheet row {row['sheet_row']}"))

    for file_name, rows in (
        ("aow_attack_data.csv", aow_attack_data),
        ("native_skill_attack_data.csv", native_skill_attack_data),
    ):
        invalid = [
            row["sheet_row"]
            for row in rows
            if row["physical_attack_attribute"] not in VALID_PHYSICAL_ATTRIBUTES
        ]
        if invalid:
            issues.append(
                ValidationIssue(
                    "error",
                    f"{file_name} has invalid physical attack attributes: {invalid[:3]}",
                )
            )
    return issues


def _validate_skill_animation_snapshot(
    data_dir: Path,
    tables: dict[str, list[dict[str, str]]],
    source_kinds: set[str],
) -> list[ValidationIssue]:
    """AoW rows a profile extracts from its own skill animations instead of a workbook."""
    issues: list[ValidationIssue] = []
    missing_sources = sorted(SKILL_ANIMATION_SOURCE_KINDS.difference(source_kinds))
    if missing_sources:
        issues.append(
            ValidationIssue("error", f"skill animation provenance is missing: {', '.join(missing_sources)}")
        )
    aows = tables["aow"]
    weapons = tables["weapons"]
    attack_rows = tables["aow_attack_data"] + tables["native_skill_attack_data"]
    coverage = read_csv(data_dir / "aow_damage_coverage.csv")
    native_coverage = read_csv(data_dir / "native_skill_damage_coverage.csv")
    exclusions = read_csv(data_dir / "skill_animation_exclusions.csv")
    effect_data = read_csv(data_dir / "aow_effect_data.csv")
    if [row["aow_id"] for row in coverage] != [row["aow_id"] for row in aows]:
        issues.append(ValidationIssue("error", "aow_damage_coverage.csv should align 1:1 with aow.csv"))
    status_counts = dict(Counter(row["status"] for row in coverage))
    if status_counts != SKILL_ANIMATION_AOW_COVERAGE:
        issues.append(
            ValidationIssue(
                "error",
                f"skill-animation Ash of War coverage is {dict(sorted(status_counts.items()))}; "
                f"expected {SKILL_ANIMATION_AOW_COVERAGE}",
            )
        )
    native_weapons = sorted(row["weapon_id"] for row in weapons if row["native_skill_id"])
    if sorted(row["weapon_id"] for row in native_coverage) != native_weapons:
        issues.append(
            ValidationIssue("error", "native_skill_damage_coverage.csv should cover every weapon's native skill")
        )
    statuses = {row["status"] for row in coverage} | {row["status"] for row in native_coverage}
    unexpected = sorted(statuses.difference({"direct_damage", "utility_only", "missing", "generic_aow"}))
    if unexpected:
        issues.append(ValidationIssue("error", f"skill damage coverage has unexpected statuses: {unexpected}"))
    if any(not row["reason"] for row in exclusions):
        issues.append(ValidationIssue("error", "skill_animation_exclusions.csv has a row without a reason"))
    weapon_types = {row["weapon_type_name"] for row in weapons}
    override_variants_by_aow: dict[str, set[str]] = defaultdict(set)
    for row in tables.get("aow_weapon_overrides", ()):
        override_variants_by_aow[row["aow_id"]].add(row["variant_weapon_type"])
    unknown_variants = sorted(
        {
            (row["aow_id"], row["variant_weapon_type"])
            for row in attack_rows
            if row["variant_weapon_type"] not in weapon_types
            and row["variant_weapon_type"] != ""
            and row["variant_weapon_type"] not in override_variants_by_aow.get(row["aow_id"], set())
        }
    )
    if unknown_variants:
        issues.append(
            ValidationIssue("error", f"AoW rows name unknown weapon types: {unknown_variants[:5]}")
        )
    issues.extend(
        validate_aow_effect_graph(
            aows,
            attack_rows,
            effect_data,
            read_csv(data_dir / "aow_effect_coverage.csv"),
            read_csv(data_dir / "aow_effect_exclusions.csv"),
            vanilla_mappings=False,
        )
    )
    issues.extend(
        validate_attack_and_route_rows(
            tables, effect_data, read_csv(data_dir / "aow_route_exclusions.csv")
        )
    )
    return issues


def _validate_vanilla_snapshot(
    data_dir: Path,
    tables: dict[str, list[dict[str, str]]],
) -> list[ValidationIssue]:
    issues: list[ValidationIssue] = []

    weapons = tables["weapons"]
    aows = tables["aow"]
    aow_attack_data = tables["aow_attack_data"]
    native_skill_attack_data = tables["native_skill_attack_data"]
    aow_route_assignments = tables["aow_route_assignments"]
    weapon_passives = tables["weapon_passives"]
    aow_effect_data = read_csv(data_dir / "aow_effect_data.csv")
    aow_effect_coverage = read_csv(data_dir / "aow_effect_coverage.csv")
    aow_effect_exclusions = read_csv(data_dir / "aow_effect_exclusions.csv")
    aow_damage_coverage = read_csv(data_dir / "aow_damage_coverage.csv")
    native_skill_damage_coverage = read_csv(data_dir / "native_skill_damage_coverage.csv")
    aow_route_exclusions = read_csv(data_dir / "aow_route_exclusions.csv")
    weapon_passive_overlays = read_csv(data_dir / "weapon_passive_overlays.csv")
    passive_effect_coverage = read_csv(data_dir / "passive_effect_coverage.csv")

    if len(aow_attack_data) < 1000:
        issues.append(
            ValidationIssue("error", f"aow_attack_data.csv row count too low: {len(aow_attack_data)}")
        )
    if len(native_skill_attack_data) < 1000:
        issues.append(
            ValidationIssue(
                "error",
                f"native_skill_attack_data.csv row count too low: {len(native_skill_attack_data)}",
            )
        )
    if len(native_skill_damage_coverage) < 1000:
        issues.append(
            ValidationIssue(
                "error",
                (
                    "native_skill_damage_coverage.csv row count too low: "
                    f"{len(native_skill_damage_coverage)}"
                ),
            )
        )
    if len(weapon_passive_overlays) < 1000:
        issues.append(
            ValidationIssue(
                "error",
                (
                    "weapon_passive_overlays.csv row count too low: "
                    f"{len(weapon_passive_overlays)}"
                ),
            )
        )
    disabled_nonstandard = [
        row
        for row in weapons
        if row["affinity"] != "Standard" and row["disable_gem_attr"] != "0"
    ]
    if disabled_nonstandard:
        sample = disabled_nonstandard[0]
        issues.append(
            ValidationIssue(
                "error",
                (
                    "nonstandard affinity rows must not disable gem attributes; "
                    f"found {sample['name']} | {sample['affinity']}"
                ),
            )
        )

    workbook = load_weapon_workbook_data(data_dir / MOTION_WORKBOOK_NAME)
    workbook_weapon_ids = set(workbook)
    standard_weapon_ids = {
        int(row["weapon_id"]) for row in weapons if row["affinity"] == "Standard"
    }
    if standard_weapon_ids != workbook_weapon_ids:
        issues.append(
            ValidationIssue(
                "error",
                (
                    "standard player weapon IDs do not match WeaponData: "
                    f"missing={sorted(workbook_weapon_ids - standard_weapon_ids)[:10]} "
                    f"extra={sorted(standard_weapon_ids - workbook_weapon_ids)[:10]}"
                ),
            )
        )

    def poise(values: Mapping[str, object]) -> tuple[object, ...]:
        return (int(str(values["move_count"])),
                *(str(values[field]) for field in WORKBOOK_POISE_FIELDS[1:]))

    poise_mismatches = [
        row["weapon_id"]
        for row in weapons
        if (source := workbook.get(weapon_series_id(int(row["weapon_id"])))) is None
        or poise(row) != poise(vars(move_poise_for_base(source, float(str(row["base_poise"])))))
    ]
    if poise_mismatches:
        issues.append(
            ValidationIssue(
                "error",
                f"weapons.csv poise data differs from WeaponData: {poise_mismatches[:10]}",
            )
        )
    issues.extend(
        validate_aow_effect_graph(
            aows,
            aow_attack_data + native_skill_attack_data,
            aow_effect_data,
            aow_effect_coverage,
            aow_effect_exclusions,
        )
    )
    if len(aow_damage_coverage) != len(aows):
        issues.append(
            ValidationIssue(
                "error",
                (
                    "aow_damage_coverage.csv should align 1:1 with aow.csv "
                    f"({len(aow_damage_coverage)} vs {len(aows)})"
                ),
            )
        )
    required_passive_columns = {
        "weapon_id",
        "name",
        "affinity",
        "effect_ids",
        "bleed",
        "frost",
        "poison",
        "scarlet_rot",
        "sleep",
        "madness",
        "death",
        "bleed_uses_status_correction",
        "frost_uses_status_correction",
        "poison_uses_status_correction",
        "scarlet_rot_uses_status_correction",
        "sleep_uses_status_correction",
        "madness_uses_status_correction",
        "death_uses_status_correction",
    }
    issues.extend(missing_columns("weapon_passives.csv", weapon_passives, required_passive_columns))
    issues.extend(validate_attack_and_route_rows(tables, aow_effect_data, aow_route_exclusions))
    route_ids_by_skill: dict[str, set[str]] = defaultdict(set)
    for row in aow_route_assignments:
        route_ids_by_skill[row["aow_name"]].add(row["route_id"])
    expected_route_ids = {
        "Wild Strikes": {"r1", "r2"},
        "Ghostflame Call": {"r1", "r2"},
        "Barbaric Roar": {
            "1h_uncharged",
            "1h_charged",
            "2h_uncharged",
            "2h_charged",
        },
    }
    for skill_name, expected in expected_route_ids.items():
        if route_ids_by_skill.get(skill_name) != expected:
            issues.append(
                ValidationIssue(
                    "error",
                    (
                        f"{skill_name} route IDs changed: "
                        f"{sorted(route_ids_by_skill.get(skill_name, set()))}"
                    ),
                )
            )

    native_statuses = {row["status"] for row in native_skill_damage_coverage}
    unexpected_native_statuses = sorted(native_statuses.difference({"matched", "generic_aow"}))
    if unexpected_native_statuses:
        issues.append(
            ValidationIssue(
                "error",
                f"native_skill_damage_coverage.csv has unexpected statuses: {', '.join(unexpected_native_statuses)}",
            )
        )
    if not any(row["match_source"] == "weapon_name_fallback" for row in native_skill_damage_coverage):
        issues.append(
            ValidationIssue(
                "error",
                "native_skill_damage_coverage.csv did not exercise weapon_name_fallback extraction",
            )
        )
    if any(row["status"] == "ambiguous_weapon_name_fallback" for row in native_skill_damage_coverage):
        issues.append(
            ValidationIssue(
                "error",
                "native_skill_damage_coverage.csv has ambiguous weapon-name fallback rows",
            )
        )

    allowed_effect_coverage_statuses = {"resolved", "excluded_missing_source"}
    unexpected_effect_statuses = sorted(
        {
            row.get("status", "")
            for row in passive_effect_coverage
            if row.get("status", "") not in allowed_effect_coverage_statuses
        }
    )
    if unexpected_effect_statuses:
        issues.append(
            ValidationIssue(
                "error",
                "passive_effect_coverage.csv has unclassified statuses: "
                + ", ".join(unexpected_effect_statuses),
            )
        )
    undocumented_effect_exclusions = [
        row
        for row in passive_effect_coverage
        if row.get("status") != "resolved" and not row.get("reason", "").strip()
    ]
    if undocumented_effect_exclusions:
        issues.append(
            ValidationIssue(
                "error",
                "passive_effect_coverage.csv contains an exclusion without a reason",
            )
        )

    antspur_standard = next(
        (row for row in weapon_passives if row["name"] == "Antspur Rapier" and row["affinity"] == "Standard"),
        None,
    )
    if antspur_standard is None:
        issues.append(ValidationIssue("error", "Antspur Rapier Standard missing from weapon_passives.csv"))
    else:
        poison = float(antspur_standard["poison"])
        scarlet_rot = float(antspur_standard.get("scarlet_rot", "0") or 0.0)
        if poison != 0.0 or scarlet_rot <= 0.0:
            issues.append(
                ValidationIssue(
                    "error",
                    (
                        "Antspur Rapier Standard passive split is wrong: "
                        f"poison={poison} scarlet_rot={scarlet_rot}"
                    ),
                )
            )

    great_katana_blood_25 = next(
        (
            row
            for row in weapon_passive_overlays
            if row["name"] == "Great Katana" and row["affinity"] == "Blood" and row["level"] == "25"
        ),
        None,
    )
    if great_katana_blood_25 is None:
        issues.append(
            ValidationIssue("error", "Great Katana Blood +25 missing from weapon_passive_overlays.csv")
        )
    elif float(great_katana_blood_25["bleed"]) < 100.0:
        issues.append(
            ValidationIssue(
                "error",
                f"Great Katana Blood +25 overlay bleed is too low: {great_katana_blood_25['bleed']}",
            )
        )

    lions_claw = next((row for row in aows if row["name"] == "Lion's Claw"), None)
    if lions_claw is None:
        issues.append(ValidationIssue("error", "Lion's Claw not found in aow.csv"))
    else:
        bleed = float(lions_claw["bleed_buildup_add"])
        if bleed != 0.0:
            issues.append(
                ValidationIssue(
                    "error",
                    f"Lion's Claw bleed_buildup_add is {bleed}, expected 0",
                )
            )

    star_fist_occult = next(
        (row for row in weapon_passives if row["name"] == "Star Fist" and row["affinity"] == "Occult"),
        None,
    )
    if star_fist_occult is None:
        issues.append(ValidationIssue("error", "Star Fist Occult missing from weapon_passives.csv"))
    elif star_fist_occult.get("bleed_uses_status_correction") not in {"", "1"}:
        issues.append(
            ValidationIssue(
                "error",
                "Star Fist Occult bleed_uses_status_correction should be blank or 1",
            )
        )

    coverage_by_name = {row["aow_name"]: row for row in aow_damage_coverage}
    for name, expected_status in (
        ("Glintstone Pebble", "direct_damage"),
        ("Carian Retaliation", "direct_damage"),
        ("Parry", "missing"),
        ("Bloodhound's Step", "missing"),
    ):
        row = coverage_by_name.get(name)
        if row is None:
            issues.append(ValidationIssue("error", f"{name} missing from aow_damage_coverage.csv"))
            continue
        if row["status"] != expected_status:
            issues.append(
                ValidationIssue(
                    "error",
                    f"{name} coverage status is {row['status']}, expected {expected_status}",
                )
            )
    impaling = coverage_by_name.get("Impaling Thrust")
    if impaling is None or int(impaling["unique_collision_rows"]) == 0:
        issues.append(
            ValidationIssue(
                "error",
                "Impaling Thrust should report unique_skill_collision_rows > 0",
            )
        )
    retaliation = coverage_by_name.get("Carian Retaliation")
    if retaliation is None or int(retaliation["parry_rows"]) == 0 or int(retaliation["bullet_rows"]) == 0:
        issues.append(
            ValidationIssue(
                "error",
                "Carian Retaliation should expose both parry and bullet rows in coverage",
            )
        )

    weapon_rows_by_name = defaultdict(list)
    for row in weapons:
        weapon_rows_by_name[row["name"]].append(row)
    for weapon_name in ("Iron Ball", "Starscourge Greatsword", "Rellana's Twin Blades"):
        rows = weapon_rows_by_name.get(weapon_name, [])
        if not rows or not all(row.get("disable_two_hand_bonus") == "1" for row in rows):
            issues.append(
                ValidationIssue(
                    "error",
                    f"{weapon_name} should disable the two-hand strength bonus",
                )
            )

    halo_rows = [row for row in native_skill_attack_data if row["weapon_name"] == "Halo Scythe"]
    if not halo_rows:
        issues.append(ValidationIssue("error", "Halo Scythe missing from native_skill_attack_data.csv"))

    return issues




def main() -> int:
    parser = argparse.ArgumentParser(description="Validate both extracted profile data snapshots.")
    parser.add_argument("--report", type=Path, help="Write a machine-readable validation report.")
    args = parser.parse_args()
    profile_dirs = {profile_id: ROOT / folder for profile_id, folder in PROFILE_DIRECTORIES.items()}
    issues: list[ValidationIssue] = []
    for profile_id, data_dir in profile_dirs.items():
        if not data_dir.exists():
            issues.append(ValidationIssue("error", f"[{profile_id}] missing data dir {data_dir}"))
            continue
        try:
            profile_issues = validate_profile_snapshot(data_dir, profile_id)
        except (OSError, KeyError, TypeError, ValueError, AttributeError) as error:
            issues.append(
                ValidationIssue(
                    "error",
                    f"[{profile_id}] validation aborted: {type(error).__name__}: {error}",
                )
            )
            continue
        issues.extend(scoped(profile_id, profile_issues))

    for issue in issues:
        print(f"ERROR: {issue.message}")
    status = "failed" if issues else "passed"
    write_validation_report(args.report, status, issues, list(profile_dirs))
    if issues:
        print(f"VALIDATION FAILED ({len(issues)} errors)")
        return 1
    print("VALIDATION PASSED")
    return 0


def write_validation_report(
    path: Path | None,
    status: str,
    issues: list[ValidationIssue],
    profiles: list[str],
) -> None:
    if path is None:
        return
    payload = {
        "status": status,
        "errors": len(issues),
        "profiles": profiles,
        "issues": [{"level": issue.level, "message": issue.message} for issue in issues],
    }
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(payload, indent=2, sort_keys=True) + "\n", encoding="utf-8")


if __name__ == "__main__":
    raise SystemExit(main())
