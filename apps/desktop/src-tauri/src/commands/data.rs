use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::hash::Hash;

use er_optimizer_core::{
    GameData, OptimizeObjective, SomberFilter, Weapon, normalize_weapon_type_display,
};
use tauri::State;

use crate::dto::{
    CatalogDto, ClassMetadataDto, CombatStateDto, CompatibleAowsForAffinityRequestDto,
    DisplayPoiseDamageDto, EightStatsDto, FilterDimensionDto, FilterOptionDto, WeaponProfileDto,
    WeaponProfileRequestDto, WeaponTypeOptionDto, check_len,
};
use crate::errors::AppError;
use crate::{AppState, ProfileData};

#[derive(Clone, Debug)]
pub struct CatalogIndex {
    weapon_names: Vec<String>,
    aow_names: Vec<String>,
    affinity_names: Vec<String>,
    weapon_type_options: Vec<WeaponTypeOptionDto>,
    affinities_by_weapon: HashMap<String, Vec<String>>,
    compatible_aows_by_weapon: HashMap<String, Vec<String>>,
    compatible_aows_by_affinity: HashMap<String, Vec<String>>,
    compatible_aows_by_weapon_affinity: HashMap<(String, String), Vec<String>>,
    upgrade_cap_by_weapon: HashMap<String, u8>,
    upgrade_cap_by_weapon_affinity: HashMap<(String, String), u8>,
    requirements_by_weapon: HashMap<String, [u8; 5]>,
    requirements_by_weapon_affinity: HashMap<(String, String), [u8; 5]>,
    disables_two_hand_bonus_by_weapon: HashMap<String, bool>,
    disables_two_hand_bonus_by_weapon_affinity: HashMap<(String, String), bool>,
    forces_two_handing_by_weapon: HashMap<String, bool>,
    filter_dimensions: Vec<FilterDimensionDto>,
    known_aow_names_lower: HashSet<String>,
    known_weapon_families_lower: HashSet<String>,
    weapon_index_by_id: HashMap<u32, usize>,
    weapons_by_name_lower: HashMap<String, Vec<usize>>,
}

impl CatalogIndex {
    pub fn build(data: &GameData) -> Self {
        #[cfg(test)]
        {
            Self::build_with_predicate_count(data).0
        }
        #[cfg(not(test))]
        {
            Self::build_inner(data).0
        }
    }

    #[cfg(test)]
    fn build_with_predicate_count(data: &GameData) -> (Self, usize) {
        Self::build_inner(data)
    }

    fn build_inner(data: &GameData) -> (Self, usize) {
        struct CompatCacheEntry {
            indices: Vec<usize>,
            mask: Vec<u64>,
        }
        #[cfg(test)]
        let mut predicate_calls = 0_usize;

        let mut weapon_names = BTreeSet::<&str>::new();
        let mut aow_names = BTreeSet::<&str>::new();
        let mut affinity_names = BTreeSet::<&str>::new();
        let mut weapon_type_options = BTreeSet::<(String, String)>::new();
        let mut affinities_by_weapon = HashMap::<String, BTreeSet<&str>>::new();
        let mut compat_masks_by_weapon = HashMap::<String, Vec<u64>>::new();
        let mut compat_masks_by_affinity = HashMap::<String, Vec<u64>>::new();
        let mut compat_masks_by_weapon_affinity = HashMap::<(String, String), Vec<u64>>::new();
        let mut native_aows_by_weapon = HashMap::<String, BTreeSet<&str>>::new();
        let mut native_aows_by_affinity = HashMap::<String, BTreeSet<&str>>::new();
        let mut native_aows_by_weapon_affinity = HashMap::<(String, String), BTreeSet<&str>>::new();
        let mut upgrade_cap_by_weapon = HashMap::<String, u8>::new();
        let mut upgrade_cap_by_weapon_affinity = HashMap::<(String, String), u8>::new();
        let mut requirements_by_weapon = HashMap::<String, [u8; 5]>::new();
        let mut requirements_by_weapon_affinity = HashMap::<(String, String), [u8; 5]>::new();
        let mut disables_two_hand_bonus_by_weapon = HashMap::<String, bool>::new();
        let mut disables_two_hand_bonus_by_weapon_affinity =
            HashMap::<(String, String), bool>::new();
        let mut forces_two_handing_by_weapon = HashMap::<String, bool>::new();
        let mut weapon_family_facets = BTreeMap::<String, (String, usize)>::new();
        let mut weapon_type_facets = BTreeMap::<String, (String, usize)>::new();
        let mut typed_weapons = BTreeSet::<(String, String)>::new();
        let mut affinity_facets = BTreeMap::<String, (String, usize)>::new();
        let mut reinforcement_facets = BTreeMap::<String, (String, usize)>::new();
        let mut aow_facets = BTreeMap::<String, (String, usize)>::new();
        let mut aow_counts = vec![0; data.aows.len()];
        let mut aow_index_by_id = HashMap::<u16, usize>::with_capacity(data.aows.len());
        let mut known_aow_names_lower = HashSet::<String>::with_capacity(data.aows.len());
        let mut known_weapon_families_lower = HashSet::<String>::new();
        let mut weapon_index_by_id = HashMap::<u32, usize>::with_capacity(data.weapons.len());
        let mut weapons_by_name_lower = HashMap::<String, Vec<usize>>::new();
        let compat_words = data.aows.len().div_ceil(64);
        let mut aow_compat_cache = HashMap::<(bool, &str, &str), CompatCacheEntry>::new();

        for (aow_index, aow) in data.aows.iter().enumerate() {
            aow_names.insert(aow.name.as_str());
            aow_index_by_id.entry(aow.aow_id).or_insert(aow_index);
            known_aow_names_lower.insert(aow.name.to_ascii_lowercase());
        }

        for (weapon_index, weapon) in data.weapons.iter().enumerate() {
            weapon_index_by_id
                .entry(weapon.weapon_id)
                .or_insert(weapon_index);
            let name_lower = weapon.name.to_ascii_lowercase();
            if let Some(indices) = weapons_by_name_lower.get_mut(&name_lower) {
                indices.push(weapon_index);
            } else {
                weapons_by_name_lower.insert(name_lower, vec![weapon_index]);
            }
            let family_id = weapon.family_filter_id();
            let family_lower = family_id.to_ascii_lowercase();
            known_weapon_families_lower.insert(family_lower);
            let native_compatible = data.native_skill_compatible_with_weapon(weapon);
            if native_compatible
                && let Some(skill) = weapon.native_skill_name.as_deref().or_else(|| {
                    data.native_skill_attack_rows(weapon.weapon_id)
                        .first()
                        .or_else(|| {
                            weapon
                                .native_skill_id
                                .and_then(|id| data.aow_attack_rows(id).first())
                        })
                        .map(|row| row.aow_name.as_str())
                })
            {
                known_aow_names_lower.insert(skill.to_ascii_lowercase());
            }

            if !data.weapon_ar_supported(weapon) {
                continue;
            }
            let weapon_key = index_key(&weapon.name);
            let affinity_key = index_key(&weapon.affinity);
            let weapon_affinity_key = (weapon_key.clone(), affinity_key.clone());
            weapon_names.insert(weapon.name.as_str());
            affinity_names.insert(weapon.affinity.as_str());
            increment_facet(&mut weapon_family_facets, family_id, weapon.name.as_str());
            // A type counts each weapon once, not once per affinity variant.
            let type_id = weapon.type_filter_id();
            if typed_weapons.insert((type_id.clone(), weapon_key.clone())) {
                let type_label = normalize_weapon_type_display(&weapon.weapon_type_name);
                increment_facet(&mut weapon_type_facets, type_id, type_label);
            }
            increment_facet(
                &mut affinity_facets,
                weapon.affinity_filter_id(),
                weapon.affinity.as_str(),
            );
            let (reinf_id, reinf_label) = if weapon.is_somber {
                ("reinforcement:somber", "Somber")
            } else {
                ("reinforcement:standard", "Standard")
            };
            increment_facet_ref(&mut reinforcement_facets, reinf_id, reinf_label);
            insert_ref_into_map(
                &mut affinities_by_weapon,
                &weapon_key,
                weapon.affinity.as_str(),
            );

            let label = normalize_weapon_type_display(&weapon.weapon_type_name).trim();
            if !label.is_empty() {
                let key = weapon
                    .weapon_type_keys
                    .split('|')
                    .find(|raw| !raw.trim().is_empty() && raw.trim().eq_ignore_ascii_case(label))
                    .or_else(|| {
                        weapon
                            .weapon_type_keys
                            .split('|')
                            .find(|raw| !raw.trim().is_empty())
                    })
                    .map(str::trim)
                    .unwrap_or(label);
                let exists = weapon_type_options
                    .iter()
                    .any(|(existing_label, existing_key)| {
                        existing_label == label && existing_key == key
                    });
                if !exists {
                    weapon_type_options.insert((label.to_string(), key.to_string()));
                }
            }

            if let Some(cap) = weapon_row_upgrade_cap(data, weapon) {
                if let Some(current) = upgrade_cap_by_weapon.get_mut(&weapon_key) {
                    *current = (*current).max(cap);
                } else {
                    upgrade_cap_by_weapon.insert(weapon_key.clone(), cap);
                }
                if let Some(current) = upgrade_cap_by_weapon_affinity.get_mut(&weapon_affinity_key)
                {
                    *current = (*current).max(cap);
                } else {
                    upgrade_cap_by_weapon_affinity.insert(weapon_affinity_key.clone(), cap);
                }
            }

            if let Some(current) = requirements_by_weapon.get_mut(&weapon_key) {
                merge_requirements(current, weapon.requirements);
            } else {
                requirements_by_weapon.insert(weapon_key.clone(), weapon.requirements);
            }
            if let Some(current) = requirements_by_weapon_affinity.get_mut(&weapon_affinity_key) {
                merge_requirements(current, weapon.requirements);
            } else {
                requirements_by_weapon_affinity
                    .insert(weapon_affinity_key.clone(), weapon.requirements);
            }

            if let Some(current) = disables_two_hand_bonus_by_weapon.get_mut(&weapon_key) {
                *current |= weapon.disable_two_hand_bonus;
            } else {
                disables_two_hand_bonus_by_weapon
                    .insert(weapon_key.clone(), weapon.disable_two_hand_bonus);
            }
            if let Some(current) =
                disables_two_hand_bonus_by_weapon_affinity.get_mut(&weapon_affinity_key)
            {
                *current |= weapon.disable_two_hand_bonus;
            } else {
                disables_two_hand_bonus_by_weapon_affinity
                    .insert(weapon_affinity_key.clone(), weapon.disable_two_hand_bonus);
            }
            if let Some(current) = forces_two_handing_by_weapon.get_mut(&weapon_key) {
                *current |= weapon.forces_two_handing();
            } else {
                forces_two_handing_by_weapon
                    .insert(weapon_key.clone(), weapon.forces_two_handing());
            }

            if let Some(skill_name) =
                native_skill_name_for_weapon_checked(data, weapon, native_compatible)
            {
                aow_names.insert(skill_name);
                insert_ref_into_map(&mut native_aows_by_weapon, &weapon_key, skill_name);
                insert_ref_into_map(&mut native_aows_by_affinity, &affinity_key, skill_name);
                insert_ref_into_pair_map(
                    &mut native_aows_by_weapon_affinity,
                    &weapon_affinity_key,
                    skill_name,
                );
                if let Some(skill_id) = weapon.native_skill_id
                    && !aow_index_by_id.contains_key(&skill_id)
                {
                    increment_facet(&mut aow_facets, format!("aow:{skill_id}"), skill_name);
                }
            }
            let entry = aow_compat_cache
                .entry((
                    weapon.can_change_aow,
                    weapon.affinity.as_str(),
                    weapon.weapon_type_keys.as_str(),
                ))
                .or_insert_with(|| {
                    let mut indices = Vec::new();
                    let mut mask = vec![0_u64; compat_words];
                    for (aow_index, aow) in data.aows.iter().enumerate() {
                        #[cfg(test)]
                        {
                            predicate_calls += 1;
                            compatibility_tests::COMPATIBILITY_CALLS
                                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        }
                        if data.aow_compatible_with_weapon(aow, weapon) {
                            indices.push(aow_index);
                            mask[aow_index / 64] |= 1_u64 << (aow_index % 64);
                        }
                    }
                    CompatCacheEntry { indices, mask }
                });
            for &aow_index in &entry.indices {
                aow_counts[aow_index] += 1;
            }
            if native_compatible
                && let Some(skill_id) = weapon.native_skill_id
                && let Some(&native_idx) = aow_index_by_id.get(&skill_id)
                && entry.indices.binary_search(&native_idx).is_err()
            {
                aow_counts[native_idx] += 1;
            }
            if !entry.indices.is_empty() {
                or_mask(&mut compat_masks_by_weapon, &weapon_key, &entry.mask);
                or_mask(&mut compat_masks_by_affinity, &affinity_key, &entry.mask);
                or_pair_mask(
                    &mut compat_masks_by_weapon_affinity,
                    &weapon_affinity_key,
                    &entry.mask,
                );
            }
        }

        for (aow, count) in data.aows.iter().zip(aow_counts) {
            if count > 0 {
                aow_facets.insert(format!("aow:{}", aow.aow_id), (aow.name.clone(), count));
            }
        }
        aow_facets.insert(
            "aow:none".to_string(),
            ("No applied Ash".to_string(), weapon_names.len()),
        );
        let filter_dimensions = vec![
            facet_dimension("weapon_family", "Weapon family", weapon_family_facets),
            facet_dimension("weapon_type", "Weapon type", weapon_type_facets),
            facet_dimension("affinity", "Affinity", affinity_facets),
            facet_dimension("aow", "Ash of War", aow_facets),
            facet_dimension("reinforcement", "Reinforcement", reinforcement_facets),
        ];

        #[cfg(not(test))]
        let predicate_calls = 0_usize;
        (
            Self {
                weapon_names: weapon_names.into_iter().map(str::to_string).collect(),
                aow_names: aow_names.into_iter().map(str::to_string).collect(),
                affinity_names: affinity_names.into_iter().map(str::to_string).collect(),
                weapon_type_options: weapon_type_options
                    .into_iter()
                    .map(|(label, key)| WeaponTypeOptionDto { key, label })
                    .collect(),
                affinities_by_weapon: finalize_ref_set_map(affinities_by_weapon),
                compatible_aows_by_weapon: finalize_compat_map(
                    compat_masks_by_weapon,
                    native_aows_by_weapon,
                    &data.aows,
                ),
                compatible_aows_by_affinity: finalize_compat_map(
                    compat_masks_by_affinity,
                    native_aows_by_affinity,
                    &data.aows,
                ),
                compatible_aows_by_weapon_affinity: finalize_compat_map(
                    compat_masks_by_weapon_affinity,
                    native_aows_by_weapon_affinity,
                    &data.aows,
                ),
                upgrade_cap_by_weapon,
                upgrade_cap_by_weapon_affinity,
                requirements_by_weapon,
                requirements_by_weapon_affinity,
                disables_two_hand_bonus_by_weapon,
                disables_two_hand_bonus_by_weapon_affinity,
                forces_two_handing_by_weapon,
                filter_dimensions,
                known_aow_names_lower,
                known_weapon_families_lower,
                weapon_index_by_id,
                weapons_by_name_lower,
            },
            predicate_calls,
        )
    }

