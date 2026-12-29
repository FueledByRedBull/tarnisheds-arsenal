"""Ash of War attack and route rows from a profile's own animations, hks and regulation.

Profiles without a motion workbook keyed to their attack IDs (Convergence) derive skill
attacks from the chain the game itself follows:

    SwordArtsParam.swordArtsTypeNew -> TAE section a(600 + type)
    hks category for the weapon     -> animation group 40000 + 100 * group
    TAE AttackBehavior/BulletBehavior event judge ID
    -> BehaviorParam_PC (weapon variation, its base variation, then 0)
    -> AtkParam_Pc directly, or Bullet.atkId_Bullet along the HitBulletID chain.
"""

from __future__ import annotations

import argparse
import re
import shutil
import struct
import sys
import tempfile
from collections import Counter, defaultdict
from dataclasses import dataclass, replace
from pathlib import Path
from typing import Collection, Mapping

ROOT = Path(__file__).resolve().parents[2]
if str(ROOT) not in sys.path:
    sys.path.insert(0, str(ROOT))

from tools.phase1.extract_motion_workbook import (  # noqa: E402
    AOW_ATTACK_FIELDS,
    ATTACK_PARAM_FIELDS,
    DAMAGE_TYPES,
    NATIVE_SKILL_ATTACK_FIELDS,
    ROUTE_ASSIGNMENT_FIELDS,
    is_damaging_row,
    load_attack_element_correct_ext_ids,
    verify_attack_rows_against_regulation,
)
from tools.phase1.param_binary import ParamValue, load_param_table  # noqa: E402
from tools.phase1.phase1_dump import format_float, read_csv, run_witchybnd, write_csv  # noqa: E402
from tools.phase1.profiles import SkillAnimationSources  # noqa: E402

ATTACK_BEHAVIOR_EVENT = 1
BULLET_BEHAVIOR_EVENT = 2
SP_EFFECT_EVENT = 66
SP_EFFECT_EVENTS = (66, 67, 302, 331)
COMBO_TRIGGER_EVENTS = (66, 67)
PC_BEHAVIOR_EVENT = 307
# Only values[1] in (2, 8) emit attacks (2 = shield/weapon attack, 8 = skill attack);
# values[1] == 4 marks dodge/i-frame windows on Quickstep/BHS/Raptor and must stay ignored.
PC_BEHAVIOR_ATTACK_TYPES = (2, 8)
BEHAVIOR_EVENTS = (ATTACK_BEHAVIOR_EVENT, BULLET_BEHAVIOR_EVENT, PC_BEHAVIOR_EVENT)
SKILL_TAE_OFFSET = 600
SKILL_ANIM_BASE = 40000
# SwordArtsParam.swordArtsTypeNew of "No Skill": the weapon has no skill to perform.
NO_SKILL_TYPE = 255
BOW_WEAPON_TYPES = frozenset({"BowSmall", "BowNormal", "BowLarge"})
WEAPON_OVERRIDE_FIELDS = ("aow_id", "weapon_id", "variant_weapon_type")
# Slots 5-9 of each ten are the Lacking FP versions of slots 0-4.
LACKING_FP_SLOT_OFFSET = 5
# GetSwordArtsRequestNew and follow-up cancel handlers in c0000.hks: these TAE SpEffects
# route R1/R2/L2 follow-ups to slots 10 and 20 of the same group.
COMBO_SP_EFFECT_SLOTS = {
    100050: 10,
    100051: 20,
    100052: 10,
    100053: 20,
    100054: 10,
    100055: 20,
    100287: 20,
}
# Charge-cancel SpEffects route to +1 (early release) or +2 (late/charged) within the
# current ten-slot block (e.g. 00 -> 01/02, 30 -> 31).
CHARGE_CANCEL_SP_EFFECT_OFFSETS = {100285: 1, 100286: 2}
# Behavior graph selectors SwordArtsOneShot_<group>_CMSG, indexed by the hks
# SwordArtsOneShotCategory (arts_idx) set for a right-hand request.
ARTS_INDEX_ANIM_GROUPS = (0, 2, 3, 20, 24, 28, 42, 47, 48, 58, 59, 1)
# residentSpEffectId branches in c0000.hks: (swordArtsTypeNew, sp_effect_id) -> arts_idx.
RESIDENT_SP_EFFECT_ARTS_INDEX: Mapping[tuple[int, int], int] = {
    (1, 1886): 11,   # Stormcaller's Dirk -> group 1
    (9, 1879): 11,   # Velvet Sword of St. Trina -> group 1
    (173, 2101): 1,  # Huntress's Estoc -> group 2
    (208, 2100): 1,  # Monk's Flamemace (Fire Monk's Fury) -> group 2
    (312, 1878): 1,  # Glaive of the Crusade -> group 2
    (320, 2102): 1,  # Halberd of the Deceiver -> group 2
}
# Engine constants the hks reads but does not define; each equals the wepmotionCategory
# of the weapon types it names.
WEAPON_CATEGORY_CONSTANTS = {
    "WEAPON_CATEGORY_SHORT_SWORD": 20,
    "WEAPON_CATEGORY_CLAW": 22,
    "WEAPON_CATEGORY_TWINBLADE": 24,
    "WEAPON_CATEGORY_CURVEDSWORD": 28,
    "WEAPON_CATEGORY_LARGE_RAPIER": 39,
    "WEAPON_CATEGORY_FIST": 42,
    "WEAPON_CATEGORY_LARGE_ARROW": 45,
    "WEAPON_CATEGORY_LARGE_SHIELD": 47,
    "WEAPON_CATEGORY_SMALL_SHIELD": 48,
    "WEAPON_CATEGORY_THROW_DAGGER": 53,
    "WEAPON_CATEGORY_MARTIAL_ARTS": 55,
    "WEAPON_CATEGORY_PERFUME_BOTTLE": 56,
    "WEAPON_CATEGORY_DUELING_SHIELD": 57,
    "WEAPON_CATEGORY_BACKHAND_SWORD": 58,
    "WEAPON_CATEGORY_LIGHT_LARGE_SWORD": 60,
    "WEAPON_CATEGORY_LARGE_KATANA": 61,
    "WEAPON_CATEGORY_BEAST_CLAW": 62,
}
# GetSwordArtsDiffCategory branches ported below; extraction stops if the script drops one.
CATEGORY_SCRIPT_MARKERS = (
    "170 <= artID and artID < 255 or artID >= 300 or AowCat_blacklist[artID]",
    "if artID == 169 then",
    "if wepCat == WEAPON_CATEGORY_CLAW then",
    "elseif wep_cat1 == WEAPON_CATEGORY_LIGHT_LARGE_SWORD then",
    "if wepCat == WEAPON_CATEGORY_LARGE_RAPIER then",
    "(artID == 90 or artID == 98 or artID == 151 or artID == 152)",
    "if artID >= 90 and artID <= 99 and",
)
REQUEST_SCRIPT_MARKERS = (
    "elseif env(GetSpEffectID, 100052) == TRUE then request = SWORDARTS_REQUEST_RIGHT_COMBO_1",
    "elseif env(GetSpEffectID, 100053) == TRUE then request = SWORDARTS_REQUEST_RIGHT_COMBO_2",
    'if env(GetSpEffectID, 100054) == TRUE then r1 = "W_SwordArtsOneShotComboEnd"',
    'elseif env(GetSpEffectID, 100055) == TRUE then r1 = "W_SwordArtsOneShotComboEnd_2"',
    'if env(GetSpEffectID, 100050) == TRUE then r2 = "W_SwordArtsOneShotComboEnd"',
    'elseif env(GetSpEffectID, 100051) == TRUE then r2 = "W_SwordArtsOneShotComboEnd_2"',
    'ExecEventAllBody("W_SwordArtsChargeCancelEarly")',
    'ExecEventAllBody("W_SwordArtsChargeCancelLate")',
    'elseif env(GetSpEffectID, 100287) == TRUE then ExecEventAllBody("W_SwordArtsOneShotComboEnd_2")',
)
PHYSICAL_ATTRIBUTES = {
    0: "slash",
    1: "strike",
    2: "pierce",
    3: "standard",
    252: "adaptive_secondary",
    253: "adaptive_primary",
}
BEHAVIOR_FIELDS = ("refType", "refId", "stamina")
BULLET_FIELDS = (
    "atkId_Bullet",
    "HitBulletID",
    "intervalCreateBulletId",
    "numShoot",
    "shootAngleInterval",
    "FollowType",
    "life",
    "homingAngle",
    "isUseSharedHitList",
)
WEAPON_FIELDS = (
    "behaviorVariationId",
    "wepmotionCategory",
    "wepmotionOneHandId",
    "residentSpEffectId",
    "residentSpEffectId1",
    "residentSpEffectId2",
)
# Normal moves in the weapon's own section a(wepmotionCategory), by weapons.csv poise column.
NORMAL_MOVE_ANIMS = {
    "one_hand_light_poise": 30000,
    "one_hand_heavy_poise": 30505,
    "one_hand_charged_heavy_poise": 30500,
    "one_hand_jumping_light_poise": 31030,
    "one_hand_jumping_heavy_poise": 31230,
    "two_hand_light_poise": 32000,
    "two_hand_heavy_poise": 32505,
    "two_hand_charged_heavy_poise": 32500,
    "two_hand_jumping_light_poise": 33030,
    "two_hand_jumping_heavy_poise": 33230,
}


