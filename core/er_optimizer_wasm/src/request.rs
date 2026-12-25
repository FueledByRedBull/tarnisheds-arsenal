use er_optimizer_core::model::COMBAT_STAT_COUNT;
use er_optimizer_core::{
    FilterDimension, OptimizeRequest, SearchRequirements, SomberFilter, StableFilter,
};

use crate::catalog::{is_class_available, uses_class_budget, weapon_upgrade_cap};
use crate::dto::{CombatStateDto, OptimizeRequestDto};
use crate::engine::ProfileData;
use crate::errors::AppError;

pub const STAT_LABELS: [&str; COMBAT_STAT_COUNT] = ["str", "dex", "int", "fai", "arc"];

pub fn validate(
    dto: &OptimizeRequestDto,
    profile: &ProfileData,
) -> Result<OptimizeRequest, AppError> {
    let rules = &profile.data.rules;
    let request = dto.to_core(rules.standard_max_upgrade, rules.somber_max_upgrade)?;
    let profile_id = &profile.data_manifest.profile.id;
    if *profile_id != dto.profile_id {
        return Err(AppError::new(
            "profileId is not an available game profile. Reload the catalog and choose an available profile.",
        ));
    }
    if !is_class_available(profile, &request.class_name)? {
        return Err(AppError::new(format!(
            "the starting class is not available for profile '{profile_id}'"
        )));
    }
    if !uses_class_budget(profile, &request.class_name) {
        check_custom_stats(profile_id, &request)?;
    }
    if request.exact_upgrade {
        for (kind, requested, supported) in [
            (
                "standard",
                request.standard_max_upgrade,
                rules.standard_max_upgrade,
            ),
            (
                "somber",
                request.somber_max_upgrade,
                rules.somber_max_upgrade,
            ),
        ] {
            if requested > supported {
                return Err(AppError::new(format!(
                    "profile '{profile_id}' does not support exact {kind} +{requested}; its maximum is +{supported}"
                )));
            }
        }
    }
    if let Some(aow_name) = &request.aow_name {
        check_aow_known(profile, aow_name)?;
    }
    check_weapon_families(profile, &request.filters)?;
    Ok(request)
}

fn check_custom_stats(profile_id: &str, request: &OptimizeRequest) -> Result<(), AppError> {
    let stats = request.current_stats;
    let level_from_stats = [
        stats.vig, stats.mnd, stats.end, stats.str, stats.dex, stats.int, stats.fai, stats.arc,
    ]
    .into_iter()
    .map(u16::from)
    .sum::<u16>();
    if request.character_level != level_from_stats {
        return Err(AppError::new(format!(
            "custom stat profile '{profile_id}' requires character level {level_from_stats} for the selected stats; got {}",
            request.character_level
        )));
    }
    for (label, lock, current) in STAT_LABELS
        .into_iter()
        .zip(request.locked_combat_stats)
        .zip(stats.combat_array())
        .map(|((label, lock), current)| (label, lock, current))
    {
        if lock != Some(current) {
            return Err(AppError::new(format!(
                "custom stat profile '{profile_id}' requires {label} to be locked to its current value"
            )));
        }
    }
    Ok(())
}

pub fn check_aow_known(profile: &ProfileData, name: &str) -> Result<(), AppError> {
    if profile.catalog_index.is_known_aow(name) {
        Ok(())
    } else {
        Err(AppError::new(
            "aowName is not an Ash of War of this profile",
        ))
    }
}

fn check_weapon_families(profile: &ProfileData, filters: &[StableFilter]) -> Result<(), AppError> {
    for filter in filters
        .iter()
        .filter(|filter| filter.dimension == FilterDimension::WeaponFamily)
    {
        if !profile.catalog_index.is_known_weapon_family(&filter.id) {
            return Err(AppError::new(
                "A weapon family filter is no longer valid for this profile; remove it and reselect the weapon family",
            ));
        }
    }
    Ok(())
}

pub fn pin_loadout(
    request: &mut OptimizeRequest,
    weapon_name: &str,
    affinity: Option<&str>,
    aow_name: Option<&str>,
) {
    request.weapon_name = Some(weapon_name.to_owned());
    request.affinity = affinity.map(str::to_owned);
    request.aow_name = aow_name.map(str::to_owned);
    request.weapon_type_key = None;
    request.somber_filter = SomberFilter::All;
    request.filters.clear();
    request.requirements = SearchRequirements::default();
    request.top_k = 1;
}