    pub fn is_known_aow(&self, name: &str) -> bool {
        self.known_aow_names_lower
            .contains(&name.to_ascii_lowercase())
    }

    pub fn is_known_weapon_family(&self, id: &str) -> bool {
        self.known_weapon_families_lower
            .contains(&id.to_ascii_lowercase())
    }

    pub fn weapon_by_id<'a>(&self, data: &'a GameData, weapon_id: u32) -> Option<&'a Weapon> {
        self.weapon_index_by_id
            .get(&weapon_id)
            .and_then(|&index| data.weapons.get(index))
    }

    pub fn weapon_indices_by_name(&self, weapon_name: &str) -> &[usize] {
        self.weapons_by_name_lower
            .get(&weapon_name.to_ascii_lowercase())
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }
}

#[tauri::command(async)]
pub fn get_profiles(
    state: State<'_, AppState>,
) -> Result<Vec<crate::dto::DataManifestDto>, AppError> {
    let mut profiles = state
        .profiles
        .values()
        .map(|profile| profile.data_manifest.clone())
        .collect::<Vec<_>>();
    profiles.sort_by(|left, right| {
        (
            left.profile.id != er_optimizer_core::VANILLA_PROFILE_ID,
            &left.profile.id,
        )
            .cmp(&(
                right.profile.id != er_optimizer_core::VANILLA_PROFILE_ID,
                &right.profile.id,
            ))
    });
    Ok(profiles)
}

#[tauri::command(async)]
pub fn get_catalog(profile_id: String, state: State<'_, AppState>) -> Result<CatalogDto, AppError> {
    let profile = state.profile(&profile_id)?;
    let data = &profile.data;
    let index = &profile.catalog_index;
    Ok(CatalogDto {
        weapon_names: index.weapon_names.clone(),
        classes: try_class_metadata(profile)?,
        weapon_type_options: index.weapon_type_options.clone(),
        aow_names: index.aow_names.clone(),
        affinity_names: index.affinity_names.clone(),
        objective_ids: get_catalog_objectives(data),
        somber_filters: SomberFilter::ALL
            .into_iter()
            .map(|filter| filter.as_str().to_string())
            .collect(),
        filter_dimensions: index.filter_dimensions.clone(),
        data_manifest: profile.data_manifest.clone(),
    })
}

