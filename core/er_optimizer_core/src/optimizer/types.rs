use crate::math::scadutree_attack_multiplier;
use crate::model::{
    AowRouteResult, COMBAT_STAT_COUNT, DamageBreakdown, DataRules, StanceDamage, StanceMove, Stats,
    Weapon,
};
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OptimizeObjective {
    MaxAr,
    MaxPhysicalAr,
    BleedThenAr,
    AowFirstHit,
    AowFullSequence,
}

impl OptimizeObjective {
    pub const ALL: [Self; 5] = [
        Self::MaxAr,
        Self::MaxPhysicalAr,
        Self::BleedThenAr,
        Self::AowFirstHit,
        Self::AowFullSequence,
    ];

    pub fn parse(raw: &str) -> Result<Self, String> {
        Self::ALL
            .into_iter()
            .find(|objective| objective.as_str() == raw)
            .ok_or_else(|| {
                "invalid objective, expected max_ar, max_physical_ar, max_ar_plus_bleed, aow_first_hit, or aow_full_sequence".to_string()
            })
    }

    /// Whether the score is a skill's damage (first hit or full sequence) rather than
    /// weapon AR or status buildup.
    pub(crate) fn scores_skill(self) -> bool {
        matches!(self, Self::AowFirstHit | Self::AowFullSequence)
    }

