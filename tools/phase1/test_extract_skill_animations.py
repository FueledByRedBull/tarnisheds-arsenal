import struct
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from tools.phase1 import extract_skill_animations
from tools.phase1.extract_skill_animations import (
    ROOT,
    ARTS_INDEX_ANIM_GROUPS,
    ATTACK_BEHAVIOR_EVENT,
    BULLET_BEHAVIOR_EVENT,
    PC_BEHAVIOR_EVENT,
    SP_EFFECT_EVENT,
    SkillHit,
    TaeEvent,
    _mint_override_variant,
    _Resolution,
    behavior_attacks,
    behavior_attacks_with_bullets,
    behavior_param_id,
    build_attack_row,
    combo_routes,
    format_poise,
    is_lacking_fp_anim,
    move_poise,
    normalize_route_priorities,
    parse_category_script,
    read_tae,
    resolve_behavior,
    route_assignments,
    skill_anim_group,
    skill_hits,
    weapon_section_route_assignments,
)
from tools.phase1.extract_motion_workbook import ATTACK_PARAM_FIELDS
from tools.phase1.profiles import PROFILE_DIRECTORIES

CATEGORY_SCRIPT = """
SWORD_ART_DIFF_CAT_DEFAULT = 0
SWORD_ART_DIFF_CAT_LARGE_WEAPON = 2
SWORD_ART_DIFF_CAT_POLEARM = 3
SwordArtsCategory = {
    [3] = {SWORD_ART_DIFF_CAT_DEFAULT, SWORD_ART_DIFF_CAT_LARGE_WEAPON,
           WEAPON_CATEGORY_TWINBLADE}, -- Spinning Slash
    [56] = {SWORD_ART_DIFF_CAT_DEFAULT, WEAPON_CATEGORY_FIST},
}
function GetSwordArtsDiffCategory(artID, idleCat, wepCat)
    local AowCat_blacklist = {
        [54]  = true,
    }
    local AowCat_whitelist = {
        [196] = true,
    }
    if AowCat_whitelist[artID] then
    elseif 170 <= artID and artID < 255 or artID >= 300 or AowCat_blacklist[artID] then
    end
    if artID == 169 then end
    if wepCat == WEAPON_CATEGORY_CLAW then
    elseif wep_cat1 == WEAPON_CATEGORY_LIGHT_LARGE_SWORD then end
    if wepCat == WEAPON_CATEGORY_LARGE_RAPIER then end
    if (artID == 90 or artID == 98 or artID == 151 or artID == 152) and x then end
    if artID >= 90 and artID <= 99 and y then end
end
"""
REQUEST_SCRIPT = """
        elseif env(GetSpEffectID, 100052) == TRUE then
            request = SWORDARTS_REQUEST_RIGHT_COMBO_1
        elseif env(GetSpEffectID, 100053) == TRUE then
            request = SWORDARTS_REQUEST_RIGHT_COMBO_2
    if env(GetSpEffectID, 100054) == TRUE then
        r1 = "W_SwordArtsOneShotComboEnd"
    elseif env(GetSpEffectID, 100055) == TRUE then
        r1 = "W_SwordArtsOneShotComboEnd_2"
    end
    if env(GetSpEffectID, 100050) == TRUE then
        r2 = "W_SwordArtsOneShotComboEnd"
    elseif env(GetSpEffectID, 100051) == TRUE then
        r2 = "W_SwordArtsOneShotComboEnd_2"
    end
    if env(GetSpEffectID, 100285) == TRUE then
        ExecEventAllBody("W_SwordArtsChargeCancelEarly")
    elseif env(GetSpEffectID, 100286) == TRUE then
        ExecEventAllBody("W_SwordArtsChargeCancelLate")
    elseif env(GetSpEffectID, 100287) == TRUE then
        ExecEventAllBody("W_SwordArtsOneShotComboEnd_2")
    end
    elseif request == SWORDARTS_REQUEST_RIGHT_NORMAL then
        if IsAttackSwordArts(c_SwordArtsID) == FALSE then
            is_find_atk = FALSE
        end
        if c_WeaponSwordArts == "60530000" then -- Jump Ash
            arts_idx = 1
        elseif arts_cat == SWORD_ART_DIFF_CAT_LARGE_WEAPON or arts_cat == WEAPON_CATEGORY_LARGE_KATANA then
            arts_idx = 1
        elseif arts_cat == WEAPON_CATEGORY_TWINBLADE then
            arts_idx = 4
        elseif arts_cat == WEAPON_CATEGORY_FIST or arts_cat
            == WEAPON_CATEGORY_BEAST_CLAW then
            arts_idx = 6
        elseif c_SwordArtsID == 312 and env(GetSpEffectID, 1878) == TRUE then
            arts_idx = 2
        elseif c_WeaponSwordArts == "10070000" then -- Godwyn's cragblade
            arts_idx = 4
        elseif c_WeaponSwordArts == "11130000" then
            arts_idx = 11
        end
        SetVariable("SwordArtsOneShotCategory", arts_idx)
"""