fn get_catalog_objectives(data: &GameData) -> Vec<String> {
    OptimizeObjective::ALL
        .into_iter()
        .filter(|objective| match objective {
            OptimizeObjective::MaxAr | OptimizeObjective::MaxPhysicalAr => {
                data.capabilities.weapon_ar
            }
            OptimizeObjective::BleedThenAr => data.capabilities.status_buildup,
            OptimizeObjective::AowFirstHit => data.capabilities.aow_damage,
            OptimizeObjective::AowFullSequence => {
                data.capabilities.aow_damage && data.capabilities.aow_routes
            }
        })
        .map(|objective| objective.as_str().to_string())
        .collect()
}

fn increment_facet(facets: &mut BTreeMap<String, (String, usize)>, id: String, label: &str) {
    if let Some(entry) = facets.get_mut(&id) {
        entry.1 += 1;
    } else {
        facets.insert(id, (label.to_string(), 1));
    }
}

fn increment_facet_ref(facets: &mut BTreeMap<String, (String, usize)>, id: &str, label: &str) {
    if let Some(entry) = facets.get_mut(id) {
        entry.1 += 1;
    } else {
        facets.insert(id.to_string(), (label.to_string(), 1));
    }
}

fn facet_dimension(
    id: &str,
    label: &str,
    facets: BTreeMap<String, (String, usize)>,
) -> FilterDimensionDto {
    let mut options = facets
        .into_iter()
        .map(|(id, (label, count))| FilterOptionDto { id, label, count })
        .collect::<Vec<_>>();
    options.sort_by(|left, right| left.label.cmp(&right.label).then(left.id.cmp(&right.id)));
    FilterDimensionDto {
        id: id.to_string(),
        label: label.to_string(),
        options,
    }
}

#[tauri::command]
pub fn get_data_manifest(
    profile_id: String,
    state: State<'_, AppState>,
) -> Result<crate::dto::DataManifestDto, AppError> {
    Ok(state.profile(&profile_id)?.data_manifest.clone())
}

#[tauri::command(async)]
pub fn compatible_aow_names_for_affinity(
    request: CompatibleAowsForAffinityRequestDto,
    state: State<'_, AppState>,
) -> Result<Vec<String>, AppError> {
    compatible_aows_inner(request, &state)
}

fn compatible_aows_inner(
    request: CompatibleAowsForAffinityRequestDto,
    state: &AppState,
) -> Result<Vec<String>, AppError> {
    let profile = state.profile(&request.profile_id)?;
    let affinity = request
        .affinity
        .ok_or_else(|| AppError::new("Choose an affinity to list its Ashes of War."))?;
    check_len("affinity", &affinity)?;
    let index = &profile.catalog_index;
    if !index
        .affinity_names
        .iter()
        .any(|name| same_key(name, &affinity))
    {
        return Err(AppError::new("affinity is not offered by this profile"));
    }
    // A listed affinity with no compatible Ashes is a valid empty answer.
    Ok(index
        .compatible_aows_by_affinity
        .get(&index_key(&affinity))
        .cloned()
        .unwrap_or_default())
}

#[tauri::command(async)]
pub fn get_weapon_profile(
    request: WeaponProfileRequestDto,
    state: State<'_, AppState>,
) -> Result<WeaponProfileDto, AppError> {
    weapon_profile_checked(&request, &state)
}

fn weapon_profile_checked(
    request: &WeaponProfileRequestDto,
    state: &AppState,
) -> Result<WeaponProfileDto, AppError> {
    let profile = state.profile(&request.profile_id)?;
    check_len("weaponName", &request.weapon_name)?;
    if let Some(affinity) = &request.affinity {
        check_len("affinity", affinity)?;
    }
    weapon_profile_inner(&profile.data, &profile.catalog_index, request)
}

fn weapon_profile_inner(
    data: &GameData,
    index: &CatalogIndex,
    request: &WeaponProfileRequestDto,
) -> Result<WeaponProfileDto, AppError> {
    let requirements =
        weapon_requirements(index, &request.weapon_name, request.affinity.as_deref())?;
    let max_upgrade = weapon_upgrade_cap(index, &request.weapon_name, request.affinity.as_deref())?;
    let weapon = data
        .weapons
        .iter()
        .find(|weapon| {
            same_key(&weapon.name, &request.weapon_name)
                && request
                    .affinity
                    .as_deref()
                    .is_none_or(|affinity| same_key(&weapon.affinity, affinity))
        })
        .ok_or_else(|| AppError::new("weapon not found"))?;
    let poise = |values: &er_optimizer_core::DisplayPoiseDamage| DisplayPoiseDamageDto {
        light: values.light.clone(),
        heavy: values.heavy.clone(),
        charged_heavy: values.charged_heavy.clone(),
        jumping_light: values.jumping_light.clone(),
        jumping_heavy: values.jumping_heavy.clone(),
    };
    Ok(WeaponProfileDto {
        can_change_aow: weapon.can_change_aow,
        native_skill_name: native_skill_name_for_weapon(data, weapon).map(str::to_owned),
        requirements: CombatStateDto {
            str_stat: requirements[0],
            dex: requirements[1],
            int_stat: requirements[2],
            fai: requirements[3],
            arc: requirements[4],
        },
        max_upgrade,
        is_somber: weapon.is_somber,
        disables_two_hand_bonus: weapon_disables_two_hand_bonus(
            index,
            &request.weapon_name,
            request.affinity.as_deref(),
        ),
        forces_two_handing: weapon_forces_two_handing(index, &request.weapon_name),
        weight: weapon.weight,
        move_count: weapon.move_count,
        one_handed_poise: poise(&weapon.one_handed_poise),
        two_handed_poise: poise(&weapon.two_handed_poise),
        affinities: affinities_for_weapon_inner(index, &request.weapon_name),
        compatible_aows: compatible_aow_names_inner(
            index,
            &request.weapon_name,
            request.affinity.as_deref(),
        ),
    })
}

/// Whether a request is budgeted by a class. Custom stats, where the profile offers it,
/// evaluates the entered stats exactly instead.
pub fn uses_class_budget(profile: &ProfileData, class_name: &str) -> bool {
    profile.data.capabilities.class_budget
        && !(profile.data.offers_custom_stats()
            && class_name.eq_ignore_ascii_case(er_optimizer_core::CUSTOM_STATS_CLASS_NAME))
}

fn custom_stats_class() -> ClassMetadataDto {
    ClassMetadataDto {
        name: er_optimizer_core::CUSTOM_STATS_CLASS_NAME.to_string(),
        base_level: 0,
        base_total: 0,
        base_stats: EightStatsDto {
            vig: 0,
            mnd: 0,
            end: 0,
            str_stat: 0,
            dex: 0,
            int_stat: 0,
            fai: 0,
            arc: 0,
        },
    }
}

/// Idus Knight and Heavy Knight exist from this game version. The manifest carries no
/// per-class availability and its schema cannot change here, so the gate stays in code.
const TARNISHED_PACK_MIN_GAME_VERSION: (u16, u16) = (1, 17);

fn is_tarnished_pack_class(name: &str) -> bool {
    matches!(name, "Idus Knight" | "Heavy Knight")
}

/// Whether the profile's game version predates the Tarnished pack classes. Only Vanilla is
/// gated, and a version that is not `major.minor` is an error rather than a reason to
/// hide classes.
fn tarnished_pack_hidden(profile: &ProfileData) -> Result<bool, AppError> {
    if profile.data.profile_id != er_optimizer_core::VANILLA_PROFILE_ID {
        return Ok(false);
    }
    let game_version = &profile.data_manifest.profile.game_version;
    let mut parts = game_version.split('.').map(str::parse::<u16>);
    match (parts.next(), parts.next()) {
        (Some(Ok(major)), Some(Ok(minor))) => Ok((major, minor) < TARNISHED_PACK_MIN_GAME_VERSION),
        _ => Err(AppError::new(format!(
            "profile manifest game version {game_version:?} is not major.minor"
        ))),
    }
}

/// `try_class_metadata` for the shipped profiles, whose game versions
/// `shipped_profiles_expose_their_classes` checks.
#[cfg(test)]
pub fn class_metadata(profile: &ProfileData) -> Vec<ClassMetadataDto> {
    try_class_metadata(profile).expect("profile manifest game version must be major.minor")
}

/// The profile's starting classes that its game version offers.
fn offered_starting_classes(
    profile: &ProfileData,
) -> Result<impl Iterator<Item = &er_optimizer_core::math::StartingClass>, AppError> {
    let hide_tarnished_pack = tarnished_pack_hidden(profile)?;
    Ok(profile
        .data
        .starting_classes
        .iter()
        .filter(move |class_info| {
            !(hide_tarnished_pack && is_tarnished_pack_class(class_info.name.as_ref()))
        }))
}

/// Whether `class_name` is one of the profile's classes (case-insensitive), without
/// building the class list.
pub fn is_class_available(profile: &ProfileData, class_name: &str) -> Result<bool, AppError> {
    let is_custom_stats =
        class_name.eq_ignore_ascii_case(er_optimizer_core::CUSTOM_STATS_CLASS_NAME);
    if !profile.data.capabilities.class_budget {
        return Ok(is_custom_stats);
    }
    Ok(offered_starting_classes(profile)?
        .any(|class_info| class_info.name.eq_ignore_ascii_case(class_name))
        || (is_custom_stats && profile.data.offers_custom_stats()))
}