    pub(crate) fn scores_ar(self) -> bool {
        !self.scores_skill()
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::MaxAr => "max_ar",
            Self::MaxPhysicalAr => "max_physical_ar",
            Self::BleedThenAr => "max_ar_plus_bleed",
            Self::AowFirstHit => "aow_first_hit",
            Self::AowFullSequence => "aow_full_sequence",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SomberFilter {
    All,
    StandardOnly,
    SomberOnly,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ResultGrouping {
    #[default]
    Automatic,
    Weapon,
    Loadout,
}

impl ResultGrouping {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw {
            "automatic" => Ok(Self::Automatic),
            "weapon" => Ok(Self::Weapon),
            "loadout" => Ok(Self::Loadout),
            _ => Err("invalid result grouping, expected automatic, weapon, or loadout".to_string()),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilterDimension {
    WeaponFamily,
    WeaponType,
    Affinity,
    Aow,
    Reinforcement,
    Coverage,
}

impl FilterDimension {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "weapon_family" => Ok(Self::WeaponFamily),
            "weapon_type" => Ok(Self::WeaponType),
            "affinity" => Ok(Self::Affinity),
            "aow" => Ok(Self::Aow),
            "reinforcement" => Ok(Self::Reinforcement),
            "coverage" => Ok(Self::Coverage),
            _ => Err("invalid filter dimension".to_string()),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilterMode {
    Include,
    Exclude,
}

impl FilterMode {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "include" => Ok(Self::Include),
            "exclude" => Ok(Self::Exclude),
            _ => Err("invalid filter mode".to_string()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StableFilter {
    pub dimension: FilterDimension,
    pub id: String,
    pub mode: FilterMode,
}

impl SomberFilter {
    pub const ALL: [Self; 3] = [Self::All, Self::StandardOnly, Self::SomberOnly];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::StandardOnly => "standard_only",
            Self::SomberOnly => "somber_only",
        }
    }
}

/// Largest accepted minimum bleed buildup.
pub const MAX_MIN_BLEED_BUILDUP: u32 = 1_000;
/// Largest accepted minimum total AR.
pub const MAX_MIN_AR: u32 = 100_000;
/// Largest accepted minimum stance damage, in thousandths.
pub const MAX_MIN_STANCE_THOUSANDTHS: u32 = 1_000_000;

/// Floors a ranked search applies to every loadout (weapon, affinity, skill and upgrade)
/// before choosing its rows. The default applies none.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SearchRequirements {
    /// Exact bleed buildup at least this value.
    pub min_bleed_buildup: Option<u32>,
    /// Exact total AR at least this value; available with `MaxAr` only.
    pub min_ar: Option<u32>,
    pub stance: Option<StanceRequirement>,
}

impl SearchRequirements {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    pub fn validate(&self, objective: OptimizeObjective) -> Result<(), String> {
        if let Some(value) = self.min_bleed_buildup
            && !(1..=MAX_MIN_BLEED_BUILDUP).contains(&value)
        {
            return Err(format!(
                "Minimum bleed buildup must be between 1 and {MAX_MIN_BLEED_BUILDUP}"
            ));
        }
        if let Some(value) = self.min_ar {
            if !(1..=MAX_MIN_AR).contains(&value) {
                return Err(format!("Minimum AR must be between 1 and {MAX_MIN_AR}"));
            }
            if objective != OptimizeObjective::MaxAr {
                return Err("Minimum AR is available with Max AR".to_string());
            }
        }
        if let Some(stance) = self.stance
            && !(1..=MAX_MIN_STANCE_THOUSANDTHS).contains(&stance.min_thousandths)
        {
            return Err(format!(
                "Minimum stance damage must be above 0 and at most {}",
                MAX_MIN_STANCE_THOUSANDTHS / 1000
            ));
        }
        Ok(())
    }
}

/// The listed stance damage of one move, with every contact landing, at least
/// `min_thousandths / 1000`. A weapon that lists no value for the move fails it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StanceRequirement {
    pub stance_move: StanceMove,
    pub two_handed: bool,
    pub min_thousandths: u32,
}

impl StanceRequirement {
    pub fn is_met_by(&self, weapon: &Weapon) -> bool {
        weapon
            .stance_thousandths(self.stance_move, self.two_handed)
            .is_some_and(|value| value >= self.min_thousandths)
    }
}

#[derive(Clone, Debug)]
pub struct OptimizeRequest {
    pub class_name: String,
    pub character_level: u16,
    pub current_stats: Stats,
    pub min_combat_stats: [u8; COMBAT_STAT_COUNT],
    pub locked_combat_stats: [Option<u8>; COMBAT_STAT_COUNT],
    pub standard_max_upgrade: u8,
    pub somber_max_upgrade: u8,
    pub exact_upgrade: bool,
    pub two_handing: bool,
    pub dlc_scaling: bool,
    pub scadutree_level: u8,
    pub weapon_name: Option<String>,
    pub affinity: Option<String>,
    pub aow_name: Option<String>,
    pub weapon_type_key: Option<String>,
    pub somber_filter: SomberFilter,
    pub filters: Vec<StableFilter>,
    pub result_grouping: ResultGrouping,
    pub objective: OptimizeObjective,
    pub top_k: usize,
    pub requirements: SearchRequirements,
}

impl OptimizeRequest {
    pub fn damage_multiplier(&self) -> f32 {
        scadutree_attack_multiplier(self.dlc_scaling, self.scadutree_level)
    }

    /// The upgrade cap that applies to a weapon of one reinforcement group. A single-path
    /// profile (`separate_upgrade_caps` false) has one cap for every weapon: the standard
    /// cap, whatever `somber_max_upgrade` holds.
    pub fn upgrade_cap(&self, is_somber: bool, rules: &DataRules) -> u8 {
        if is_somber && rules.separate_upgrade_caps {
            self.somber_max_upgrade
        } else {
            self.standard_max_upgrade
        }
    }

    /// Sets the cap `upgrade_cap` reads for that group. A single-path profile writes both
    /// fields, so the request states the one cap the same way for every weapon.
    pub fn set_upgrade_cap(&mut self, is_somber: bool, cap: u8, rules: &DataRules) {
        if is_somber && rules.separate_upgrade_caps {
            self.somber_max_upgrade = cap;
        } else {
            self.standard_max_upgrade = cap;
            if !rules.separate_upgrade_caps {
                self.somber_max_upgrade = cap;
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct OptimizeResult {
    pub(super) exact_key: super::ObjectiveKey,
    pub weapon_id: u32,
    pub weapon_name: String,
    pub weapon_type_name: String,
    pub affinity: String,
    pub is_somber: bool,
    pub upgrade: u8,
    pub stats: Stats,
    pub requirements: [u8; COMBAT_STAT_COUNT],
    pub effective_scaling: [f32; COMBAT_STAT_COUNT],
    pub ar: DamageBreakdown,
    pub aow_id: Option<u16>,
    pub aow_name: Option<String>,
    pub bleed_buildup: f32,
    pub bleed_buildup_add: f32,
    pub frost_buildup: f32,
    pub poison_buildup: f32,
    pub scarlet_rot_buildup: f32,
    pub sleep_buildup: f32,
    pub madness_buildup: f32,
    pub death_buildup: f32,
    pub aow_first_hit_damage: f32,
    pub aow_full_sequence_damage: f32,
    pub aow_route: Option<AowRouteResult>,
    pub score: f32,
    pub one_handed_stance: StanceDamage,
    pub two_handed_stance: StanceDamage,
}

#[derive(Clone, Debug)]
pub struct ArBleedFrontierPoint {
    pub result: OptimizeResult,
    /// Exact AR loss from the highest-AR frontier endpoint, projected for display.
    pub ar_loss: f32,
    /// Exact AR loss as a percentage of the highest-AR endpoint, projected for display.
    pub ar_loss_percent: f32,
    /// Bleed gain over the highest-AR endpoint, projected for display.
    pub bleed_gain: f32,
    /// Minimum whole basis-point sacrifice required to reach this point.
    pub minimum_ar_loss_bps: u16,
}

impl OptimizeResult {
    pub fn compare_numeric(&self, other: &Self) -> std::cmp::Ordering {
        self.exact_key.cmp(&other.exact_key)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct SearchEstimate {
    pub weapon_candidates: usize,
    pub stat_candidates: u64,
    pub combinations: u64,
}

#[derive(Clone, Debug)]
pub struct LevelOptimizeResult {
    pub level: u16,
    pub rows: Vec<OptimizeResult>,
}

#[derive(Clone, Copy, Debug)]
pub struct ProgressSnapshot {
    pub checked: u64,
    pub total: u64,
    pub eligible: u64,
    pub best_score: f32,
    pub elapsed_ms: u64,
}

#[derive(Clone, Copy, Debug)]
pub struct OptimizePhaseTimings {
    pub preparation: Duration,
    pub scoring: Duration,
    pub materialization: Duration,
}

#[derive(Clone, Debug)]
pub struct ProfiledOptimizeResult {
    pub rows: Vec<OptimizeResult>,
    pub timings: OptimizePhaseTimings,
    pub estimate: SearchEstimate,
}