def tae_bytes(anims: dict[int, list[tuple[int, float, tuple[int, ...]]]]) -> bytes:
    """A minimal 64-bit TAE3 file: header, animation table, structs, events, params."""
    data = bytearray(0x60)
    data[0:8] = b"TAE \x00\x00\x00\xff"
    struct.pack_into("<iq", data, 0x54, len(anims), 0x60)
    table = len(data)
    data += bytes(16 * len(anims))
    for index, (anim_id, events) in enumerate(anims.items()):
        anim_offset = len(data)
        data += bytes(40)
        struct.pack_into("<qq", data, table + 16 * index, anim_id, anim_offset)
        headers = len(data)
        data += bytes(24 * len(events))
        struct.pack_into("<q", data, anim_offset, headers)
        struct.pack_into("<i", data, anim_offset + 32, len(events))
        for event_index, (event_type, start, values) in enumerate(events):
            time_offset = len(data)
            data += struct.pack("<ff", start, start + 0.1)
            params_offset = len(data)
            data += struct.pack(f"<{len(values)}i", *values)
            data_offset = len(data)
            data += struct.pack("<iiq", event_type, 0, params_offset)
            struct.pack_into(
                "<qqq", data, headers + 24 * event_index, time_offset, time_offset + 4, data_offset
            )
    return bytes(data)


class TaeReaderTests(unittest.TestCase):
    def test_reads_only_the_requested_animations_when_given(self) -> None:
        data = tae_bytes({30000: [], 40000: [], 50000: []})
        self.assertEqual(sorted(read_tae(data, 0, {30000, 50000})), [30000, 50000])

    def test_reads_behavior_and_sp_effect_events_and_skips_others(self) -> None:
        data = tae_bytes(
            {
                30000: [(ATTACK_BEHAVIOR_EVENT, 0.1, (0, 0, 1))],
                40000: [
                    (ATTACK_BEHAVIOR_EVENT, 0.9, (0, 0, 3010)),
                    (0, 0.5, (72, 0, -1)),
                    (BULLET_BEHAVIOR_EVENT, 1.0, (10101, 0, 7754)),
                    (SP_EFFECT_EVENT, 1.2, (100052,)),
                ],
            }
        )
        anims = read_tae(data, first_anim_id=40000)
        self.assertEqual(list(anims), [40000])
        events = anims[40000]
        self.assertEqual([event.event_type for event in events], [1, 2, 66])
        self.assertEqual(events[0].values, (0, 0, 3010))
        self.assertEqual(events[2].values, (100052,))
        self.assertAlmostEqual(events[1].start, 1.0, places=6)

    def test_rejects_other_formats_truncation_and_duplicates(self) -> None:
        data = tae_bytes({40000: [(ATTACK_BEHAVIOR_EVENT, 0.1, (0, 0, 3010))]})
        with self.assertRaisesRegex(ValueError, "64-bit"):
            read_tae(b"TAE \x00\x00\x00\x00" + data[8:])
        with self.assertRaisesRegex(ValueError, "bounds"):
            read_tae(data[:0x70])
        negative = bytearray(data)
        struct.pack_into("<q", negative, 0x58, -16)
        with self.assertRaisesRegex(ValueError, "negative"):
            read_tae(bytes(negative))
        duplicate = bytearray(tae_bytes({40000: [], 40001: []}))
        struct.pack_into("<q", duplicate, 0x70, 40000)
        with self.assertRaisesRegex(ValueError, "duplicate"):
            read_tae(bytes(duplicate))


