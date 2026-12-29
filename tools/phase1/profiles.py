from __future__ import annotations

import json
from dataclasses import dataclass
from pathlib import Path
from typing import Mapping, TypedDict, cast


VANILLA_AFFINITIES: Mapping[int, str] = {
    0: "Standard",
    1: "Heavy",
    2: "Keen",
    3: "Quality",
    4: "Fire",
    5: "Flame Art",
    6: "Lightning",
    7: "Sacred",
    8: "Magic",
    9: "Cold",
    10: "Poison",
    11: "Blood",
    12: "Occult",
}

CONVERGENCE_AFFINITIES: Mapping[int, str] = {
    0: "Standard",
    1: "Heavy",
    2: "Keen",
    3: "Quality",
    4: "Glint",
    5: "Dragonkin",
    6: "Gravity",
    7: "Flame",
    8: "Golden",
    9: "Draconic",
    10: "Bestial",
    11: "Night",
    12: "Lava",
    13: "Frenzy",
    14: "Death",
    15: "Godslayer",
    16: "Frost",
    17: "Aberrant",
    18: "Bloodflame",
    19: "Rotten",
    20: "Storm",
    21: "Mystic",
}


class ProfileFolder(TypedDict):
    id: str
    directory: str


class ProfileFacts(TypedDict):
    schemaVersion: int
    modelVersion: str
    extractorVersion: str
    runtimeFiles: list[str]
    classCatalogFile: str
    classLevelOffset: int
    builtInClassBudgetProfile: str
    profiles: list[ProfileFolder]


def load_profile_facts() -> ProfileFacts:
    """The snapshot contract and profile folders that core/er_optimizer_core/build.rs also reads."""
    path = Path(__file__).resolve().parents[2] / "data" / "profile-facts.json"
    return cast(ProfileFacts, json.loads(path.read_text(encoding="utf-8")))


PROFILE_FACTS = load_profile_facts()
# Profile id -> snapshot folder relative to the repository root.
PROFILE_DIRECTORIES: Mapping[str, Path] = {
    profile["id"]: Path(profile["directory"]) for profile in PROFILE_FACTS["profiles"]
}


@dataclass(frozen=True)
class ProfileCapabilities:
    weapon_ar: bool
    weapon_ar_for_ammunition: bool
    class_budget: bool
    status_buildup: bool
    weapon_passives: bool
    aow_compatibility: bool
    aow_damage: bool
    aow_routes: bool

    def as_manifest_dict(self) -> dict[str, bool]:
        return {
            "weaponAr": self.weapon_ar,
            "weaponArForAmmunition": self.weapon_ar_for_ammunition,
            "classBudget": self.class_budget,
            "statusBuildup": self.status_buildup,
            "weaponPassives": self.weapon_passives,
            "aowCompatibility": self.aow_compatibility,
            "aowDamage": self.aow_damage,
            "aowRoutes": self.aow_routes,
        }


@dataclass(frozen=True)
class ProfileRules:
    standard_max_upgrade: int
    somber_max_upgrade: int
    separate_upgrade_caps: bool
    scadutree_scaling: bool
    zero_attack_element_uses_weapon_scaling: bool
    extended_scaling_grades: bool
    status_buildup_scales: bool

    def as_manifest_dict(self) -> dict[str, bool | int]:
        return {
            "standardMaxUpgrade": self.standard_max_upgrade,
            "somberMaxUpgrade": self.somber_max_upgrade,
            "separateUpgradeCaps": self.separate_upgrade_caps,
            "scadutreeScaling": self.scadutree_scaling,
            "zeroAttackElementUsesWeaponScaling": self.zero_attack_element_uses_weapon_scaling,
            "extendedScalingGrades": self.extended_scaling_grades,
            "statusBuildupScales": self.status_buildup_scales,
        }


@dataclass(frozen=True)
class SkillAnimationSources:
    """Mod files that replace the motion workbook for AoW attacks and routes."""

    anibnd: Path
    request_script: Path
    category_script: Path
    # Pinned like the regulation: another mod build must not extract under this dataset.
    anibnd_sha256: str
    request_script_sha256: str
    category_script_sha256: str