/// The profile's classes, or an error when its manifest game version cannot be read.
pub fn try_class_metadata(profile: &ProfileData) -> Result<Vec<ClassMetadataDto>, AppError> {
    if !profile.data.capabilities.class_budget {
        return Ok(vec![custom_stats_class()]);
    }
    let mut classes = offered_starting_classes(profile)?
        .map(|class_info| ClassMetadataDto {
            name: class_info.name.to_string(),
            base_level: class_info.base_level,
            base_total: class_info.base_total,
            base_stats: EightStatsDto {
                vig: class_info.base_stats.vig,
                mnd: class_info.base_stats.mnd,
                end: class_info.base_stats.end,
                str_stat: class_info.base_stats.str,
                dex: class_info.base_stats.dex,
                int_stat: class_info.base_stats.int,
                fai: class_info.base_stats.fai,
                arc: class_info.base_stats.arc,
            },
        })
        .collect::<Vec<_>>();
    // Saved builds and exact-stat entry keep working next to a mod's own classes.
    if profile.data.offers_custom_stats() {
        classes.push(custom_stats_class());
    }
    Ok(classes)
}

pub fn affinities_for_weapon_inner(index: &CatalogIndex, weapon_name: &str) -> Vec<String> {
    index
        .affinities_by_weapon
        .get(&index_key(weapon_name))
        .cloned()
        .unwrap_or_default()
}

pub fn compatible_aow_names_inner(
    index: &CatalogIndex,
    weapon_name: &str,
    affinity: Option<&str>,
) -> Vec<String> {
    lookup(
        &index.compatible_aows_by_weapon,
        &index.compatible_aows_by_weapon_affinity,
        weapon_name,
        affinity,
    )
    .cloned()
    .unwrap_or_default()
}

/// Highest level within the profile's cap that this row's reinforcement table defines.
pub fn weapon_row_upgrade_cap(data: &GameData, weapon: &Weapon) -> Option<u8> {
    let cap = data.rules.max_upgrade(weapon.is_somber);
    (0..=cap)
        .rev()
        .find(|&level| data.reinforce_level(weapon.reinforce_type, level).is_some())
}

pub fn weapon_upgrade_cap(
    index: &CatalogIndex,
    weapon_name: &str,
    affinity: Option<&str>,
) -> Result<u8, AppError> {
    lookup(
        &index.upgrade_cap_by_weapon,
        &index.upgrade_cap_by_weapon_affinity,
        weapon_name,
        affinity,
    )
    .copied()
    .ok_or_else(|| AppError::new("weapon not found for upgrade cap"))
}

pub fn weapon_requirements(
    index: &CatalogIndex,
    weapon_name: &str,
    affinity: Option<&str>,
) -> Result<[u8; 5], AppError> {
    lookup(
        &index.requirements_by_weapon,
        &index.requirements_by_weapon_affinity,
        weapon_name,
        affinity,
    )
    .copied()
    .ok_or_else(|| AppError::new("weapon not found for requirements"))
}

pub fn weapon_disables_two_hand_bonus(
    index: &CatalogIndex,
    weapon_name: &str,
    affinity: Option<&str>,
) -> bool {
    lookup(
        &index.disables_two_hand_bonus_by_weapon,
        &index.disables_two_hand_bonus_by_weapon_affinity,
        weapon_name,
        affinity,
    )
    .copied()
    .unwrap_or(false)
}

pub fn weapon_forces_two_handing(index: &CatalogIndex, weapon_name: &str) -> bool {
    index
        .forces_two_handing_by_weapon
        .get(&index_key(weapon_name))
        .copied()
        .unwrap_or(false)
}

fn index_key(value: &str) -> String {
    value.trim().to_ascii_lowercase()
}

/// Equality under the same normalization as `index_key`, without allocating.
fn same_key(left: &str, right: &str) -> bool {
    left.trim().eq_ignore_ascii_case(right.trim())
}

fn lookup<'a, T>(
    by_weapon: &'a HashMap<String, T>,
    by_weapon_affinity: &'a HashMap<(String, String), T>,
    weapon_name: &str,
    affinity: Option<&str>,
) -> Option<&'a T> {
    match affinity {
        Some(affinity) => by_weapon_affinity.get(&(index_key(weapon_name), index_key(affinity))),
        None => by_weapon.get(&index_key(weapon_name)),
    }
}

fn merge_requirements(current: &mut [u8; 5], next: [u8; 5]) {
    for idx in 0..current.len() {
        current[idx] = current[idx].max(next[idx]);
    }
}

fn native_skill_name_for_weapon<'a>(data: &'a GameData, weapon: &'a Weapon) -> Option<&'a str> {
    native_skill_name_for_weapon_checked(
        data,
        weapon,
        data.native_skill_compatible_with_weapon(weapon),
    )
}

fn native_skill_name_for_weapon_checked<'a>(
    data: &'a GameData,
    weapon: &'a Weapon,
    native_compatible: bool,
) -> Option<&'a str> {
    if !native_compatible {
        return None;
    }
    let native_rows = data.native_skill_attack_rows(weapon.weapon_id);
    weapon
        .native_skill_name
        .as_deref()
        .or_else(|| native_rows.first().map(|row| row.aow_name.as_str()))
        .filter(|name| !name.is_empty())
}

fn insert_ref_into_map<'a>(
    map: &mut HashMap<String, BTreeSet<&'a str>>,
    key: &str,
    value: &'a str,
) {
    if let Some(values) = map.get_mut(key) {
        values.insert(value);
    } else {
        let mut values = BTreeSet::new();
        values.insert(value);
        map.insert(key.to_string(), values);
    }
}

fn insert_ref_into_pair_map<'a>(
    map: &mut HashMap<(String, String), BTreeSet<&'a str>>,
    key: &(String, String),
    value: &'a str,
) {
    if let Some(values) = map.get_mut(key) {
        values.insert(value);
    } else {
        let mut values = BTreeSet::new();
        values.insert(value);
        map.insert(key.clone(), values);
    }
}

fn or_mask(map: &mut HashMap<String, Vec<u64>>, key: &str, mask: &[u64]) {
    if let Some(target) = map.get_mut(key) {
        for (dst, src) in target.iter_mut().zip(mask) {
            *dst |= *src;
        }
    } else {
        map.insert(key.to_string(), mask.to_vec());
    }
}

fn or_pair_mask(
    map: &mut HashMap<(String, String), Vec<u64>>,
    key: &(String, String),
    mask: &[u64],
) {
    if let Some(target) = map.get_mut(key) {
        for (dst, src) in target.iter_mut().zip(mask) {
            *dst |= *src;
        }
    } else {
        map.insert(key.clone(), mask.to_vec());
    }
}

fn finalize_ref_set_map(map: HashMap<String, BTreeSet<&str>>) -> HashMap<String, Vec<String>> {
    map.into_iter()
        .map(|(key, values)| (key, values.into_iter().map(str::to_string).collect()))
        .collect()
}

fn finalize_compat_map<'a, K: Eq + Hash>(
    masks: HashMap<K, Vec<u64>>,
    mut extras: HashMap<K, BTreeSet<&'a str>>,
    aows: &'a [er_optimizer_core::Aow],
) -> HashMap<K, Vec<String>> {
    let mut result = HashMap::with_capacity(masks.len().max(extras.len()));
    for (key, mask) in masks {
        let mut names = extras.remove(&key).unwrap_or_default();
        for (word_idx, &word) in mask.iter().enumerate() {
            let mut bits = word;
            while bits != 0 {
                let bit = bits.trailing_zeros() as usize;
                names.insert(aows[word_idx * 64 + bit].name.as_str());
                bits &= bits - 1;
            }
        }
        if !names.is_empty() {
            result.insert(key, names.into_iter().map(str::to_string).collect());
        }
    }
    for (key, names) in extras {
        if !names.is_empty() {
            result.insert(key, names.into_iter().map(str::to_string).collect());
        }
    }
    result
}

#[cfg(test)]
mod compatibility_tests {
    use super::*;

    #[test]
    fn every_catalog_skill_passes_the_ash_of_war_check() {
        let state = crate::test_app_state();
        for profile_id in [
            er_optimizer_core::VANILLA_PROFILE_ID,
            er_optimizer_core::CONVERGENCE_PROFILE_ID,
        ] {
            let profile = state.profile(profile_id).unwrap();
            let names = &profile.catalog_index.aow_names;
            assert!(!names.is_empty(), "{profile_id}");
            for name in names {
                crate::request::check_aow_known(profile, name)
                    .unwrap_or_else(|error| panic!("{profile_id} {name}: {}", error.message));
            }
        }
    }