class JudgeChainTests(unittest.TestCase):
    def test_judge_maps_to_behavior_rows_through_the_variation_chain(self) -> None:
        self.assertEqual(behavior_param_id(3010, 0), 300_000_010)
        self.assertEqual(behavior_param_id(7754, 130), 700_130_754)
        # Judges below 1000 are weapon-attack behaviors.
        self.assertEqual(behavior_param_id(811, 5000), 105_000_811)
        behaviors = {300_000_010: {}, 301_800_441: {}, 301_812_010: {}}
        self.assertEqual(resolve_behavior(3010, 1812, behaviors), 301_812_010)
        self.assertEqual(resolve_behavior(3441, 1812, behaviors), 301_800_441)
        self.assertEqual(resolve_behavior(3010, 1700, behaviors), 300_000_010)
        self.assertIsNone(resolve_behavior(3441, 1700, behaviors))

    def test_behaviors_resolve_to_attacks_directly_or_along_the_bullet_chain(self) -> None:
        bullets = {
            1: {"atkId_Bullet": 500, "HitBulletID": 2, "intervalCreateBulletId": -1},
            2: {"atkId_Bullet": 501, "HitBulletID": 1, "intervalCreateBulletId": 9},
            3: {"atkId_Bullet": 0, "HitBulletID": 4, "intervalCreateBulletId": -1},
            # A timer bullet adds its attack once; repeating an attack adds nothing.
            9: {"atkId_Bullet": 502, "HitBulletID": 10, "intervalCreateBulletId": -1},
            10: {"atkId_Bullet": 500, "HitBulletID": -1, "intervalCreateBulletId": -1},
        }
        self.assertEqual(behavior_attacks({"refType": 0, "refId": 42}, bullets), ([(42, False)], []))
        self.assertEqual(
            behavior_attacks({"refType": 1, "refId": 1}, bullets),
            ([(500, True), (501, True), (502, True)], []),
        )
        self.assertEqual(behavior_attacks({"refType": 1, "refId": 3}, bullets), ([], ["missing_bullet"]))
        self.assertEqual(
            behavior_attacks({"refType": 2, "refId": 1}, bullets), ([], ["unsupported_behavior_ref_type_2"])
        )

    def test_skill_hits_number_hits_in_time_order_and_report_problems(self) -> None:
        behaviors = {
            300_000_010: {"refType": 0, "refId": 300_000_010, "stamina": 40},
            700_000_754: {"refType": 1, "refId": 1, "stamina": 0},
        }
        bullets = {1: {"atkId_Bullet": 200_033_958, "HitBulletID": -1, "intervalCreateBulletId": -1}}
        anims = {
            40000: (
                TaeEvent(BULLET_BEHAVIOR_EVENT, 1.0, (10101, 0, 7754)),
                TaeEvent(ATTACK_BEHAVIOR_EVENT, 0.5, (0, 0, 3010)),
                TaeEvent(ATTACK_BEHAVIOR_EVENT, 0.7, (0, 0, 3999)),
                TaeEvent(SP_EFFECT_EVENT, 0.1, (100052,)),
            )
        }
        hits, problems = skill_hits(anims, 0, behaviors, bullets)
        self.assertEqual(
            [(hit.hit_order, hit.attack_id, hit.is_bullet, hit.stamina) for hit in hits],
            [(1, 300_000_010, False, 40), (3, 200_033_958, True, 0)],
        )
        self.assertEqual(problems, [(40000, 3999, "unresolved_behavior")])


