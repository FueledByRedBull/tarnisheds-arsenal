use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::{Arc, OnceLock};

use num_bigint::BigInt;
use num_integer::Integer;
use num_traits::{ToPrimitive, Zero};

use crate::math::exact::rational;
use crate::math::exact_value::ExactRational;

pub const STAT_STR: usize = 0;
pub const STAT_DEX: usize = 1;
pub const STAT_INT: usize = 2;
pub const STAT_FAI: usize = 3;
pub const STAT_ARC: usize = 4;
pub const COMBAT_STAT_COUNT: usize = 5;
pub const DAMAGE_TYPE_COUNT: usize = 5;
/// Highest value of any character stat.
pub const MAX_STAT_VALUE: u8 = 99;
/// Highest Rune Level of a class budget.
pub const MAX_RUNE_LEVEL: u16 = 713;
/// Affinity of an uninfused weapon.
pub const STANDARD_AFFINITY: &str = "Standard";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stats {
    pub vig: u8,
    pub mnd: u8,
    pub end: u8,
    pub str: u8,
    pub dex: u8,
    pub int: u8,
    pub fai: u8,
    pub arc: u8,
}

impl Stats {
    pub fn sum_all_8(self) -> u16 {
        u16::from(self.vig)
            + u16::from(self.mnd)
            + u16::from(self.end)
            + u16::from(self.str)
            + u16::from(self.dex)
            + u16::from(self.int)
            + u16::from(self.fai)
            + u16::from(self.arc)
    }

    pub fn combat_array(self) -> [u8; COMBAT_STAT_COUNT] {
        [self.str, self.dex, self.int, self.fai, self.arc]
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DamageType {
    Physical = 0,
    Magic = 1,
    Fire = 2,
    Lightning = 3,
    Holy = 4,
}

impl DamageType {
    pub const ALL: [DamageType; DAMAGE_TYPE_COUNT] = [
        DamageType::Physical,
        DamageType::Magic,
        DamageType::Fire,
        DamageType::Lightning,
        DamageType::Holy,
    ];

    pub fn as_index(self) -> usize {
        self as usize
    }
}

impl fmt::Display for DamageType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let value = match self {
            DamageType::Physical => "physical",
            DamageType::Magic => "magic",
            DamageType::Fire => "fire",
            DamageType::Lightning => "lightning",
            DamageType::Holy => "holy",
        };
        write!(f, "{value}")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhysicalAttackAttribute {
    Standard,
    Strike,
    Slash,
    Pierce,
    AdaptivePrimary,
    AdaptiveSecondary,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StaminaCostMode {
    WeaponScaled,
    Precalculated,
}

impl fmt::Display for PhysicalAttackAttribute {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let value = match self {
            Self::Standard => "standard",
            Self::Strike => "strike",
            Self::Slash => "slash",
            Self::Pierce => "pierce",
            Self::AdaptivePrimary => "adaptive_primary",
            Self::AdaptiveSecondary => "adaptive_secondary",
        };
        write!(f, "{value}")
    }
}

#[derive(Clone, Debug, Default)]
pub struct DisplayPoiseDamage {
    pub light: String,
    pub heavy: String,
    pub charged_heavy: String,
    pub jumping_light: String,
    pub jumping_heavy: String,
}

impl DisplayPoiseDamage {
    pub fn text(&self, stance_move: StanceMove) -> &str {
        match stance_move {
            StanceMove::Light => &self.light,
            StanceMove::Heavy => &self.heavy,
            StanceMove::ChargedHeavy => &self.charged_heavy,
            StanceMove::JumpingLight => &self.jumping_light,
            StanceMove::JumpingHeavy => &self.jumping_heavy,
        }
    }
}

pub const STANCE_MOVE_COUNT: usize = 5;

/// A move whose stance damage weapons.csv lists per handedness.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StanceMove {
    Light,
    Heavy,
    ChargedHeavy,
    JumpingLight,
    JumpingHeavy,
}

impl StanceMove {
    pub const ALL: [Self; STANCE_MOVE_COUNT] = [
        Self::Light,
        Self::Heavy,
        Self::ChargedHeavy,
        Self::JumpingLight,
        Self::JumpingHeavy,
    ];

    pub fn index(self) -> usize {
        self as usize
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Heavy => "heavy",
            Self::ChargedHeavy => "charged_heavy",
            Self::JumpingLight => "jumping_light",
            Self::JumpingHeavy => "jumping_heavy",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|stance_move| stance_move.as_str() == value)
    }
}

/// Stance damage in thousandths for every listed contact of a move landing, indexed by
/// `StanceMove::index`; `None` when the snapshot lists no value for that move.
pub type StanceDamage = [Option<u32>; STANCE_MOVE_COUNT];

