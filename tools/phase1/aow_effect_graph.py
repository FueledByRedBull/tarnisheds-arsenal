from __future__ import annotations

from collections import defaultdict
from pathlib import Path
from typing import Collection, Iterable, Mapping

from tools.phase1.param_binary import ParamValue, load_param_table
from tools.phase1.phase1_dump import STATUS_ATTACK_POWER_FIELDS, format_float, read_csv, write_csv


DAMAGE_FIELDS = (
    ("physical_attack_power", "physicsAttackPower"),
    ("magic_attack_power", "magicAttackPower"),
    ("fire_attack_power", "fireAttackPower"),
    ("lightning_attack_power", "thunderAttackPower"),
    ("holy_attack_power", "darkAttackPower"),
)
STATUS_FIELDS = tuple((f"{status}_buildup", field) for status, field in STATUS_ATTACK_POWER_FIELDS.items())
LINK_FIELDS = (
    ("replace", "replaceSpEffectId"),
    ("cycle", "cycleOccurrenceSpEffectId"),
    ("attack_occurrence", "atkOccurrenceSpEffectId"),
)
ATTACK_EFFECT_FIELDS = tuple(f"spEffectId{index}" for index in range(5))
BULLET_FIELDS = (
    "atkId_Bullet",
    "spEffectIDForShooter",
    *ATTACK_EFFECT_FIELDS,
    "HitBulletID",
    "intervalCreateBulletId",
)
RATE_FIELDS = (
    "slashDamageCutRate",
    "blowDamageCutRate",
    "thrustDamageCutRate",
    "neutralDamageCutRate",
    "magicDamageCutRate",
    "fireDamageCutRate",
    "thunderDamageCutRate",
    "darkDamageCutRate",
    "physicsDiffenceRate",
    "magicDiffenceRate",
    "fireDiffenceRate",
    "thunderDiffenceRate",
    "darkDiffenceRate",
    "physicsAttackRate",
    "magicAttackRate",
    "fireAttackRate",
    "thunderAttackRate",
    "darkAttackRate",
    "slashAttackRate",
    "blowAttackRate",
    "thrustAttackRate",
    "neutralAttackRate",
    "physicsAttackPowerRate",
    "magicAttackPowerRate",
    "fireAttackPowerRate",
    "thunderAttackPowerRate",
    "darkAttackPowerRate",
    "slashAttackPowerRate",
    "blowAttackPowerRate",
    "thrustAttackPowerRate",
    "neutralAttackPowerRate",
    "atkPlayerDmgCorrectRate_Physics",
    "atkPlayerDmgCorrectRate_Magic",
    "atkPlayerDmgCorrectRate_Fire",
    "atkPlayerDmgCorrectRate_Thunder",
    "atkPlayerDmgCorrectRate_Dark",
    "defPlayerDmgCorrectRate_Physics",
    "defPlayerDmgCorrectRate_Magic",
    "defPlayerDmgCorrectRate_Fire",
    "defPlayerDmgCorrectRate_Thunder",
    "defPlayerDmgCorrectRate_Dark",
    "atkEnemyDmgCorrectRate_Physics",
    "atkEnemyDmgCorrectRate_Magic",
    "atkEnemyDmgCorrectRate_Fire",
    "atkEnemyDmgCorrectRate_Thunder",
    "atkEnemyDmgCorrectRate_Dark",
    "defEnemyDmgCorrectRate_Physics",
    "defEnemyDmgCorrectRate_Magic",
    "defEnemyDmgCorrectRate_Fire",
    "defEnemyDmgCorrectRate_Thunder",
    "defEnemyDmgCorrectRate_Dark",
    "defObjDmgCorrectRate",
    "weakDmgRateA",
    "weakDmgRateB",
    "weakDmgRateC",
    "weakDmgRateD",
    "weakDmgRateE",
    "weakDmgRateF",
    "guardStaminaMult",
    "guardStaminaCutRate",
    "guardDefFlickPowerRate",
    "NoGuardDamageRate",
    "staminaAttackRate",
    "saAttackPowerRate",
    "saReceiveDamageRate",
    "toughnessDamageCutRate",
    "maxHpRate",
    "maxMpRate",
    "maxStaminaRate",
    "registPoizonChangeRate",
    "registDiseaseChangeRate",
    "registBloodChangeRate",
    "registCurseChangeRate",
    "registFreezeChangeRate",
    "registSleepChangeRate",
    "registMadnessChangeRate",
    "poisonDefDamageRate",
    "diseaseDefDamageRate",
    "bloodDefDamageRate",
    "curseDefDamageRate",
    "freezeDefDamageRate",
    "sleepDefDamageRate",
    "madnessDefDamageRate",
)
# Percent-scaled u8 multipliers whose SpEffect.xml default is 100, not 1.0.
PERCENT_RATE_FIELDS = (
    "bloodDamageRate",
    "freezeDamageRate",
    "madnessDamageRate",
    "sleepDamageRate",
)
# Flat additive fields whose SpEffect.xml default is 0.
FLAT_MODIFIER_FIELDS = (
    "slashAttackPower",
    "blowAttackPower",
    "thrustAttackPower",
    "neutralAttackPower",
    "physicsDiffence",
    "magicDiffence",
    "fireDiffence",
    "thunderDiffence",
    "darkDiffence",
    "changeSaPoint",
    "changeStrengthPoint",
    "changeMagicPoint",
    "changeFaithPoint",
    "changeStaminaPoint",
    "changeStaminaRate",
    "changeMpPoint",
    "changeMpRate",
    "changePoisonResistPoint",
    "changeDiseaseResistPoint",
    "changeBloodResistPoint",
    "changeCurseResistPoint",
    "changeFreezeResistPoint",
    "changeSleepResistPoint",
    "changeMadnessResistPoint",
)
SP_EFFECT_FIELDS = (
    "effectEndurance",
    "motionInterval",
    "changeHpRate",
    "changeHpPoint",
    "isHpBurnEffect",
    "behaviorId",
    *[source for _, source in DAMAGE_FIELDS],
    *[source for _, source in STATUS_FIELDS],
    *[source for _, source in LINK_FIELDS],
    *RATE_FIELDS,
    *PERCENT_RATE_FIELDS,
    *FLAT_MODIFIER_FIELDS,
    "wepParamChange",
    "stateInfo",
    "effectTargetSelf",
    "effectTargetEnemy",
    "effectTargetAttacker",
    "isUseStatusAilmentAtkPowerCorrect",
    "isUseAtkParamAtkPowerCorrect",
)
OUTPUT_FIELDS = [
    "record_id",
    "aow_id",
    "aow_name",
    "sheet_row",
    "source_kind",
    "source_param_ids",
    "effect_id",
    "effect_name",
    "parent_effect_id",
    "link_kind",
    "role",
    "activation_action_id",
    "activation_timing",
    "hand_variant",
    "is_canonical",
    "is_supported",
    "reason",
    "duration_seconds",
    *[output for output, _ in DAMAGE_FIELDS],
    *[output for output, _ in STATUS_FIELDS],
    "uses_status_correction",
    "uses_attack_correction",
]