    #[test]
    fn catalog_facets_count_supported_rows_without_double_counting_native_skills() {
        for profile in ["vanilla", "convergence"] {
            let data = er_optimizer_core::load_embedded_game_profile(profile).unwrap();
            let index = CatalogIndex::build(&data);
            let supported: Vec<_> = data
                .weapons
                .iter()
                .filter(|weapon| data.weapon_ar_supported(weapon))
                .collect();
            let mut expected = BTreeMap::new();
            expected.insert(
                "aow:none".to_string(),
                ("No applied Ash".to_string(), index.weapon_names.len()),
            );
            let mut native_and_applied = 0;
            for aow in &data.aows {
                let count = supported
                    .iter()
                    .filter(|weapon| {
                        let applied = data.aow_compatible_with_weapon(aow, weapon);
                        let native = weapon.native_skill_id == Some(aow.aow_id)
                            && data.native_skill_compatible_with_weapon(weapon);
                        native_and_applied += usize::from(applied && native);
                        applied || native
                    })
                    .count();
                if count > 0 {
                    expected.insert(format!("aow:{}", aow.aow_id), (aow.name.clone(), count));
                }
            }
            for weapon in &supported {
                if let Some(name) = native_skill_name_for_weapon(&data, weapon)
                    && let Some(id) = weapon.native_skill_id
                    && !data.aows.iter().any(|aow| aow.aow_id == id)
                {
                    increment_facet(&mut expected, format!("aow:{id}"), name);
                }
            }
            assert!(
                native_and_applied > 0,
                "fixture must exercise native/applied overlap"
            );
            assert_eq!(
                serde_json::to_value(
                    index
                        .filter_dimensions
                        .iter()
                        .find(|dimension| dimension.id == "aow")
                        .unwrap()
                )
                .unwrap(),
                serde_json::to_value(facet_dimension("aow", "Ash of War", expected)).unwrap(),
                "{profile}",
            );
        }
    }

    #[test]
    fn weapon_type_facets_count_distinct_weapons_not_affinity_variants() {
        for profile in ["vanilla", "convergence"] {
            let data = er_optimizer_core::load_embedded_game_profile(profile).unwrap();
            let index = CatalogIndex::build(&data);
            let mut expected = BTreeMap::<String, BTreeSet<String>>::new();
            let mut variants = 0;
            for weapon in data
                .weapons
                .iter()
                .filter(|weapon| data.weapon_ar_supported(weapon))
            {
                variants += 1;
                expected
                    .entry(weapon.type_filter_id())
                    .or_default()
                    .insert(index_key(&weapon.name));
            }
            let dimension = index
                .filter_dimensions
                .iter()
                .find(|dimension| dimension.id == "weapon_type")
                .unwrap();
            let counted: usize = dimension.options.iter().map(|option| option.count).sum();
            assert!(
                counted < variants,
                "{profile}: counts must not include affinity variants"
            );
            for option in &dimension.options {
                assert_eq!(
                    option.count,
                    expected[&option.id].len(),
                    "{profile} {}",
                    option.id
                );
            }
        }
    }

    #[test]
    fn optimized_catalog_build_matches_brute_force_reference_and_reduces_predicate_calls() {
        fn brute_force_snapshot(data: &GameData) -> serde_json::Value {
            let mut weapon_names = BTreeSet::new();
            let mut aow_names = BTreeSet::new();
            let mut affinity_names = BTreeSet::new();
            let mut weapon_type_options = BTreeSet::<(String, String)>::new();
            let mut affinities_by_weapon = HashMap::<String, BTreeSet<String>>::new();
            let mut compatible_aows_by_weapon = HashMap::<String, BTreeSet<String>>::new();
            let mut compatible_aows_by_affinity = HashMap::<String, BTreeSet<String>>::new();
            let mut compatible_aows_by_weapon_affinity =
                HashMap::<(String, String), BTreeSet<String>>::new();
            let mut upgrade_cap_by_weapon = HashMap::<String, u8>::new();
            let mut upgrade_cap_by_weapon_affinity = HashMap::<(String, String), u8>::new();
            let mut requirements_by_weapon = HashMap::<String, [u8; 5]>::new();
            let mut requirements_by_weapon_affinity = HashMap::<(String, String), [u8; 5]>::new();
            let mut disables_two_hand_bonus_by_weapon = HashMap::<String, bool>::new();
            let mut disables_two_hand_bonus_by_weapon_affinity =
                HashMap::<(String, String), bool>::new();
            let mut forces_two_handing_by_weapon = HashMap::<String, bool>::new();
            let mut weapon_family_facets = BTreeMap::<String, (String, usize)>::new();
            let mut weapon_type_facets = BTreeMap::<String, (String, usize)>::new();
            let mut typed_weapons = BTreeSet::<(String, String)>::new();
            let mut affinity_facets = BTreeMap::<String, (String, usize)>::new();
            let mut reinforcement_facets = BTreeMap::<String, (String, usize)>::new();
            let mut aow_facets = BTreeMap::<String, (String, usize)>::new();
            let mut aow_counts = vec![0; data.aows.len()];
            let aow_ids = data
                .aows
                .iter()
                .map(|aow| aow.aow_id)
                .collect::<BTreeSet<_>>();
            for aow in &data.aows {
                aow_names.insert(aow.name.clone());
            }
            let insert_name = |by_w: &mut HashMap<String, BTreeSet<String>>,
                               by_a: &mut HashMap<String, BTreeSet<String>>,
                               by_wa: &mut HashMap<(String, String), BTreeSet<String>>,
                               wk: &str,
                               ak: &str,
                               name: &str| {
                by_w.entry(wk.to_string())
                    .or_default()
                    .insert(name.to_string());
                by_a.entry(ak.to_string())
                    .or_default()
                    .insert(name.to_string());
                by_wa
                    .entry((wk.to_string(), ak.to_string()))
                    .or_default()
                    .insert(name.to_string());
            };
            let mut brute_calls = 0usize;
            for weapon in &data.weapons {
                if !data.weapon_ar_supported(weapon) {
                    continue;
                }
                let wk = index_key(&weapon.name);
                let ak = index_key(&weapon.affinity);
                let wak = (wk.clone(), ak.clone());
                weapon_names.insert(weapon.name.clone());
                affinity_names.insert(weapon.affinity.clone());
                increment_facet(
                    &mut weapon_family_facets,
                    weapon.family_filter_id(),
                    &weapon.name,
                );
                let type_id = weapon.type_filter_id();
                if typed_weapons.insert((type_id.clone(), wk.clone())) {
                    increment_facet(
                        &mut weapon_type_facets,
                        type_id,
                        normalize_weapon_type_display(&weapon.weapon_type_name),
                    );
                }
                increment_facet(
                    &mut affinity_facets,
                    weapon.affinity_filter_id(),
                    &weapon.affinity,
                );
                increment_facet_ref(
                    &mut reinforcement_facets,
                    if weapon.is_somber {
                        "reinforcement:somber"
                    } else {
                        "reinforcement:standard"
                    },
                    if weapon.is_somber {
                        "Somber"
                    } else {
                        "Standard"
                    },
                );
                affinities_by_weapon
                    .entry(wk.clone())
                    .or_default()
                    .insert(weapon.affinity.clone());
                let label = normalize_weapon_type_display(&weapon.weapon_type_name)
                    .trim()
                    .to_string();
                if !label.is_empty() {
                    let key = weapon
                        .weapon_type_keys
                        .split('|')
                        .find(|raw| {
                            !raw.trim().is_empty() && raw.trim().eq_ignore_ascii_case(&label)
                        })
                        .or_else(|| {
                            weapon
                                .weapon_type_keys
                                .split('|')
                                .find(|raw| !raw.trim().is_empty())
                        })
                        .map(str::trim)
                        .unwrap_or(label.as_str())
                        .to_string();
                    weapon_type_options.insert((label, key));
                }
                if let Some(cap) = weapon_row_upgrade_cap(data, weapon) {
                    upgrade_cap_by_weapon
                        .entry(wk.clone())
                        .and_modify(|c| *c = (*c).max(cap))
                        .or_insert(cap);
                    upgrade_cap_by_weapon_affinity
                        .entry(wak.clone())
                        .and_modify(|c| *c = (*c).max(cap))
                        .or_insert(cap);
                }
                requirements_by_weapon
                    .entry(wk.clone())
                    .and_modify(|c| merge_requirements(c, weapon.requirements))
                    .or_insert(weapon.requirements);
                requirements_by_weapon_affinity
                    .entry(wak.clone())
                    .and_modify(|c| merge_requirements(c, weapon.requirements))
                    .or_insert(weapon.requirements);
                disables_two_hand_bonus_by_weapon
                    .entry(wk.clone())
                    .and_modify(|c| *c |= weapon.disable_two_hand_bonus)
                    .or_insert(weapon.disable_two_hand_bonus);
                disables_two_hand_bonus_by_weapon_affinity
                    .entry(wak.clone())
                    .and_modify(|c| *c |= weapon.disable_two_hand_bonus)
                    .or_insert(weapon.disable_two_hand_bonus);
                forces_two_handing_by_weapon
                    .entry(wk.clone())
                    .and_modify(|c| *c |= weapon.forces_two_handing())
                    .or_insert_with(|| weapon.forces_two_handing());
                let native_compatible = data.native_skill_compatible_with_weapon(weapon);
                if let Some(skill_name) = native_skill_name_for_weapon(data, weapon) {
                    aow_names.insert(skill_name.to_string());
                    insert_name(
                        &mut compatible_aows_by_weapon,
                        &mut compatible_aows_by_affinity,
                        &mut compatible_aows_by_weapon_affinity,
                        &wk,
                        &ak,
                        skill_name,
                    );
                    if let Some(skill_id) = weapon.native_skill_id
                        && !aow_ids.contains(&skill_id)
                    {
                        increment_facet(&mut aow_facets, format!("aow:{skill_id}"), skill_name);
                    }
                }
                for (aow_index, aow) in data.aows.iter().enumerate() {
                    brute_calls += 1;
                    let compatible = data.aow_compatible_with_weapon(aow, weapon);
                    if compatible
                        || (native_compatible && weapon.native_skill_id == Some(aow.aow_id))
                    {
                        aow_counts[aow_index] += 1;
                    }
                    if compatible {
                        insert_name(
                            &mut compatible_aows_by_weapon,
                            &mut compatible_aows_by_affinity,
                            &mut compatible_aows_by_weapon_affinity,
                            &wk,
                            &ak,
                            &aow.name,
                        );
                    }
                }
            }
            assert!(brute_calls > 0);
            for (aow, count) in data.aows.iter().zip(aow_counts) {
                if count > 0 {
                    aow_facets.insert(format!("aow:{}", aow.aow_id), (aow.name.clone(), count));
                }
            }
            aow_facets.insert(
                "aow:none".to_string(),
                ("No applied Ash".to_string(), weapon_names.len()),
            );
            let finalize =
                |map: HashMap<String, BTreeSet<String>>| -> HashMap<String, Vec<String>> {
                    map.into_iter()
                        .map(|(k, v)| (k, v.into_iter().collect()))
                        .collect()
                };
            let finalize_pairs =
                |map: HashMap<(String, String), BTreeSet<String>>| -> serde_json::Value {
                    let mut entries = map
                        .into_iter()
                        .map(|(k, v)| (k, v.into_iter().collect::<Vec<_>>()))
                        .collect::<Vec<_>>();
                    entries.sort_by(|l, r| l.0.cmp(&r.0));
                    serde_json::to_value(entries).unwrap()
                };
            fn pairs<V: serde::Serialize>(
                values: &HashMap<(String, String), V>,
            ) -> serde_json::Value {
                let mut entries = values.iter().collect::<Vec<_>>();
                entries.sort_by(|left, right| left.0.cmp(right.0));
                serde_json::to_value(entries).unwrap()
            }
            let filter_dimensions = vec![
                facet_dimension("weapon_family", "Weapon family", weapon_family_facets),
                facet_dimension("weapon_type", "Weapon type", weapon_type_facets),
                facet_dimension("affinity", "Affinity", affinity_facets),
                facet_dimension("aow", "Ash of War", aow_facets),
                facet_dimension("reinforcement", "Reinforcement", reinforcement_facets),
            ];
            serde_json::json!({
                "weapon_names": weapon_names.into_iter().collect::<Vec<_>>(),
                "aow_names": aow_names.into_iter().collect::<Vec<_>>(),
                "affinity_names": affinity_names.into_iter().collect::<Vec<_>>(),
                "weapon_type_options": weapon_type_options
                    .into_iter()
                    .map(|(label, key)| WeaponTypeOptionDto { key, label })
                    .collect::<Vec<_>>(),
                "affinities_by_weapon": finalize(affinities_by_weapon),
                "compatible_aows_by_weapon": finalize(compatible_aows_by_weapon),
                "compatible_aows_by_affinity": finalize(compatible_aows_by_affinity),
                "compatible_aows_by_weapon_affinity": finalize_pairs(compatible_aows_by_weapon_affinity),
                "upgrade_cap_by_weapon": upgrade_cap_by_weapon,
                "upgrade_cap_by_weapon_affinity": pairs(&upgrade_cap_by_weapon_affinity),
                "requirements_by_weapon": requirements_by_weapon,
                "requirements_by_weapon_affinity": pairs(&requirements_by_weapon_affinity),
                "disables_two_hand_bonus_by_weapon": disables_two_hand_bonus_by_weapon,
                "disables_two_hand_bonus_by_weapon_affinity": pairs(&disables_two_hand_bonus_by_weapon_affinity),
                "forces_two_handing_by_weapon": forces_two_handing_by_weapon,
                "filter_dimensions": filter_dimensions,
            })
        }

        for profile in ["vanilla", "convergence"] {
            let data = er_optimizer_core::load_embedded_game_profile(profile).unwrap();
            let supported_count = data
                .weapons
                .iter()
                .filter(|weapon| data.weapon_ar_supported(weapon))
                .count();
            let (index, cached_calls) = CatalogIndex::build_with_predicate_count(&data);
            assert!(
                cached_calls < supported_count * data.aows.len(),
                "{profile}: cache must reduce compatibility calls ({cached_calls} vs {})",
                supported_count * data.aows.len()
            );
            assert_eq!(
                catalog_snapshot(&index),
                brute_force_snapshot(&data),
                "{profile}: optimized catalog snapshot must match brute force"
            );
        }
    }