@dataclass(frozen=True)
class ProfileDefinition:
    id: str
    display_name: str
    game_version: str
    mod_version: str | None
    raw_dir: Path
    output_dir: Path
    affinity_by_slot: Mapping[int, str]
    somber_reinforce_types: frozenset[int]
    regulation_sha256: str
    capabilities: ProfileCapabilities
    rules: ProfileRules
    use_workbook_weapon_metadata: bool
    weapon_name_overrides: Mapping[int, str]
    sword_art_name_overrides: Mapping[int, str]
    weapon_name_xmls: tuple[Path, ...] = ()
    arts_name_xmls: tuple[Path, ...] = ()
    # GR_MenuText FMG XML naming the classes; required with class_catalog_from_regulation.
    class_name_xml: Path | None = None
    version_file: Path | None = None
    weapon_reference_path: Path | None = None
    # Raised when regenerated content changes for the same game and mod version.
    dataset_revision: int = 1
    class_catalog_from_regulation: bool = False
    # Goods ID whose cost on a weapon's first upgrade marks it Somber; overrides
    # somber_reinforce_types when a reinforce type mixes Smithing and Somber weapons.
    somber_upgrade_material: int | None = None
    skill_animation_sources: SkillAnimationSources | None = None
    persistent_roots_path: Path | None = None

    @property
    def regulation_path(self) -> Path:
        return self.raw_dir / "regulation.bin"

    @property
    def dataset_version(self) -> str:
        version = f"{self.id}-{self.mod_version or self.game_version}"
        return version if self.dataset_revision == 1 else f"{version}-r{self.dataset_revision}"

    def as_manifest_dict(self) -> dict[str, str | None]:
        return {
            "id": self.id,
            "displayName": self.display_name,
            "gameVersion": self.game_version,
            "modVersion": self.mod_version,
        }