def _positive_ids(values: Iterable[ParamValue | str]) -> tuple[int, ...]:
    ids: list[int] = []
    for value in values:
        parsed = int(float(value))
        if parsed > 0:
            ids.append(parsed)
    return tuple(ids)


def _has_payload(
    effect: Mapping[str, ParamValue],
    fields: tuple[tuple[str, str], ...],
) -> bool:
    return any(float(effect[source]) > 0.0 for _, source in fields)


def _has_rate_modifier(effect: Mapping[str, ParamValue]) -> bool:
    return any(float(effect[field]) != 1.0 for field in RATE_FIELDS)


def _has_percent_rate_modifier(effect: Mapping[str, ParamValue]) -> bool:
    return any(float(effect[field]) != 100.0 for field in PERCENT_RATE_FIELDS)


def _has_flat_modifier(effect: Mapping[str, ParamValue]) -> bool:
    return any(float(effect[field]) != 0.0 for field in FLAT_MODIFIER_FIELDS)


def _has_gameplay_modifier(effect: Mapping[str, ParamValue]) -> bool:
    return (
        _has_rate_modifier(effect)
        or _has_percent_rate_modifier(effect)
        or _has_flat_modifier(effect)
    )


def _link_children(effect: Mapping[str, ParamValue]) -> tuple[int, ...]:
    return tuple(
        child_id
        for _, link_field in LINK_FIELDS
        if (child_id := int(effect[link_field])) > 0
    )


