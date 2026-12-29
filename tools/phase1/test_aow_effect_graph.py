from __future__ import annotations

import csv
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from tools.phase1 import aow_effect_graph
from tools.phase1.aow_effect_graph import (
    ATTACK_EFFECT_FIELDS,
    DAMAGE_FIELDS,
    FLAT_MODIFIER_FIELDS,
    PERCENT_RATE_FIELDS,
    RATE_FIELDS,
    STATUS_FIELDS,
    _classify_direct_effect,
    _has_flat_modifier,
    _has_hp_change,
    _has_percent_rate_modifier,
    _has_rate_modifier,
    _is_pure_link_chain,
    build_aow_effect_graph,
)
from tools.phase1.param_binary import ParamTable, ParamValue
from tools.phase1.phase1_dump import read_csv, write_csv

ROOT = Path(__file__).resolve().parents[2]
CONVERGENCE_ROOTS_CSV = ROOT / "tools/phase1/aow_persistent_effect_roots_convergence.csv"
CONVERGENCE_AOW_CSV = ROOT / "data/profiles/convergence/aow.csv"
EXPECTED_PERSISTENT_HEADER = [
    "aow_id",
    "aow_name",
    "effect_root_id",
    "hand_variant",
    "is_canonical",
    "activation_action_id",
    "provenance",
]


def make_effect(**overrides: ParamValue) -> dict[str, ParamValue]:
    row: dict[str, ParamValue] = {
        "effectEndurance": 0.0,
        "motionInterval": 0.0,
        "changeHpRate": 0.0,
        "changeHpPoint": 0,
        "isHpBurnEffect": 0,
        "behaviorId": -1,
        "replaceSpEffectId": -1,
        "cycleOccurrenceSpEffectId": -1,
        "atkOccurrenceSpEffectId": -1,
        "wepParamChange": 0,
        "stateInfo": 0,
        "effectTargetSelf": True,
        "effectTargetEnemy": True,
        "effectTargetAttacker": False,
        "isUseStatusAilmentAtkPowerCorrect": False,
        "isUseAtkParamAtkPowerCorrect": False,
    }
    for _, field in DAMAGE_FIELDS:
        row[field] = 0
    for _, field in STATUS_FIELDS:
        row[field] = 0
    for field in RATE_FIELDS:
        row[field] = 1.0
    for field in PERCENT_RATE_FIELDS:
        row[field] = 100
    for field in FLAT_MODIFIER_FIELDS:
        row[field] = 0
    row.update(overrides)
    return row


def make_attack(**overrides: ParamValue) -> dict[str, ParamValue]:
    row: dict[str, ParamValue] = {field: -1 for field in ATTACK_EFFECT_FIELDS}
    row.update(overrides)
    return row


def make_bullet(
    *,
    atk_id: int = -1,
    shooter_effect_id: int = -1,
    sp_effect_ids: tuple[int, ...] = (),
) -> dict[str, ParamValue]:
    row: dict[str, ParamValue] = {
        "atkId_Bullet": atk_id,
        "spEffectIDForShooter": shooter_effect_id,
        "HitBulletID": -1,
        "intervalCreateBulletId": -1,
    }
    for index, field in enumerate(ATTACK_EFFECT_FIELDS):
        row[field] = sp_effect_ids[index] if index < len(sp_effect_ids) else -1
    return row


def make_param_table(param_type: str, rows: dict[int, dict[str, ParamValue]]) -> ParamTable:
    return ParamTable(param_type=param_type, data_version=1, row_size=1, rows=rows)


def write_graph_inputs(
    phase1_dir: Path,
    *,
    aow_rows: list[dict[str, str | int]],
    attack_rows: list[dict[str, str | int]],
) -> None:
    write_csv(phase1_dir / "aow.csv", ["aow_id", "name"], aow_rows)
    attack_fields = [
        "aow_id",
        "aow_name",
        "sheet_row",
        "atk_id",
        *[f"sp_effect_id{index}" for index in range(5)],
    ]
    write_csv(phase1_dir / "aow_attack_data.csv", attack_fields, attack_rows)
    write_csv(phase1_dir / "native_skill_attack_data.csv", attack_fields, [])