def _heavy_special_routes(first_anim: int) -> tuple[tuple[str, str, tuple[int, ...]], ...]:
    return (
        ("1h_uncharged", "1H / Uncharged", (first_anim + 5, first_anim + 15)),
        ("1h_charged", "1H / Charged", (first_anim, first_anim + 10)),
        ("2h_uncharged", "2H / Uncharged", (first_anim + 2005, first_anim + 2015)),
        ("2h_charged", "2H / Charged", (first_anim + 2000, first_anim + 2010)),
    )


# Skills whose hits are moves in the weapon's own section rather than a(600 + type):
# (route ID, label, animations). War Cry and Barbaric Roar turn the R2 into HeavySpecial
# (hks SpEffects 1811/1816 and 1681/1686), and Shield Strike is the shield's own chain.
WEAPON_SECTION_ROUTES: Mapping[int, tuple[tuple[str, str, tuple[int, ...]], ...]] = {
    650: _heavy_special_routes(30600),
    651: _heavy_special_routes(30620),
    1008: _heavy_special_routes(30600),
    1058: _heavy_special_routes(30600),
    1065: _heavy_special_routes(30600),
    8000: (("full", "Full sequence", (35000, 35010, 35020, 35030)),),
}
# Skills whose HeavySpecial animations (< 40000) live inside the skill's own TAE section
# rather than the weapon category section (Golden Tempering lives in a852.tae).
SKILL_SECTION_ROUTES: Mapping[int, tuple[tuple[str, str, tuple[int, ...]], ...]] = {
    1052: (
        ("uncharged", "Uncharged", (30605,)),
        ("charged", "Charged", (30600,)),
    ),
}
# Carian Retaliation's parry fires this behavior from an SpEffect, not a TAE event.
EFFECT_BEHAVIORS = {305: (2140,)}
# Effect roles that need a route even on a hit without damage.
ROUTE_EFFECT_ROLES = {"per_hit_status", "per_hit_attack_power", "replacement_or_chained"}
EXCLUSION_FIELDS = ("aow_id", "weapon_id", "tae_section", "anim_id", "judge_id", "reason")
AOW_COVERAGE_FIELDS = (
    "aow_id",
    "aow_name",
    "status",
    "standard_rows",
    "damaging_rows",
    "lacking_fp_rows",
    "variant_rows",
    "bullet_rows",
    "parry_rows",
    "unique_collision_rows",
)
NATIVE_COVERAGE_FIELDS = (
    "weapon_id",
    "weapon_name",
    "native_skill_id",
    "native_skill_name",
    "tae_section",
    "anim_group",
    "attack_rows",
    "damaging_rows",
    "status",
)


@dataclass(frozen=True)
class TaeEvent:
    event_type: int
    start: float
    values: tuple[int, ...]
    direction: int = 0


@dataclass(frozen=True)
class CategoryScript:
    categories: Mapping[int, frozenset[int]]
    whitelist: frozenset[int]
    blacklist: frozenset[int]
    # Right-hand selector branches in script order: ("category" | "weapon", key, arts_idx).
    arts_index_branches: tuple[tuple[str, int, int], ...]


@dataclass(frozen=True)
class SkillHit:
    anim_id: int
    hit_order: int
    judge_id: int
    behavior_id: int
    attack_id: int
    is_bullet: bool
    stamina: int
    # Position among the attacks one behavior applies.
    chain_index: int = 0
    # Bullet IDs from this behavior's chain whose atkId_Bullet equals attack_id.
    # Excluded from SkillHit.key so identical hits across weapons still merge.
    spawned_bullet_ids: frozenset[int] = frozenset()
    hit_count: int = 1

    @property
    def key(self) -> tuple[int, int, int, int, int]:
        # What a row records: behaviors that reach the same attack and cost are the same hit.
        return (self.anim_id, self.hit_order, self.chain_index, self.stamina, self.attack_id)


@dataclass(frozen=True)
class _Resolution:
    """A skill's hits for one animation group and behavior variation."""

    tae_section: int
    group: int
    hits: tuple[SkillHit, ...]
    problems: tuple[tuple[int, int, str], ...]
    missing: str
    variation_id: int = 0
    has_sp_effect_event: bool = False

    @property
    def content(self) -> frozenset[tuple[int, int, int, int, int, int]]:
        return frozenset((*hit.key, hit.hit_count) for hit in self.hits)


@dataclass
class _Skill:
    """Rows of one skill ID, shared by the AoW and native tables so routes stay consistent."""

    name: str
    tae_section: int
    rows: dict[tuple[str, int, int, int, int, int], dict[str, str]]


def read_tae(
    data: bytes, first_anim_id: int = 0, anim_ids: Collection[int] | None = None
) -> dict[int, tuple[TaeEvent, ...]]:
    """Behavior and SpEffect events of a 64-bit little-endian TAE3 file's animations
    numbered from first_anim_id, or only anim_ids when given."""
    if data[:4] != b"TAE " or data[4] != 0 or data[7] != 0xFF:
        raise ValueError("not a 64-bit little-endian TAE file")

    def unpack(fmt: str, offset: int) -> tuple:
        # struct accepts negative offsets as counting from the end; a corrupt pointer must fail.
        if offset < 0:
            raise ValueError(f"TAE offset {offset} is negative")
        return struct.unpack_from(fmt, data, offset)

    try:
        anim_count = unpack("<i", 0x54)[0]
        table_offset = unpack("<q", 0x58)[0]
        anims: dict[int, tuple[TaeEvent, ...]] = {}
        for index in range(anim_count):
            anim_id, anim_offset = unpack("<qq", table_offset + 16 * index)
            if anim_id < first_anim_id or (anim_ids is not None and anim_id not in anim_ids):
                continue
            header_offset = unpack("<q", anim_offset)[0]
            event_count = unpack("<i", anim_offset + 32)[0]
            events = []
            for event_index in range(event_count):
                start_offset, _end_offset, data_offset = unpack("<qqq", header_offset + 24 * event_index)
                event_type = unpack("<i", data_offset)[0]
                if event_type not in (*BEHAVIOR_EVENTS, *SP_EFFECT_EVENTS):
                    continue
                params_offset = unpack("<q", data_offset + 8)[0]
                if event_type == 331:
                    count = 2
                elif event_type in SP_EFFECT_EVENTS:
                    count = 1
                else:
                    count = 3
                values = unpack(f"<{count}i", params_offset)
                if event_type == PC_BEHAVIOR_EVENT and values[1] not in PC_BEHAVIOR_ATTACK_TYPES:
                    continue
                direction = 0
                if (
                    event_type == ATTACK_BEHAVIOR_EVENT
                    and params_offset + 16 <= len(data)
                    and (data_offset < params_offset or params_offset + 16 <= data_offset)
                ):
                    direction = unpack("<i", params_offset + 12)[0]
                events.append(
                    TaeEvent(
                        event_type,
                        unpack("<f", start_offset)[0],
                        values,
                        direction,
                    )
                )
            if anim_id in anims:
                raise ValueError(f"duplicate TAE animation {anim_id}")
            anims[anim_id] = tuple(events)
    except struct.error as error:
        raise ValueError(f"TAE structure exceeds file bounds: {error}") from error
    return anims


def _lua_table(text: str, name: str) -> str:
    match = re.search(rf"{re.escape(name)}\s*=\s*\{{(.*?)\n\s*\}}", text, re.DOTALL)
    if match is None:
        raise ValueError(f"hks table {name} not found")
    return re.sub(r"--[^\n]*", "", match.group(1))


def parse_category_script(category_text: str, request_text: str) -> CategoryScript:
    missing = [
        marker
        for markers, text in ((CATEGORY_SCRIPT_MARKERS, category_text), (REQUEST_SCRIPT_MARKERS, request_text))
        for marker in markers
        if marker not in re.sub(r"\s+", " ", text)
    ]
    if missing:
        raise ValueError(f"skill category script changed; missing: {missing}")
    constants = dict(WEAPON_CATEGORY_CONSTANTS)
    for name, number in re.findall(r"^(SWORD_ART_DIFF_CAT_\w+)\s*=\s*(\d+)", category_text, re.M):
        constants[name] = int(number)

    def value(name: str) -> int:
        if name not in constants:
            raise ValueError(f"unknown hks category constant {name}")
        return constants[name]

    def ids(name: str) -> frozenset[int]:
        return frozenset(int(art_id) for art_id in re.findall(r"\[(\d+)\]", _lua_table(category_text, name)))

    categories = {
        int(art_id): frozenset(value(name.strip()) for name in body.split(",") if name.strip())
        for art_id, body in re.findall(
            r"\[(\d+)\]\s*=\s*\{([^}]*)\}", _lua_table(category_text, "SwordArtsCategory")
        )
    }
    # Category-only and weapon-ID-only branches of the right-hand request choose the
    # selector index, first match wins; branches keyed on a SpEffect or state are skipped.
    block = request_text.split("elseif request == SWORDARTS_REQUEST_RIGHT_NORMAL then", 1)[-1]
    block = re.sub(r"--[^\n]*", "", block.split('SetVariable("SwordArtsOneShotCategory"', 1)[0])
    branches: list[tuple[str, int, int]] = []
    for condition, index in re.findall(
        r"\b(?:if|elseif)\s+((?:(?!\bthen\b).)*?)\s+then\s+arts_idx\s*=\s*(\d+)", block, re.DOTALL
    ):
        names = re.findall(r"arts_cat\s*==\s*(\w+)", condition)
        weapon = re.fullmatch(r'\s*c_WeaponSwordArts\s*==\s*"(\d+)"\s*', condition)
        if names and not re.sub(r"arts_cat\s*==\s*\w+|\bor\b|\s", "", condition):
            branches += [("category", value(name), int(index)) for name in names]
        elif weapon:
            branches.append(("weapon", int(weapon.group(1)), int(index)))
    category_indexes = [index for kind, _, index in branches if kind == "category"]
    if not category_indexes or max(category_indexes) >= len(ARTS_INDEX_ANIM_GROUPS):
        raise ValueError("right-hand Sword Arts category selection was not found")
    return CategoryScript(
        categories=categories,
        whitelist=ids("local AowCat_whitelist"),
        blacklist=ids("local AowCat_blacklist"),
        arts_index_branches=tuple(branches),
    )