    #[test]
    fn o1_lookup_indices_match_brute_force_for_both_profiles() {
        let state = crate::test_app_state();
        for profile_id in ["vanilla", "convergence"] {
            let profile = state.profile(profile_id).unwrap();
            let data = &profile.data;
            let index = &profile.catalog_index;

            // Every weapon ID resolves to the first matching row.
            let mut seen_ids = BTreeSet::new();
            for weapon in &data.weapons {
                if seen_ids.insert(weapon.weapon_id) {
                    let expected = data
                        .weapons
                        .iter()
                        .find(|w| w.weapon_id == weapon.weapon_id);
                    assert_eq!(
                        index
                            .weapon_by_id(data, weapon.weapon_id)
                            .map(|w| w.weapon_id),
                        expected.map(|w| w.weapon_id),
                        "{profile_id}: weapon_by_id {}",
                        weapon.weapon_id
                    );
                }
            }
            assert!(index.weapon_by_id(data, u32::MAX).is_none());

            // Every weapon name resolves to the exact matching row indices in order.
            let mut seen_names = BTreeSet::new();
            for weapon in &data.weapons {
                let key = weapon.name.to_ascii_lowercase();
                if seen_names.insert(key) {
                    let expected: Vec<usize> = data
                        .weapons
                        .iter()
                        .enumerate()
                        .filter(|(_, w)| w.name.eq_ignore_ascii_case(&weapon.name))
                        .map(|(idx, _)| idx)
                        .collect();
                    assert_eq!(
                        index.weapon_indices_by_name(&weapon.name.to_ascii_uppercase()),
                        expected.as_slice(),
                        "{profile_id}: weapon_indices_by_name {}",
                        weapon.name
                    );
                }
            }
            assert!(index.weapon_indices_by_name("No Such Weapon").is_empty());

            // Every known family passes, unknown fails.
            for weapon in &data.weapons {
                let family = weapon.family_filter_id();
                assert!(
                    index.is_known_weapon_family(&family.to_ascii_uppercase()),
                    "{profile_id}: {family}"
                );
            }
            assert!(!index.is_known_weapon_family("family:does-not-exist"));

            // Every Ash and compatible native skill (including fallback rows across ALL weapons) passes.
            for aow in &data.aows {
                assert!(
                    index.is_known_aow(&aow.name.to_ascii_uppercase()),
                    "{profile_id}: {}",
                    aow.name
                );
            }
            for weapon in &data.weapons {
                if data.native_skill_compatible_with_weapon(weapon)
                    && let Some(skill) = weapon.native_skill_name.as_deref().or_else(|| {
                        data.native_skill_attack_rows(weapon.weapon_id)
                            .first()
                            .or_else(|| {
                                weapon
                                    .native_skill_id
                                    .and_then(|id| data.aow_attack_rows(id).first())
                            })
                            .map(|row| row.aow_name.as_str())
                    })
                {
                    assert!(
                        index.is_known_aow(&skill.to_ascii_uppercase()),
                        "{profile_id}: native {skill}"
                    );
                }
            }
            assert!(!index.is_known_aow("No Such Ash of War"));
        }
    }

    pub(super) static COMPATIBILITY_CALLS: std::sync::atomic::AtomicUsize =
        std::sync::atomic::AtomicUsize::new(0);

