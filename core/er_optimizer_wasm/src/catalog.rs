use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::hash::Hash;

use er_optimizer_core::{
    CONVERGENCE_PROFILE_ID, GameData, OptimizeObjective, SomberFilter, VANILLA_PROFILE_ID, Weapon,
    load_embedded_game_profile_manifest, normalize_weapon_type_display,
};

use crate::dto::{
    CatalogDto, ClassMetadataDto, CombatStateDto, CompatibleAowsForAffinityRequestDto,
    DataManifestDto, DisplayPoiseDamageDto, EightStatsDto, FilterDimensionDto, FilterOptionDto,
    WeaponProfileDto, WeaponProfileRequestDto, WeaponTypeOptionDto, check_len,
};
use crate::engine::ProfileData;
use crate::errors::AppError;

#[derive(Clone, Debug)]
pub struct CatalogIndex {
    pub weapon_names: Vec<String>,
    pub aow_names: Vec<String>,
    pub affinity_names: Vec<String>,
    pub weapon_type_options: Vec<WeaponTypeOptionDto>,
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
    pub filter_dimensions: Vec<FilterDimensionDto>,
    known_aow_names_lower: HashSet<String>,
    known_weapon_families_lower: HashSet<String>,
    weapon_index_by_id: HashMap<u32, usize>,
    weapons_by_name_lower: HashMap<String, Vec<usize>>,
}

impl CatalogIndex {
    pub fn build(data: &GameData) -> Self {
        struct CompatCacheEntry {
            indices: Vec<usize>,
            mask: Vec<u64>,
        }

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
        }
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

pub fn get_profiles_inner() -> Result<Vec<DataManifestDto>, AppError> {
    let mut profiles = Vec::with_capacity(2);
    for profile_id in [VANILLA_PROFILE_ID, CONVERGENCE_PROFILE_ID] {
        let manifest = load_embedded_game_profile_manifest(profile_id).map_err(AppError::new)?;
        profiles.push(DataManifestDto::from(manifest));
    }
    profiles.sort_by(|left, right| {
        (left.profile.id != VANILLA_PROFILE_ID, &left.profile.id)
            .cmp(&(right.profile.id != VANILLA_PROFILE_ID, &right.profile.id))
    });
    Ok(profiles)
}

pub fn get_catalog_inner(profile: &ProfileData) -> Result<CatalogDto, AppError> {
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

pub fn compatible_aows_inner(
    request: &CompatibleAowsForAffinityRequestDto,
    profile: &ProfileData,
) -> Result<Vec<String>, AppError> {
    let affinity = request
        .affinity
        .as_deref()
        .ok_or_else(|| AppError::new("Choose an affinity to list its Ashes of War."))?;
    check_len("affinity", affinity)?;
    let index = &profile.catalog_index;
    if !index
        .affinity_names
        .iter()
        .any(|name| same_key(name, affinity))
    {
        return Err(AppError::new("affinity is not offered by this profile"));
    }
    Ok(index
        .compatible_aows_by_affinity
        .get(&index_key(affinity))
        .cloned()
        .unwrap_or_default())
}

pub fn weapon_profile_checked(
    request: &WeaponProfileRequestDto,
    profile: &ProfileData,
) -> Result<WeaponProfileDto, AppError> {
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

const TARNISHED_PACK_MIN_GAME_VERSION: (u16, u16) = (1, 17);

fn is_tarnished_pack_class(name: &str) -> bool {
    matches!(name, "Idus Knight" | "Heavy Knight")
}

fn tarnished_pack_hidden(profile: &ProfileData) -> Result<bool, AppError> {
    if profile.data.profile_id != VANILLA_PROFILE_ID {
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