def sword_arts_diff_category(script: CategoryScript, art_id: int, idle_cat: int, wep_cat: int) -> int:
    """GetSwordArtsDiffCategory for a right-hand, one-handed request."""
    constant = WEAPON_CATEGORY_CONSTANTS
    if art_id not in script.whitelist and (
        170 <= art_id < 255 or art_id >= 300 or art_id in script.blacklist
    ):
        return 0
    if art_id == 169:
        return constant["WEAPON_CATEGORY_LARGE_ARROW"]
    cousin = wep_cat
    if wep_cat == constant["WEAPON_CATEGORY_CLAW"]:
        cousin = constant["WEAPON_CATEGORY_FIST"]
    elif wep_cat == constant["WEAPON_CATEGORY_LIGHT_LARGE_SWORD"]:
        return 0
    idle = idle_cat - 10 if idle_cat >= 10 else idle_cat
    if wep_cat == constant["WEAPON_CATEGORY_LARGE_RAPIER"]:
        idle = 0
    if art_id in (90, 98, 151, 152) and wep_cat == constant["WEAPON_CATEGORY_DUELING_SHIELD"]:
        return 0
    categories = script.categories.get(art_id)
    if categories is None:
        return 0
    if wep_cat in categories:
        return wep_cat
    if cousin in categories:
        return cousin
    if 90 <= art_id <= 99:
        return 0
    return idle if idle in categories else 0


def skill_anim_group(
    script: CategoryScript,
    art_id: int,
    idle_cat: int,
    wep_cat: int,
    weapon_id: int | None = None,
    resident_sp_effects: Collection[int] = (),
) -> int | None:
    """The skill animation group, or None when the script picks an index with no known group."""
    category = sword_arts_diff_category(script, art_id, idle_cat, wep_cat)
    index = next(
        (
            index
            for kind, key, index in script.arts_index_branches
            if key == (category if kind == "category" else weapon_id)
        ),
        None,
    )
    if index is None:
        index = next(
            (
                mapped
                for sp_effect in resident_sp_effects
                if (mapped := RESIDENT_SP_EFFECT_ARTS_INDEX.get((art_id, sp_effect))) is not None
            ),
            0,
        )
    return ARTS_INDEX_ANIM_GROUPS[index] if index < len(ARTS_INDEX_ANIM_GROUPS) else None