def _has_hp_change(effect: Mapping[str, ParamValue]) -> bool:
    return float(effect["changeHpRate"]) != 0.0 or float(effect["changeHpPoint"]) != 0.0


def _is_pure_link_chain(
    root_id: int,
    effects: Mapping[int, Mapping[str, ParamValue]],
) -> bool:
    root = effects.get(root_id)
    if root is None:
        return False
    if (
        _has_payload(root, DAMAGE_FIELDS + STATUS_FIELDS)
        or _has_gameplay_modifier(root)
        or int(root["behaviorId"]) > 0
    ):
        return False
    if _has_hp_change(root) and (
        not bool(root["isHpBurnEffect"])
        or float(root["effectEndurance"]) <= 0.0
        or float(root["motionInterval"]) <= 0.0
        or int(root["replaceSpEffectId"]) > 0
    ):
        return False

    root_children = _link_children(root)
    if not root_children:
        return False

    # 3-color iterative DFS: 0 = unvisited, 1 = visiting (on stack), 2 = done.
    color: dict[int, int] = {root_id: 1}
    stack: list[tuple[int, tuple[int, ...], int]] = [(root_id, root_children, 0)]
    while stack:
        current_id, children, index = stack[-1]
        if index == len(children):
            color[current_id] = 2
            stack.pop()
            continue
        stack[-1] = (current_id, children, index + 1)
        child_id = children[index]
        child_state = color.get(child_id, 0)
        if child_state == 1:
            return False
        if child_state == 2:
            continue
        child = effects.get(child_id)
        if child is None:
            return False
        if (
            _has_payload(child, DAMAGE_FIELDS + STATUS_FIELDS)
            or _has_hp_change(child)
            or _has_gameplay_modifier(child)
            or int(child["behaviorId"]) > 0
        ):
            return False
        color[child_id] = 1
        stack.append((child_id, _link_children(child), 0))
    return True


def _classify_direct_effect(
    effect: Mapping[str, ParamValue],
    source_kind: str,
    *,
    effect_id: int = 0,
    effects: Mapping[int, Mapping[str, ParamValue]] | None = None,
) -> tuple[str, bool, str]:
    if source_kind == "bullet_shooter":
        return "self_buff", True, "applies to the projectile shooter rather than the target hit"
    if int(effect["replaceSpEffectId"]) > 0:
        if effects is not None and effect_id in effects and _is_pure_link_chain(effect_id, effects):
            return (
                "visual_or_non_gameplay",
                True,
                "non-AR/non-status DoT or marker chain has no modeled attack-power, status, or conditional burst payload",
            )
        return (
            "replacement_or_chained",
            False,
            "conditional replacement semantics are not immediate per-hit buildup",
        )
    has_status = _has_payload(effect, STATUS_FIELDS)
    has_damage = _has_payload(effect, DAMAGE_FIELDS)
    targets_enemy = bool(effect["effectTargetEnemy"])
    if has_status and targets_enemy:
        return "per_hit_status", True, "target status payload is attached to this hit by numeric ID"
    if has_damage and targets_enemy:
        return (
            "per_hit_attack_power",
            False,
            "direct SpEffect attack-power payload semantics require separate damage modeling",
        )
    if bool(effect["effectTargetAttacker"]) or not targets_enemy:
        return "self_mechanic", True, "effect targets the attacker/self and is not target buildup"
    if any(int(effect[source]) > 0 for _, source in LINK_FIELDS):
        if effects is not None and effect_id in effects and _is_pure_link_chain(effect_id, effects):
            return (
                "visual_or_non_gameplay",
                True,
                "non-AR/non-status DoT or marker chain has no modeled attack-power, status, or conditional burst payload",
            )
        return (
            "replacement_or_chained",
            False,
            "effect delegates through a conditional SpEffect chain",
        )
    return "visual_or_non_gameplay", True, "effect has no modeled attack-power or status payload"