class PureLinkChainTests(unittest.TestCase):
    def test_accepts_timed_hp_burn_dots_and_pure_marker_replacement(self) -> None:
        effects: dict[int, dict[str, ParamValue]] = {
            6845: make_effect(
                effectEndurance=5.0,
                motionInterval=0.1,
                changeHpRate=0.045,
                changeHpPoint=4,
                isHpBurnEffect=1,
                cycleOccurrenceSpEffectId=392020,
            ),
            6850: make_effect(
                effectEndurance=2.0,
                motionInterval=0.1,
                changeHpRate=0.1,
                changeHpPoint=1,
                isHpBurnEffect=1,
                cycleOccurrenceSpEffectId=392020,
            ),
            1620000: make_effect(
                effectEndurance=1.0,
                motionInterval=0.2,
                changeHpRate=0.2,
                changeHpPoint=3,
                isHpBurnEffect=1,
                cycleOccurrenceSpEffectId=392020,
            ),
            392020: make_effect(
                effectEndurance=0.2,
                effectTargetSelf=False,
                effectTargetEnemy=False,
            ),
            391820: make_effect(
                replaceSpEffectId=391821,
                effectTargetSelf=False,
                effectTargetEnemy=True,
            ),
            391821: make_effect(
                effectEndurance=5.0,
                effectTargetSelf=False,
                effectTargetEnemy=False,
            ),
        }
        for root_id in (6845, 6850, 1620000, 391820):
            with self.subTest(root_id=root_id):
                self.assertTrue(_is_pure_link_chain(root_id, effects))
                role, supported, _ = _classify_direct_effect(
                    effects[root_id],
                    "attack_param",
                    effect_id=root_id,
                    effects=effects,
                )
                self.assertEqual((role, supported), ("visual_or_non_gameplay", True))

    def test_rejects_conditional_burst_rate_modifiers_behavior_missing_and_cycles(self) -> None:
        effects: dict[int, dict[str, ParamValue]] = {
            # Conditional burst (1620 -> 1621/1622)
            1620: make_effect(replaceSpEffectId=1622, cycleOccurrenceSpEffectId=1621),
            1621: make_effect(
                effectEndurance=0.1,
                motionInterval=0.2,
                changeHpRate=5.0,
                changeHpPoint=100,
                isHpBurnEffect=0,
            ),
            1622: make_effect(
                effectEndurance=20.0,
                motionInterval=1.0,
                changeHpRate=0.14,
                changeHpPoint=14,
                poizonAttackPower=160,
            ),
            # Aura rate modifiers (1768, 1730, 1871)
            1768: make_effect(
                effectEndurance=30.0,
                motionInterval=0.05,
                cycleOccurrenceSpEffectId=1769,
                atkEnemyDmgCorrectRate_Physics=1.2,
            ),
            1769: make_effect(effectEndurance=0.1, motionInterval=0.05),
            1730: make_effect(
                effectEndurance=45.0,
                motionInterval=0.06,
                cycleOccurrenceSpEffectId=1731,
                defPlayerDmgCorrectRate_Fire=0.985,
            ),
            1731: make_effect(effectEndurance=0.1),
            1871: make_effect(
                effectEndurance=60.0,
                motionInterval=0.06,
                cycleOccurrenceSpEffectId=1877,
                weakDmgRateB=1.5,
            ),
            1877: make_effect(
                effectEndurance=0.1,
                motionInterval=0.05,
                atkPlayerDmgCorrectRate_Physics=1.025,
            ),
            # Child fireDamageCutRate != 1.0 (1485301 -> 1485305)
            1485301: make_effect(cycleOccurrenceSpEffectId=1485305),
            1485305: make_effect(effectEndurance=20.0, fireDamageCutRate=1.015),
            # Child HP burst (1440100 -> 1440101)
            1440100: make_effect(replaceSpEffectId=1440101),
            1440101: make_effect(
                effectEndurance=0.1,
                motionInterval=0.2,
                changeHpRate=1.0,
                changeHpPoint=100,
                isHpBurnEffect=0,
            ),
            # Root with behaviorId > 0
            9001: make_effect(behaviorId=2106, cycleOccurrenceSpEffectId=9002),
            9002: make_effect(effectEndurance=1.0),
            # Child with behaviorId > 0
            9003: make_effect(cycleOccurrenceSpEffectId=9004),
            9004: make_effect(behaviorId=2106, effectEndurance=1.0),
            # Missing child ID
            9005: make_effect(cycleOccurrenceSpEffectId=999999),
            # isHpBurnEffect=False with HP change on root
            9006: make_effect(
                effectEndurance=5.0,
                motionInterval=0.1,
                changeHpRate=0.05,
                isHpBurnEffect=0,
                cycleOccurrenceSpEffectId=9002,
            ),
            # isHpBurnEffect=True with replaceSpEffectId > 0
            9007: make_effect(
                effectEndurance=5.0,
                motionInterval=0.1,
                changeHpRate=0.05,
                isHpBurnEffect=1,
                replaceSpEffectId=9002,
            ),
            # HP burn missing positive endurance / interval
            9008: make_effect(
                effectEndurance=0.0,
                motionInterval=0.1,
                changeHpRate=0.05,
                isHpBurnEffect=1,
                cycleOccurrenceSpEffectId=9002,
            ),
            9009: make_effect(
                effectEndurance=5.0,
                motionInterval=0.0,
                changeHpRate=0.05,
                isHpBurnEffect=1,
                cycleOccurrenceSpEffectId=9002,
            ),
            # Cycle back to root
            9010: make_effect(cycleOccurrenceSpEffectId=9011),
            9011: make_effect(cycleOccurrenceSpEffectId=9010),
            # No links at all
            9012: make_effect(),
        }
        for root_id in (
            1620,
            1768,
            1730,
            1871,
            1485301,
            1440100,
            9001,
            9003,
            9005,
            9006,
            9007,
            9008,
            9009,
            9010,
            9012,
        ):
            with self.subTest(root_id=root_id):
                self.assertFalse(_is_pure_link_chain(root_id, effects))
                if root_id != 9012:
                    role, supported, _ = _classify_direct_effect(
                        effects[root_id],
                        "attack_param",
                        effect_id=root_id,
                        effects=effects,
                    )
                    self.assertEqual((role, supported), ("replacement_or_chained", False))

    def test_helpers_and_backwards_compatible_classification(self) -> None:
        self.assertFalse(_has_rate_modifier(make_effect()))
        self.assertTrue(_has_rate_modifier(make_effect(fireDamageCutRate=0.9)))
        self.assertFalse(_has_percent_rate_modifier(make_effect()))
        self.assertTrue(_has_percent_rate_modifier(make_effect(bloodDamageRate=120)))
        self.assertFalse(_has_flat_modifier(make_effect()))
        self.assertTrue(_has_flat_modifier(make_effect(changePoisonResistPoint=90)))
        self.assertFalse(_has_hp_change(make_effect()))
        self.assertTrue(_has_hp_change(make_effect(changeHpPoint=-5)))
        self.assertTrue(_has_hp_change(make_effect(changeHpRate=0.1)))

        dot = make_effect(
            effectEndurance=5.0,
            motionInterval=0.1,
            changeHpRate=0.045,
            changeHpPoint=4,
            isHpBurnEffect=1,
            cycleOccurrenceSpEffectId=392020,
        )
        # Without effects mapping, _classify_direct_effect remains fail-closed.
        self.assertEqual(
            _classify_direct_effect(dot, "attack_param")[:2],
            ("replacement_or_chained", False),
        )
        marker = make_effect(replaceSpEffectId=391821)
        self.assertEqual(
            _classify_direct_effect(marker, "attack_param")[:2],
            ("replacement_or_chained", False),
        )

    def test_rejects_non_root_cycles_and_accepts_diamonds(self) -> None:
        effects: dict[int, dict[str, ParamValue]] = {
            # Self-loop on child: 1 -> 2 -> 2
            1: make_effect(cycleOccurrenceSpEffectId=2),
            2: make_effect(cycleOccurrenceSpEffectId=2),
            # 2-cycle on children: 10 -> 11 -> 12 -> 11
            10: make_effect(cycleOccurrenceSpEffectId=11),
            11: make_effect(replaceSpEffectId=12),
            12: make_effect(cycleOccurrenceSpEffectId=11),
            # Valid DAG diamond: 20 -> {21, 22} -> 23
            20: make_effect(replaceSpEffectId=21, cycleOccurrenceSpEffectId=22),
            21: make_effect(cycleOccurrenceSpEffectId=23),
            22: make_effect(cycleOccurrenceSpEffectId=23),
            23: make_effect(effectEndurance=1.0),
        }
        self.assertFalse(_is_pure_link_chain(1, effects))
        self.assertFalse(_is_pure_link_chain(10, effects))
        self.assertTrue(_is_pure_link_chain(20, effects))

    def test_rejects_weak_point_guard_flat_resist_and_percent_rate_modifiers(self) -> None:
        effects: dict[int, dict[str, ParamValue]] = {
            # Weak-point multiplier (like SpEffect 3260)
            3260: make_effect(
                cycleOccurrenceSpEffectId=520016,
                weakDmgRateC=1.2,
                weakDmgRateD=1.3,
                weakDmgRateE=1.07,
            ),
            520016: make_effect(effectEndurance=1.5),
            # Guard stamina multiplier on child (like SpEffect 800 -> 801)
            800: make_effect(cycleOccurrenceSpEffectId=801),
            801: make_effect(effectEndurance=10.0, guardStaminaMult=0.5),
            # Flat resist points on child (like SpEffect 3603 -> 3604)
            3603: make_effect(cycleOccurrenceSpEffectId=3604),
            3604: make_effect(effectEndurance=180.0, changePoisonResistPoint=90),
            # Percent-scaled status damage rate (default 100, not 1.0)
            4000: make_effect(cycleOccurrenceSpEffectId=4001),
            4001: make_effect(effectEndurance=5.0, bloodDamageRate=150),
        }
        for root_id in (3260, 800, 3603, 4000):
            with self.subTest(root_id=root_id):
                self.assertFalse(_is_pure_link_chain(root_id, effects))
                self.assertEqual(
                    _classify_direct_effect(
                        effects[root_id],
                        "attack_param",
                        effect_id=root_id,
                        effects=effects,
                    )[:2],
                    ("replacement_or_chained", False),
                )