class NormalMoveTests(unittest.TestCase):
    BEHAVIORS = {
        100_100_100: {"refType": 0, "refId": 7, "stamina": 5},
        100_100_101: {"refType": 1, "refId": 1, "stamina": 0},
        100_100_102: {"refType": 0, "refId": 8, "stamina": 0},
    }
    BULLETS = {1: {"atkId_Bullet": 9, "HitBulletID": -1, "intervalCreateBulletId": -1}}
    ATTACKS = {
        7: {"atkSuperArmorCorrection": 130, "atkSuperArmor": 0},
        8: {"atkSuperArmorCorrection": 0, "atkSuperArmor": 0},
        9: {"atkSuperArmorCorrection": 0, "atkSuperArmor": 4},
    }

    def test_poise_lists_contacts_in_time_order_and_skips_ticks_without_stance_damage(self) -> None:
        events = (
            TaeEvent(BULLET_BEHAVIOR_EVENT, 0.3, (0, 0, 101)),
            TaeEvent(ATTACK_BEHAVIOR_EVENT, 0.2, (0, 0, 102)),
            TaeEvent(ATTACK_BEHAVIOR_EVENT, 0.1, (0, 0, 100)),
        )
        self.assertEqual(
            move_poise(events, 100, 3.0, self.BEHAVIORS, self.BULLETS, self.ATTACKS), "3.9 + (4.0 Bullet)"
        )
        self.assertEqual(move_poise((), 100, 3.0, self.BEHAVIORS, self.BULLETS, self.ATTACKS), "")

    def test_poise_keeps_one_decimal_and_drops_float_noise(self) -> None:
        self.assertEqual(format_poise(3.0), "3.0")
        self.assertEqual(format_poise(3 * 1.3), "3.9")
        self.assertEqual(format_poise(10.175), "10.175")

    def test_only_skill_animations_have_lacking_fp_slots(self) -> None:
        self.assertTrue(is_lacking_fp_anim(40005))
        self.assertFalse(is_lacking_fp_anim(40000))
        self.assertFalse(is_lacking_fp_anim(30605))

    def test_a_bullet_volley_counts_once_per_animation_but_a_repeated_swing_does_not(self) -> None:
        behaviors = {
            100_000_001: {"refType": 1, "refId": 1, "stamina": 0},
            100_000_002: {"refType": 0, "refId": 7, "stamina": 0},
        }
        volley = {
            40000: tuple(TaeEvent(BULLET_BEHAVIOR_EVENT, index / 10, (0, 0, 1)) for index in range(3)),
            40010: tuple(TaeEvent(ATTACK_BEHAVIOR_EVENT, index / 10, (0, 0, 2)) for index in range(2)),
        }
        hits, _ = skill_hits(volley, 0, behaviors, self.BULLETS)
        self.assertEqual([(hit.anim_id, hit.attack_id) for hit in hits], [(40000, 9), (40010, 7), (40010, 7)])

    def test_weapon_section_routes_skip_routes_without_damage(self) -> None:
        def row(sheet_row: int, anim_id: int, damaging: str) -> dict[str, str]:
            return {
                "sheet_row": str(sheet_row),
                "sequence_variant": f"a{anim_id:06d}",
                "hit_order": "1",
                "is_damaging": damaging,
            }

        routes = (
            ("empty", "Empty", (30700,)),
            ("1h_uncharged", "1H / Uncharged", (30605, 30615)),
            ("1h_charged", "1H / Charged", (30600,)),
        )
        rows = [row(1, 30605, "1"), row(2, 30615, "1"), row(3, 30600, "1"), row(4, 30700, "0")]
        assignments = weapon_section_route_assignments(650, "Barbaric Roar", routes, rows)
        self.assertEqual(
            [(item["route_id"], item["route_priority"], item["action_id"], item["sheet_row"]) for item in assignments],
            [
                ("1h_uncharged", 0, "stage_1", 1),
                ("1h_uncharged", 0, "stage_2", 2),
                ("1h_charged", 1, "stage_1", 3),
            ],
        )