def _effect_values(effect: dict[str, ParamValue]) -> dict[str, str]:
    values = {
        output: format_float(float(effect[source])) for output, source in DAMAGE_FIELDS + STATUS_FIELDS
    }
    values.update(
        {
            "duration_seconds": format_float(float(effect["effectEndurance"])),
            "uses_status_correction": "1"
            if bool(effect["isUseStatusAilmentAtkPowerCorrect"])
            else "0",
            "uses_attack_correction": "1"
            if bool(effect["isUseAtkParamAtkPowerCorrect"])
            else "0",
        }
    )
    return values


def _record(
    *,
    aow_id: int,
    aow_name: str,
    sheet_row: int,
    source_kind: str,
    source_param_ids: Iterable[int],
    effect_id: int,
    effect_name: str,
    effect: dict[str, ParamValue],
    parent_effect_id: int = 0,
    link_kind: str = "direct",
    role: str,
    activation_action_id: str = "",
    activation_timing: str = "on_hit",
    hand_variant: str = "",
    is_canonical: str = "",
    is_supported: bool,
    reason: str,
) -> dict[str, str]:
    row = {
        "record_id": "",
        "aow_id": str(aow_id),
        "aow_name": aow_name,
        "sheet_row": str(sheet_row),
        "source_kind": source_kind,
        "source_param_ids": "|".join(str(value) for value in sorted(set(source_param_ids))),
        "effect_id": str(effect_id),
        "effect_name": effect_name,
        "parent_effect_id": str(parent_effect_id),
        "link_kind": link_kind,
        "role": role,
        "activation_action_id": activation_action_id,
        "activation_timing": activation_timing,
        "hand_variant": hand_variant,
        "is_canonical": is_canonical,
        "is_supported": "1" if is_supported else "0",
        "reason": reason,
    }
    row.update(_effect_values(effect))
    return row


def _effect_signature(effect: dict[str, ParamValue]) -> tuple[float | bool, ...]:
    return tuple(
        [float(effect[source]) for _, source in DAMAGE_FIELDS + STATUS_FIELDS]
        + [
            bool(effect["isUseStatusAilmentAtkPowerCorrect"]),
            bool(effect["isUseAtkParamAtkPowerCorrect"]),
        ]
    )