    fn catalog_snapshot(index: &CatalogIndex) -> serde_json::Value {
        fn pairs<V: serde::Serialize>(values: &HashMap<(String, String), V>) -> serde_json::Value {
            let mut entries = values.iter().collect::<Vec<_>>();
            entries.sort_by(|left, right| left.0.cmp(right.0));
            serde_json::to_value(entries).unwrap()
        }
        serde_json::json!({
            "weapon_names": index.weapon_names,
            "aow_names": index.aow_names,
            "affinity_names": index.affinity_names,
            "weapon_type_options": index.weapon_type_options,
            "affinities_by_weapon": index.affinities_by_weapon,
            "compatible_aows_by_weapon": index.compatible_aows_by_weapon,
            "compatible_aows_by_affinity": index.compatible_aows_by_affinity,
            "compatible_aows_by_weapon_affinity": pairs(&index.compatible_aows_by_weapon_affinity),
            "upgrade_cap_by_weapon": index.upgrade_cap_by_weapon,
            "upgrade_cap_by_weapon_affinity": pairs(&index.upgrade_cap_by_weapon_affinity),
            "requirements_by_weapon": index.requirements_by_weapon,
            "requirements_by_weapon_affinity": pairs(&index.requirements_by_weapon_affinity),
            "disables_two_hand_bonus_by_weapon": index.disables_two_hand_bonus_by_weapon,
            "disables_two_hand_bonus_by_weapon_affinity": pairs(&index.disables_two_hand_bonus_by_weapon_affinity),
            "forces_two_handing_by_weapon": index.forces_two_handing_by_weapon,
            "filter_dimensions": index.filter_dimensions,
        })
    }

    #[test]
    #[ignore = "release-mode workflow benchmark"]
    fn workflow_benchmark_catalog() {
        for profile in ["vanilla", "convergence"] {
            let data = er_optimizer_core::load_embedded_game_profile(profile).unwrap();
            let mut samples = Vec::new();
            let mut predicate_calls = 0;
            let mut expected = None;
            for sample in 0..6 {
                COMPATIBILITY_CALLS.store(0, std::sync::atomic::Ordering::Relaxed);
                let started = std::time::Instant::now();
                let index = CatalogIndex::build(&data);
                let elapsed = started.elapsed().as_secs_f64() * 1000.0;
                predicate_calls = COMPATIBILITY_CALLS.load(std::sync::atomic::Ordering::Relaxed);
                let snapshot = catalog_snapshot(&index);
                if let Some(expected) = &expected {
                    assert_eq!(&snapshot, expected);
                } else {
                    expected = Some(snapshot);
                }
                if sample > 0 {
                    samples.push(elapsed);
                }
            }
            let mut sorted = samples.clone();
            sorted.sort_by(f64::total_cmp);
            println!(
                "WORKFLOW_BENCH {}",
                serde_json::json!({
                    "workflow": "catalog",
                    "profile": profile,
                    "model_version": data.model_version,
                    "predicate_calls": predicate_calls,
                    "warmups": 1,
                    "median_ms": sorted[sorted.len() / 2],
                    "best_ms": sorted[0],
                    "worst_ms": sorted[sorted.len() - 1],
                    "samples_ms": samples,
                    "results": [expected],
                })
            );
        }
    }

    #[test]
    fn starting_classes_follow_the_game_version() {
        let state = crate::test_app_state();
        let vanilla = state.profile("vanilla").unwrap();
        let with_version = |game_version: &str| {
            let mut data_manifest = vanilla.data_manifest.clone();
            data_manifest.profile.game_version = game_version.to_string();
            let profile = ProfileData {
                data: std::sync::Arc::clone(&vanilla.data),
                catalog_index: std::sync::Arc::clone(&vanilla.catalog_index),
                data_manifest,
            };
            let listed = try_class_metadata(&profile).map(|classes| {
                classes
                    .iter()
                    .any(|class_info| class_info.name == "Idus Knight")
            });
            let available = is_class_available(&profile, "idus knight");
            assert_eq!(listed.is_ok(), available.is_ok(), "{game_version}");
            if let (Ok(listed), Ok(available)) = (&listed, &available) {
                assert_eq!(listed, available, "{game_version}");
            }
            listed
        };
        for (game_version, expected) in [
            ("1.16.1", false),
            ("1.17", true),
            ("1.17.1", true),
            ("1.18", true),
        ] {
            assert_eq!(
                with_version(game_version).unwrap(),
                expected,
                "{game_version}"
            );
        }
        for game_version in ["unknown", "", "1", "1.x"] {
            assert!(with_version(game_version).is_err(), "{game_version:?}");
        }
    }

    #[test]
    fn shipped_profiles_expose_their_classes() {
        let state = crate::test_app_state();
        for profile_id in ["vanilla", "convergence"] {
            let profile = state.profile(profile_id).unwrap();
            let classes = try_class_metadata(profile).unwrap();
            let mut expected = profile
                .data
                .starting_classes
                .iter()
                .map(|class_info| class_info.name.to_string())
                .collect::<Vec<_>>();
            if profile.data.offers_custom_stats() {
                expected.push(er_optimizer_core::CUSTOM_STATS_CLASS_NAME.to_string());
            }
            assert_eq!(
                classes
                    .iter()
                    .map(|class_info| class_info.name.clone())
                    .collect::<Vec<_>>(),
                expected,
                "{profile_id}"
            );
            assert_eq!(class_metadata(profile).len(), classes.len(), "{profile_id}");
        }
        let vanilla = try_class_metadata(state.profile("vanilla").unwrap()).unwrap();
        for name in ["Idus Knight", "Heavy Knight"] {
            assert!(vanilla.iter().any(|class_info| class_info.name == name));
        }
    }