pub fn lock_to_stats(request: &mut OptimizeRequest, stats: CombatStateDto) {
    request.locked_combat_stats = stats.to_array().map(Some);
}

pub fn unlock_stats(request: &mut OptimizeRequest) {
    request.locked_combat_stats = [None; COMBAT_STAT_COUNT];
}

pub fn set_min_stats(request: &mut OptimizeRequest, mins: [u8; COMBAT_STAT_COUNT]) {
    request.min_combat_stats = mins;
}

pub fn set_exact_upgrade(
    request: &mut OptimizeRequest,
    profile: &ProfileData,
    upgrade: u8,
    is_somber: bool,
) {
    request.set_upgrade_cap(is_somber, upgrade, &profile.data.rules);
    request.exact_upgrade = true;
}

pub fn set_upgrade_range(
    request: &mut OptimizeRequest,
    profile: &ProfileData,
    is_somber: bool,
    max_upgrade: u8,
) {
    let rules = &profile.data.rules;
    request.exact_upgrade = false;
    request.standard_max_upgrade = rules.standard_max_upgrade;
    request.somber_max_upgrade = rules.somber_max_upgrade;
    request.set_upgrade_cap(is_somber, max_upgrade, rules);
}

pub fn settle_upgrade_caps(
    request: &mut OptimizeRequest,
    profile: &ProfileData,
) -> Result<(), AppError> {
    let weapon = match request.weapon_name.as_deref() {
        Some(weapon_name) => Some(weapon_reinforcement_info(
            profile,
            weapon_name,
            request.affinity.as_deref(),
        )?),
        None => None,
    };
    if request.exact_upgrade {
        let Some((is_somber, _)) = weapon else {
            return Ok(());
        };
        let requested = request.upgrade_cap(is_somber, &profile.data.rules);
        let available = request.weapon_name.as_deref().is_some_and(|name| {
            profile
                .catalog_index
                .weapon_indices_by_name(name)
                .iter()
                .map(|&index| &profile.data.weapons[index])
                .any(|weapon| {
                    request
                        .affinity
                        .as_deref()
                        .is_none_or(|affinity| weapon.affinity.eq_ignore_ascii_case(affinity))
                        && profile
                            .data
                            .reinforce_level(weapon.reinforce_type, requested)
                            .is_some()
                })
        });
        if !available {
            return Err(AppError::new(format!(
                "the selected weapon does not support exact +{requested}; choose an available reinforcement level or use range mode"
            )));
        }
        return Ok(());
    }
    request.standard_max_upgrade = request
        .standard_max_upgrade
        .min(profile.data.rules.standard_max_upgrade);
    request.somber_max_upgrade = request
        .somber_max_upgrade
        .min(profile.data.rules.somber_max_upgrade);
    if let Some((is_somber, weapon_cap)) = weapon {
        let rules = &profile.data.rules;
        let cap = request.upgrade_cap(is_somber, rules).min(weapon_cap);
        request.set_upgrade_cap(is_somber, cap, rules);
    }
    Ok(())
}

fn weapon_reinforcement_info(
    profile: &ProfileData,
    weapon_name: &str,
    affinity: Option<&str>,
) -> Result<(bool, u8), AppError> {
    let mut matches = profile
        .catalog_index
        .weapon_indices_by_name(weapon_name)
        .iter()
        .map(|&index| &profile.data.weapons[index])
        .filter(|weapon| affinity.is_none_or(|value| weapon.affinity.eq_ignore_ascii_case(value)));
    let Some(first) = matches.next() else {
        return Err(AppError::new("weapon not found in profile data"));
    };
    let is_somber = first.is_somber;
    if matches.any(|weapon| weapon.is_somber != is_somber) {
        return Err(AppError::new(
            "the weapon has mixed reinforcement types; specify an affinity",
        ));
    }
    let profile_upgrade_cap = weapon_upgrade_cap(&profile.catalog_index, weapon_name, affinity)?;
    Ok((is_somber, profile_upgrade_cap))
}