def build_aow_effect_graph(
    *,
    project_root: Path,
    phase1_dir: Path,
    regulation_bin_dir: Path,
    paramdex_defs_dir: Path,
    effect_names: dict[int, str],
    persistent_roots: bool = True,
    persistent_roots_path: Path | None = None,
    allow_absent_effects: bool = False,
    bullet_ids_by_attack_key: Mapping[tuple[int, int], Collection[int]] | None = None,
) -> None:
    attack_rows_by_key: dict[tuple[int, int], dict[str, str]] = {}
    for filename in ("aow_attack_data.csv", "native_skill_attack_data.csv"):
        for row in read_csv(phase1_dir / filename):
            key = (int(row["aow_id"]), int(row["sheet_row"]))
            previous = attack_rows_by_key.get(key)
            if previous is not None:
                compared = ("atk_id", *[f"sp_effect_id{index}" for index in range(5)])
                if any(previous[field] != row[field] for field in compared):
                    raise ValueError(f"conflicting duplicate attack effect source for {key}")
                continue
            attack_rows_by_key[key] = row

    aow_names = {int(row["aow_id"]): row["name"] for row in read_csv(phase1_dir / "aow.csv")}
    atk = load_param_table(
        regulation_bin_dir / "AtkParam_Pc.param",
        paramdex_defs_dir / "AtkParam.xml",
        ATTACK_EFFECT_FIELDS,
    )
    bullets = load_param_table(
        regulation_bin_dir / "Bullet.param",
        paramdex_defs_dir / "BulletParam.xml",
        BULLET_FIELDS,
    )
    effects = load_param_table(
        regulation_bin_dir / "SpEffectParam.param",
        paramdex_defs_dir / "SpEffect.xml",
        SP_EFFECT_FIELDS,
    )

    bullets_by_attack: dict[int, list[tuple[int, dict[str, ParamValue]]]] = defaultdict(list)
    if bullet_ids_by_attack_key is None:
        for bullet_id, bullet in bullets.rows.items():
            attack_id = int(bullet["atkId_Bullet"])
            if attack_id > 0:
                bullets_by_attack[attack_id].append((bullet_id, bullet))

    records: list[dict[str, str]] = []
    coverage: list[dict[str, str]] = []
    absent: list[dict[str, str]] = []
    for (aow_id, sheet_row), attack in sorted(attack_rows_by_key.items()):
        aow_name = aow_names.get(aow_id, attack["aow_name"])
        attack_id = int(attack["atk_id"])
        workbook_effect_ids = _positive_ids(
            attack[f"sp_effect_id{index}"] for index in range(5)
        )
        if attack_id <= 0:
            if workbook_effect_ids:
                raise ValueError(
                    f"attack row {(aow_id, sheet_row)} has SpEffect IDs but no AtkParam ID"
                )
            coverage.append(
                {
                    "aow_id": str(aow_id),
                    "sheet_row": str(sheet_row),
                    "atk_id": str(attack_id),
                    "atk_effect_count": "0",
                    "bullet_source_count": "0",
                    "effect_record_count": "0",
                    "supported_target_effect_count": "0",
                    "status": "no_attack_param",
                    "reason": "workbook row has no AtkParam reference",
                }
            )
            continue
        if attack_id not in atk.rows:
            raise ValueError(f"workbook AtkParam ID {attack_id} is absent from regulation")
        regulation_effect_ids = _positive_ids(atk.rows[attack_id][field] for field in ATTACK_EFFECT_FIELDS)
        if workbook_effect_ids != regulation_effect_ids:
            raise ValueError(
                f"SpEffect mismatch for attack row {(aow_id, sheet_row)} / AtkParam {attack_id}: "
                f"workbook={workbook_effect_ids}, regulation={regulation_effect_ids}"
            )

        grouped_sources: dict[tuple[str, int], set[int]] = defaultdict(set)
        for effect_id in regulation_effect_ids:
            grouped_sources[("attack_param", effect_id)].add(attack_id)
        if bullet_ids_by_attack_key is not None:
            allowed_ids = bullet_ids_by_attack_key.get((aow_id, sheet_row), ())
            bullet_sources: list[tuple[int, dict[str, ParamValue]]] = []
            for bullet_id in sorted(set(allowed_ids)):
                bullet = bullets.rows.get(bullet_id)
                if bullet is None:
                    raise ValueError(
                        f"scoped bullet {bullet_id} is absent from Bullet.param "
                        f"for aow_id={aow_id} sheet_row={sheet_row}"
                    )
                bullet_sources.append((bullet_id, bullet))
        else:
            bullet_sources = bullets_by_attack.get(attack_id, [])
        for bullet_id, bullet in bullet_sources:
            for effect_id in _positive_ids(bullet[field] for field in ATTACK_EFFECT_FIELDS):
                grouped_sources[("bullet_target", effect_id)].add(bullet_id)
            shooter_effect_id = int(bullet["spEffectIDForShooter"])
            if shooter_effect_id > 0:
                grouped_sources[("bullet_shooter", shooter_effect_id)].add(bullet_id)

        before_count = len(records)
        supported_target_count = 0
        for (source_kind, effect_id), source_ids in sorted(grouped_sources.items()):
            effect = effects.rows.get(effect_id)
            if effect is None and allow_absent_effects:
                # The game skips an ID with no row, so the hit carries no such effect.
                absent.append(
                    {
                        "aow_id": str(aow_id),
                        "sheet_row": str(sheet_row),
                        "effect_id": str(effect_id),
                        "role": "absent",
                        "reason": "referenced SpEffect has no regulation row",
                    }
                )
                continue
            if effect is None:
                raise ValueError(
                    f"referenced SpEffect {effect_id} is absent for attack row {(aow_id, sheet_row)}"
                )
            role, supported, reason = _classify_direct_effect(
                effect,
                source_kind,
                effect_id=effect_id,
                effects=effects.rows,
            )
            if supported and role == "per_hit_status":
                supported_target_count += 1
            records.append(
                _record(
                    aow_id=aow_id,
                    aow_name=aow_name,
                    sheet_row=sheet_row,
                    source_kind=source_kind,
                    source_param_ids=source_ids,
                    effect_id=effect_id,
                    effect_name=effect_names.get(effect_id, ""),
                    effect=effect,
                    role=role,
                    is_supported=supported,
                    reason=reason,
                )
            )
            if role == "replacement_or_chained":
                for link_kind, link_field in LINK_FIELDS:
                    child_id = int(effect[link_field])
                    if child_id <= 0:
                        continue
                    child = effects.rows.get(child_id)
                    if child is None:
                        raise ValueError(
                            f"SpEffect {effect_id} references absent {link_kind} effect {child_id}"
                        )
                    records.append(
                        _record(
                            aow_id=aow_id,
                            aow_name=aow_name,
                            sheet_row=sheet_row,
                            source_kind="sp_effect_chain",
                            source_param_ids=(effect_id,),
                            effect_id=child_id,
                            effect_name=effect_names.get(child_id, ""),
                            effect=child,
                            parent_effect_id=effect_id,
                            link_kind=link_kind,
                            role="replacement_or_chained",
                            activation_timing="conditional",
                            is_supported=False,
                            reason="conditional child effect is recorded but not treated as immediate hit buildup",
                        )
                    )

        effect_record_count = len(records) - before_count
        coverage.append(
            {
                "aow_id": str(aow_id),
                "sheet_row": str(sheet_row),
                "atk_id": str(attack_id),
                "atk_effect_count": str(len(regulation_effect_ids)),
                "bullet_source_count": str(len(bullet_sources)),
                "effect_record_count": str(effect_record_count),
                "supported_target_effect_count": str(supported_target_count),
                "status": "resolved" if effect_record_count else "no_effects",
                "reason": "numeric AtkParam/Bullet/SpEffect graph resolved"
                if effect_record_count
                else "no target or shooter SpEffect is attached",
            }
        )

    # The verified script setups default to Vanilla's; other profiles supply their own path or none.
    persistent_csv = (
        persistent_roots_path
        if persistent_roots_path is not None
        else project_root / "tools/phase1/aow_persistent_effect_roots.csv"
    )
    persistent_rows = read_csv(persistent_csv) if persistent_roots else []
    signatures_by_aow: dict[int, list[tuple[float | bool, ...]]] = defaultdict(list)
    for mapping in persistent_rows:
        aow_id = int(mapping["aow_id"])
        expected_name = aow_names.get(aow_id)
        if expected_name != mapping["aow_name"]:
            raise ValueError(
                f"persistent effect mapping name mismatch for {aow_id}: "
                f"dataset={expected_name!r}, mapping={mapping['aow_name']!r}"
            )
        root_id = int(mapping["effect_root_id"])
        root_effect = effects.rows.get(root_id)
        if root_effect is None:
            raise ValueError(f"persistent SpEffect root {root_id} is absent for AoW {aow_id}")
        active_parent_id = root_id
        active_id = int(root_effect["cycleOccurrenceSpEffectId"])
        if active_id <= 0 or active_id not in effects.rows:
            raise ValueError(f"persistent SpEffect root {root_id} has no resolvable cycle child")
        active_effect = effects.rows[active_id]
        if (
            not _has_payload(active_effect, DAMAGE_FIELDS + STATUS_FIELDS)
            and int(active_effect["atkOccurrenceSpEffectId"]) <= 0
        ):
            second_id = int(active_effect["cycleOccurrenceSpEffectId"])
            if second_id > 0 and second_id not in {root_id, active_id}:
                if second_id not in effects.rows:
                    raise ValueError(
                        f"persistent SpEffect root {root_id} cycle child {active_id} "
                        f"references absent cycle child {second_id}"
                    )
                active_parent_id = active_id
                active_id = second_id
                active_effect = effects.rows[active_id]
        occurrence_id = int(active_effect["atkOccurrenceSpEffectId"])
        occurrence = effects.rows.get(occurrence_id) if occurrence_id > 0 else None
        if occurrence_id > 0 and occurrence is None:
            raise ValueError(
                f"persistent effect {active_id} references absent attack occurrence {occurrence_id}"
            )
        overlapping_status = occurrence is not None and any(
            float(active_effect[field]) > 0 and float(occurrence[field]) > 0
            for _, field in STATUS_FIELDS
        )
        status_reason = (
            "persistent weapon and on-hit status overlap; their engine correction and stacking "
            "are unverified, so the buff status increment is not modeled"
        )
        common = {
            "aow_id": aow_id,
            "aow_name": expected_name,
            "sheet_row": 0,
            "activation_action_id": mapping["activation_action_id"],
            "hand_variant": mapping["hand_variant"],
            "is_canonical": mapping["is_canonical"],
        }
        records.append(
            _record(
                **common,
                source_kind="verified_script_setup",
                source_param_ids=(root_id,),
                effect_id=root_id,
                effect_name=effect_names.get(root_id, ""),
                effect=root_effect,
                role="persistent_setup",
                activation_timing="after_action",
                is_supported=True,
                reason=mapping["provenance"],
            )
        )
        records.append(
            _record(
                **common,
                source_kind="sp_effect_cycle",
                source_param_ids=(active_parent_id,),
                effect_id=active_id,
                effect_name=effect_names.get(active_id, ""),
                effect=active_effect,
                parent_effect_id=active_parent_id,
                link_kind="cycle",
                role="persistent_weapon_buff",
                activation_timing="after_action",
                is_supported=not overlapping_status,
                reason=(status_reason if overlapping_status else
                        "active persistent buff is the root effect's numeric cycle child"),
            )
        )
        signature = list(_effect_signature(active_effect))
        if occurrence is not None:
            records.append(
                _record(
                    **common,
                    source_kind="sp_effect_attack_occurrence",
                    source_param_ids=(active_id,),
                    effect_id=occurrence_id,
                    effect_name=effect_names.get(occurrence_id, ""),
                    effect=occurrence,
                    parent_effect_id=active_id,
                    link_kind="attack_occurrence",
                    role="persistent_on_hit",
                    activation_timing="while_buff_active",
                    is_supported=not overlapping_status,
                    reason=(status_reason if overlapping_status else
                            "on-hit payload is linked by atkOccurrenceSpEffectId and remains distinct"),
                )
            )
            signature.extend(_effect_signature(occurrence))
        signatures_by_aow[aow_id].append(tuple(signature))

    for aow_id, signatures in signatures_by_aow.items():
        if len(signatures) != 2 or signatures[0] != signatures[1]:
            raise ValueError(
                f"persistent right/left effect variants do not have equivalent payloads for AoW {aow_id}"
            )

    records.sort(
        key=lambda row: (
            int(row["aow_id"]),
            int(row["sheet_row"]),
            row["source_kind"],
            int(row["effect_id"]),
            int(row["parent_effect_id"]),
            row["hand_variant"],
        )
    )
    for index, row in enumerate(records, start=1):
        row["record_id"] = str(index)

    exclusions = [
        {
            "aow_id": row["aow_id"],
            "sheet_row": row["sheet_row"],
            "effect_id": row["effect_id"],
            "role": row["role"],
            "reason": row["reason"],
        }
        for row in records
        if row["is_supported"] == "0"
    ]
    exclusions = list({tuple(row.items()): row for row in exclusions + absent}.values())
    write_csv(phase1_dir / "aow_effect_data.csv", OUTPUT_FIELDS, records)
    write_csv(
        phase1_dir / "aow_effect_coverage.csv",
        [
            "aow_id",
            "sheet_row",
            "atk_id",
            "atk_effect_count",
            "bullet_source_count",
            "effect_record_count",
            "supported_target_effect_count",
            "status",
            "reason",
        ],
        coverage,
    )
    write_csv(
        phase1_dir / "aow_effect_exclusions.csv",
        ["aow_id", "sheet_row", "effect_id", "role", "reason"],
        exclusions,
    )
    print(f"Wrote {len(records)} ID-linked AoW effect records")
    print(f"Wrote {len(coverage)} AoW effect coverage rows")
    print(f"Wrote {len(exclusions)} explicit AoW effect exclusions")