#[derive(Clone, Debug)]
pub struct Weapon {
    pub weapon_id: u32,
    pub name: String,
    pub affinity: String,
    pub native_skill_id: Option<u16>,
    pub native_skill_name: Option<String>,
    pub weapon_type_id: u16,
    pub weapon_type_name: String,
    pub weapon_type_keys: String,
    pub weight: f32,
    pub base_poise: f32,
    pub critical_damage_percent: u16,
    pub stamina_consumption_rate: f32,
    pub move_count: u16,
    pub one_handed_poise: DisplayPoiseDamage,
    pub two_handed_poise: DisplayPoiseDamage,
    pub one_handed_stance: StanceDamage,
    pub two_handed_stance: StanceDamage,
    pub physical_attributes: [PhysicalAttackAttribute; 2],
    pub base: [f32; DAMAGE_TYPE_COUNT],
    pub scaling: [f32; COMBAT_STAT_COUNT],
    pub requirements: [u8; COMBAT_STAT_COUNT],
    pub reinforce_type: u16,
    pub attack_element_correct_id: usize,
    pub damage_curve_ids: [usize; DAMAGE_TYPE_COUNT],
    pub status_curve_ids: StatusCurveIds,
    pub can_change_aow: bool,
    pub is_somber: bool,
    pub disable_two_hand_bonus: bool,
}

#[derive(Clone, Copy, Debug)]
pub struct StatusCurveIds {
    pub poison: usize,
    pub blood: usize,
    pub sleep: usize,
    pub madness: usize,
}

// EquipParamWeapon wepType values (weapons.csv weapon_type_id) of the ranged types.
const WEAPON_TYPE_LIGHT_BOW: u16 = 50;
const WEAPON_TYPE_BOW: u16 = 51;
const WEAPON_TYPE_GREATBOW: u16 = 53;
const WEAPON_TYPE_CROSSBOW: u16 = 55;
const WEAPON_TYPE_BALLISTA: u16 = 56;

impl Weapon {
    pub fn stance_thousandths(&self, stance_move: StanceMove, two_handed: bool) -> Option<u32> {
        let stance = if two_handed {
            &self.two_handed_stance
        } else {
            &self.one_handed_stance
        };
        stance[stance_move.index()]
    }

    pub fn forces_two_handing(&self) -> bool {
        matches!(
            self.weapon_type_id,
            WEAPON_TYPE_LIGHT_BOW | WEAPON_TYPE_BOW | WEAPON_TYPE_GREATBOW | WEAPON_TYPE_BALLISTA
        )
    }

    pub fn family_filter_id(&self) -> String {
        // Standard rows can be distinct forms inside one affinity-sized block.
        let id = if self.affinity.eq_ignore_ascii_case(STANDARD_AFFINITY) {
            self.weapon_id
        } else {
            self.weapon_id - self.weapon_id % 10_000
        };
        format!("weapon:{id}")
    }

    pub fn type_filter_id(&self) -> String {
        format!("weapon-type:{}", self.weapon_type_id)
    }