class BuildAowEffectGraphTests(unittest.TestCase):
    def _run_graph(
        self,
        *,
        aow_rows: list[dict[str, str | int]],
        attack_rows: list[dict[str, str | int]],
        atk_table: dict[int, dict[str, ParamValue]],
        bullet_table: dict[int, dict[str, ParamValue]],
        effect_table: dict[int, dict[str, ParamValue]],
        persistent_roots: bool = False,
        persistent_roots_path: Path | None = None,
        bullet_ids_by_attack_key: dict[tuple[int, int], list[int]] | None = None,
    ) -> tuple[list[dict[str, str]], list[dict[str, str]]]:
        tables = {
            "AtkParam_Pc.param": make_param_table("ATK_PARAM_ST", atk_table),
            "Bullet.param": make_param_table("BULLET_PARAM_ST", bullet_table),
            "SpEffectParam.param": make_param_table("SP_EFFECT_PARAM_ST", effect_table),
        }
        with tempfile.TemporaryDirectory() as td:
            phase1_dir = Path(td)
            write_graph_inputs(phase1_dir, aow_rows=aow_rows, attack_rows=attack_rows)
            with patch.object(
                aow_effect_graph,
                "load_param_table",
                side_effect=lambda param_path, *_: tables[param_path.name],
            ):
                build_aow_effect_graph(
                    project_root=phase1_dir,
                    phase1_dir=phase1_dir,
                    regulation_bin_dir=phase1_dir,
                    paramdex_defs_dir=phase1_dir,
                    effect_names={},
                    persistent_roots=persistent_roots,
                    persistent_roots_path=persistent_roots_path,
                    bullet_ids_by_attack_key=bullet_ids_by_attack_key,
                )
            return (
                read_csv(phase1_dir / "aow_effect_data.csv"),
                read_csv(phase1_dir / "aow_effect_coverage.csv"),
            )

    def test_bullet_ids_by_attack_key_scopes_bullets_and_fails_closed(self) -> None:
        aow_rows = [{"aow_id": 100, "name": "Test Skill"}]
        attack_rows = [
            {
                "aow_id": 100,
                "aow_name": "Test Skill",
                "sheet_row": 1,
                "atk_id": 1,
                "sp_effect_id0": -1,
                "sp_effect_id1": -1,
                "sp_effect_id2": -1,
                "sp_effect_id3": -1,
                "sp_effect_id4": -1,
            },
            {
                "aow_id": 100,
                "aow_name": "Test Skill",
                "sheet_row": 2,
                "atk_id": 1,
                "sp_effect_id0": -1,
                "sp_effect_id1": -1,
                "sp_effect_id2": -1,
                "sp_effect_id3": -1,
                "sp_effect_id4": -1,
            },
        ]
        atk_table = {1: make_attack()}
        bullet_table = {
            10: make_bullet(atk_id=1, sp_effect_ids=(500,)),
            20: make_bullet(atk_id=1, sp_effect_ids=(501,)),
        }
        effect_table = {
            500: make_effect(bloodAttackPower=30),
            501: make_effect(freezeAttackPower=40),
        }

        # Scoped: melee hit (row 1) gets 0 bullets; bullet hit (row 2) gets only bullet 10.
        records, coverage = self._run_graph(
            aow_rows=aow_rows,
            attack_rows=attack_rows,
            atk_table=atk_table,
            bullet_table=bullet_table,
            effect_table=effect_table,
            bullet_ids_by_attack_key={(100, 2): [10]},
        )
        cov_by_row = {int(row["sheet_row"]): row for row in coverage}
        self.assertEqual(cov_by_row[1]["bullet_source_count"], "0")
        self.assertEqual(cov_by_row[2]["bullet_source_count"], "1")
        self.assertEqual([(r["sheet_row"], r["effect_id"]) for r in records], [("2", "500")])

        # Unscoped (None): preserves global atkId_Bullet lookup (both bullets on both rows).
        records_none, coverage_none = self._run_graph(
            aow_rows=aow_rows,
            attack_rows=attack_rows,
            atk_table=atk_table,
            bullet_table=bullet_table,
            effect_table=effect_table,
            bullet_ids_by_attack_key=None,
        )
        for row in coverage_none:
            self.assertEqual(row["bullet_source_count"], "2")
        self.assertEqual(len(records_none), 4)

        # Unknown bullet ID fails closed.
        with self.assertRaisesRegex(
            ValueError,
            r"scoped bullet 999 is absent from Bullet\.param for aow_id=100 sheet_row=1",
        ):
            self._run_graph(
                aow_rows=aow_rows,
                attack_rows=attack_rows,
                atk_table=atk_table,
                bullet_table=bullet_table,
                effect_table=effect_table,
                bullet_ids_by_attack_key={(100, 1): [999]},
            )

    def test_persistent_roots_path_and_two_hop_cycle_resolution(self) -> None:
        aow_rows = [{"aow_id": 500, "name": "Two-Hop Buff"}]
        effect_table = {
            # Right variant: 100 -> 101 (no payload) -> 102 (fire +50)
            100: make_effect(cycleOccurrenceSpEffectId=101),
            101: make_effect(cycleOccurrenceSpEffectId=102),
            102: make_effect(effectEndurance=30.0, fireAttackPower=50),
            # Left variant: 200 -> 201 (no payload) -> 202 (fire +50)
            200: make_effect(cycleOccurrenceSpEffectId=201),
            201: make_effect(cycleOccurrenceSpEffectId=202),
            202: make_effect(effectEndurance=30.0, fireAttackPower=50),
        }
        with tempfile.TemporaryDirectory() as td:
            roots_csv = Path(td) / "custom_roots.csv"
            write_csv(
                roots_csv,
                EXPECTED_PERSISTENT_HEADER,
                [
                    {
                        "aow_id": 500,
                        "aow_name": "Two-Hop Buff",
                        "effect_root_id": 100,
                        "hand_variant": "right",
                        "is_canonical": 1,
                        "activation_action_id": "slot_00",
                        "provenance": "test right",
                    },
                    {
                        "aow_id": 500,
                        "aow_name": "Two-Hop Buff",
                        "effect_root_id": 200,
                        "hand_variant": "left",
                        "is_canonical": 0,
                        "activation_action_id": "slot_00",
                        "provenance": "test left",
                    },
                ],
            )
            records, _ = self._run_graph(
                aow_rows=aow_rows,
                attack_rows=[],
                atk_table={},
                bullet_table={},
                effect_table=effect_table,
                persistent_roots=True,
                persistent_roots_path=roots_csv,
            )
            cycle_rows = {
                r["hand_variant"]: r for r in records if r["source_kind"] == "sp_effect_cycle"
            }
            self.assertEqual(cycle_rows["right"]["effect_id"], "102")
            self.assertEqual(cycle_rows["right"]["parent_effect_id"], "101")
            self.assertEqual(cycle_rows["right"]["fire_attack_power"], "50")
            self.assertEqual(cycle_rows["left"]["effect_id"], "202")
            self.assertEqual(cycle_rows["left"]["parent_effect_id"], "201")
            self.assertEqual(cycle_rows["left"]["fire_attack_power"], "50")

            # Missing 2nd-hop cycle target fails closed.
            broken_effects = {k: v for k, v in effect_table.items() if k != 102}
            with self.assertRaisesRegex(ValueError, "references absent cycle child 102"):
                self._run_graph(
                    aow_rows=aow_rows,
                    attack_rows=[],
                    atk_table={},
                    bullet_table={},
                    effect_table=broken_effects,
                    persistent_roots=True,
                    persistent_roots_path=roots_csv,
                )