class CategoryScriptTests(unittest.TestCase):
    def test_parses_categories_and_maps_weapons_to_animation_groups(self) -> None:
        script = parse_category_script(CATEGORY_SCRIPT, REQUEST_SCRIPT)
        self.assertEqual(script.categories[3], frozenset({0, 2, 24}))
        self.assertEqual(script.blacklist, frozenset({54}))
        self.assertEqual(script.whitelist, frozenset({196}))
        # SpEffect branches are skipped; weapon-ID branches keep their place in the order.
        self.assertEqual(
            script.arts_index_branches,
            (
                ("weapon", 60530000, 1),
                ("category", 2, 1),
                ("category", 61, 1),
                ("category", 24, 4),
                ("category", 42, 6),
                ("category", 62, 6),
                ("weapon", 10070000, 4),
                ("weapon", 11130000, 11),
            ),
        )
        self.assertEqual(skill_anim_group(script, 3, idle_cat=2, wep_cat=25), 2)
        self.assertEqual(skill_anim_group(script, 3, idle_cat=12, wep_cat=25), 2)
        self.assertEqual(skill_anim_group(script, 3, idle_cat=3, wep_cat=24), 24)
        self.assertEqual(skill_anim_group(script, 3, idle_cat=0, wep_cat=23), 0)
        # Claws borrow the Fist category; skills past 170 never vary.
        self.assertEqual(skill_anim_group(script, 56, idle_cat=0, wep_cat=22), 42)
        self.assertEqual(skill_anim_group(script, 200, idle_cat=2, wep_cat=25), 0)

    def test_weapon_branches_apply_in_script_order(self) -> None:
        script = parse_category_script(CATEGORY_SCRIPT, REQUEST_SCRIPT)
        # Jump Ash precedes every category branch; Godwyn's only applies when none matched.
        self.assertEqual(skill_anim_group(script, 3, idle_cat=3, wep_cat=24, weapon_id=60530000), 2)
        self.assertEqual(skill_anim_group(script, 3, idle_cat=0, wep_cat=23, weapon_id=10070000), 24)
        self.assertEqual(skill_anim_group(script, 3, idle_cat=2, wep_cat=25, weapon_id=10070000), 2)
        # arts_idx 11 maps to group 1 (Ringed Finger / Velvet Sword of St. Trina).
        self.assertEqual(ARTS_INDEX_ANIM_GROUPS[11], 1)
        self.assertEqual(skill_anim_group(script, 3, idle_cat=0, wep_cat=23, weapon_id=11130000), 1)
        # residentSpEffectId branches route Monk's Flamemace (2100) and Sleep Estoc (1879).
        self.assertEqual(skill_anim_group(script, 208, idle_cat=0, wep_cat=33, resident_sp_effects=(2100,)), 2)
        self.assertEqual(skill_anim_group(script, 9, idle_cat=0, wep_cat=27, resident_sp_effects=(1879,)), 1)

    def test_changed_script_fails_closed(self) -> None:
        with self.assertRaisesRegex(ValueError, "script changed"):
            parse_category_script(CATEGORY_SCRIPT.replace("if artID == 169 then", ""), REQUEST_SCRIPT)
        with self.assertRaisesRegex(ValueError, "unknown hks category constant"):
            parse_category_script(
                CATEGORY_SCRIPT.replace("WEAPON_CATEGORY_TWINBLADE}", "WEAPON_CATEGORY_NEW}"),
                REQUEST_SCRIPT,
            )


class RouteTests(unittest.TestCase):
    def test_combo_effects_chain_follow_ups_and_lacking_fp_starts_nothing(self) -> None:
        anims = {
            40000: (TaeEvent(SP_EFFECT_EVENT, 1.0, (100052,)),),
            40005: (TaeEvent(SP_EFFECT_EVENT, 1.0, (100052,)),),
            40010: (TaeEvent(SP_EFFECT_EVENT, 1.0, (100053,)),),
            40020: (),
            40030: (TaeEvent(SP_EFFECT_EVENT, 1.0, (100053,)),),
            40035: (TaeEvent(SP_EFFECT_EVENT, 1.0, (100052,)),),
        }
        self.assertEqual(
            combo_routes(anims),
            [[40000], [40000, 40010], [40000, 40010, 40020], [40030], [40030, 40020]],
        )

    def test_assignments_cover_damaging_and_effect_rows_with_longest_route_first(self) -> None:
        anims = {40000: (TaeEvent(SP_EFFECT_EVENT, 1.0, (100052,)),), 40010: (), 40060: (), 40070: ()}
        rows = [
            {"sheet_row": "1", "sequence_variant": "a040000", "hit_order": "1", "is_damaging": "1"},
            {"sheet_row": "2", "sequence_variant": "a040010", "hit_order": "1", "is_damaging": "1"},
            {"sheet_row": "3", "sequence_variant": "a040060", "hit_order": "1", "is_damaging": "0"},
            {"sheet_row": "4", "sequence_variant": "a040070", "hit_order": "2", "is_damaging": "0"},
        ]
        assignments = route_assignments(7, "Skill", anims, rows, effect_rows={4})
        routes = {
            (row["route_id"], row["route_label"], row["route_priority"])
            for row in assignments
        }
        self.assertEqual(
            routes,
            {
                ("slots_00_10", "Activation + Follow-up 1", 0),
                ("slots_00", "Activation", 1),
                ("slots_70", "Animation slot 70", 2),
            },
        )
        follow_up = [row for row in assignments if row["route_id"] == "slots_00_10"]
        self.assertEqual(
            [(row["sheet_row"], row["action_id"], row["action_order"]) for row in follow_up],
            [(1, "slot_00", 1), (2, "slot_10", 2)],
        )