PROFILES: Mapping[str, ProfileDefinition] = {
    "vanilla": ProfileDefinition(
        id="vanilla",
        display_name="Vanilla",
        game_version="1.17.2",
        mod_version=None,
        raw_dir=Path("data/raw/Vanilla"),
        output_dir=PROFILE_DIRECTORIES["vanilla"],
        affinity_by_slot=VANILLA_AFFINITIES,
        # 3000 is the unupgradeable Meteorite Staff, historically flagged somber.
        somber_reinforce_types=frozenset({2200, 2400, 3000, 3200, 3300, 3400, 8300, 8500}),
        regulation_sha256="b8cdab84c0772f66811fdc5176a381877ca6657b37d420cc2c1562a90d63870e",
        capabilities=ProfileCapabilities(
            weapon_ar=True,
            weapon_ar_for_ammunition=True,
            class_budget=True,
            status_buildup=True,
            weapon_passives=True,
            aow_compatibility=True,
            aow_damage=True,
            aow_routes=True,
        ),
        rules=ProfileRules(
            standard_max_upgrade=25,
            somber_max_upgrade=10,
            separate_upgrade_caps=True,
            scadutree_scaling=True,
            zero_attack_element_uses_weapon_scaling=False,
            extended_scaling_grades=False,
            status_buildup_scales=True,
        ),
        use_workbook_weapon_metadata=True,
        # Revision 2 reads weapon base poise from the regulation: the workbook's rows for
        # Black Steel Greathammer and Hookclaws are the Heavy param's.
        dataset_revision=2,
        weapon_name_overrides={
            3_560_000: "Leontiel's Greatsword",
            8_530_000: "Hefty Scimitar",
            13_510_000: "Golden Order Flail",
            31_540_000: "Silver Grooved Shield",
            62_520_000: "Ritual Thrusting Shield",
            64_530_000: "Reverse-Bladed Sword",
            66_530_000: "Reed Great Katana",
            67_530_000: "Idus Sword",
        },
        sword_art_name_overrides={
            1_200: "Muleta",
            1_201: "Causality's Wrath",
            8_000: "Shield Strike",
        },
    ),
    "convergence": ProfileDefinition(
        id="convergence",
        display_name="The Convergence",
        game_version="1.17.1",
        mod_version="3.0.3.0",
        raw_dir=Path("data/raw/Conv"),
        output_dir=PROFILE_DIRECTORIES["convergence"],
        affinity_by_slot=CONVERGENCE_AFFINITIES,
        somber_reinforce_types=frozenset(),
        # Somber Smithing Stone [1]; the mod puts Smithing weapons on types 2200 and 2400.
        somber_upgrade_material=10160,
        regulation_sha256="7bcd46b957ac49cfe4e9ad2a31a090a8bcc1d3681d3829c1f5aa4fd114530838",
        capabilities=ProfileCapabilities(
            weapon_ar=True,
            weapon_ar_for_ammunition=False,
            class_budget=True,
            status_buildup=True,
            weapon_passives=True,
            aow_compatibility=True,
            aow_damage=True,
            aow_routes=True,
        ),
        rules=ProfileRules(
            standard_max_upgrade=15,
            somber_max_upgrade=15,
            separate_upgrade_caps=False,
            # The mod keeps SpEffects 20000100-20000120 and Vanilla's fragments unchanged.
            scadutree_scaling=True,
            zero_attack_element_uses_weapon_scaling=False,
            extended_scaling_grades=True,
            status_buildup_scales=False,
        ),
        use_workbook_weapon_metadata=False,
        weapon_name_overrides={},
        sword_art_name_overrides={},
        weapon_name_xmls=(
            Path("data/raw/Conv/WeaponName.fmg.xml"),
            Path("data/raw/Conv/WeaponName_dlc01.fmg.xml"),
        ),
        arts_name_xmls=(
            Path("data/raw/Conv/ArtsName.fmg.xml"),
            Path("data/raw/Conv/ArtsName_dlc01.fmg.xml"),
        ),
        class_name_xml=Path("data/raw/Conv/GR_MenuText.fmg.xml"),
        version_file=Path("data/raw/Conv/version.txt"),
        weapon_reference_path=Path("data/reference/convergence-3.0.3.0-weapons.json"),
        # Revision 2 adds AoW damage and routes and names classes from the menu text; revision 3
        # adds weapon poise, buffed heavies, shield and timer-bullet hits, and Scadutree scaling;
        # revision 4 takes Somber identity from the upgrade stones; revision 5 adds weapon overrides,
        # scoped bullet/effect links, SpEffect names, homing-phalanx hit counts, TAE 307/HKS/
        # HeavySpecial/hold-loop routes, and Convergence persistent buff roots.
        dataset_revision=5,
        class_catalog_from_regulation=True,
        persistent_roots_path=Path("tools/phase1/aow_persistent_effect_roots_convergence.csv"),
        skill_animation_sources=SkillAnimationSources(
            anibnd=Path("data/raw/Conv/c0000.anibnd.dcx"),
            request_script=Path("data/raw/Conv/c0000.hks"),
            category_script=Path("data/raw/Conv/CommonIncludes.hks"),
            anibnd_sha256="afdeb72540c6c6cafe0bc40c296127635947c991aa38b692a7eae768abda86da",
            request_script_sha256="12b18dc8679de83677e3c7f1a240a99902263cb02ba4db5029bf4ecb92da3a8c",
            category_script_sha256="81b1377e0160593ce39ad8193846bd3cb1621200af1824192cbec1b2ad0fa170",
        ),
    ),
}

PROFILE_ALIASES = {
    "conv": "convergence",
    "convergence": "convergence",
    "vanilla": "vanilla",
}


def profile_definition(value: str) -> ProfileDefinition:
    normalized = value.strip().lower()
    profile_id = PROFILE_ALIASES.get(normalized)
    if profile_id is None:
        choices = ", ".join(sorted(PROFILES))
        raise ValueError(f"unknown game profile {value!r}; expected one of: {choices}")
    return PROFILES[profile_id]


def discover_witchybnd(root: Path) -> Path:
    candidates = sorted(root.glob("data/raw/WitchyBND-*/WitchyBND.exe"))
    if len(candidates) != 1:
        raise FileNotFoundError(
            f"expected one WitchyBND.exe under data/raw/WitchyBND-*/, found {len(candidates)}; "
            "pass --witchybnd <path>"
        )
    return candidates[0]