    #[test]
    fn class_availability_matches_the_class_list() {
        let state = crate::test_app_state();
        for profile_id in ["vanilla", "convergence"] {
            let profile = state.profile(profile_id).unwrap();
            let classes = class_metadata(profile);
            let names = classes
                .iter()
                .map(|class_info| class_info.name.clone())
                .chain([
                    "Not A Class".to_string(),
                    String::new(),
                    " Wretch".to_string(),
                ])
                .collect::<Vec<_>>();
            for name in names {
                for candidate in [name.clone(), name.to_ascii_uppercase(), name.to_lowercase()] {
                    let listed = classes
                        .iter()
                        .any(|class_info| class_info.name.eq_ignore_ascii_case(&candidate));
                    assert_eq!(
                        is_class_available(profile, &candidate).unwrap(),
                        listed,
                        "{profile_id}: {candidate:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn weapon_lookups_agree_on_padding_and_case_and_never_echo_input() {
        let data = er_optimizer_core::load_embedded_game_profile("vanilla").unwrap();
        let index = CatalogIndex::build(&data);
        let request = |weapon_name: &str, affinity: Option<&str>| WeaponProfileRequestDto {
            profile_id: "vanilla".to_owned(),
            weapon_name: weapon_name.to_owned(),
            affinity: affinity.map(str::to_owned),
        };
        let exact =
            weapon_profile_inner(&data, &index, &request("Uchigatana", Some("Keen"))).unwrap();
        let padded =
            weapon_profile_inner(&data, &index, &request("  uchigatana ", Some(" KEEN\t")))
                .unwrap();
        assert_eq!(
            serde_json::to_value(&exact).unwrap(),
            serde_json::to_value(&padded).unwrap()
        );
        const MARKER: &str = "zz-marker-zz";
        for (weapon_name, affinity) in [(MARKER, None), ("Uchigatana", Some(MARKER))] {
            let error =
                weapon_profile_inner(&data, &index, &request(weapon_name, affinity)).unwrap_err();
            assert!(!error.message.contains(MARKER), "{}", error.message);
        }
        for error in [
            weapon_requirements(&index, MARKER, None).unwrap_err(),
            weapon_upgrade_cap(&index, MARKER, None).unwrap_err(),
        ] {
            assert!(!error.message.contains(MARKER), "{}", error.message);
        }
    }

    #[test]
    fn compatible_ashes_reject_unknown_affinities_without_echo() {
        let state = crate::test_app_state();
        let ask = |affinity: &str| {
            compatible_aows_inner(
                CompatibleAowsForAffinityRequestDto {
                    profile_id: "vanilla".to_owned(),
                    affinity: Some(affinity.to_owned()),
                },
                &state,
            )
        };
        assert_eq!(ask("keen").unwrap(), ask(" Keen ").unwrap());
        assert!(!ask("Keen").unwrap().is_empty());
        let error = ask("zz-marker-zz").unwrap_err();
        assert!(!error.message.contains("zz-marker-zz"), "{}", error.message);
    }

    #[test]
    fn weapon_flag_maps_cover_every_weapon_with_requirements() {
        for profile in ["vanilla", "convergence"] {
            let data = er_optimizer_core::load_embedded_game_profile(profile).unwrap();
            let index = CatalogIndex::build(&data);
            let keys = |map: &HashMap<String, bool>| map.keys().cloned().collect::<BTreeSet<_>>();
            let pair_keys = |map: &HashMap<(String, String), bool>| {
                map.keys().cloned().collect::<BTreeSet<_>>()
            };
            let weapons = index.requirements_by_weapon.keys().cloned().collect();
            assert_eq!(keys(&index.disables_two_hand_bonus_by_weapon), weapons);
            assert_eq!(keys(&index.forces_two_handing_by_weapon), weapons);
            assert_eq!(
                pair_keys(&index.disables_two_hand_bonus_by_weapon_affinity),
                index
                    .requirements_by_weapon_affinity
                    .keys()
                    .cloned()
                    .collect::<BTreeSet<_>>(),
                "{profile}"
            );
        }
    }

    #[test]
    fn catalog_objectives_match_core_profile_validation() {
        let state = crate::test_app_state();
        for profile_id in ["vanilla", "convergence"] {
            let profile = state.profile(profile_id).unwrap();
            let offered = get_catalog_objectives(&profile.data);
            let mut request = crate::test_optimize_request();
            request.profile_id = profile_id.to_string();
            request.standard_max_upgrade = Some(0);
            request.somber_max_upgrade = Some(0);
            if profile.data.offers_custom_stats() {
                request.class_name = er_optimizer_core::CUSTOM_STATS_CLASS_NAME.to_string();
                request.character_level = [9_u16, 12, 13, 12, 15, 9, 8, 8].iter().sum();
                request.vig = 9;
                request.mnd = 12;
                crate::dto::lock_request_to_stats(
                    &mut request,
                    crate::dto::CombatStateDto {
                        str_stat: 12,
                        dex: 15,
                        int_stat: 9,
                        fai: 8,
                        arc: 8,
                    },
                );
            }
            for objective in OptimizeObjective::ALL {
                request.objective = objective.as_str().to_string();
                let core_request = er_optimizer_core::OptimizeRequest::try_from(&request).unwrap();
                let accepted = er_optimizer_core::prepare_search_with_cancel(
                    &core_request,
                    &profile.data,
                    || true,
                )
                .is_ok();
                assert_eq!(
                    offered.contains(&objective.as_str().to_string()),
                    accepted,
                    "{profile_id}: {objective:?}"
                );
            }
        }
    }

    #[test]
    fn weapon_profiles_expose_native_skills_and_mount_permissions() {
        let data = er_optimizer_core::load_embedded_game_profile("vanilla").unwrap();
        let index = CatalogIndex::build(&data);
        for (weapon_name, affinity, native_skill, can_change) in [
            ("Buckler", None, Some("Buckler Parry"), true),
            ("Buckler", Some("Blood"), None, true),
            ("Rivers of Blood", None, Some("Corpse Piler"), false),
            ("Icerind Hatchet", None, Some("Hoarfrost Stomp"), false),
        ] {
            let profile = weapon_profile_inner(
                &data,
                &index,
                &WeaponProfileRequestDto {
                    profile_id: "vanilla".to_owned(),
                    weapon_name: weapon_name.to_owned(),
                    affinity: affinity.map(str::to_owned),
                },
            )
            .unwrap();
            assert_eq!(
                profile.native_skill_name.as_deref(),
                native_skill,
                "{weapon_name}"
            );
            assert_eq!(profile.can_change_aow, can_change, "{weapon_name}");
        }
    }

    #[test]
    fn catalog_exposes_every_affinity_once() {
        for (profile, expected_count) in [("vanilla", 13), ("convergence", 22)] {
            let data = er_optimizer_core::load_embedded_game_profile(profile).unwrap();
            let index = CatalogIndex::build(&data);
            assert!(
                index
                    .filter_dimensions
                    .iter()
                    .all(|dimension| dimension.id != "coverage")
            );
            let options = &index
                .filter_dimensions
                .iter()
                .find(|dimension| dimension.id == "affinity")
                .unwrap()
                .options;
            assert_eq!(options.len(), expected_count, "{profile}");
            let expected = data
                .weapons
                .iter()
                .filter(|weapon| data.weapon_ar_supported(weapon))
                .map(|weapon| weapon.affinity.as_str())
                .collect::<BTreeSet<_>>();
            assert_eq!(
                options
                    .iter()
                    .map(|option| option.label.as_str())
                    .collect::<BTreeSet<_>>(),
                expected
            );
        }
    }

    #[test]
    fn catalog_preserves_native_skills_without_bypassing_compatibility() {
        for (profile, cases) in [
            (
                "vanilla",
                vec![
                    ("Godskin Peeler", "Cold", "Black Flame Tornado", false),
                    ("Icerind Hatchet", "Standard", "Flaming Strike", false),
                    ("Uchigatana", "Keen", "Firebreather", false),
                    ("Shortbow", "Standard", "Rain of Arrows", true),
                    (
                        "Firespark Perfume Bottle",
                        "Standard",
                        "Rolling Sparks",
                        true,
                    ),
                    ("Steel-Wire Torch", "Standard", "Firebreather", true),
                    ("Buckler", "Standard", "Buckler Parry", true),
                    ("Buckler", "Blood", "Buckler Parry", false),
                    ("Dueling Shield", "Flame Art", "Flaming Strike", true),
                ],
            ),
            (
                "convergence",
                vec![("Dueling Shield", "Night", "Flaming Strike", true)],
            ),
        ] {
            let data = er_optimizer_core::load_embedded_game_profile(profile).unwrap();
            let index = CatalogIndex::build(&data);
            for (weapon, affinity, skill, expected) in cases {
                let names = compatible_aow_names_inner(&index, weapon, Some(affinity));
                assert_eq!(
                    names.iter().any(|name| name == skill),
                    expected,
                    "{profile}: {weapon} / {affinity} / {skill}"
                );
                if expected {
                    assert!(index.aow_names.iter().any(|name| name == skill));
                }
            }
        }
    }

    #[test]
    fn weapon_profiles_use_profile_caps_and_reinforcement_identity() {
        for (profile_id, weapon_name, expected_cap, expected_somber) in [
            (
                "convergence",
                "Galvanic Culling Blade [Twinblade]",
                15,
                true,
            ),
            ("vanilla", "Black Knife", 10, true),
            ("vanilla", "Dagger", 25, false),
            ("vanilla", "Meteorite Staff", 0, true),
        ] {
            let data = er_optimizer_core::load_embedded_game_profile(profile_id).unwrap();
            let index = CatalogIndex::build(&data);
            let profile = weapon_profile_inner(
                &data,
                &index,
                &WeaponProfileRequestDto {
                    profile_id: profile_id.to_owned(),
                    weapon_name: weapon_name.to_owned(),
                    affinity: Some("Standard".to_owned()),
                },
            )
            .unwrap();

            assert_eq!(
                profile.max_upgrade, expected_cap,
                "{profile_id}: {weapon_name}"
            );
            assert_eq!(
                profile.is_somber, expected_somber,
                "{profile_id}: {weapon_name}"
            );
        }
    }

    #[test]
    fn upgrade_metadata_uses_available_levels_within_the_profile_ceiling() {
        let mut data = er_optimizer_core::load_embedded_game_profile("vanilla").unwrap();
        let weapon = data
            .weapons
            .iter()
            .find(|w| w.name == "Dagger" && w.affinity == "Standard")
            .unwrap();
        let reinforce_type = usize::from(weapon.reinforce_type);
        data.reinforce[reinforce_type][25] = None;
        let index = CatalogIndex::build(&data);
        assert_eq!(
            weapon_upgrade_cap(&index, "Dagger", Some("Standard")).unwrap(),
            24
        );
        data.rules.standard_max_upgrade = 3;
        let index = CatalogIndex::build(&data);
        assert_eq!(
            weapon_upgrade_cap(&index, "Dagger", Some("Standard")).unwrap(),
            3
        );
        data.reinforce[reinforce_type].fill(None);
        let index = CatalogIndex::build(&data);
        assert!(weapon_upgrade_cap(&index, "Dagger", Some("Standard")).is_err());
    }
}

#[cfg(test)]
mod hostile_request_tests {
    use super::*;
    use crate::{assert_rejected_quickly, oversized_text};

    #[test]
    fn data_commands_reject_oversized_text() {
        let state = crate::test_app_state();
        let profile_id = || er_optimizer_core::VANILLA_PROFILE_ID.to_string();
        // get_catalog and get_data_manifest read only the profile id.
        assert_rejected_quickly("profile lookup", || {
            state.profile(&oversized_text()).map(|_| ())
        });
        for (label, request) in [
            (
                "weapon profile profileId",
                WeaponProfileRequestDto {
                    profile_id: oversized_text(),
                    weapon_name: "Uchigatana".into(),
                    affinity: None,
                },
            ),
            (
                "weapon profile weaponName",
                WeaponProfileRequestDto {
                    profile_id: profile_id(),
                    weapon_name: oversized_text(),
                    affinity: None,
                },
            ),
            (
                "weapon profile affinity",
                WeaponProfileRequestDto {
                    profile_id: profile_id(),
                    weapon_name: "Uchigatana".into(),
                    affinity: Some(oversized_text()),
                },
            ),
        ] {
            assert_rejected_quickly(label, || {
                weapon_profile_checked(&request, &state).map(|_| ())
            });
        }
        for (label, request) in [
            (
                "compatible Ashes profileId",
                CompatibleAowsForAffinityRequestDto {
                    profile_id: oversized_text(),
                    affinity: Some("Keen".into()),
                },
            ),
            (
                "compatible Ashes affinity",
                CompatibleAowsForAffinityRequestDto {
                    profile_id: profile_id(),
                    affinity: Some(oversized_text()),
                },
            ),
        ] {
            assert_rejected_quickly(label, || compatible_aows_inner(request, &state).map(|_| ()));
        }
    }
}