class AttackRowTests(unittest.TestCase):
    def test_attack_row_copies_atk_param_values_and_flags_variants(self) -> None:
        attack: dict[str, int | float] = {field: 0 for field in ATTACK_PARAM_FIELDS.values()}
        attack.update(atkPhysCorrection=150.0, atkSuperArmor=12.5, throwFlag=0, atkAttribute=253)
        attack["spEffectId0"] = -1
        hit = SkillHit(
            anim_id=42405, hit_order=2, judge_id=3011, behavior_id=300000011,
            attack_id=300000011, is_bullet=False, stamina=40,
        )
        row = build_attack_row(
            hit, sheet_row=9, aow_id=103, aow_name="Spinning Slash", variant="Twinblade", attack=attack
        )
        self.assertEqual(row["raw_name"], "[Twinblade] Spinning Slash a042405 [2] (Lacking FP)")
        self.assertEqual(
            (row["is_lacking_fp"], row["is_damaging"], row["physical_mv"], row["poise_base"]),
            ("1", "1", "150", "12.5"),
        )
        self.assertEqual(
            (row["physical_attack_attribute"], row["stamina_cost"], row["sp_effect_id0"]),
            ("adaptive_primary", "40", "-1"),
        )


class CommandLineTests(unittest.TestCase):
    def run_main(self, *arguments: str) -> None:
        with (
            patch("sys.argv", ["extract_skill_animations.py", *arguments]),
            patch("tools.phase1.phase1_dump.unpack_regulation", side_effect=AssertionError("must stop first")),
        ):
            extract_skill_animations.main()

    def test_tracked_snapshots_are_refused(self) -> None:
        for directory in PROFILE_DIRECTORIES.values():
            with self.subTest(directory=directory), self.assertRaisesRegex(ValueError, "tracked snapshot"):
                self.run_main(str(ROOT / directory))

    def test_regulation_must_match_the_profile_pin(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            raw = Path(temporary)
            with self.assertRaisesRegex(FileNotFoundError, "regulation.bin not found"):
                self.run_main(str(raw / "copy"), "--raw-dir", str(raw))
            (raw / "regulation.bin").write_bytes(b"another regulation")
            with self.assertRaisesRegex(ValueError, "expects"):
                self.run_main(str(raw / "copy"), "--raw-dir", str(raw))


class Wave1CExtractorTests(unittest.TestCase):
    def test_tae_307_parses_types_2_and_8_and_ignores_dodge_type_4(self) -> None:
        data = tae_bytes(
            {
                35000: [(PC_BEHAVIOR_EVENT, 0.4, (0, 2, 400))],
                40000: [
                    (PC_BEHAVIOR_EVENT, 0.1, (0, 4, 504)),  # dodge i-frames -> ignored
                    (PC_BEHAVIOR_EVENT, 0.7, (0, 8, 3085)),
                    (67, 0.2, (100285,)),
                    (302, 0.3, (1766,)),
                    (331, 0.4, (-1, 865)),
                ],
            }
        )
        anims = read_tae(data, first_anim_id=0)
        self.assertEqual([(e.event_type, e.values) for e in anims[35000]], [(307, (0, 2, 400))])
        self.assertEqual(
            [(e.event_type, e.values) for e in anims[40000]],
            [(307, (0, 8, 3085)), (67, (100285,)), (302, (1766,)), (331, (-1, 865))],
        )

    def test_targeted_behavior_resolution_handles_prayerful_strike_and_swift_slash(self) -> None:
        behaviors = {
            400_000_002: {"refType": 0, "refId": 300_000_902, "stamina": 15},
            700_000_072: {"refType": 1, "refId": 1, "stamina": 0},
            700_000_073: {"refType": 0, "refId": 700_000_073, "stamina": 55},
        }
        bullets = {1: {"atkId_Bullet": 200_003_105, "HitBulletID": -1, "intervalCreateBulletId": -1}}
        anims = {
            40000: (TaeEvent(ATTACK_BEHAVIOR_EVENT, 1.0, (0, 2, 2), direction=1),),
            40005: (
                TaeEvent(ATTACK_BEHAVIOR_EVENT, 0.9, (0, 0, 6072)),
                TaeEvent(ATTACK_BEHAVIOR_EVENT, 1.0, (0, 1, 6073)),
            ),
        }
        hits, problems = skill_hits(anims, 0, behaviors, bullets)
        self.assertEqual(problems, [])
        self.assertEqual(
            [(h.anim_id, h.behavior_id, h.attack_id) for h in hits],
            [
                (40000, 400_000_002, 300_000_902),
                (40005, 700_000_072, 200_003_105),
                (40005, 700_000_073, 700_000_073),
            ],
        )

    def test_scoped_bullets_and_homing_phalanx_hit_count(self) -> None:
        phalanx = {
            "atkId_Bullet": 900,
            "HitBulletID": 901,
            "intervalCreateBulletId": -1,
            "numShoot": 4,
            "shootAngleInterval": 0.0,
            "FollowType": 1,
            "life": -1.0,
            "homingAngle": 90.0,
            "isUseSharedHitList": False,
        }
        hit_child = {**phalanx, "atkId_Bullet": 902, "HitBulletID": -1, "numShoot": 1, "FollowType": 0, "life": 0.5}
        fan = {**phalanx, "atkId_Bullet": 903, "HitBulletID": -1, "shootAngleInterval": 15.0}
        shared = {**phalanx, "atkId_Bullet": 904, "HitBulletID": -1, "isUseSharedHitList": True}
        timed = {**phalanx, "atkId_Bullet": 905, "HitBulletID": -1, "life": 3.0}
        bullets = {10: phalanx, 901: hit_child, 20: fan, 30: shared, 40: timed}

        direct, _ = behavior_attacks_with_bullets({"refType": 0, "refId": 50}, bullets)
        self.assertEqual(direct, [(50, False, frozenset(), 1)])

        detailed, _ = behavior_attacks_with_bullets({"refType": 1, "refId": 10}, bullets)
        self.assertEqual(
            detailed,
            [
                (900, True, frozenset({10}), 4),
                (902, True, frozenset({901}), 1),
            ],
        )
        for bid in (20, 30, 40):
            non_phalanx, _ = behavior_attacks_with_bullets({"refType": 1, "refId": bid}, bullets)
            self.assertEqual(non_phalanx[0][3], 1)

    def test_combo_sp_effects_charge_cancels_and_hold_loop_routes(self) -> None:
        anims = {
            40000: (TaeEvent(67, 0.5, (100285,)), TaeEvent(SP_EFFECT_EVENT, 0.8, (100286,))),
            40001: (),
            40002: (),
        }
        self.assertEqual(combo_routes(anims), [[40000], [40000, 40001], [40000, 40002]])

        hold_anims = {
            40050: (),
            40051: (),
            40052: (),
            40060: (),
            40062: (),
            40070: (),
        }
        hold_rows = [
            {"sheet_row": "1", "sequence_variant": "a040051", "hit_order": "1", "atk_id": "10", "is_damaging": "1"},
            {"sheet_row": "2", "sequence_variant": "a040052", "hit_order": "1", "atk_id": "10", "is_damaging": "1"},
            {"sheet_row": "3", "sequence_variant": "a040060", "hit_order": "1", "atk_id": "20", "is_damaging": "1"},
            {"sheet_row": "4", "sequence_variant": "a040062", "hit_order": "1", "atk_id": "20", "is_damaging": "1"},
            {"sheet_row": "5", "sequence_variant": "a040070", "hit_order": "1", "atk_id": "30", "is_damaging": "1"},
        ]
        hold_assignments = route_assignments(
            200, "Wild Strikes", hold_anims, hold_rows, hit_count_by_row={(200, 1): 4}
        )
        labels = {row["route_id"]: row["route_label"] for row in hold_assignments}
        self.assertEqual(labels["hold_loop_r1"], "Hold loop (1 loop) + R1 exit")
        self.assertEqual(labels["hold_loop_r2"], "Hold loop (1 loop) + R2 exit")
        self.assertEqual(labels["hold_loop"], "Hold loop (1 loop)")
        self.assertNotIn("hold_loop_r1_62", labels)
        self.assertTrue(all(row["hit_count"] == 4 for row in hold_assignments if row["sheet_row"] == 1))

        rush_anims = {40000: (), 40003: (), 40004: ()}
        rush_rows = [
            {"sheet_row": "1", "sequence_variant": "a040000", "hit_order": "1", "atk_id": "1", "is_damaging": "1"},
            {"sheet_row": "2", "sequence_variant": "a040003", "hit_order": "1", "atk_id": "2", "is_damaging": "1"},
            {"sheet_row": "3", "sequence_variant": "a040004", "hit_order": "1", "atk_id": "3", "is_damaging": "1"},
        ]
        rush_labels = {row["route_id"]: row["route_label"] for row in route_assignments(1, "Charge", rush_anims, rush_rows)}
        self.assertEqual(rush_labels["slots_00_03_04"], "Activation + Hold loop (1 loop) + Loop exit")
        self.assertEqual(rush_labels["slots_00_04"], "Activation + Loop exit")

    def test_override_variant_minting_is_deterministic_and_collision_safe(self) -> None:
        res = _Resolution(tae_section=648, group=48, hits=(), problems=(), missing="", variation_id=3005)
        self.assertEqual(_mint_override_variant(res, {""}), "override:48:3005")
        self.assertEqual(_mint_override_variant(res, {"", "override:48:3005"}), "override:48:3005_2")
        self.assertEqual(
            _mint_override_variant(res, {""}, weapon_section_route=True),
            "override:wep_648_3005",
        )

    def test_same_animation_bullet_dedup_merges_bullet_ids_and_max_hit_count(self) -> None:
        behaviors = {
            700_000_001: {"refType": 1, "refId": 100, "stamina": 0},
            700_000_002: {"refType": 1, "refId": 200, "stamina": 0},
        }
        base_bullet = {
            "atkId_Bullet": 600_000_501,
            "HitBulletID": -1,
            "intervalCreateBulletId": -1,
            "numShoot": 1,
            "shootAngleInterval": 0.0,
            "FollowType": 0,
            "life": 1.0,
            "homingAngle": 0.0,
            "isUseSharedHitList": False,
        }
        bullets = {
            100: {**base_bullet, "numShoot": 2, "FollowType": 1, "life": -1.0, "homingAngle": 90.0},
            200: {**base_bullet, "numShoot": 4, "FollowType": 1, "life": -1.0, "homingAngle": 90.0},
        }
        anims = {
            40000: (
                TaeEvent(BULLET_BEHAVIOR_EVENT, 0.1, (0, 0, 7001)),
                TaeEvent(BULLET_BEHAVIOR_EVENT, 0.2, (0, 0, 7002)),
            )
        }
        hits, problems = skill_hits(anims, 0, behaviors, bullets)
        self.assertEqual(problems, [])
        self.assertEqual(len(hits), 1)
        self.assertEqual(hits[0].attack_id, 600_000_501)
        self.assertEqual(hits[0].spawned_bullet_ids, frozenset({100, 200}))
        self.assertEqual(hits[0].hit_count, 4)

    def test_normalize_route_priorities_unifies_priorities_per_aow_route(self) -> None:
        routes: list[dict[str, str | int]] = [
            {"aow_id": 107, "route_id": "slots_00_10", "route_priority": 0, "action_order": 1},
            {"aow_id": 107, "route_id": "slots_00_10", "route_priority": 0, "action_order": 2},
            {"aow_id": 107, "route_id": "slots_00", "route_priority": 1, "action_order": 1},
            {"aow_id": 107, "route_id": "slots_00", "route_priority": 0, "action_order": 1},
            {"aow_id": 107, "route_id": "slots_10", "route_priority": 1, "action_order": 1},
        ]
        normalize_route_priorities(routes)
        by_route = {str(row["route_id"]): set() for row in routes}
        for row in routes:
            by_route[str(row["route_id"])].add(row["route_priority"])
        self.assertEqual(
            by_route,
            {"slots_00_10": {0}, "slots_00": {1}, "slots_10": {2}},
        )

    def test_resolution_content_distinguishes_hit_count(self) -> None:
        hit_one = SkillHit(
            anim_id=40000, hit_order=1, judge_id=1, behavior_id=10, attack_id=500, is_bullet=True, stamina=0, hit_count=1
        )
        hit_four = SkillHit(
            anim_id=40000, hit_order=1, judge_id=1, behavior_id=10, attack_id=500, is_bullet=True, stamina=0, hit_count=4
        )
        res_one = _Resolution(tae_section=600, group=0, hits=(hit_one,), problems=(), missing="")
        res_four = _Resolution(tae_section=600, group=0, hits=(hit_four,), problems=(), missing="")
        self.assertNotEqual(res_one.content, res_four.content)


if __name__ == "__main__":
    unittest.main()