class ConvergencePersistentRootsCsvTests(unittest.TestCase):
    def test_csv_format_and_aow_catalog_match(self) -> None:
        raw = CONVERGENCE_ROOTS_CSV.read_bytes()
        self.assertNotIn(b"\r", raw, "expected LF line endings")
        text = raw.decode("utf-8")
        lines = text.splitlines()
        self.assertEqual(lines[0].split(","), EXPECTED_PERSISTENT_HEADER)

        with CONVERGENCE_AOW_CSV.open(encoding="utf-8") as handle:
            aow_names = {int(row["aow_id"]): row["name"] for row in csv.DictReader(handle)}

        rows = read_csv(CONVERGENCE_ROOTS_CSV)
        self.assertEqual(len(rows), 18)
        sorted_keys = [(int(r["aow_id"]), r["hand_variant"] == "left") for r in rows]
        self.assertEqual(sorted_keys, sorted(sorted_keys))

        by_aow: dict[int, list[dict[str, str]]] = {}
        for row in rows:
            aow_id = int(row["aow_id"])
            self.assertEqual(row["aow_name"], aow_names[aow_id])
            self.assertIn(row["hand_variant"], ("right", "left"))
            self.assertEqual(row["is_canonical"], "1" if row["hand_variant"] == "right" else "0")
            self.assertTrue(int(row["effect_root_id"]) > 0)
            self.assertIn(row["activation_action_id"], ("slot_00", "slot_10"))
            self.assertTrue(row["provenance"])
            by_aow.setdefault(aow_id, []).append(row)

        self.assertEqual(
            sorted(by_aow),
            [201, 214, 217, 227, 228, 606, 807, 4140, 4170],
        )
        for aow_id, pair in by_aow.items():
            self.assertEqual([r["hand_variant"] for r in pair], ["right", "left"], aow_id)
            expected_action = "slot_10" if aow_id == 214 else "slot_00"
            self.assertEqual(
                {r["activation_action_id"] for r in pair},
                {expected_action},
                aow_id,
            )


if __name__ == "__main__":
    unittest.main()