    pub fn affinity_filter_id(&self) -> String {
        let slot = if self.affinity.eq_ignore_ascii_case(STANDARD_AFFINITY) {
            0
        } else {
            self.weapon_id % 10_000 / 100
        };
        format!("affinity:{slot}")
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ReinforceLevel {
    pub damage_mult: [f32; DAMAGE_TYPE_COUNT],
    pub scaling_mult: [f32; COMBAT_STAT_COUNT],
    pub base_attack_mult: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct AttackElementCorrect {
    pub scales: [[bool; DAMAGE_TYPE_COUNT]; COMBAT_STAT_COUNT],
}

impl AttackElementCorrect {
    pub fn stat_scales(self, stat_idx: usize, damage_type: DamageType) -> bool {
        self.scales[stat_idx][damage_type.as_index()]
    }
}

#[derive(Clone, Debug)]
pub struct AttackElementCorrectExt {
    pub scales: [[bool; DAMAGE_TYPE_COUNT]; COMBAT_STAT_COUNT],
    pub overwrite: [[Option<f32>; DAMAGE_TYPE_COUNT]; COMBAT_STAT_COUNT],
    pub influence: [[f32; DAMAGE_TYPE_COUNT]; COMBAT_STAT_COUNT],
}

impl AttackElementCorrectExt {
    pub fn stat_scales(&self, stat_idx: usize, damage_idx: usize) -> bool {
        self.scales[stat_idx][damage_idx]
    }

    pub fn overwrite_rate(&self, stat_idx: usize, damage_idx: usize) -> Option<f32> {
        self.overwrite[stat_idx][damage_idx]
    }

    pub fn influence_rate(&self, stat_idx: usize, damage_idx: usize) -> f32 {
        self.influence[stat_idx][damage_idx]
    }
}

#[derive(Clone, Debug)]
pub struct AowAttackRow {
    pub sheet_row: u16,
    pub aow_id: u16,
    pub aow_name: String,
    pub raw_name: String,
    pub variant_weapon_type: String,
    pub hit_order: u16,
    pub is_lacking_fp: bool,
    pub atk_id: u32,
    pub overwrite_attack_element_correct_id: Option<usize>,
    pub is_disable_both_hands_bonus: bool,
    pub is_add_base_atk: bool,
    pub is_arrow_attack: bool,
    pub is_bullet_attack: bool,
    pub is_throw_attack: bool,
    pub physical_attack_attribute: PhysicalAttackAttribute,
    pub motion_values: [f32; DAMAGE_TYPE_COUNT],
    pub attack_base: [f32; DAMAGE_TYPE_COUNT],
    pub status_mv: f32,
    pub weapon_buff_mv: f32,
    pub poise_mv: f32,
    pub poise_base: f32,
    pub stamina_cost: f32,
    pub stamina_cost_mode: StaminaCostMode,
}

impl AowAttackRow {
    pub fn is_damaging(&self) -> bool {
        self.motion_values.iter().any(|value| *value > 0.0)
            || (self.uses_fixed_attack_base() && self.attack_base.iter().any(|value| *value > 0.0))
    }

    pub(crate) fn uses_fixed_attack_base(&self) -> bool {
        self.is_add_base_atk || self.is_arrow_attack || self.is_bullet_attack
    }

    pub(crate) fn has_fixed_damage(&self, profile_id: &str) -> bool {
        // Patch 1.04 removed weapon/attribute scaling from Carian Retaliation swords.
        profile_id == crate::data::VANILLA_PROFILE_ID
            && CARIAN_RETALIATION_BULLET_ATK_IDS.contains(&self.atk_id)
    }

    pub fn resolved_physical_attribute(&self, weapon: &Weapon) -> PhysicalAttackAttribute {
        match self.physical_attack_attribute {
            PhysicalAttackAttribute::AdaptivePrimary => weapon.physical_attributes[0],
            PhysicalAttackAttribute::AdaptiveSecondary => weapon.physical_attributes[1],
            fixed => fixed,
        }
    }
}

/// Carian Retaliation's sword bullets, whose Vanilla damage is a fixed base.
const CARIAN_RETALIATION_BULLET_ATK_IDS: [u32; 2] = [300_000_682, 300_000_683];

#[derive(Clone, Copy, Debug, Default)]
pub struct StatusBuildup {
    pub bleed: f32,
    pub frost: f32,
    pub poison: f32,
    pub scarlet_rot: f32,
    pub sleep: f32,
    pub madness: f32,
    pub death: f32,
}

impl StatusBuildup {
    pub fn scale(self, multiplier: f32) -> Self {
        Self {
            bleed: self.bleed * multiplier,
            frost: self.frost * multiplier,
            poison: self.poison * multiplier,
            scarlet_rot: self.scarlet_rot * multiplier,
            sleep: self.sleep * multiplier,
            madness: self.madness * multiplier,
            death: self.death * multiplier,
        }
    }

    pub fn combined_with(self, other: Self) -> Self {
        Self {
            bleed: self.bleed + other.bleed,
            frost: self.frost + other.frost,
            poison: self.poison + other.poison,
            scarlet_rot: self.scarlet_rot + other.scarlet_rot,
            sleep: self.sleep + other.sleep,
            madness: self.madness + other.madness,
            death: self.death + other.death,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct StatusCorrectionFlags {
    pub bleed: Option<bool>,
    pub frost: Option<bool>,
    pub poison: Option<bool>,
    pub scarlet_rot: Option<bool>,
    pub sleep: Option<bool>,
    pub madness: Option<bool>,
    pub death: Option<bool>,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct StatusEffectSource {
    pub buildup: StatusBuildup,
    pub correction_flags: StatusCorrectionFlags,
}

impl StatusBuildup {
    pub fn with_aow_additions(self, aow: Option<&Aow>) -> Self {
        let Some(aow) = aow else {
            return self;
        };
        Self {
            bleed: self.bleed + aow.bleed_buildup_add,
            frost: self.frost + aow.frost_buildup_add,
            poison: self.poison + aow.poison_buildup_add,
            scarlet_rot: self.scarlet_rot + aow.scarlet_rot_buildup_add,
            sleep: self.sleep,
            madness: self.madness,
            death: self.death,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Aow {
    pub aow_id: u16,
    pub name: String,
    pub bleed_buildup_add: f32,
    pub frost_buildup_add: f32,
    pub poison_buildup_add: f32,
    pub scarlet_rot_buildup_add: f32,
    pub valid_weapon_types: String,
    pub valid_affinities: String,
    pub(crate) buff_attack_power: [f32; DAMAGE_TYPE_COUNT],
    pub scaling_status_add: StatusBuildup,
    pub scaling_status_flags: StatusCorrectionFlags,
    pub persistent_weapon_status_add: StatusBuildup,
    pub persistent_on_hit_status_add: StatusBuildup,
    pub buff_activation_action_id: Option<String>,
    pub(crate) buff_exact: OnceLock<AshBuffExact>,
}

/// Exact flat attack-power buff, converted once per Ash on first read, so `buff_attack_power`
/// must not change after that. A conversion failure is kept as the error each caller would have
/// raised converting the components itself.
#[derive(Clone, Debug)]
pub(crate) struct AshBuffExact {
    /// The physical component alone.
    pub(crate) physical: Result<ExactRational, String>,
    /// The sum of all components.
    pub(crate) total: Result<ExactRational, String>,
}

impl Aow {
    pub fn buff_attack_power(&self) -> &[f32; DAMAGE_TYPE_COUNT] {
        &self.buff_attack_power
    }

    pub(crate) fn buff_exact(&self) -> &AshBuffExact {
        self.buff_exact.get_or_init(|| {
            let components: Vec<_> = self
                .buff_attack_power
                .map(|value| rational(value, "model coefficient"))
                .into_iter()
                .collect();
            AshBuffExact {
                physical: components[0].clone(),
                total: components
                    .into_iter()
                    .collect::<Result<Vec<_>, _>>()
                    .map(|values| values.into_iter().sum()),
            }
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AowEffectRole {
    PersistentSetup,
    PersistentWeaponBuff,
    PersistentOnHit,
    PerHitStatus,
    PerHitAttackPower,
    SelfBuff,
    SelfMechanic,
    ReplacementOrChained,
    VisualOrNonGameplay,
}

impl AowEffectRole {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::PersistentSetup => "persistent_setup",
            Self::PersistentWeaponBuff => "persistent_weapon_buff",
            Self::PersistentOnHit => "persistent_on_hit",
            Self::PerHitStatus => "per_hit_status",
            Self::PerHitAttackPower => "per_hit_attack_power",
            Self::SelfBuff => "self_buff",
            Self::SelfMechanic => "self_mechanic",
            Self::ReplacementOrChained => "replacement_or_chained",
            Self::VisualOrNonGameplay => "visual_or_non_gameplay",
        }
    }
}

#[derive(Clone, Debug)]
pub struct AowEffect {
    pub record_id: u32,
    pub aow_id: u16,
    pub sheet_row: u16,
    pub effect_id: u32,
    pub effect_name: String,
    pub role: AowEffectRole,
    pub activation_action_id: String,
    pub activation_timing: String,
    pub is_canonical: Option<bool>,
    pub is_supported: bool,
    pub reason: String,
    pub attack_power: [f32; DAMAGE_TYPE_COUNT],
    pub status_buildup: StatusBuildup,
    pub uses_status_correction: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct DamageBreakdown {
    pub physical: f32,
    pub magic: f32,
    pub fire: f32,
    pub lightning: f32,
    pub holy: f32,
}

impl DamageBreakdown {
    pub fn total(self) -> f32 {
        self.physical + self.magic + self.fire + self.lightning + self.holy
    }
}

#[derive(Clone, Debug)]
pub struct AowRouteAssignment {
    pub route_id: String,
    pub route_label: String,
    pub route_priority: u16,
    pub action_id: String,
    pub action_order: u16,
    pub hit_order: u16,
    pub hit_count: u16,
}

#[derive(Clone, Debug)]
pub struct AowHitResult {
    pub sheet_row: u16,
    pub hit_order: u16,
    pub raw_name: String,
    pub damage: DamageBreakdown,
    pub poise_damage: f32,
    pub status_buildup: StatusBuildup,
    pub physical_attack_attribute: PhysicalAttackAttribute,
    pub buff_active: bool,
    pub effects: Vec<AowEffect>,
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct AowActionResult {
    pub action_id: String,
    pub action_order: u16,
    pub stamina_cost: f32,
    pub hits: Vec<AowHitResult>,
}

#[derive(Clone, Debug)]
pub struct AowRouteResult {
    pub route_id: String,
    pub route_label: String,
    pub route_priority: u16,
    pub buff_activation_action_id: Option<String>,
    pub actions: Vec<AowActionResult>,
    pub first_hit_damage: f32,
    pub total_damage: DamageBreakdown,
    pub total_poise_damage: f32,
    pub total_status_buildup: StatusBuildup,
    pub total_stamina_cost: f32,
}

#[derive(Clone, Debug)]
pub struct DataCapabilities {
    pub weapon_ar: bool,
    pub weapon_ar_for_ammunition: bool,
    pub class_budget: bool,
    pub status_buildup: bool,
    pub weapon_passives: bool,
    pub aow_compatibility: bool,
    pub aow_damage: bool,
    pub aow_routes: bool,
}

#[derive(Clone, Debug)]
pub struct DataRules {
    pub standard_max_upgrade: u8,
    pub somber_max_upgrade: u8,
    pub separate_upgrade_caps: bool,
    pub scadutree_scaling: bool,
    pub zero_attack_element_uses_weapon_scaling: bool,
    pub extended_scaling_grades: bool,
    pub status_buildup_scales: bool,
}

impl DataRules {
    /// The highest upgrade the profile allows a weapon of one reinforcement group. A
    /// single-path profile has one maximum, which the manifest holds in both fields.
    pub fn max_upgrade(&self, is_somber: bool) -> u8 {
        if is_somber && self.separate_upgrade_caps {
            self.somber_max_upgrade
        } else {
            self.standard_max_upgrade
        }
    }
}

/// Bit-exact `ceil(value * 2^shift)` for finite nonnegative `f32`, with zero downward rounding.
/// Returns `None` for negative, non-finite, or overflowing values.
pub(crate) fn f32_ceil_scaled_u64(value: f32, shift: u32) -> Option<u64> {
    if !value.is_finite() || value < 0.0 {
        return None;
    }
    let bits = value.to_bits();
    let exp_bits = (bits >> 23) & 0xff;
    let frac = bits & 0x007f_ffff;
    let (mantissa, exp): (u128, i32) = if exp_bits == 0 {
        if frac == 0 {
            return Some(0);
        }
        (u128::from(frac), -149)
    } else {
        (u128::from(frac | (1 << 23)), exp_bits as i32 - 150)
    };
    let total_exp = i64::from(exp) + i64::from(shift);
    if total_exp >= 0 {
        if total_exp >= 64 {
            return None;
        }
        let val = mantissa.checked_shl(total_exp as u32)?;
        u64::try_from(val).ok()
    } else {
        let rshift = (-total_exp) as u64;
        if rshift >= 24 {
            // 0 < mantissa / 2^rshift < 1 because 1 <= mantissa < 2^24.
            Some(1)
        } else {
            let r = rshift as u32;
            let mask = (1_u128 << r) - 1;
            let q = mantissa >> r;
            let rem = mantissa & mask;
            u64::try_from(if rem != 0 { q + 1 } else { q }).ok()
        }
    }
}

/// Bit-exact `ceil(value * 2^shift)` as `i128` for any `ExactRational` (positive, zero, or
/// negative), rounding toward `+infinity` with zero downward rounding.
/// Returns `None` if the result does not fit in `i128`.
#[allow(dead_code)] // Wired into optimizer.rs by Lane 2E.
pub(crate) fn exact_ceil_scaled_i128(value: &ExactRational, shift: u32) -> Option<i128> {
    if value.is_zero() {
        return Some(0);
    }
    if let Some(ratio) = value.small() {
        let numer = *ratio.numer();
        let denom = *ratio.denom();
        // `ExactRational::Small` guarantees denom > 0 and numer != i128::MIN.
        if (denom as u128).is_power_of_two() {
            let dz = denom.trailing_zeros();
            let exp = i64::from(shift) - i64::from(dz);
            if exp >= 0 {
                if exp >= 127 {
                    return None;
                }
                let sh = exp as u32;
                if numer.unsigned_abs() <= (i128::MAX as u128) >> sh {
                    return Some(numer << sh);
                }
                return None;
            }
            let rshift = (-exp) as u64;
            if numer > 0 {
                if rshift >= 128 {
                    return Some(1);
                }
                let r = rshift as u32;
                let mask = (1_u128 << r) - 1;
                let q = numer >> r;
                return Some(if ((numer as u128) & mask) != 0 {
                    q + 1
                } else {
                    q
                });
            }
            let mag = numer.unsigned_abs();
            if rshift >= 128 {
                return Some(0);
            }
            let q = mag >> (rshift as u32);
            return i128::try_from(q).ok().and_then(i128::checked_neg);
        }
        if shift < 127 && numer.unsigned_abs() <= (i128::MAX as u128) >> shift {
            let scaled = numer << shift;
            return Some(Integer::div_ceil(&scaled, &denom));
        }
        let big_num = BigInt::from(numer) << (shift as usize);
        let big_den = BigInt::from(denom);
        return big_num.div_ceil(&big_den).to_i128();
    }
    let big = value.to_big();
    let big_num = big.numer() << (shift as usize);
    big_num.div_ceil(big.denom()).to_i128()
}

#[derive(Clone, Debug)]
pub(crate) struct CalcCurveMeta {
    /// Start index of the maximal contiguous valid nondecreasing run ending at each stat index.
    /// `u16::MAX` marks a missing, negative, or non-finite entry so range queries fall back to
    /// the fail-closed scan and preserve exact errors.
    run_start: Vec<u16>,
    /// Precomputed exact rational values for valid entries; `None` for invalid/missing entries.
    exact: Vec<Option<crate::math::exact_value::ExactRational>>,
    /// Precomputed `ceil(gamma(x) * 2^32)` from exact `f32` bits; `None` for invalid/overflowing.
    #[allow(dead_code)] // Wired into optimizer.rs by Lane 2E.
    pub(crate) ceil_q32: Vec<Option<u64>>,
    /// Dense `f32` curve values when every entry in `0..curve.len()` is `Some(v)`, finite, and
    /// nonnegative (matching `compile_formula`'s validation).
    pub(crate) dense_f32: Option<Arc<[f32]>>,
}

impl CalcCurveMeta {
    pub(crate) fn from_curve(curve: &[Option<f32>]) -> Self {
        let mut run_start = Vec::with_capacity(curve.len());
        let mut exact = Vec::with_capacity(curve.len());
        let mut ceil_q32 = Vec::with_capacity(curve.len());
        let mut dense = Vec::with_capacity(curve.len());
        let mut all_valid = true;
        let mut prev_value: Option<f32> = None;
        let mut prev_run_start: u16 = u16::MAX;
        for (idx, entry) in curve.iter().enumerate() {
            match entry {
                Some(value) if value.is_finite() && *value >= 0.0 => {
                    let start = match prev_value {
                        Some(prev) if *value >= prev && prev_run_start != u16::MAX => {
                            prev_run_start
                        }
                        _ => u16::try_from(idx).unwrap_or(u16::MAX),
                    };
                    run_start.push(start);
                    exact.push(crate::math::exact::rational(*value, "calc-correct curve").ok());
                    ceil_q32.push(f32_ceil_scaled_u64(*value, 32));
                    if all_valid {
                        dense.push(*value);
                    }
                    prev_value = Some(*value);
                    prev_run_start = start;
                }
                _ => {
                    run_start.push(u16::MAX);
                    exact.push(None);
                    ceil_q32.push(None);
                    all_valid = false;
                    prev_value = None;
                    prev_run_start = u16::MAX;
                }
            }
        }
        Self {
            run_start,
            exact,
            ceil_q32,
            dense_f32: all_valid.then(|| dense.into()),
        }
    }

    pub(crate) fn monotone_max(
        &self,
        min_stat: u16,
        max_stat: u16,
    ) -> Option<&crate::math::exact_value::ExactRational> {
        if min_stat > max_stat {
            return None;
        }
        let hi = usize::from(max_stat);
        let start = *self.run_start.get(hi)?;
        if start <= min_stat {
            self.exact.get(hi)?.as_ref()
        } else {
            None
        }
    }

    #[allow(dead_code)] // Wired into optimizer.rs by Lane 2E.
    pub(crate) fn ceil_q32_at(&self, stat_value: u16) -> Option<u64> {
        *self.ceil_q32.get(usize::from(stat_value))?
    }

    #[allow(dead_code)] // Wired into optimizer.rs by Lane 2E.
    pub(crate) fn max_ceil_q32_in_range(&self, low: u16, high: u16) -> Option<u64> {
        if low > high {
            return None;
        }
        let hi = usize::from(high);
        let start = *self.run_start.get(hi)?;
        if start <= low {
            // Monotone nondecreasing and valid on [low, hi]; ceil_q32 preserves order.
            return *self.ceil_q32.get(hi)?;
        }
        let mut maximum = 0_u64;
        for stat in usize::from(low)..=hi {
            let value = (*self.ceil_q32.get(stat)?)?;
            if value > maximum {
                maximum = value;
            }
        }
        Some(maximum)
    }
}

#[derive(Clone, Debug)]
pub struct GameData {
    pub dataset_version: String,
    pub model_version: String,
    pub profile_id: String,
    pub profile_display_name: String,
    pub capabilities: DataCapabilities,
    pub rules: DataRules,
    pub weapons: Vec<Weapon>,
    pub reinforce: Vec<Vec<Option<ReinforceLevel>>>,
    pub calc_correct: Vec<Option<Vec<Option<f32>>>>,
    pub(crate) calc_curve_meta: Vec<Option<CalcCurveMeta>>,
    /// Sorted by param id with unique ids (the loader enforces both; lookups binary-search).
    /// Ids reach ~20 million while only ~190 exist, so a table indexed by id took ~480 MB.
    pub(crate) attack_element_correct: Vec<(usize, AttackElementCorrect)>,
    pub attack_element_correct_ext: HashMap<usize, AttackElementCorrectExt>,
    pub aows: Vec<Aow>,
    pub aow_attack_rows: HashMap<u16, Vec<AowAttackRow>>,
    pub aow_weapon_overrides: HashMap<(u16, u32), String>,
    pub(crate) aow_override_weapons: HashSet<u32>,
    pub native_skill_attack_rows: HashMap<u32, Vec<AowAttackRow>>,
    pub aow_route_assignments: HashMap<(u16, u16), Vec<AowRouteAssignment>>,
    pub aow_effects: HashMap<(u16, u16), Vec<AowEffect>>,
    pub weapon_passives: HashMap<u32, StatusEffectSource>,
    pub weapon_passive_overlays: HashMap<u32, Vec<Option<StatusEffectSource>>>,
    /// Character-creation classes of this profile; empty without class budgets.
    pub starting_classes: Vec<crate::math::StartingClass>,
    pub(crate) search_index: crate::search_index::SearchIndexSlot,
}

impl GameData {
    pub(crate) fn search_index(&self) -> &crate::search_index::SearchIndex {
        self.search_index
            .0
            .get_or_init(|| crate::search_index::SearchIndex::build(self))
    }

    pub fn warm_search_index(&self) {
        let _ = self.search_index();
    }

    /// The profile's class of that name, or the neutral Custom stats budget where the
    /// profile offers it.
    pub fn class_by_name(&self, name: &str) -> Option<crate::math::StartingClass> {
        if name.eq_ignore_ascii_case(crate::math::CUSTOM_STATS_CLASS_NAME) {
            return self
                .offers_custom_stats()
                .then(crate::math::custom_stats_class);
        }
        self.starting_classes
            .iter()
            .find(|class_info| class_info.name.eq_ignore_ascii_case(name))
            .cloned()
    }

    /// Whether Custom stats is an exact-stat entry next to this profile's classes: a
    /// profile without class budgets, or a mod whose own catalog replaced Custom stats
    /// as the only class. The built-in class-budget profile (Vanilla) offers only its classes.
    pub fn offers_custom_stats(&self) -> bool {
        !self.capabilities.class_budget
            || self.profile_id != crate::snapshot::BUILT_IN_CLASS_BUDGET_PROFILE_ID
    }

    pub fn weapon_ar_supported(&self, weapon: &Weapon) -> bool {
        self.capabilities.weapon_ar
            && (self.capabilities.weapon_ar_for_ammunition || !weapon_uses_ammunition(weapon))
    }

    pub fn aow_effects(&self, aow_id: u16, sheet_row: u16) -> &[AowEffect] {
        self.aow_effects
            .get(&(aow_id, sheet_row))
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    pub fn aow_compatible_with_weapon(&self, aow: &Aow, weapon: &Weapon) -> bool {
        weapon.can_change_aow
            && aow
                .valid_affinities
                .split('|')
                .any(|affinity| affinity == weapon.affinity)
            && weapon
                .weapon_type_keys
                .split('|')
                .filter(|key| !key.is_empty())
                .any(|key| aow.valid_weapon_types.split('|').any(|valid| valid == key))
    }

    pub fn native_skill_compatible_with_weapon(&self, weapon: &Weapon) -> bool {
        let Some(skill_id) = weapon.native_skill_id else {
            return false;
        };
        if weapon.affinity.eq_ignore_ascii_case(STANDARD_AFFINITY) {
            return true;
        }
        self.aows
            .iter()
            .find(|aow| aow.aow_id == skill_id)
            .is_some_and(|aow| self.aow_compatible_with_weapon(aow, weapon))
    }

    pub fn aow_route_assignments(&self, aow_id: u16, sheet_row: u16) -> &[AowRouteAssignment] {
        self.aow_route_assignments
            .get(&(aow_id, sheet_row))
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    pub fn reinforce_level(&self, reinforce_type: u16, level: u8) -> Option<&ReinforceLevel> {
        self.reinforce
            .get(usize::from(reinforce_type))
            .and_then(|levels| levels.get(usize::from(level)))
            .and_then(Option::as_ref)
    }

    pub fn calc_curve_value(&self, curve_id: usize, stat_value: u16) -> Option<f32> {
        self.calc_correct
            .get(curve_id)
            .and_then(Option::as_ref)
            .and_then(|curve| curve.get(usize::from(stat_value)))
            .copied()
            .flatten()
    }

    pub(crate) fn calc_curve_monotone_max(
        &self,
        curve_id: usize,
        min_stat: u16,
        max_stat: u16,
    ) -> Option<&crate::math::exact_value::ExactRational> {
        self.calc_curve_meta
            .get(curve_id)
            .and_then(Option::as_ref)
            .and_then(|meta| meta.monotone_max(min_stat, max_stat))
    }

    #[allow(dead_code)] // Wired into optimizer.rs by Lane 2E.
    pub(crate) fn calc_curve_ceil_q32(&self, curve_id: usize, stat_value: u16) -> Option<u64> {
        if let Some(Some(meta)) = self.calc_curve_meta.get(curve_id) {
            return meta.ceil_q32_at(stat_value);
        }
        f32_ceil_scaled_u64(self.calc_curve_value(curve_id, stat_value)?, 32)
    }

    #[allow(dead_code)] // Wired into optimizer.rs by Lane 2E.
    pub(crate) fn calc_curve_max_ceil_q32(
        &self,
        curve_id: usize,
        min_stat: u16,
        max_stat: u16,
    ) -> Option<u64> {
        if let Some(Some(meta)) = self.calc_curve_meta.get(curve_id) {
            return meta.max_ceil_q32_in_range(min_stat, max_stat);
        }
        if min_stat > max_stat {
            return None;
        }
        let mut maximum = 0_u64;
        for stat in min_stat..=max_stat {
            let value = f32_ceil_scaled_u64(self.calc_curve_value(curve_id, stat)?, 32)?;
            if value > maximum {
                maximum = value;
            }
        }
        Some(maximum)
    }

    pub(crate) fn calc_curve_dense_f32(&self, curve_id: usize) -> Option<&Arc<[f32]>> {
        self.calc_curve_meta
            .get(curve_id)
            .and_then(Option::as_ref)
            .and_then(|meta| meta.dense_f32.as_ref())
    }

    #[cfg(test)]
    pub(crate) fn calc_curve_mut(&mut self, curve_id: usize) -> Option<&mut Vec<Option<f32>>> {
        if let Some(meta) = self.calc_curve_meta.get_mut(curve_id) {
            *meta = None;
        }
        self.calc_correct.get_mut(curve_id).and_then(Option::as_mut)
    }

    pub fn attack_element(
        &self,
        attack_element_correct_id: usize,
    ) -> Option<&AttackElementCorrect> {
        self.attack_element_correct
            .binary_search_by_key(&attack_element_correct_id, |(id, _)| *id)
            .ok()
            .map(|index| &self.attack_element_correct[index].1)
    }

    pub fn attack_element_ext(
        &self,
        attack_element_correct_id: usize,
    ) -> Option<&AttackElementCorrectExt> {
        self.attack_element_correct_ext
            .get(&attack_element_correct_id)
    }

    pub fn aow_attack_rows(&self, aow_id: u16) -> &[AowAttackRow] {
        self.aow_attack_rows
            .get(&aow_id)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    pub fn aow_weapon_override(&self, aow_id: u16, weapon_id: u32) -> Option<&str> {
        self.aow_weapon_overrides
            .get(&(aow_id, weapon_id))
            .map(String::as_str)
    }

    pub fn has_aow_weapon_override(&self, weapon_id: u32) -> bool {
        self.aow_override_weapons.contains(&weapon_id)
    }

    pub fn native_skill_attack_rows(&self, weapon_id: u32) -> &[AowAttackRow] {
        self.native_skill_attack_rows
            .get(&weapon_id)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    pub fn weapon_passive(&self, weapon_id: u32) -> StatusEffectSource {
        self.weapon_passives
            .get(&weapon_id)
            .copied()
            .unwrap_or_default()
    }

    pub fn weapon_passive_overlay(&self, weapon_id: u32, level: u8) -> Option<StatusEffectSource> {
        self.weapon_passive_overlays
            .get(&weapon_id)
            .and_then(|levels| levels.get(usize::from(level)))
            .and_then(|entry| *entry)
    }
}

pub fn normalize_weapon_type_display(raw: &str) -> &str {
    match raw.trim() {
        "Hand-to-Hand" => "Hand-to-Hand Arts",
        "Heavy Spear" => "Great Spear",
        "Reverse-hand Blade" => "Backhand Blade",
        "Scythe" => "Reaper",
        "Seal" => "Sacred Seal",
        "Staff" => "Glintstone Staff",
        other => other,
    }
}

pub fn weapon_uses_ammunition(weapon: &Weapon) -> bool {
    matches!(
        weapon.weapon_type_id,
        WEAPON_TYPE_LIGHT_BOW
            | WEAPON_TYPE_BOW
            | WEAPON_TYPE_GREATBOW
            | WEAPON_TYPE_CROSSBOW
            | WEAPON_TYPE_BALLISTA
    )
}

#[cfg(test)]
mod tests {
    use super::{normalize_weapon_type_display, weapon_uses_ammunition};

    #[test]
    fn ranged_rules_follow_the_weapon_type_id_not_its_label() {
        let data = crate::data::load_embedded_game_profile(crate::data::VANILLA_PROFILE_ID)
            .expect("embedded Vanilla");
        // (type label in the data, forces two-handing, uses ammunition)
        for (label, forced, ammunition) in [
            ("Light Bow", true, true),
            ("Bow", true, true),
            ("Greatbow", true, true),
            ("Crossbow", false, true),
            ("Ballista", true, true),
            ("Dagger", false, false),
        ] {
            let mut weapon = data
                .weapons
                .iter()
                .find(|weapon| weapon.weapon_type_name == label)
                .unwrap_or_else(|| panic!("{label}"))
                .clone();
            weapon.weapon_type_name = "Relabeled".to_string();
            assert_eq!(weapon.forces_two_handing(), forced, "{label}");
            assert_eq!(weapon_uses_ammunition(&weapon), ammunition, "{label}");
        }
    }

    #[test]
    fn weapon_type_display_aliases_are_canonical() {
        for (raw, expected) in [
            ("Hand-to-Hand", "Hand-to-Hand Arts"),
            ("Heavy Spear", "Great Spear"),
            ("Reverse-hand Blade", "Backhand Blade"),
            ("Scythe", "Reaper"),
            ("Seal", "Sacred Seal"),
            ("Staff", "Glintstone Staff"),
            (" Katana ", "Katana"),
        ] {
            assert_eq!(normalize_weapon_type_display(raw), expected);
        }
    }
}