def variation_chain(variation_id: int) -> tuple[int, ...]:
    return tuple(dict.fromkeys((variation_id, variation_id // 100 * 100, 0)))


def behavior_param_id(judge_id: int, variation_id: int) -> int:
    # Judges below 1000 are weapon-attack behaviors, which live in the 1xxxxxxxx rows.
    category, rest = divmod(judge_id, 1000)
    return max(category, 1) * 100_000_000 + variation_id * 1000 + rest


def resolve_behavior(
    judge_id: int,
    variation_id: int,
    behaviors: Mapping[int, Mapping[str, ParamValue]],
) -> int | None:
    for variation in variation_chain(variation_id):
        behavior_id = behavior_param_id(judge_id, variation)
        if behavior_id in behaviors:
            return behavior_id
    return None


def _homing_phalanx_hit_count(bullet: Mapping[str, ParamValue]) -> int:
    """Return numShoot only for unshared, zero-interval, infinite-life homing phalanxes."""
    num_shoot = int(bullet.get("numShoot", 1))
    if (
        num_shoot > 1
        and not bool(bullet.get("isUseSharedHitList", False))
        and float(bullet.get("shootAngleInterval", 0.0)) == 0.0
        and int(bullet.get("FollowType", 0)) == 1
        and float(bullet.get("life", 0.0)) == -1.0
        and float(bullet.get("homingAngle", 0.0)) > 0.0
    ):
        return num_shoot
    return 1


def behavior_attacks_with_bullets(
    behavior: Mapping[str, ParamValue],
    bullets: Mapping[int, Mapping[str, ParamValue]],
) -> tuple[list[tuple[int, bool, frozenset[int], int]], list[str]]:
    """(AtkParam ID, is bullet, scoped bullet IDs, hit count) tuples and unmodeled reasons."""
    ref_id = int(behavior["refId"])
    ref_type = int(behavior["refType"])
    if ref_type == 0:
        return ([(ref_id, False, frozenset(), 1)] if ref_id > 0 else []), []
    if ref_type != 1:
        return [], [f"unsupported_behavior_ref_type_{ref_type}"]
    order: list[int] = []
    bullet_ids_by_attack: dict[int, set[int]] = defaultdict(set)
    hit_count_by_attack: dict[int, int] = {}
    problems: list[str] = []
    seen: set[int] = set()
    # Timer-spawned bullets count once, as the Vanilla workbook lists them.
    pending = [ref_id]
    while pending:
        bullet_id = pending.pop()
        if bullet_id <= 0 or bullet_id in seen:
            continue
        seen.add(bullet_id)
        bullet = bullets.get(bullet_id)
        if bullet is None:
            problems.append("missing_bullet")
            continue
        attack_id = int(bullet["atkId_Bullet"])
        # A chain or timer repeating one attack counts it once, as the workbook does.
        if attack_id > 0:
            if attack_id not in bullet_ids_by_attack:
                order.append(attack_id)
                hit_count_by_attack[attack_id] = 1
            bullet_ids_by_attack[attack_id].add(bullet_id)
            hit_count_by_attack[attack_id] = max(
                hit_count_by_attack[attack_id], _homing_phalanx_hit_count(bullet)
            )
        pending += [int(bullet["intervalCreateBulletId"]), int(bullet["HitBulletID"])]
    return (
        [
            (attack_id, True, frozenset(bullet_ids_by_attack[attack_id]), hit_count_by_attack[attack_id])
            for attack_id in order
        ],
        problems,
    )


def behavior_attacks(
    behavior: Mapping[str, ParamValue],
    bullets: Mapping[int, Mapping[str, ParamValue]],
) -> tuple[list[tuple[int, bool]], list[str]]:
    """(AtkParam ID, is bullet) pairs a behavior applies, and why any hits stay unmodeled."""
    detailed, problems = behavior_attacks_with_bullets(behavior, bullets)
    return [(attack_id, is_bullet) for attack_id, is_bullet, _, _ in detailed], problems


def anim_slot(anim_id: int) -> int:
    return anim_id % 100


def is_lacking_fp_slot(slot: int) -> bool:
    return slot % 10 >= LACKING_FP_SLOT_OFFSET


def is_lacking_fp_anim(anim_id: int) -> bool:
    # Only skill animations use the Lacking FP slots; a normal move's number means nothing here.
    return anim_id >= SKILL_ANIM_BASE and is_lacking_fp_slot(anim_slot(anim_id))


def group_anims(
    section: Mapping[int, tuple[TaeEvent, ...]], group: int
) -> dict[int, tuple[TaeEvent, ...]]:
    first = SKILL_ANIM_BASE + 100 * group
    return {anim_id: events for anim_id, events in section.items() if first <= anim_id < first + 100}


def _resolve_event_behavior(
    event: TaeEvent,
    judge_id: int,
    variation_id: int,
    behaviors: Mapping[int, Mapping[str, ParamValue]],
) -> int | None:
    behavior_id = resolve_behavior(judge_id, variation_id, behaviors)
    if behavior_id is not None:
        return behavior_id
    # Prayerful Strike (a657:40000/40005) and Regal Beastclaw (a844) emit EV1 with
    # aidx=2, dir=1, jdg=2, which the engine dispatches to BehaviorParam_PC 400000002.
    if (
        event.event_type == ATTACK_BEHAVIOR_EVENT
        and event.values[1] == 2
        and event.direction == 1
        and (400_000_000 + judge_id) in behaviors
    ):
        return 400_000_000 + judge_id
    # Swift Slash LFP (a877:40005) emits judges 6072/6073 whose rows live at 700000072/073.
    if (
        judge_id in (6072, 6073)
        and behavior_param_id(judge_id, 0) not in behaviors
        and behavior_param_id(judge_id + 1000, 0) in behaviors
    ):
        return behavior_param_id(judge_id + 1000, 0)
    return None


def skill_hits(
    anims: Mapping[int, tuple[TaeEvent, ...]],
    variation_id: int,
    behaviors: Mapping[int, Mapping[str, ParamValue]],
    bullets: Mapping[int, Mapping[str, ParamValue]],
) -> tuple[list[SkillHit], list[tuple[int, int, str]]]:
    """Resolved hits in animation and time order, and (anim, judge, reason) problems."""
    hits: list[SkillHit] = []
    problems: list[tuple[int, int, str]] = []
    for anim_id, events in sorted(anims.items()):
        behavior_events = sorted(
            (event for event in events if event.event_type in BEHAVIOR_EVENTS),
            key=lambda event: event.start,
        )
        # A volley of one bullet attack counts once per animation, as the workbook lists it.
        shot: dict[int, int] = {}
        for hit_order, event in enumerate(behavior_events, start=1):
            judge_id = event.values[2]
            if judge_id < 0:
                problems.append((anim_id, judge_id, "negative_judge"))
                continue
            behavior_id = _resolve_event_behavior(event, judge_id, variation_id, behaviors)
            if behavior_id is None:
                problems.append((anim_id, judge_id, "unresolved_behavior"))
                continue
            behavior = behaviors[behavior_id]
            attacks, attack_problems = behavior_attacks_with_bullets(behavior, bullets)
            problems.extend((anim_id, judge_id, reason) for reason in attack_problems)
            if not attacks and not attack_problems:
                problems.append((anim_id, judge_id, "behavior_without_attack"))
            for chain_index, (attack_id, is_bullet, spawned_bullet_ids, hit_count) in enumerate(attacks):
                if is_bullet:
                    if attack_id in shot:
                        prev_index = shot[attack_id]
                        prev = hits[prev_index]
                        hits[prev_index] = replace(
                            prev,
                            spawned_bullet_ids=prev.spawned_bullet_ids | spawned_bullet_ids,
                            hit_count=max(prev.hit_count, hit_count),
                        )
                        continue
                    shot[attack_id] = len(hits)
                hits.append(
                    SkillHit(
                        anim_id=anim_id,
                        hit_order=hit_order,
                        judge_id=judge_id,
                        behavior_id=behavior_id,
                        attack_id=attack_id,
                        is_bullet=is_bullet,
                        stamina=int(behavior["stamina"]),
                        chain_index=chain_index,
                        spawned_bullet_ids=spawned_bullet_ids if is_bullet else frozenset(),
                        hit_count=hit_count,
                    )
                )
    return hits, problems


def _combo_successors(anims: Mapping[int, tuple[TaeEvent, ...]]) -> tuple[dict[int, list[int]], dict[tuple[int, int], int]]:
    successors: dict[int, list[int]] = {}
    edge_sp: dict[tuple[int, int], int] = {}
    for anim_id, events in anims.items():
        slot = anim_slot(anim_id)
        base = anim_id - slot
        slot_block = (slot // 10) * 10
        targets: set[int] = set()
        if not is_lacking_fp_slot(slot):
            for event in events:
                if event.event_type not in COMBO_TRIGGER_EVENTS or not event.values:
                    continue
                sp_id = event.values[0]
                target: int | None = None
                if (combo_slot := COMBO_SP_EFFECT_SLOTS.get(sp_id)) is not None:
                    target = base + combo_slot
                elif (charge_offset := CHARGE_CANCEL_SP_EFFECT_OFFSETS.get(sp_id)) is not None:
                    target = base + slot_block + charge_offset
                if target is not None and target in anims and target != anim_id:
                    targets.add(target)
                    edge_sp.setdefault((anim_id, target), sp_id)
        successors[anim_id] = sorted(targets)
    return successors, edge_sp


def combo_routes(anims: Mapping[int, tuple[TaeEvent, ...]]) -> list[list[int]]:
    """Every full-FP action chain: a root animation, then each combo continuation."""
    successors, _ = _combo_successors(anims)
    continuations = {anim for targets in successors.values() for anim in targets}
    routes: list[list[int]] = []

    def extend(chain: list[int]) -> None:
        routes.append(chain)
        for successor in successors[chain[-1]]:
            if successor not in chain:
                extend([*chain, successor])

    for anim_id in sorted(anims):
        if not is_lacking_fp_slot(anim_slot(anim_id)) and anim_id not in continuations:
            extend([anim_id])
    return routes


def format_poise(value: float) -> str:
    text = f"{value:.3f}".rstrip("0")
    return text + "0" if text.endswith(".") else text


def move_poise(
    events: tuple[TaeEvent, ...],
    variation_id: int,
    base_poise: float,
    behaviors: Mapping[int, Mapping[str, ParamValue]],
    bullets: Mapping[int, Mapping[str, ParamValue]],
    attacks: Mapping[int, Mapping[str, ParamValue]],
) -> str:
    """A move's stance damage per contact, in the Vanilla workbook's notation."""
    parts = []
    for hit in skill_hits({0: events}, variation_id, behaviors, bullets)[0]:
        attack = attacks.get(hit.attack_id)
        if attack is None:
            continue
        correction, fixed = float(attack["atkSuperArmorCorrection"]), float(attack["atkSuperArmor"])
        if correction or fixed:
            value = format_poise(base_poise * correction / 100 + fixed)
            parts.append(f"({value} Bullet)" if hit.is_bullet else value)
    return " + ".join(parts)


def _slot_label(
    slot: int,
    is_follow_up: bool,
    *,
    trigger_sp: int | None = None,
    has_hold_loop: bool = False,
    has_rush_loop: bool = False,
) -> str:
    if trigger_sp == 100285:
        return "Charge release"
    if trigger_sp == 100286:
        return "Charged"
    if trigger_sp == 100054:
        return "R1 exit"
    if trigger_sp == 100055:
        return "R1 follow-up"
    if trigger_sp == 100050:
        return "R2 exit"
    if trigger_sp == 100051:
        return "R2 follow-up"
    if has_hold_loop:
        if slot in (51, 52, 53):
            return "Hold loop (1 loop)"
        if slot in (60, 62, 63):
            return "R1 exit"
        if slot in (70, 72, 73):
            return "R2 exit"
    if has_rush_loop:
        if slot % 10 == 3:
            return "Hold loop (1 loop)"
        if slot % 10 == 4:
            return "Loop exit"
    if is_follow_up:
        return f"Follow-up {slot // 10}"
    return "Activation" if slot == 0 else f"Animation slot {slot:02d}"


def build_attack_row(
    hit: SkillHit,
    *,
    sheet_row: int,
    aow_id: int,
    aow_name: str,
    variant: str,
    attack: Mapping[str, ParamValue],
) -> dict[str, str]:
    lacking_fp = is_lacking_fp_anim(hit.anim_id)
    attribute = int(attack["atkAttribute"])
    if attribute not in PHYSICAL_ATTRIBUTES:
        raise ValueError(f"AtkParam {hit.attack_id} has unsupported atkAttribute {attribute}")
    sequence = f"a{hit.anim_id:06d}"
    raw_name = f"{aow_name} {sequence} [{hit.hit_order}]".lstrip()
    if variant:
        raw_name = f"[{variant}] {raw_name}"
    if lacking_fp:
        raw_name += " (Lacking FP)"
    row = {
        "sheet_row": str(sheet_row),
        "aow_id": str(aow_id),
        "aow_name": aow_name,
        "raw_name": raw_name,
        "variant_weapon_type": variant,
        "sequence_variant": sequence,
        "hit_kind": "bullet" if hit.is_bullet else "direct",
        "hit_order": str(hit.hit_order),
        "is_lacking_fp": "1" if lacking_fp else "0",
        "atk_id": str(hit.attack_id),
        "is_bullet_attack": "1" if hit.is_bullet else "0",
        "is_throw_attack": "1" if int(attack["throwFlag"]) == 2 else "0",
        "physical_attack_attribute": PHYSICAL_ATTRIBUTES[attribute],
        "stamina_cost": format_float(hit.stamina),
        "stamina_cost_mode": "weapon_scaled",
    }
    for column, field in ATTACK_PARAM_FIELDS.items():
        value = attack[field]
        if column.startswith("is_"):
            row[column] = "1" if value else "0"
        elif column.startswith(("sp_effect_id", "overwrite_")):
            row[column] = str(int(value))
        else:
            row[column] = format_float(float(value))
    row["is_damaging"] = "1" if is_damaging_row(
        {damage: float(row[f"{damage}_mv"]) for damage in DAMAGE_TYPES},
        {damage: float(row[f"attack_base_{damage}"]) for damage in DAMAGE_TYPES},
        row["is_add_base_atk"] == "1",
        row["is_arrow_attack"] == "1",
        hit.is_bullet,
    ) else "0"
    return row


def _row_signature(rows: list[dict[str, str]]) -> tuple[tuple[str, str], ...]:
    """Comparable signature of an animation's rows for deduplicating exit variants."""
    return tuple(
        sorted((row.get("hit_order", ""), row.get("atk_id", "")) for row in rows)
    )


def _has_sp_effect_event(anims: Mapping[int, tuple[TaeEvent, ...]]) -> bool:
    return any(
        not is_lacking_fp_anim(anim_id) and event.event_type in SP_EFFECT_EVENTS
        for anim_id, events in anims.items()
        for event in events
    )


def _has_dummy_behavior(
    anims: Mapping[int, tuple[TaeEvent, ...]],
    variation_id: int,
    behaviors: Mapping[int, Mapping[str, ParamValue]],
) -> bool:
    for anim_id, events in anims.items():
        if is_lacking_fp_anim(anim_id):
            continue
        for event in events:
            if event.event_type not in BEHAVIOR_EVENTS:
                continue
            behavior_id = _resolve_event_behavior(event, event.values[2], variation_id, behaviors)
            if behavior_id is not None and int(behaviors[behavior_id]["refId"]) == 0:
                return True
    return False


def route_assignments(
    aow_id: int,
    aow_name: str,
    anims: Mapping[int, tuple[TaeEvent, ...]],
    rows: list[dict[str, str]],
    effect_rows: Collection[int] = (),
    hit_count_by_row: Mapping[tuple[int, int], int] | None = None,
) -> list[dict[str, str | int]]:
    """Assign one variant's rows to every combo chain of its animation group that deals
    damage or carries a supported per-hit effect (effect_rows holds those sheet rows)."""
    rows_by_anim: dict[int, list[dict[str, str]]] = defaultdict(list)
    for row in rows:
        rows_by_anim[int(row["sequence_variant"][1:])].append(row)

    def counts(row: dict[str, str]) -> bool:
        return row["is_damaging"] == "1" or int(row["sheet_row"]) in effect_rows

    def anim_counts(anim_id: int) -> bool:
        return any(counts(row) for row in rows_by_anim[anim_id])

    full_fp_anims = {
        anim_id for anim_id in anims if not is_lacking_fp_slot(anim_slot(anim_id))
    }
    _, edge_sp = _combo_successors(anims)
    chains = [
        chain
        for chain in combo_routes(anims)
        if any(anim_counts(anim_id) for anim_id in chain)
    ]

    # Detect labeled 1-loop hold/stance routes:
    # 1. Stance holding loops (slots 50/51/52/53) with R1 (60/62/63) and R2 (70/72/73) exits.
    hold_loop_anims = sorted(
        anim_id
        for anim_id in full_fp_anims
        if anim_slot(anim_id) in (51, 52, 53) and anim_counts(anim_id)
    )
    has_hold_loop = bool(hold_loop_anims) and any(
        anim_slot(anim_id) in (50, 51, 52, 53) for anim_id in full_fp_anims
    )
    extra_chains: list[tuple[list[int], str, str]] = []
    if has_hold_loop:
        primary_loop = hold_loop_anims[0]
        base = primary_loop - anim_slot(primary_loop)
        # Synthesize 1-loop + R1 exit / R2 exit routes, skipping duplicate exit signatures.
        for exit_slots, exit_kind, exit_label in (
            ((60, 62, 63), "r1", "R1 exit"),
            ((70, 72, 73), "r2", "R2 exit"),
        ):
            seen_exit_sigs: set[tuple[tuple[str, str], ...]] = set()
            for exit_slot in exit_slots:
                exit_anim = base + exit_slot
                if exit_anim not in full_fp_anims or not anim_counts(exit_anim):
                    continue
                sig = _row_signature(rows_by_anim[exit_anim])
                if sig and sig in seen_exit_sigs:
                    continue
                seen_exit_sigs.add(sig)
                exit_chains = [c for c in chains if c[0] == exit_anim]
                if not exit_chains:
                    exit_chains = [[exit_anim]]
                for tail in exit_chains:
                    if tail == [exit_anim]:
                        route_id = f"hold_loop_{exit_kind}" if exit_slot == exit_slots[0] else f"hold_loop_{exit_kind}_{exit_slot:02d}"
                        label = f"Hold loop (1 loop) + {exit_label}"
                    else:
                        tail_slots = "_".join(f"{anim_slot(a):02d}" for a in tail)
                        route_id = f"hold_loop_{tail_slots}"
                        label = " + ".join(
                            [
                                "Hold loop (1 loop)",
                                exit_label,
                                *(
                                    _slot_label(
                                        anim_slot(a),
                                        True,
                                        trigger_sp=edge_sp.get((tail[idx - 1], a)),
                                        has_hold_loop=True,
                                    )
                                    for idx, a in enumerate(tail[1:], start=1)
                                ),
                            ]
                        )
                    extra_chains.append(([primary_loop, *tail], route_id, label))
        extra_chains.append(([primary_loop], "hold_loop", "Hold loop (1 loop)"))

    # 2. Rushing loops (X0 -> X3 -> X4, e.g. 00 -> 03 -> 04 on Prelate's Charge).
    rush_loop_bases = sorted(
        {
            anim_id - (anim_slot(anim_id) % 10)
            for anim_id in full_fp_anims
            if anim_slot(anim_id) % 10 == 0
            and (anim_id + 3) in full_fp_anims
            and (anim_id + 4) in full_fp_anims
        }
    )
    has_rush_loop = bool(rush_loop_bases)
    for rush_base in rush_loop_bases:
        start_anim, loop_anim, exit_anim = rush_base, rush_base + 3, rush_base + 4
        if any(anim_counts(a) for a in (start_anim, loop_anim, exit_anim)):
            s0, s3, s4 = anim_slot(start_anim), anim_slot(loop_anim), anim_slot(exit_anim)
            extra_chains.append(
                (
                    [start_anim, loop_anim, exit_anim],
                    f"slots_{s0:02d}_{s3:02d}_{s4:02d}",
                    f"{_slot_label(s0, False)} + Hold loop (1 loop) + Loop exit",
                )
            )
            if anim_counts(start_anim) or anim_counts(exit_anim):
                extra_chains.append(
                    (
                        [start_anim, exit_anim],
                        f"slots_{s0:02d}_{s4:02d}",
                        f"{_slot_label(s0, False)} + Loop exit",
                    )
                )

    # Longest chains first, so a skill's full combo is its default route.
    combined: list[tuple[list[int], str, str]] = []
    seen_route_ids: set[str] = set()
    for chain, route_id, label in extra_chains:
        if route_id in seen_route_ids:
            continue
        seen_route_ids.add(route_id)
        combined.append((chain, route_id, label))
    for chain in sorted(chains, key=lambda item: (-len(item), item)):
        slots = [anim_slot(anim_id) for anim_id in chain]
        route_id = "slots_" + "_".join(f"{slot:02d}" for slot in slots)
        if route_id in seen_route_ids:
            continue
        seen_route_ids.add(route_id)
        label = " + ".join(
            _slot_label(
                slot,
                index > 0,
                trigger_sp=edge_sp.get((chain[index - 1], chain[index])) if index > 0 else None,
                has_hold_loop=has_hold_loop,
                has_rush_loop=has_rush_loop,
            )
            for index, slot in enumerate(slots)
        )
        combined.append((chain, route_id, label))

    combined.sort(key=lambda item: (-len(item[0]), item[0], item[1]))
    assignments: list[dict[str, str | int]] = []
    seen_keys: set[tuple[int, int, str]] = set()
    for priority, (chain, route_id, label) in enumerate(combined):
        for action_order, anim_id in enumerate(chain, start=1):
            for row in rows_by_anim[anim_id]:
                sheet_row = int(row["sheet_row"])
                key = (aow_id, sheet_row, route_id)
                if key in seen_keys:
                    continue
                seen_keys.add(key)
                assignments.append(
                    {
                        "aow_id": aow_id,
                        "aow_name": aow_name,
                        "sheet_row": sheet_row,
                        "route_id": route_id,
                        "route_label": label,
                        "route_priority": priority,
                        "action_id": f"slot_{anim_slot(anim_id):02d}",
                        "action_order": action_order,
                        "hit_order": int(row["hit_order"]),
                        "hit_count": hit_count_by_row.get((aow_id, sheet_row), 1)
                        if hit_count_by_row
                        else 1,
                    }
                )
    return assignments


def normalize_route_priorities(routes: list[dict[str, str | int]]) -> None:
    """Assign a single deterministic route_priority per (aow_id, route_id)."""
    by_aow: dict[int, list[dict[str, str | int]]] = defaultdict(list)
    for row in routes:
        by_aow[int(row["aow_id"])].append(row)
    for aow_rows in by_aow.values():
        max_order: dict[str, int] = {}
        min_priority: dict[str, int] = {}
        for row in aow_rows:
            route_id = str(row["route_id"])
            action_order = int(row["action_order"])
            priority = int(row["route_priority"])
            max_order[route_id] = max(max_order.get(route_id, 0), action_order)
            min_priority[route_id] = min(min_priority.get(route_id, priority), priority)
        ordered = sorted(
            max_order,
            key=lambda rid: (-max_order[rid], min_priority[rid], rid),
        )
        priority_map = {rid: idx for idx, rid in enumerate(ordered)}
        for row in aow_rows:
            row["route_priority"] = priority_map[str(row["route_id"])]


def weapon_section_route_assignments(
    aow_id: int,
    aow_name: str,
    routes: tuple[tuple[str, str, tuple[int, ...]], ...],
    rows: list[dict[str, str]],
    hit_count_by_row: Mapping[tuple[int, int], int] | None = None,
) -> list[dict[str, str | int]]:
    """Assign one variant's rows to the fixed routes of a skill played from the weapon's section."""
    rows_by_anim: dict[int, list[dict[str, str]]] = defaultdict(list)
    for row in rows:
        rows_by_anim[int(row["sequence_variant"][1:])].append(row)
    assignments: list[dict[str, str | int]] = []
    priority = 0
    for route_id, label, anims in routes:
        if not any(row["is_damaging"] == "1" for anim_id in anims for row in rows_by_anim[anim_id]):
            continue
        for action_order, anim_id in enumerate(anims, start=1):
            for row in rows_by_anim[anim_id]:
                sheet_row = int(row["sheet_row"])
                assignments.append(
                    {
                        "aow_id": aow_id,
                        "aow_name": aow_name,
                        "sheet_row": sheet_row,
                        "route_id": route_id,
                        "route_label": label,
                        "route_priority": priority,
                        "action_id": f"stage_{action_order}",
                        "action_order": action_order,
                        "hit_order": int(row["hit_order"]),
                        "hit_count": hit_count_by_row.get((aow_id, sheet_row), 1)
                        if hit_count_by_row
                        else 1,
                    }
                )
        priority += 1
    return assignments


def _mint_override_variant(
    resolution: _Resolution,
    used_labels: set[str],
    *,
    weapon_section_route: bool = False,
) -> str:
    """Mint a deterministic non-type, non-`var<digits>` override label."""
    if weapon_section_route:
        base = f"override:wep_{resolution.tae_section}_{resolution.variation_id}"
    else:
        base = f"override:{resolution.group}:{resolution.variation_id}"
    label = base
    counter = 2
    while label in used_labels:
        label = f"{base}_{counter}"
        counter += 1
    return label


def run_skill_animation_exports(
    phase1_dir: Path,
    regulation_bin_dir: Path,
    paramdex_defs_dir: Path,
    sources: SkillAnimationSources,
    witchybnd_path: Path,
    workdir: Path,
    check_regulation: bool = True,
    persistent_roots_path: Path | None = None,
) -> None:
    """Write the skill tables and weapon poise into phase1_dir. check_regulation=False lets
    the workbook comparison read another game version's regulation through these animations."""
    from tools.phase1.aow_effect_graph import build_aow_effect_graph
    from tools.phase1.phase1_dump import load_param_name_map
    from tools.phase1.snapshot_manifest import sha256_file

    for path, expected in (
        (sources.anibnd, sources.anibnd_sha256),
        (sources.request_script, sources.request_script_sha256),
        (sources.category_script, sources.category_script_sha256),
    ):
        if (actual := sha256_file(path)) != expected:
            raise ValueError(f"{path} has SHA-256 {actual}; the profile expects {expected}")
    script = parse_category_script(
        sources.category_script.read_text(encoding="utf-8-sig"),
        sources.request_script.read_text(encoding="utf-8-sig"),
    )
    tae_dir = unpack_anibnd(sources.anibnd, witchybnd_path, workdir)
    sections: dict[int, dict[int, tuple[TaeEvent, ...]] | None] = {}

    def section(number: int) -> dict[int, tuple[TaeEvent, ...]] | None:
        if number not in sections:
            path = tae_dir / f"a{number}.tae"
            sections[number] = read_tae(path.read_bytes(), SKILL_ANIM_BASE) if path.is_file() else None
        return sections[number]

    skill_section_moves_cache: dict[tuple[int, frozenset[int]], dict[int, tuple[TaeEvent, ...]]] = {}

    def skill_section_moves(number: int, anim_ids: Collection[int]) -> dict[int, tuple[TaeEvent, ...]]:
        key = (number, frozenset(anim_ids))
        if key not in skill_section_moves_cache:
            path = tae_dir / f"a{number}.tae"
            skill_section_moves_cache[key] = (
                read_tae(path.read_bytes(), 0, key[1]) if path.is_file() else {}
            )
        return skill_section_moves_cache[key]

    weapon_sections: dict[int, dict[int, tuple[TaeEvent, ...]]] = {}
    weapon_anims = {
        *NORMAL_MOVE_ANIMS.values(),
        *(anim for routes in WEAPON_SECTION_ROUTES.values() for route in routes for anim in route[2]),
    }

    def weapon_section(category: int) -> dict[int, tuple[TaeEvent, ...]]:
        if category not in weapon_sections:
            path = tae_dir / f"a{category}.tae"
            weapon_sections[category] = read_tae(path.read_bytes(), 0, weapon_anims) if path.is_file() else {}
        return weapon_sections[category]

    def table(name: str, definition: str, fields: Collection[str]) -> dict[int, dict[str, ParamValue]]:
        return load_param_table(regulation_bin_dir / name, paramdex_defs_dir / definition, fields).rows

    behaviors = table("BehaviorParam_PC.param", "BehaviorParam.xml", BEHAVIOR_FIELDS)
    bullets = table("Bullet.param", "BulletParam.xml", BULLET_FIELDS)
    sword_arts = table("SwordArtsParam.param", "SwordArtsParam.xml", ("swordArtsTypeNew",))
    weapon_params = table("EquipParamWeapon.param", "EquipParamWeapon.xml", WEAPON_FIELDS)
    attacks = table(
        "AtkParam_Pc.param",
        "AtkParam.xml",
        {"throwFlag", "atkAttribute", "atkSuperArmor", "atkSuperArmorCorrection", *ATTACK_PARAM_FIELDS.values()},
    )
    known_overrides = load_attack_element_correct_ext_ids(phase1_dir)
    aows = read_csv(phase1_dir / "aow.csv")
    weapons = read_csv(phase1_dir / "weapons.csv")
    skills: dict[int, _Skill] = {}
    exclusions: list[dict[str, str]] = []
    resolutions: dict[tuple[int, int, int], _Resolution] = {}
    bullet_ids_by_attack_key: dict[tuple[int, int], set[int]] = defaultdict(set)
    hit_count_by_row: dict[tuple[int, int], int] = {}

    def exclude(skill_id: int, weapon_id: object, tae: object, anim_id: object, judge_id: object, reason: str) -> None:
        values = (skill_id, weapon_id, tae, anim_id, judge_id, reason)
        exclusions.append(dict(zip(EXCLUSION_FIELDS, map(str, values))))

    def resolve(skill_id: int, weapon_id: int | None) -> _Resolution:
        """The skill's hits as the hks and behavior variation select them for a weapon."""
        art = sword_arts.get(skill_id)
        if art is None:
            return _Resolution(0, 0, (), (), "missing_sword_arts_param")
        art_type = int(art["swordArtsTypeNew"])
        if art_type == NO_SKILL_TYPE:
            return _Resolution(0, 0, (), (), "no_skill")
        if skill_id in WEAPON_SECTION_ROUTES:
            if weapon_id is None:
                return _Resolution(0, 0, (), (), "weapon_section_without_weapon")
            param = weapon_params[weapon_id]
            category, variation = int(param["wepmotionCategory"]), int(param["behaviorVariationId"])
            cache_key = (skill_id, category, variation)
            if cache_key not in resolutions:
                moves = weapon_section(category)
                anims = {
                    anim: moves[anim]
                    for route in WEAPON_SECTION_ROUTES[skill_id]
                    for anim in route[2]
                    if anim in moves
                }
                hits, problems = skill_hits(anims, variation, behaviors, bullets)
                missing = "" if hits or problems else "no_behavior_events"
                resolutions[cache_key] = _Resolution(
                    category,
                    0,
                    tuple(hits),
                    tuple(problems),
                    missing,
                    variation_id=variation,
                    has_sp_effect_event=_has_sp_effect_event(anims)
                    or _has_dummy_behavior(anims, variation, behaviors),
                )
            return resolutions[cache_key]
        if skill_id in SKILL_SECTION_ROUTES:
            tae_number = SKILL_TAE_OFFSET + art_type
            variation = int(weapon_params[weapon_id]["behaviorVariationId"]) if weapon_id is not None else 0
            cache_key = (skill_id, -tae_number, variation)
            if cache_key not in resolutions:
                route_anims = [anim for route in SKILL_SECTION_ROUTES[skill_id] for anim in route[2]]
                moves = skill_section_moves(tae_number, route_anims)
                anims = {anim: moves[anim] for anim in route_anims if anim in moves}
                if not moves and not (tae_dir / f"a{tae_number}.tae").is_file():
                    resolution = _Resolution(tae_number, 0, (), (), "missing_tae_section", variation_id=variation)
                else:
                    hits, problems = skill_hits(anims, variation, behaviors, bullets)
                    missing = "" if hits or problems else "no_behavior_events"
                    resolution = _Resolution(
                        tae_number,
                        0,
                        tuple(hits),
                        tuple(problems),
                        missing,
                        variation_id=variation,
                        has_sp_effect_event=_has_sp_effect_event(anims)
                        or _has_dummy_behavior(anims, variation, behaviors),
                    )
                resolutions[cache_key] = resolution
            return resolutions[cache_key]
        group = variation = 0
        if weapon_id is not None:
            param = weapon_params[weapon_id]
            resident_sp_effects = (
                int(param["residentSpEffectId"]),
                int(param["residentSpEffectId1"]),
                int(param["residentSpEffectId2"]),
            )
            selected = skill_anim_group(
                script,
                art_type,
                int(param["wepmotionOneHandId"]),
                int(param["wepmotionCategory"]),
                weapon_id,
                resident_sp_effects=resident_sp_effects,
            )
            if selected is None:
                return _Resolution(0, 0, (), (), "unmapped_arts_index")
            group = selected
            variation = int(param["behaviorVariationId"])
        cache_key = (skill_id, group, variation)
        if cache_key not in resolutions:
            tae_number = SKILL_TAE_OFFSET + art_type
            anims_in_section = section(tae_number)
            anims = group_anims(anims_in_section or {}, group)
            if anims_in_section is None:
                resolution = _Resolution(tae_number, group, (), (), "missing_tae_section", variation_id=variation)
            elif not anims:
                resolution = _Resolution(tae_number, group, (), (), "missing_group_animation", variation_id=variation)
            else:
                hits, problems = skill_hits(anims, variation, behaviors, bullets)
                for behavior_id in EFFECT_BEHAVIORS.get(skill_id, ()):
                    extra, extra_problems = behavior_attacks_with_bullets(behaviors[behavior_id], bullets)
                    problems += [(min(anims), behavior_id, reason) for reason in extra_problems]
                    hits += [
                        SkillHit(
                            min(anims),
                            len(hits) + 1,
                            behavior_id,
                            behavior_id,
                            attack_id,
                            is_bullet,
                            0,
                            index,
                            spawned_bullet_ids if is_bullet else frozenset(),
                            hit_count,
                        )
                        for index, (attack_id, is_bullet, spawned_bullet_ids, hit_count) in enumerate(extra)
                    ]
                missing = "" if hits or problems else "no_behavior_events"
                resolution = _Resolution(
                    tae_number,
                    group,
                    tuple(hits),
                    tuple(problems),
                    missing,
                    variation_id=variation,
                    has_sp_effect_event=_has_sp_effect_event(anims)
                    or _has_dummy_behavior(anims, variation, behaviors),
                )
            resolutions[cache_key] = resolution
        return resolutions[cache_key]

    def register(
        skill_id: int, name: str, variant: str, resolution: _Resolution, weapon_id: object
    ) -> list[dict[str, str]]:
        """Numbered rows for a resolution; identical hits share one sheet row per variant."""
        tae = resolution.tae_section or ""
        if resolution.missing:
            anim = SKILL_ANIM_BASE + 100 * resolution.group if resolution.tae_section else ""
            exclude(skill_id, weapon_id, tae, anim, "", resolution.missing)
        for anim_id, judge_id, reason in resolution.problems:
            exclude(skill_id, weapon_id, tae, anim_id, judge_id, reason)
        if not resolution.hits:
            return []
        skill = skills.setdefault(skill_id, _Skill(name, resolution.tae_section, {}))
        rows = []
        for hit in resolution.hits:
            attack = attacks.get(hit.attack_id)
            if attack is None:
                exclude(skill_id, weapon_id, tae, hit.anim_id, hit.judge_id, f"missing_attack_param_{hit.attack_id}")
                continue
            override = int(attack["overwriteAttackElementCorrectId"])
            if check_regulation and override > 0 and override not in known_overrides:
                # As for the workbook: a hit must not silently lose its element override.
                raise ValueError(f"attack {hit.attack_id} overrides unknown AttackElementCorrect {override}")
            key = (variant, *hit.key)
            if key not in skill.rows:
                skill.rows[key] = build_attack_row(
                    hit,
                    sheet_row=len(skill.rows) + 1,
                    aow_id=skill_id,
                    aow_name=name,
                    variant=variant,
                    attack=attack,
                )
            row = skill.rows[key]
            sheet_row = int(row["sheet_row"])
            if hit.is_bullet and hit.spawned_bullet_ids:
                bullet_ids_by_attack_key[(skill_id, sheet_row)].update(hit.spawned_bullet_ids)
            hit_count_by_row[(skill_id, sheet_row)] = max(
                hit_count_by_row.get((skill_id, sheet_row), 1), hit.hit_count
            )
            rows.append(row)
        return rows

    # Generic Ashes of War: the hits most mountable weapons get are the untyped rows; a
    # weapon type whose own majority differs gets typed rows. Weapons that differ from
    # their type's choice reuse an already-registered variant when identical, or receive
    # a deterministic `override:...` variant recorded in aow_weapon_overrides.csv.
    aow_rows: list[dict[str, str]] = []
    coverage: list[dict[str, object]] = []
    weapon_overrides: list[dict[str, str]] = []
    weapon_override_map: dict[tuple[int, int], str] = {}
    selected_content: dict[tuple[int, str], frozenset[tuple[int, int, int, int, int, int]]] = {}
    for ash in aows:
        aow_id = int(ash["aow_id"])
        valid_types = set(filter(None, ash["valid_weapon_types"].split("|")))
        art_row = sword_arts.get(aow_id)
        art_type = int(art_row["swordArtsTypeNew"]) if art_row is not None else -1
        is_bow_aow = bool(valid_types) and valid_types.issubset(BOW_WEAPON_TYPES)
        by_type: dict[str, Counter[_Resolution]] = defaultdict(Counter)
        weapons_by_resolution: dict[tuple[str, _Resolution], list[int]] = defaultdict(list)
        for weapon in weapons:
            if weapon["can_change_aow"] == "1" and valid_types & set(weapon["weapon_type_keys"].split("|")):
                weapon_id = int(weapon["weapon_id"])
                resolution = resolve(aow_id, weapon_id)
                by_type[weapon["weapon_type_name"]][resolution] += 1
                weapons_by_resolution[(weapon["weapon_type_name"], resolution)].append(weapon_id)
        overall = sum(by_type.values(), Counter[_Resolution]())
        generic = (
            max(overall, key=lambda item: (overall[item], -item.group))
            if overall else resolve(aow_id, None)
        )
        registered_variants: dict[frozenset[tuple[int, int, int, int, int, int]], str] = {}
        used_variant_labels: set[str] = {""}
        selected = register(aow_id, ash["name"], "", generic, "")
        if selected:
            registered_variants[generic.content] = ""
        typed: list[dict[str, str]] = []
        choices_by_type: dict[str, _Resolution] = {}
        for type_name, counts in sorted(by_type.items()):
            choice = max(counts, key=lambda item: (counts[item], item.content == generic.content, -item.group))
            choices_by_type[type_name] = choice
            selected_content[(aow_id, type_name)] = choice.content
            if choice.content != generic.content:
                type_rows = register(aow_id, ash["name"], type_name, choice, "")
                typed += type_rows
                if type_rows:
                    registered_variants.setdefault(choice.content, type_name)
                used_variant_labels.add(type_name)
        for type_name, counts in sorted(by_type.items()):
            choice = choices_by_type[type_name]
            for item in sorted(counts, key=lambda res: (res.group, res.variation_id, res.tae_section)):
                if item.content == choice.content:
                    continue
                if not item.hits:
                    for weapon_id in weapons_by_resolution[(type_name, item)]:
                        exclude(aow_id, weapon_id, "", "", "", "weapon_unlike_its_type_rows")
                    continue
                override_label = registered_variants.get(item.content)
                if override_label is None:
                    override_label = _mint_override_variant(
                        item,
                        used_variant_labels,
                        weapon_section_route=aow_id in WEAPON_SECTION_ROUTES,
                    )
                    override_rows = register(aow_id, ash["name"], override_label, item, "")
                    if not override_rows:
                        for weapon_id in weapons_by_resolution[(type_name, item)]:
                            exclude(aow_id, weapon_id, "", "", "", "weapon_unlike_its_type_rows")
                        continue
                    typed += override_rows
                    registered_variants[item.content] = override_label
                    used_variant_labels.add(override_label)
                for weapon_id in weapons_by_resolution[(type_name, item)]:
                    weapon_overrides.append(
                        {
                            "aow_id": str(aow_id),
                            "weapon_id": str(weapon_id),
                            "variant_weapon_type": override_label,
                        }
                    )
                    weapon_override_map[(aow_id, weapon_id)] = override_label
        selected_content[(aow_id, "")] = generic.content
        aow_rows += selected + typed
        rows = selected + typed
        damaging = sum(row["is_damaging"] == "1" for row in rows)
        if damaging:
            status = "direct_damage"
        elif rows or (not is_bow_aow and art_type != NO_SKILL_TYPE and generic.has_sp_effect_event):
            status = "utility_only"
        else:
            status = "missing"
        coverage.append(
            {
                "aow_id": aow_id,
                "aow_name": ash["name"],
                "status": status,
                "standard_rows": len(rows),
                "damaging_rows": damaging,
                "lacking_fp_rows": sum(row["is_lacking_fp"] == "1" for row in rows),
                "variant_rows": len(typed),
                "bullet_rows": sum(row["is_bullet_attack"] == "1" for row in rows),
                "parry_rows": 0,
                "unique_collision_rows": 0,
            }
        )

    # Native skills get exact per-weapon rows wherever the AoW rows the core would select
    # for that weapon resolve differently (unique skills, variations, animation groups).
    # Weapons already mapped in aow_weapon_overrides.csv reuse those rows without duplicating.
    native_rows: list[dict[str, str]] = []
    native_coverage: list[dict[str, object]] = []
    aow_names = {int(ash["aow_id"]): ash["name"] for ash in aows}
    for weapon in weapons:
        if not weapon["native_skill_id"]:
            continue
        weapon_id = int(weapon["weapon_id"])
        skill_id = int(weapon["native_skill_id"])
        # An unnamed native skill keeps an empty name rather than an invented one.
        name = weapon["native_skill_name"] or aow_names.get(skill_id, "")
        resolution = resolve(skill_id, weapon_id)
        override_variant = weapon_override_map.get((skill_id, weapon_id))
        if override_variant is not None:
            is_generic = True
        else:
            generic_content = selected_content.get(
                (skill_id, weapon["weapon_type_name"]), selected_content.get((skill_id, ""))
            )
            is_generic = generic_content == resolution.content
        rows = [] if is_generic else register(skill_id, name, "", resolution, weapon_id)
        native_rows += [
            {
                **row,
                "weapon_id": weapon["weapon_id"],
                "weapon_name": weapon["name"],
                "unique_skill_weapon": weapon["name"],
            }
            for row in rows
        ]
        damaging = sum(row["is_damaging"] == "1" for row in rows)
        native_art_row = sword_arts.get(skill_id)
        native_art_type = int(native_art_row["swordArtsTypeNew"]) if native_art_row is not None else -1
        if is_generic:
            native_status = "generic_aow"
        elif native_art_type == NO_SKILL_TYPE:
            native_status = "missing"
        elif damaging:
            native_status = "direct_damage"
        elif rows or resolution.has_sp_effect_event:
            native_status = "utility_only"
        else:
            native_status = "missing"
        native_coverage.append(
            {
                "weapon_id": weapon_id,
                "weapon_name": weapon["name"],
                "native_skill_id": skill_id,
                "native_skill_name": name,
                "tae_section": resolution.tae_section or "",
                "anim_group": resolution.group,
                "attack_rows": len(rows),
                "damaging_rows": damaging,
                "status": native_status,
            }
        )

    aow_rows.sort(key=lambda row: (int(row["aow_id"]), int(row["sheet_row"])))
    native_rows.sort(key=lambda row: (int(row["weapon_id"]), int(row["sheet_row"])))
    weapon_overrides.sort(key=lambda row: (int(row["aow_id"]), int(row["weapon_id"])))
    write_csv(phase1_dir / "aow_attack_data.csv", list(AOW_ATTACK_FIELDS), aow_rows)
    write_csv(phase1_dir / "native_skill_attack_data.csv", list(NATIVE_SKILL_ATTACK_FIELDS), native_rows)
    write_csv(phase1_dir / "aow_weapon_overrides.csv", list(WEAPON_OVERRIDE_FIELDS), weapon_overrides)
    if check_regulation:
        for file_name in ("aow_attack_data.csv", "native_skill_attack_data.csv"):
            verify_attack_rows_against_regulation(read_csv(phase1_dir / file_name), attacks, file_name)
    write_csv(phase1_dir / "aow_damage_coverage.csv", list(AOW_COVERAGE_FIELDS), coverage)
    write_csv(phase1_dir / "native_skill_damage_coverage.csv", list(NATIVE_COVERAGE_FIELDS), native_coverage)

    try:
        effect_names = load_param_name_map(witchybnd_path, "SpEffectParam")
    except FileNotFoundError:
        effect_names = {}

    build_aow_effect_graph(
        project_root=ROOT,
        phase1_dir=phase1_dir,
        regulation_bin_dir=regulation_bin_dir,
        paramdex_defs_dir=paramdex_defs_dir,
        effect_names=effect_names,
        persistent_roots=True,
        persistent_roots_path=persistent_roots_path,
        allow_absent_effects=True,
        bullet_ids_by_attack_key=bullet_ids_by_attack_key,
    )
    effect_rows: dict[int, set[int]] = defaultdict(set)
    for effect in read_csv(phase1_dir / "aow_effect_data.csv"):
        if effect["is_supported"] == "1" and effect["role"] in ROUTE_EFFECT_ROLES:
            effect_rows[int(effect["aow_id"])].add(int(effect["sheet_row"]))
    routes: list[dict[str, str | int]] = []
    lacking: list[dict[str, str]] = []
    for skill_id, skill in sorted(skills.items()):
        buckets: dict[tuple[str, int], list[dict[str, str]]] = defaultdict(list)
        for (variant, anim_id, *_), row in skill.rows.items():
            if row["is_lacking_fp"] == "1":
                lacking.append(
                    {
                        "aow_id": str(skill_id),
                        "sheet_row": row["sheet_row"],
                        "raw_name": row["raw_name"],
                        "reason": "lacking_fp_variant",
                    }
                )
            buckets[(variant, (anim_id - SKILL_ANIM_BASE) // 100)].append(row)
        fixed_routes = WEAPON_SECTION_ROUTES.get(skill_id) or SKILL_SECTION_ROUTES.get(skill_id)
        if fixed_routes is not None:
            by_variant: dict[str, list[dict[str, str]]] = defaultdict(list)
            for (variant, *_), row in skill.rows.items():
                by_variant[variant].append(row)
            for rows in by_variant.values():
                routes += weapon_section_route_assignments(
                    skill_id, skill.name, fixed_routes, rows, hit_count_by_row=hit_count_by_row
                )
            continue
        anims_in_section = section(skill.tae_section) or {}
        skill_routes: list[dict[str, str | int]] = []
        for (_, group), rows in sorted(buckets.items()):
            anims = group_anims(anims_in_section, group)
            skill_routes += route_assignments(
                skill_id, skill.name, anims, rows, effect_rows[skill_id], hit_count_by_row=hit_count_by_row
            )
        normalize_route_priorities(skill_routes)
        routes += skill_routes
    routes.sort(key=lambda row: (int(row["aow_id"]), int(row["sheet_row"]), int(row["route_priority"])))
    write_csv(phase1_dir / "aow_route_assignments.csv", list(ROUTE_ASSIGNMENT_FIELDS), routes)
    lacking.sort(key=lambda row: (int(row["aow_id"]), int(row["sheet_row"])))
    write_csv(phase1_dir / "aow_route_exclusions.csv", ["aow_id", "sheet_row", "raw_name", "reason"], lacking)
    unique_exclusions = sorted(
        {tuple(row.values()): row for row in exclusions}.values(), key=lambda row: tuple(row.values())
    )
    write_csv(phase1_dir / "skill_animation_exclusions.csv", list(EXCLUSION_FIELDS), unique_exclusions)

    for weapon in weapons:
        param = weapon_params[int(weapon["weapon_id"])]
        moves = weapon_section(int(param["wepmotionCategory"]))
        for column, anim_id in NORMAL_MOVE_ANIMS.items():
            weapon[column] = move_poise(
                moves.get(anim_id, ()),
                int(param["behaviorVariationId"]),
                float(weapon["base_poise"]),
                behaviors,
                bullets,
                attacks,
            )
        weapon["move_count"] = str(sum(bool(weapon[column]) for column in NORMAL_MOVE_ANIMS))
    write_csv(phase1_dir / "weapons.csv", list(weapons[0]), weapons)
    print(f"Wrote {len(aow_rows)} AoW and {len(native_rows)} native skill attack rows")
    print(f"Wrote {len(weapon_overrides)} weapon overrides, {len(routes)} route assignments, and {len(unique_exclusions)} skill animation exclusions")


def unpack_anibnd(anibnd: Path, witchybnd_path: Path, workdir: Path) -> Path:
    workdir.mkdir(parents=True, exist_ok=True)
    target = Path(tempfile.mkdtemp(prefix="anibnd-", dir=workdir)) / anibnd.name
    shutil.copy2(anibnd, target)
    run_witchybnd(witchybnd_path, target)
    tae_dirs = {path.parent for path in target.parent.rglob("*.tae")}
    if len(tae_dirs) != 1:
        raise RuntimeError(f"expected one TAE folder in {anibnd.name}, found {len(tae_dirs)}")
    return tae_dirs.pop()


def main() -> int:
    from tools.phase1.phase1_dump import (
        check_regulation_sha256,
        paramdex_path,
        repository_path,
        unpack_regulation,
    )
    from tools.phase1.profiles import PROFILE_DIRECTORIES, discover_witchybnd, profile_definition

    parser = argparse.ArgumentParser(
        description="Write AoW attack and route CSVs from a profile's animations into a copied snapshot folder."
    )
    parser.add_argument("snapshot_dir", type=Path, help="copy of a snapshot folder (weapons.csv, aow.csv, ...)")
    parser.add_argument("--profile", default="convergence")
    parser.add_argument("--raw-dir", type=Path, help="folder holding regulation.bin and the skill sources")
    parser.add_argument("--witchybnd", type=Path)
    args = parser.parse_args()
    profile = profile_definition(args.profile)
    configured = profile.skill_animation_sources
    if configured is None:
        raise ValueError(f"{profile.id} has no skill animation sources")
    snapshot_dir = args.snapshot_dir.resolve()
    # Tracked snapshots change only through phase1_dump, which rewrites the manifest's hashes.
    if snapshot_dir in {repository_path(directory) for directory in PROFILE_DIRECTORIES.values()}:
        raise ValueError(f"{snapshot_dir} is a tracked snapshot; run this on a copy")
    raw_dir = args.raw_dir.resolve() if args.raw_dir else repository_path(profile.raw_dir)
    check_regulation_sha256(raw_dir / "regulation.bin", profile)
    sources = replace(
        configured,
        anibnd=raw_dir / configured.anibnd.name,
        request_script=raw_dir / configured.request_script.name,
        category_script=raw_dir / configured.category_script.name,
    )
    witchybnd = (args.witchybnd or discover_witchybnd(ROOT)).resolve()
    with tempfile.TemporaryDirectory(prefix="skill-anim-") as temp:
        unpacked = unpack_regulation(raw_dir / "regulation.bin", witchybnd, Path(temp))
        run_skill_animation_exports(
            snapshot_dir, unpacked, paramdex_path(witchybnd, "Defs"), sources, witchybnd, Path(temp)
        )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
