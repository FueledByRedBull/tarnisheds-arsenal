use super::*;

/// Player-facing names of the combat stats, in `combat_array` order.
const COMBAT_STAT_LABELS: [&str; COMBAT_STAT_COUNT] = ["STR", "DEX", "INT", "FAI", "ARC"];

pub(super) fn build_combat_constraints(
    request: &OptimizeRequest,
    data: &GameData,
) -> Result<CombatConstraints, String> {
    validate_stat_caps(request)?;
    let class_info = data
        .class_by_name(&request.class_name)
        .ok_or("starting class is not available for this profile")?;
    let free_points =
        compute_free_points(&class_info, request.character_level, &request.current_stats)?;
    let current = request.current_stats.combat_array();

    let mut mins = [0_u8; COMBAT_STAT_COUNT];
    let mut maxs = [MAX_STAT_VALUE; COMBAT_STAT_COUNT];
    let mut mandatory_raise: u16 = 0;
    for idx in 0..COMBAT_STAT_COUNT {
        mins[idx] = current[idx].max(request.min_combat_stats[idx]);
        if let Some(locked) = request.locked_combat_stats[idx] {
            if locked < mins[idx] {
                let name = COMBAT_STAT_LABELS[idx];
                return Err(format!(
                    "Exact {name} {locked} is below the lowest {name} this build allows ({}: the class's base value or your minimum {name}). Raise the exact {name} or lower the minimum.",
                    mins[idx]
                ));
            }
            mins[idx] = locked;
            maxs[idx] = locked;
        }
        mandatory_raise += u16::from(mins[idx].saturating_sub(current[idx]));
    }
    if mandatory_raise > free_points {
        return Err(format!(
            "Your minimum and exact STR, DEX, INT, FAI and ARC need {mandatory_raise} level-ups, but this level leaves only {free_points} to spend. Raise the level or lower those stats."
        ));
    }

    let remaining_free = free_points - mandatory_raise;
    let capacity: u16 = maxs
        .iter()
        .zip(mins.iter())
        .map(|(max_v, min_v)| u16::from(*max_v - *min_v))
        .sum();
    if remaining_free > capacity {
        return Err(format!(
            "The exact stats leave {remaining_free} level-ups with nowhere to go: every other stat of STR, DEX, INT, FAI and ARC is exact or at {MAX_STAT_VALUE}. Unlock a stat or lower the level."
        ));
    }

    Ok(CombatConstraints {
        mins,
        maxs,
        remaining_free,
    })
}

pub(super) fn validate_stat_caps(request: &OptimizeRequest) -> Result<(), String> {
    let stats = [
        ("VIG", request.current_stats.vig),
        ("MND", request.current_stats.mnd),
        ("END", request.current_stats.end),
        ("STR", request.current_stats.str),
        ("DEX", request.current_stats.dex),
        ("INT", request.current_stats.int),
        ("FAI", request.current_stats.fai),
        ("ARC", request.current_stats.arc),
    ];
    for (name, value) in stats {
        if value > MAX_STAT_VALUE {
            return Err(format!("{name} must be at most {MAX_STAT_VALUE}"));
        }
    }
    for (idx, name) in COMBAT_STAT_LABELS.iter().enumerate() {
        if request.min_combat_stats[idx] > MAX_STAT_VALUE {
            return Err(format!("Minimum {name} must be at most {MAX_STAT_VALUE}"));
        }
        if request.locked_combat_stats[idx].is_some_and(|value| value > MAX_STAT_VALUE) {
            return Err(format!("Exact {name} must be at most {MAX_STAT_VALUE}"));
        }
    }
    Ok(())
}

#[cfg(test)]
pub(super) fn prepare_weapons<'a>(
    request: &OptimizeRequest,
    data: &'a GameData,
    constraints: CombatConstraints,
) -> Result<Vec<PreparedWeapon<'a>>, SearchError> {
    prepare_weapons_with_cancel(request, data, Some(constraints), &mut || true)
}

// Weapons each Rayon thread prepares between cancellation checks. Scaling by thread count
// keeps outer fork/join barriers rare while staying far inside the 250 ms cancellation target.
pub(super) const PREPARE_WEAPONS_PER_THREAD: usize = 64;

pub(super) fn prepare_weapon_chunk() -> usize {
    PREPARE_WEAPONS_PER_THREAD * rayon::current_num_threads().max(1)
}

pub(super) fn prepare_weapons_with_cancel<'a>(
    request: &OptimizeRequest,
    data: &'a GameData,
    constraints: Option<CombatConstraints>,
    should_continue: &mut dyn FnMut() -> bool,
) -> Result<Vec<PreparedWeapon<'a>>, SearchError> {
    let index = data.search_index();
    // Each weapon prepares independently, so chunks run in parallel. Results keep weapon
    // order and the first error by weapon order wins, exactly as a serial pass would.
    let matching_weapons: Vec<(usize, &'a Weapon)> = data
        .weapons
        .iter()
        .enumerate()
        .filter(|&(_, weapon)| weapon_matches_request(weapon, request, data))
        .collect();
    let mut out = Vec::new();
    for chunk in matching_weapons.chunks(prepare_weapon_chunk()) {
        if !should_continue() {
            return Err(SearchError::Cancelled);
        }
        let prepared: Vec<Result<Vec<PreparedWeapon<'a>>, String>> = chunk
            .par_iter()
            .map_init(Vec::new, |scratch, &(weapon_ord, weapon)| {
                prepare_matching_weapon(
                    weapon_ord,
                    weapon,
                    request,
                    data,
                    index,
                    constraints,
                    scratch,
                )
            })
            .collect();
        for weapon in prepared {
            out.extend(weapon?);
        }
    }
    Ok(out)
}

/// The weapon's prepared entries: one, or with a minimum bleed buildup one per distinct ARC
/// floor (none when no Ash choice and upgrade can reach it).
fn prepare_matching_weapon<'a>(
    weapon_ord: usize,
    weapon: &'a Weapon,
    request: &OptimizeRequest,
    data: &'a GameData,
    index: &'a SearchIndex,
    constraints: Option<CombatConstraints>,
    aow_scratch: &mut Vec<AowChoice<'a>>,
) -> Result<Vec<PreparedWeapon<'a>>, String> {
    if !data.weapon_ar_supported(weapon) {
        return Ok(Vec::new());
    }
    // Reusable evaluators can change stat budgets after preparation.
    if constraints
        .is_some_and(|constraints| !weapon_requirements_can_fit(request, constraints, weapon, 0))
    {
        return Ok(Vec::new());
    }
    let Some(upgrades) = available_upgrades(weapon, request, data) else {
        return Ok(Vec::new());
    };
    let Some(aow_choices) =
        resolve_aow_choices_indexed_scratch(weapon_ord, weapon, request, data, index, aow_scratch)?
    else {
        return Ok(Vec::new());
    };
    let Some(min_bleed) = request.requirements.min_bleed_buildup else {
        return Ok(vec![prepared_entry(
            weapon_ord,
            weapon,
            aow_choices,
            upgrades,
            0,
            index,
            data,
        )]);
    };
    let mut entries = split_by_bleed_floor(
        weapon_ord,
        weapon,
        request,
        index,
        data,
        aow_choices,
        upgrades,
        min_bleed,
    )?;
    if let Some(constraints) = constraints {
        entries.retain(|entry| {
            weapon_requirements_can_fit(request, constraints, weapon, entry.arc_floor)
        });
    }
    Ok(entries)
}

pub(super) fn build_dominated_flags(
    weapon_ord: usize,
    weapon: &Weapon,
    upgrades: &[u8],
    index: &SearchIndex,
    data: &GameData,
) -> DominatedFlags {
    if upgrades.len() <= 1 {
        return DominatedFlags::Bits(0);
    }
    let pair_count = upgrades.len() - 1;
    let is_dom = |pair: &[u8]| {
        if pair[1] == pair[0].saturating_add(1) {
            index.adjacent_upgrade_inputs_dominated(weapon_ord, pair[0])
        } else {
            None
        }
        .unwrap_or_else(|| {
            crate::math::exact::upgrade_inputs_dominated(weapon, pair[0], pair[1], data)
        })
    };
    if pair_count <= 64 {
        let mut bits = 0_u64;
        for (idx, pair) in upgrades.windows(2).enumerate() {
            if is_dom(pair) {
                bits |= 1_u64 << idx;
            }
        }
        DominatedFlags::Bits(bits)
    } else {
        DominatedFlags::Heap(upgrades.windows(2).map(is_dom).collect())
    }
}

fn prepared_entry<'a>(
    weapon_ord: usize,
    weapon: &'a Weapon,
    aow_choices: Vec<AowChoice<'a>>,
    upgrades: UpgradeList,
    arc_floor: u8,
    index: &SearchIndex,
    data: &GameData,
) -> PreparedWeapon<'a> {
    let inputs_dominated_by_next =
        build_dominated_flags(weapon_ord, weapon, &upgrades, index, data);
    PreparedWeapon {
        weapon_ord,
        weapon,
        aow_choices,
        upgrades,
        inputs_dominated_by_next,
        arc_floor,
    }
}

/// Splits a weapon's Ash choices and upgrades into entries that share one ARC floor for
/// `min_bleed`, dropping pairs that cannot reach it. Bleed reads an Ash only through its
/// bleed effect fields, so choices sharing them share every floor; choices keep table
/// order inside an entry, and entries follow first appearance.
#[allow(clippy::too_many_arguments)]
fn split_by_bleed_floor<'a>(
    weapon_ord: usize,
    weapon: &'a Weapon,
    request: &OptimizeRequest,
    index: &SearchIndex,
    data: &GameData,
    aow_choices: Vec<AowChoice<'a>>,
    upgrades: UpgradeList,
    min_bleed: u32,
) -> Result<Vec<PreparedWeapon<'a>>, String> {
    let target = ExactRational::from_integer(BigInt::from(min_bleed));
    let mut floors_by_effect: Vec<([u32; 4], Vec<Option<u8>>)> = Vec::new();
    let mut choice_groups: Vec<(Vec<Option<u8>>, Vec<AowChoice<'a>>)> = Vec::new();
    for choice in aow_choices {
        let effect = bleed_effect_key(&choice);
        let floors = match floors_by_effect.iter().find(|(key, _)| *key == effect) {
            Some((_, floors)) => floors.clone(),
            None => {
                let floors = upgrades
                    .iter()
                    .map(|&upgrade| {
                        bleed_arc_floor(weapon, upgrade, request, data, choice.aow, &target)
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                floors_by_effect.push((effect, floors.clone()));
                floors
            }
        };
        match choice_groups.iter_mut().find(|(group, _)| *group == floors) {
            Some((_, choices)) => choices.push(choice),
            None => choice_groups.push((floors, vec![choice])),
        }
    }
    let mut entries = Vec::new();
    for (floors, choices) in choice_groups {
        let mut distinct: Vec<u8> = Vec::new();
        for floor in floors.iter().flatten() {
            if !distinct.contains(floor) {
                distinct.push(*floor);
            }
        }
        for floor in distinct {
            let entry_upgrades = UpgradeList::from_vec(
                upgrades
                    .iter()
                    .zip(&floors)
                    .filter(|(_, upgrade_floor)| **upgrade_floor == Some(floor))
                    .map(|(upgrade, _)| *upgrade)
                    .collect(),
            );
            entries.push(prepared_entry(
                weapon_ord,
                weapon,
                choices.clone(),
                entry_upgrades,
                floor,
                index,
                data,
            ));
        }
    }
    Ok(entries)
}

/// The lowest ARC whose exact bleed with this Ash and upgrade is at least `target`, or
/// `None` when no ARC reaches it. Bleed reads stats only through ARC's status-curve value
/// and does not decrease as that value rises while the reinforce ARC multiplier is
/// non-negative (see `max_bleed`); with a curve that also does not decrease over ARC, the
/// qualifying ARC values are upward closed and a binary search finds the floor. Otherwise
/// every ARC is evaluated, and a set that is not upward closed is an error rather than a
/// floor that would admit or drop allocations wrongly.
pub(super) fn bleed_arc_floor(
    weapon: &Weapon,
    upgrade: u8,
    request: &OptimizeRequest,
    data: &GameData,
    aow: Option<&Aow>,
    target: &ExactRational,
) -> Result<Option<u8>, String> {
    let mut stats = request.current_stats;
    let mut meets = |arc: u8| -> Result<bool, String> {
        stats.arc = arc;
        Ok(crate::math::exact::exact_bleed(weapon, upgrade, &stats, data, aow)? >= *target)
    };
    let curve = |arc: u8| data.calc_curve_value(weapon.status_curve_ids.blood, u16::from(arc));
    let monotone = data
        .reinforce_level(weapon.reinforce_type, upgrade)
        .is_some_and(|reinforce| reinforce.scaling_mult[STAT_ARC] >= 0.0)
        && (1..=MAX_STAT_VALUE).all(|arc| match (curve(arc - 1), curve(arc)) {
            (Some(lower), Some(upper)) => lower <= upper,
            _ => false,
        });
    if monotone {
        if !meets(MAX_STAT_VALUE)? {
            return Ok(None);
        }
        let (mut low, mut high) = (0_u8, MAX_STAT_VALUE);
        while low < high {
            let middle = low + (high - low) / 2;
            if meets(middle)? {
                high = middle;
            } else {
                low = middle + 1;
            }
        }
        return Ok(Some(low));
    }
    let mut floor = None;
    for arc in 0..=MAX_STAT_VALUE {
        match (meets(arc)?, floor) {
            (true, None) => floor = Some(arc),
            (false, Some(_)) => {
                return Err(format!(
                    "minimum bleed buildup is not exact for {} {} at +{upgrade}: bleed falls as ARC rises",
                    weapon.affinity, weapon.name
                ));
            }
            _ => {}
        }
    }
    Ok(floor)
}

pub(super) fn weapon_matches_request(
    weapon: &Weapon,
    request: &OptimizeRequest,
    data: &GameData,
) -> bool {
    if let Some(lock_weapon) = request.weapon_name.as_deref()
        && !weapon.name.eq_ignore_ascii_case(lock_weapon)
    {
        return false;
    }
    if let Some(lock_affinity) = request.affinity.as_deref()
        && !weapon.affinity.eq_ignore_ascii_case(lock_affinity)
    {
        return false;
    }
    if let Some(type_key) = request.weapon_type_key.as_deref()
        && !weapon_type_matches(weapon, type_key)
    {
        return false;
    }
    if let Some(stance) = request.requirements.stance
        && !stance.is_met_by(weapon)
    {
        return false;
    }
    let reinforcement_matches = match request.somber_filter {
        SomberFilter::All => true,
        SomberFilter::StandardOnly => !weapon.is_somber,
        SomberFilter::SomberOnly => weapon.is_somber,
    };
    if !reinforcement_matches {
        return false;
    }
    if request.filters.is_empty() {
        return true;
    }
    let mut filter_mask = 0_u8;
    for filter in &request.filters {
        filter_mask |= filter_dimension_bit(filter.dimension);
    }
    let has = |dimension: FilterDimension| (filter_mask & filter_dimension_bit(dimension)) != 0;
    let family_ok = !has(FilterDimension::WeaponFamily) || {
        let family_id = weapon.family_filter_id();
        filter_dimension_matches(request, FilterDimension::WeaponFamily, |id| {
            id.eq_ignore_ascii_case(&family_id)
        })
    };
    if !family_ok {
        return false;
    }
    let type_ok = !has(FilterDimension::WeaponType) || {
        let type_id = weapon.type_filter_id();
        filter_dimension_matches(request, FilterDimension::WeaponType, |id| {
            id.eq_ignore_ascii_case(&type_id)
        })
    };
    if !type_ok {
        return false;
    }
    let affinity_ok = !has(FilterDimension::Affinity) || {
        let affinity_id = weapon.affinity_filter_id();
        filter_dimension_matches(request, FilterDimension::Affinity, |id| {
            id.eq_ignore_ascii_case(&affinity_id)
        })
    };
    if !affinity_ok {
        return false;
    }
    let reinforcement_ok = !has(FilterDimension::Reinforcement) || {
        let reinforcement_id = if weapon.is_somber {
            "reinforcement:somber"
        } else {
            "reinforcement:standard"
        };
        filter_dimension_matches(request, FilterDimension::Reinforcement, |id| {
            id.eq_ignore_ascii_case(reinforcement_id)
        })
    };
    if !reinforcement_ok {
        return false;
    }
    if !has(FilterDimension::Coverage) {
        return true;
    }
    filter_dimension_matches(request, FilterDimension::Coverage, |id| {
        id.eq_ignore_ascii_case("coverage:weapon-ar")
            || (data.capabilities.status_buildup && id.eq_ignore_ascii_case("coverage:status"))
            || (data.capabilities.aow_compatibility
                && id.eq_ignore_ascii_case("coverage:aow-compatibility"))
            || (data.capabilities.aow_damage && id.eq_ignore_ascii_case("coverage:aow-damage"))
            || (data.capabilities.aow_routes && id.eq_ignore_ascii_case("coverage:aow-routes"))
    })
}

fn filter_dimension_bit(dimension: FilterDimension) -> u8 {
    match dimension {
        FilterDimension::WeaponFamily => 1 << 0,
        FilterDimension::WeaponType => 1 << 1,
        FilterDimension::Affinity => 1 << 2,
        FilterDimension::Aow => 1 << 3,
        FilterDimension::Reinforcement => 1 << 4,
        FilterDimension::Coverage => 1 << 5,
    }
}

pub(super) fn filter_dimension_matches(
    request: &OptimizeRequest,
    dimension: FilterDimension,
    matches_id: impl Fn(&str) -> bool,
) -> bool {
    if request.filters.is_empty() {
        return true;
    }
    let mut has_include = false;
    let mut include_matches = false;
    for filter in request
        .filters
        .iter()
        .filter(|filter| filter.dimension == dimension)
    {
        match filter.mode {
            FilterMode::Exclude if matches_id(&filter.id) => return false,
            FilterMode::Include => {
                has_include = true;
                include_matches |= matches_id(&filter.id);
            }
            FilterMode::Exclude => {}
        }
    }
    !has_include || include_matches
}

pub(super) fn weapon_type_matches(weapon: &Weapon, type_key: &str) -> bool {
    normalize_weapon_type_display(&weapon.weapon_type_name).eq_ignore_ascii_case(type_key)
        || weapon.weapon_type_name.eq_ignore_ascii_case(type_key)
        || weapon
            .weapon_type_keys
            .split('|')
            .any(|key| key.eq_ignore_ascii_case(type_key))
}

const UPGRADE_LEVELS: [u8; 256] = {
    let mut arr = [0_u8; 256];
    let mut i = 0;
    while i < 256 {
        arr[i] = i as u8;
        i += 1;
    }
    arr
};

#[derive(Clone, Debug)]
pub(super) enum DominatedFlags {
    Bits(u64),
    Heap(Vec<bool>),
}

impl DominatedFlags {
    #[inline]
    pub(super) fn get(&self, idx: usize) -> Option<bool> {
        match self {
            Self::Bits(mask) => (idx < 64).then(|| ((*mask >> idx) & 1) != 0),
            Self::Heap(vec) => vec.get(idx).copied(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum UpgradeList {
    Single([u8; 1]),
    Range { start: u8, len: u8 },
    Many(Vec<u8>),
}

impl UpgradeList {
    pub(super) fn single(level: u8) -> Self {
        Self::Single([level])
    }

    pub(super) fn range(start: u8, len: u8) -> Self {
        debug_assert!(usize::from(start) + usize::from(len) <= UPGRADE_LEVELS.len());
        if len == 1 {
            Self::Single([start])
        } else {
            Self::Range { start, len }
        }
    }

    pub(super) fn from_vec(levels: Vec<u8>) -> Self {
        if levels.len() == 1 {
            return Self::Single([levels[0]]);
        }
        if !levels.is_empty()
            && levels.len() <= usize::from(u8::MAX)
            && levels
                .windows(2)
                .all(|pair| pair[1] == pair[0].saturating_add(1) && pair[1] > pair[0])
        {
            return Self::Range {
                start: levels[0],
                len: levels.len() as u8,
            };
        }
        Self::Many(levels)
    }
}

impl std::ops::Deref for UpgradeList {
    type Target = [u8];

    fn deref(&self) -> &Self::Target {
        match self {
            Self::Single(level) => level.as_slice(),
            Self::Range { start, len } => {
                let s = usize::from(*start);
                &UPGRADE_LEVELS[s..s + usize::from(*len)]
            }
            Self::Many(levels) => levels.as_slice(),
        }
    }
}

impl AsRef<[u8]> for UpgradeList {
    fn as_ref(&self) -> &[u8] {
        self
    }
}

impl PartialEq<Vec<u8>> for UpgradeList {
    fn eq(&self, other: &Vec<u8>) -> bool {
        self.as_ref() == other.as_slice()
    }
}

impl<'a> IntoIterator for &'a UpgradeList {
    type Item = &'a u8;
    type IntoIter = std::slice::Iter<'a, u8>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

pub(super) fn available_upgrades(
    weapon: &Weapon,
    request: &OptimizeRequest,
    data: &GameData,
) -> Option<UpgradeList> {
    let levels = data.reinforce.get(usize::from(weapon.reinforce_type))?;
    if levels.is_empty() {
        return None;
    }

    let cap = request.upgrade_cap(weapon.is_somber, &data.rules);

    if request.exact_upgrade {
        let fixed = cap;
        return data
            .reinforce_level(weapon.reinforce_type, fixed)
            .is_some()
            .then(|| UpgradeList::single(fixed));
    }

    let limit = usize::from(cap).min(levels.len().saturating_sub(1));
    let mut first: Option<u8> = None;
    let mut count = 0_usize;
    let mut contiguous = true;
    for (level, value) in levels.iter().enumerate().take(limit + 1) {
        if value.is_some() {
            if let Some(start) = first {
                if level != usize::from(start) + count {
                    contiguous = false;
                    break;
                }
            } else {
                first = Some(level as u8);
            }
            count += 1;
        }
    }
    let start = first?;
    if contiguous && count <= usize::from(u8::MAX) {
        return Some(UpgradeList::range(start, count as u8));
    }

    let out: Vec<u8> = levels
        .iter()
        .enumerate()
        .take(limit + 1)
        .filter_map(|(level, value)| value.is_some().then_some(level as u8))
        .collect();
    (!out.is_empty()).then(|| UpgradeList::from_vec(out))
}

#[cfg(test)]
fn find_weapon_ord(weapon: &Weapon, data: &GameData) -> usize {
    data.weapons
        .iter()
        .position(|candidate| {
            std::ptr::eq(candidate, weapon) || candidate.weapon_id == weapon.weapon_id
        })
        .expect("weapon must belong to game data")
}

#[cfg(test)]
pub(super) fn resolve_aow_choices<'a>(
    weapon: &'a Weapon,
    request: &OptimizeRequest,
    data: &'a GameData,
) -> Result<Option<Vec<AowChoice<'a>>>, SearchError> {
    let index = data.search_index();
    let weapon_ord = find_weapon_ord(weapon, data);
    Ok(resolve_aow_choices_indexed(
        weapon_ord, weapon, request, data, index,
    )?)
}

fn native_skill_choice_indexed<'a>(
    weapon: &'a Weapon,
    meta: &WeaponIndexMeta,
    prep_meta: &'a crate::search_index::WeaponPrepMeta,
    data: &'a GameData,
) -> Option<AowChoice<'a>> {
    if !meta.native_compatible {
        return None;
    }
    let native_skill_id = meta.native_skill_id?;
    let aow =
        (meta.native_aow_ord != NO_AOW_ORD).then(|| &data.aows[usize::from(meta.native_aow_ord)]);
    let skill_name = weapon
        .native_skill_name
        .as_deref()
        .or_else(|| aow.map(|aow| aow.name.as_str()))
        .or(prep_meta.native_skill_fallback_name.as_deref())
        .filter(|name| !name.is_empty());
    Some(AowChoice {
        no_applied_ash: weapon.affinity.eq_ignore_ascii_case(STANDARD_AFFINITY),
        aow,
        aow_ord: meta.native_aow_ord,
        skill_id: Some(native_skill_id),
        skill_name,
        row_set_id: meta.native_row_set,
    })
}

#[cfg(test)]
pub(super) fn resolve_aow_choices_indexed<'a>(
    weapon_ord: usize,
    weapon: &'a Weapon,
    request: &OptimizeRequest,
    data: &'a GameData,
    index: &'a SearchIndex,
) -> Result<Option<Vec<AowChoice<'a>>>, String> {
    let mut scratch = Vec::new();
    resolve_aow_choices_indexed_scratch(weapon_ord, weapon, request, data, index, &mut scratch)
}

pub(super) fn resolve_aow_choices_indexed_scratch<'a>(
    weapon_ord: usize,
    weapon: &'a Weapon,
    request: &OptimizeRequest,
    data: &'a GameData,
    index: &'a SearchIndex,
    choices: &mut Vec<AowChoice<'a>>,
) -> Result<Option<Vec<AowChoice<'a>>>, String> {
    let meta = index.weapon_meta(weapon_ord);
    let prep_meta = index.weapon_prep_meta(weapon_ord);
    let native = native_skill_choice_indexed(weapon, meta, prep_meta, data);
    let native_skill_id = native.and_then(|choice| choice.skill_id);
    let compat_entries = index.compat_entries_for_weapon(weapon_ord);
    let scores_skill = request.objective.scores_skill();
    let has_override = prep_meta.has_aow_override();

    // Every objective's fixed-stat evaluation scores the chosen Ash's route, and no route
    // with per-hit attack power can be scored yet, so those choices are skipped for every
    // objective instead of failing the whole search.
    choices.clear();
    choices.reserve(compat_entries.len().saturating_add(1));
    if let Some(choice) = native
        && !meta.native_unmodeled
    {
        choices.push(choice);
    }
    if native.is_none() && weapon.affinity.eq_ignore_ascii_case(STANDARD_AFFINITY) {
        choices.push(AowChoice {
            no_applied_ash: true,
            aow: None,
            aow_ord: NO_AOW_ORD,
            skill_id: None,
            skill_name: None,
            row_set_id: NO_ROW_SET,
        });
    }
    for &entry in compat_entries {
        if let Some(choice) = native.filter(|choice| choice.skill_id == Some(entry.aow_id)) {
            if choice.no_applied_ash && !meta.native_unmodeled {
                let mut applied = choice;
                applied.no_applied_ash = false;
                choices.push(applied);
            }
            continue;
        }
        let row_set_id = if !has_override {
            if entry.has_unmodeled_attack_power() {
                continue;
            }
            if scores_skill && (entry.default_row_set == NO_ROW_SET || entry.is_unsupported()) {
                continue;
            }
            entry.default_row_set
        } else {
            let rs_id = index.row_set_for_weapon_aow_ord(
                weapon.weapon_id,
                meta,
                entry.aow_ord,
                entry.aow_id,
            );
            let rs_entry = index.row_set_entry(rs_id);
            if rs_entry.is_some_and(|e| e.has_unmodeled_attack_power) {
                continue;
            }
            if scores_skill && rs_entry.is_none_or(|e| e.has_unsupported_effect) {
                continue;
            }
            rs_id
        };
        let aow = &data.aows[usize::from(entry.aow_ord)];
        choices.push(AowChoice {
            no_applied_ash: false,
            aow: Some(aow),
            aow_ord: entry.aow_ord,
            skill_id: Some(entry.aow_id),
            skill_name: Some(aow.name.as_str()),
            row_set_id,
        });
    }
    if let Some(name) = request.aow_name.as_deref() {
        choices.retain(|choice| {
            choice
                .skill_name
                .is_some_and(|skill| skill.eq_ignore_ascii_case(name))
        });
        if choices.is_empty() {
            let known = data
                .aows
                .iter()
                .any(|aow| aow.name.eq_ignore_ascii_case(name))
                || data.weapons.iter().any(|candidate| {
                    candidate
                        .native_skill_name
                        .as_deref()
                        .is_some_and(|skill| skill.eq_ignore_ascii_case(name))
                        && data.native_skill_compatible_with_weapon(candidate)
                });
            if !known {
                return Err("Ash of War is not available for this profile".to_string());
            }
        }
    }
    let has_filters = !request.filters.is_empty();
    // Validated profiles guarantee unique `aow_id` in `data.aows`, so the only possible
    // duplicate skill is the weapon's own `native_skill_id` (native vs applied Ash).
    let mut emitted_native_skill = false;
    choices.retain(|choice| {
        if scores_skill {
            let Some(entry) = index.row_set_entry(choice.row_set_id) else {
                return false;
            };
            if entry.has_unsupported_effect {
                return false;
            }
        }
        let is_native_id = native_skill_id.is_some() && choice.skill_id == native_skill_id;
        if is_native_id && emitted_native_skill {
            return false;
        }
        if has_filters
            && !filter_dimension_matches(request, FilterDimension::Aow, |id| {
                if id.eq_ignore_ascii_case("aow:none") {
                    choice.no_applied_ash
                } else {
                    choice
                        .skill_id
                        .is_some_and(|skill| id.eq_ignore_ascii_case(&format!("aow:{skill}")))
                }
            })
        {
            return false;
        }
        if is_native_id {
            emitted_native_skill = true;
        }
        true
    });
    if choices.is_empty() {
        return Ok(None);
    }
    let mut out = Vec::with_capacity(choices.len());
    out.extend_from_slice(choices);
    Ok(Some(out))
}

#[cfg(test)]
pub(super) fn native_skill_choice_for_weapon<'a>(
    weapon: &'a Weapon,
    data: &'a GameData,
) -> Option<AowChoice<'a>> {
    let index = data.search_index();
    let weapon_ord = find_weapon_ord(weapon, data);
    native_skill_choice_indexed(
        weapon,
        index.weapon_meta(weapon_ord),
        index.weapon_prep_meta(weapon_ord),
        data,
    )
}

pub(super) fn select_aow_attack_rows<'a>(
    aow_id: u16,
    weapon: &Weapon,
    data: &'a GameData,
) -> Vec<&'a AowAttackRow> {
    let rows = data.aow_attack_rows(aow_id);
    if let Some(override_variant) = data.aow_weapon_override(aow_id, weapon.weapon_id) {
        return rows
            .iter()
            .filter(|row| row.variant_weapon_type == override_variant)
            .collect();
    }
    select_attack_rows(rows, weapon)
}

pub(super) fn select_attack_rows<'a>(
    rows: &'a [AowAttackRow],
    weapon: &Weapon,
) -> Vec<&'a AowAttackRow> {
    if rows.is_empty() {
        return Vec::new();
    }

    let matched_rows: Vec<&AowAttackRow> = rows
        .iter()
        .filter(|row| {
            !row.variant_weapon_type.is_empty()
                && variant_weapon_type_matches(&row.variant_weapon_type, &weapon.weapon_type_name)
        })
        .collect();
    if !matched_rows.is_empty() {
        return matched_rows;
    }

    let generic_rows: Vec<&AowAttackRow> = rows
        .iter()
        .filter(|row| row.variant_weapon_type.is_empty())
        .collect();
    if !generic_rows.is_empty() {
        return generic_rows;
    }

    let placeholder_rows: Vec<&AowAttackRow> = rows
        .iter()
        .filter(|row| is_placeholder_variant(&row.variant_weapon_type))
        .collect();
    if placeholder_rows.is_empty() {
        return Vec::new();
    }

    let mut seen = HashSet::new();
    let mut deduped = Vec::new();
    for row in placeholder_rows {
        let key = raw_name_without_variant_prefix(&row.raw_name).to_ascii_lowercase();
        if seen.insert(key) {
            deduped.push(row);
        }
    }
    deduped
}

pub(super) fn variant_weapon_type_matches(variant: &str, weapon_type_name: &str) -> bool {
    if variant.is_empty() {
        return false;
    }
    normalize_type_token(variant) == normalize_type_token(weapon_type_name)
}

pub(super) fn normalize_type_token(value: &str) -> String {
    let mut normalized = value
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .collect::<String>()
        .to_ascii_lowercase();
    normalized = match normalized.as_str() {
        "backhandblade" => "reversehandblade".to_string(),
        "greatspear" => "heavyspear".to_string(),
        "reaper" => "scythe".to_string(),
        _ => normalized,
    };
    normalized
}

pub(super) fn is_placeholder_variant(variant: &str) -> bool {
    let normalized = normalize_type_token(variant);
    normalized.starts_with("var")
        && normalized.get(3..).is_some_and(|suffix| {
            !suffix.is_empty() && suffix.chars().all(|ch| ch.is_ascii_digit())
        })
}

pub(super) fn raw_name_without_variant_prefix(raw_name: &str) -> &str {
    if let Some(remainder) = raw_name
        .strip_prefix('[')
        .and_then(|tail| tail.split_once(']').map(|(_, remainder)| remainder.trim()))
    {
        return remainder;
    }
    raw_name
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) struct RelevantStatSearch {
    pub(super) mins: [u8; COMBAT_STAT_COUNT],
    pub(super) maxs: [u8; COMBAT_STAT_COUNT],
    pub(super) active: [bool; COMBAT_STAT_COUNT],
    pub(super) remaining_free: u16,
    pub(super) candidate_count: u64,
}

pub(super) fn relevant_stat_search(
    request: &OptimizeRequest,
    data: &GameData,
    constraints: CombatConstraints,
    prepared: &PreparedWeapon<'_>,
    aow_choice: &AowChoice<'_>,
) -> Option<RelevantStatSearch> {
    let index = data.search_index();
    let active = active_stats_for_choice_indexed(prepared, aow_choice, data, index);
    RelevantStatSearch::new(request, constraints, prepared, active)
}

impl RelevantStatSearch {
    pub(super) fn shape(&self) -> DpSearchShape {
        DpSearchShape {
            mins: self.mins,
            maxs: self.maxs,
            active: self.active,
        }
    }

    pub(super) fn new(
        request: &OptimizeRequest,
        constraints: CombatConstraints,
        prepared: &PreparedWeapon<'_>,
        active: [bool; COMBAT_STAT_COUNT],
    ) -> Option<Self> {
        let mut mins = constraints.mins;
        let maxs = constraints.maxs;
        let mut remaining_free = constraints.remaining_free;
        let requirement_mins =
            weapon_requirement_mins(request, prepared.weapon, prepared.arc_floor);
        for idx in 0..COMBAT_STAT_COUNT {
            if requirement_mins[idx] > maxs[idx] {
                return None;
            }
            if requirement_mins[idx] > mins[idx] {
                let raise = u16::from(requirement_mins[idx] - mins[idx]);
                if raise > remaining_free {
                    return None;
                }
                mins[idx] = requirement_mins[idx];
                remaining_free -= raise;
            }
        }

        let candidate_count = crate::optimizer::counting::count_relevant_distributions(
            &mins,
            &maxs,
            &active,
            remaining_free,
        );
        (candidate_count > 0).then_some(Self {
            mins,
            maxs,
            active,
            remaining_free,
            candidate_count,
        })
    }

    pub(super) fn visit<F>(&self, current: &mut [u8; COMBAT_STAT_COUNT], mut visitor: F)
    where
        F: FnMut(&[u8; COMBAT_STAT_COUNT]) -> bool,
    {
        visit_relevant_stat_candidates_inner(0, self.remaining_free, self, current, &mut visitor);
    }

    pub(super) fn inactive_capacity(&self) -> u16 {
        (0..COMBAT_STAT_COUNT)
            .filter(|idx| !self.active[*idx])
            .map(|idx| u16::from(self.maxs[idx] - self.mins[idx]))
            .sum()
    }

    pub(super) fn min_active_spend(&self) -> u16 {
        self.remaining_free.saturating_sub(self.inactive_capacity())
    }

    pub(super) fn max_active_spend(&self) -> u16 {
        let active_capacity: u16 = (0..COMBAT_STAT_COUNT)
            .filter(|idx| self.active[*idx])
            .map(|idx| u16::from(self.maxs[idx] - self.mins[idx]))
            .sum();
        self.remaining_free.min(active_capacity)
    }
}

pub(super) fn visit_relevant_stat_candidates_inner<F>(
    idx: usize,
    remaining_free: u16,
    search: &RelevantStatSearch,
    current: &mut [u8; COMBAT_STAT_COUNT],
    visitor: &mut F,
) -> bool
where
    F: FnMut(&[u8; COMBAT_STAT_COUNT]) -> bool,
{
    if idx == COMBAT_STAT_COUNT {
        if remaining_free > search.inactive_capacity() {
            return true;
        }
        let mut filled = *current;
        fill_inactive_stats(search, &mut filled, remaining_free);
        return visitor(&filled);
    }

    if !search.active[idx] {
        current[idx] = search.mins[idx];
        return visit_relevant_stat_candidates_inner(
            idx + 1,
            remaining_free,
            search,
            current,
            visitor,
        );
    }

    let cap = u16::from(search.maxs[idx] - search.mins[idx]).min(remaining_free);
    for add in 0..=cap {
        current[idx] = search.mins[idx] + (add as u8);
        if !visit_relevant_stat_candidates_inner(
            idx + 1,
            remaining_free - add,
            search,
            current,
            visitor,
        ) {
            current[idx] = search.mins[idx];
            return false;
        }
    }
    current[idx] = search.mins[idx];
    true
}

#[allow(clippy::needless_range_loop)]
pub(super) fn fill_inactive_stats(
    search: &RelevantStatSearch,
    current: &mut [u8; COMBAT_STAT_COUNT],
    mut remaining_free: u16,
) {
    for idx in 0..COMBAT_STAT_COUNT {
        if search.active[idx] {
            continue;
        }
        let later_capacity: u16 = ((idx + 1)..COMBAT_STAT_COUNT)
            .filter(|later| !search.active[*later])
            .map(|later| u16::from(search.maxs[later] - search.mins[later]))
            .sum();
        let cap = u16::from(search.maxs[idx] - search.mins[idx]).min(remaining_free);
        let add = remaining_free.saturating_sub(later_capacity).min(cap);
        current[idx] = search.mins[idx] + (add as u8);
        remaining_free -= add;
    }
}

pub(super) fn weapon_requirements_can_fit(
    request: &OptimizeRequest,
    constraints: CombatConstraints,
    weapon: &Weapon,
    arc_floor: u8,
) -> bool {
    let requirement_mins = weapon_requirement_mins(request, weapon, arc_floor);
    let mut remaining_free = constraints.remaining_free;
    let mut capacity = 0_u16;
    for (idx, &requirement_min) in requirement_mins.iter().enumerate() {
        if requirement_min > constraints.maxs[idx] {
            return false;
        }
        let minimum = constraints.mins[idx].max(requirement_min);
        let raise = u16::from(minimum - constraints.mins[idx]);
        if raise > remaining_free {
            return false;
        }
        remaining_free -= raise;
        capacity = capacity.saturating_add(u16::from(constraints.maxs[idx] - minimum));
    }
    remaining_free <= capacity
}

/// Stat minima a weapon imposes: its requirements, and `arc_floor` for a minimum bleed.
pub(super) fn weapon_requirement_mins(
    request: &OptimizeRequest,
    weapon: &Weapon,
    arc_floor: u8,
) -> [u8; COMBAT_STAT_COUNT] {
    std::array::from_fn(|idx| {
        if idx == STAT_STR {
            minimum_str_for_requirement(
                weapon.requirements[STAT_STR],
                weapon_uses_two_handing(request, weapon),
                weapon.disable_two_hand_bonus,
            )
        } else if idx == STAT_ARC {
            weapon.requirements[idx].max(arc_floor)
        } else {
            weapon.requirements[idx]
        }
    })
}

pub(super) fn weapon_can_scale_bleed(prepared: &PreparedWeapon<'_>, data: &GameData) -> bool {
    let arc_scaling = prepared.weapon.scaling[STAT_ARC];
    if !data.rules.status_buildup_scales || arc_scaling <= 0.0 || arc_scaling.is_nan() {
        return false;
    }
    prepared.upgrades.iter().any(|upgrade| {
        let mut source = data.weapon_passive(prepared.weapon.weapon_id);
        if let Some(overlay) = data.weapon_passive_overlay(prepared.weapon.weapon_id, *upgrade) {
            crate::math::merge_status_value(
                &mut source.buildup.bleed,
                &mut source.correction_flags.bleed,
                overlay.buildup.bleed,
                overlay.correction_flags.bleed,
            );
        }
        bleed_source_stat_can_scale(source, prepared.weapon, STAT_ARC)
    })
}

pub(super) fn active_stats_for_choice_indexed(
    prepared: &PreparedWeapon<'_>,
    aow_choice: &AowChoice<'_>,
    data: &GameData,
    index: &SearchIndex,
) -> [bool; COMBAT_STAT_COUNT] {
    let weapon_desc = index
        .weapon_prep_meta(prepared.weapon_ord)
        .weapon_record_desc;
    let weapon_bleed = index
        .weapon_can_scale_bleed_fast(prepared.weapon_ord, &prepared.upgrades)
        .unwrap_or_else(|| weapon_can_scale_bleed(prepared, data));
    let base_mask = weapon_desc.ar_active_mask | if weapon_bleed { 1_u8 << STAT_ARC } else { 0 };
    let active_mask = index.active_mask_for_choice(
        &weapon_desc,
        &prepared.weapon.scaling,
        base_mask,
        weapon_bleed,
        aow_choice.aow_ord,
        aow_choice.row_set_id,
        data,
    );
    crate::search_index::mask_to_bools(active_mask)
}

#[cfg(test)]
pub(super) fn active_stats_for_choice(
    prepared: &PreparedWeapon<'_>,
    aow_choice: &AowChoice<'_>,
    data: &GameData,
) -> [bool; COMBAT_STAT_COUNT] {
    active_stats_for_choice_indexed(prepared, aow_choice, data, data.search_index())
}

#[cfg(test)]
pub(super) fn attack_row_stat_can_increase_damage(
    weapon: &Weapon,
    row: &AowAttackRow,
    data: &GameData,
    stat_idx: usize,
) -> bool {
    attack_row_damage_pairs(weapon, row, data).any(|(override_id, damage_type)| {
        damage_type_stat_can_scale(weapon, data, stat_idx, damage_type, override_id)
    })
}

/// The element override and damage types through which a row's damage can scale.
#[cfg(test)]
fn attack_row_damage_pairs<'r>(
    weapon: &'r Weapon,
    row: &'r AowAttackRow,
    data: &GameData,
) -> impl Iterator<Item = (Option<usize>, DamageType)> + 'r {
    let scales = !row.is_lacking_fp && row.is_damaging() && !row.has_fixed_damage(&data.profile_id);
    DamageType::ALL
        .iter()
        .filter(move |damage_type| {
            let damage_idx = damage_type.as_index();
            scales
                && (weapon.base[damage_idx] > 0.0 && row.motion_values[damage_idx] > 0.0
                    || row.uses_fixed_attack_base() && row.attack_base[damage_idx] > 0.0)
        })
        .map(move |damage_type| (row.overwrite_attack_element_correct_id, *damage_type))
}

#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn stat_can_increase_bleed_for_choice(
    prepared: &PreparedWeapon<'_>,
    aow_choice: &AowChoice<'_>,
    data: &GameData,
    stat_idx: usize,
) -> bool {
    let arc_scaling = prepared.weapon.scaling[STAT_ARC];
    if stat_idx != STAT_ARC
        || !data.rules.status_buildup_scales
        || arc_scaling <= 0.0
        || arc_scaling.is_nan()
    {
        return false;
    }

    weapon_can_scale_bleed(prepared, data)
        || aow_choice.aow.is_some_and(|aow| {
            bleed_source_stat_can_scale(aow_status_source(aow), prepared.weapon, stat_idx)
        })
}

pub(super) fn aow_status_source(aow: &Aow) -> StatusEffectSource {
    StatusEffectSource {
        buildup: aow.scaling_status_add,
        correction_flags: aow.scaling_status_flags,
    }
}

pub(super) fn bleed_source_stat_can_scale(
    source: StatusEffectSource,
    weapon: &Weapon,
    stat_idx: usize,
) -> bool {
    if stat_idx != STAT_ARC || weapon.scaling[stat_idx] <= 0.0 {
        return false;
    }
    status_value_can_scale(source.buildup.bleed, source.correction_flags.bleed)
}

pub(super) fn status_value_can_scale(value: f32, flag: Option<bool>) -> bool {
    value > 0.0 && crate::math::uses_status_correction(flag)
}

pub(super) fn minimum_str_for_requirement(
    requirement: u8,
    two_handing: bool,
    disable_two_hand_bonus: bool,
) -> u8 {
    if !two_handing || disable_two_hand_bonus {
        return requirement;
    }
    for candidate in 0..=requirement {
        if effective_str(candidate, true, false) >= u16::from(requirement) {
            return candidate;
        }
    }
    requirement
}

#[cfg(test)]
pub(super) fn weapon_stat_can_increase_ar(
    weapon: &Weapon,
    data: &GameData,
    stat_idx: usize,
) -> bool {
    DamageType::ALL.iter().any(|damage_type| {
        weapon.base[damage_type.as_index()] > 0.0
            && damage_type_stat_can_scale(weapon, data, stat_idx, *damage_type, None)
    })
}

#[cfg(test)]
pub(super) fn damage_type_stat_can_scale(
    weapon: &Weapon,
    data: &GameData,
    stat_idx: usize,
    damage_type: DamageType,
    override_id: Option<usize>,
) -> bool {
    let id = override_id.unwrap_or(weapon.attack_element_correct_id);
    let damage_idx = damage_type.as_index();
    let record = match (data.attack_element_ext(id), override_id) {
        (Some(ext), _) => crate::math::correction::Record::Ext(ext),
        (None, Some(_)) => return false,
        (None, None) => match data.attack_element(id) {
            Some(plain) => crate::math::correction::Record::Plain(plain),
            // Loading rejects a weapon without its record; counting the stat keeps the
            // active-stat selection a superset.
            None => return weapon.scaling[stat_idx] > 0.0,
        },
    };
    record.scales(stat_idx, damage_idx)
        && record.ar_scaling(weapon.scaling[stat_idx], stat_idx, damage_idx) > 0.0
}

#[cfg(test)]
#[allow(clippy::needless_range_loop)]
pub(super) fn count_stat_candidates(constraints: CombatConstraints) -> u64 {
    let mut caps = [0_u8; COMBAT_STAT_COUNT];
    for idx in 0..COMBAT_STAT_COUNT {
        caps[idx] = constraints.maxs[idx] - constraints.mins[idx];
    }
    let mut memo: HashMap<(usize, u16), u64> = HashMap::new();
    count_distributions(&caps, 0, constraints.remaining_free, &mut memo)
}

#[cfg(test)]
pub(super) fn count_distributions(
    caps: &[u8; COMBAT_STAT_COUNT],
    idx: usize,
    remaining: u16,
    memo: &mut HashMap<(usize, u16), u64>,
) -> u64 {
    if idx == COMBAT_STAT_COUNT {
        return if remaining == 0 { 1 } else { 0 };
    }
    if let Some(value) = memo.get(&(idx, remaining)) {
        return *value;
    }

    let mut total = 0_u64;
    let max_add = u16::from(caps[idx]).min(remaining);
    for add in 0..=max_add {
        total = total.saturating_add(count_distributions(caps, idx + 1, remaining - add, memo));
    }
    memo.insert((idx, remaining), total);
    total
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{
        AttackElementCorrect, DataCapabilities, DataRules, DisplayPoiseDamage,
        PhysicalAttackAttribute, ReinforceLevel, STANCE_MOVE_COUNT, StaminaCostMode,
        StatusCorrectionFlags, StatusCurveIds,
    };

    fn make_weapon(weapon_id: u32, affinity: &str, native_skill_id: Option<u16>) -> Weapon {
        Weapon {
            weapon_id,
            name: format!("Weapon {weapon_id}"),
            affinity: affinity.into(),
            native_skill_id,
            native_skill_name: native_skill_id.map(|_| "Test Skill".into()),
            weapon_type_id: 1,
            weapon_type_name: "Straight Sword".into(),
            weapon_type_keys: "straight_sword".into(),
            weight: 1.0,
            base_poise: 1.0,
            critical_damage_percent: 100,
            stamina_consumption_rate: 1.0,
            move_count: 1,
            one_handed_poise: DisplayPoiseDamage::default(),
            two_handed_poise: DisplayPoiseDamage::default(),
            one_handed_stance: [None; STANCE_MOVE_COUNT],
            two_handed_stance: [None; STANCE_MOVE_COUNT],
            physical_attributes: [
                PhysicalAttackAttribute::Standard,
                PhysicalAttackAttribute::Standard,
            ],
            base: [100.0, 0.0, 0.0, 0.0, 0.0],
            scaling: [0.0; COMBAT_STAT_COUNT],
            requirements: [0; COMBAT_STAT_COUNT],
            reinforce_type: 0,
            attack_element_correct_id: 0,
            damage_curve_ids: [0; crate::model::DAMAGE_TYPE_COUNT],
            status_curve_ids: StatusCurveIds {
                poison: 0,
                blood: 0,
                sleep: 0,
                madness: 0,
            },
            can_change_aow: true,
            is_somber: false,
            disable_two_hand_bonus: false,
        }
    }

    fn make_row(aow_id: u16, sheet_row: u16, variant: &str) -> AowAttackRow {
        AowAttackRow {
            sheet_row,
            aow_id,
            aow_name: "Test Skill".into(),
            raw_name: format!("Hit {sheet_row}"),
            variant_weapon_type: variant.into(),
            hit_order: 0,
            is_lacking_fp: false,
            atk_id: u32::from(sheet_row),
            overwrite_attack_element_correct_id: None,
            is_disable_both_hands_bonus: false,
            is_add_base_atk: false,
            is_arrow_attack: false,
            is_bullet_attack: false,
            is_throw_attack: false,
            physical_attack_attribute: PhysicalAttackAttribute::Standard,
            motion_values: [100.0, 0.0, 0.0, 0.0, 0.0],
            attack_base: [0.0; crate::model::DAMAGE_TYPE_COUNT],
            status_mv: 0.0,
            weapon_buff_mv: 0.0,
            poise_mv: 0.0,
            poise_base: 0.0,
            stamina_cost: 0.0,
            stamina_cost_mode: StaminaCostMode::WeaponScaled,
        }
    }

    fn make_data(weapons: Vec<Weapon>, overrides: Vec<((u16, u32), &str)>) -> GameData {
        let aow = Aow {
            aow_id: 200,
            name: "Test Skill".into(),
            bleed_buildup_add: 0.0,
            frost_buildup_add: 0.0,
            poison_buildup_add: 0.0,
            scarlet_rot_buildup_add: 0.0,
            valid_weapon_types: "straight_sword".into(),
            valid_affinities: "Standard|Heavy".into(),
            buff_attack_power: [0.0; crate::model::DAMAGE_TYPE_COUNT],
            scaling_status_add: StatusBuildup::default(),
            scaling_status_flags: StatusCorrectionFlags::default(),
            persistent_weapon_status_add: StatusBuildup::default(),
            persistent_on_hit_status_add: StatusBuildup::default(),
            buff_activation_action_id: None,
            buff_exact: OnceLock::new(),
        };
        let aow_weapon_overrides: HashMap<(u16, u32), String> = overrides
            .iter()
            .map(|&(key, variant)| (key, variant.into()))
            .collect();
        let aow_override_weapons: HashSet<u32> = overrides.iter().map(|&((_, id), _)| id).collect();
        GameData {
            dataset_version: "test".into(),
            model_version: "test".into(),
            profile_id: "test".into(),
            profile_display_name: "Test".into(),
            capabilities: DataCapabilities {
                weapon_ar: true,
                weapon_ar_for_ammunition: true,
                class_budget: false,
                status_buildup: false,
                weapon_passives: false,
                aow_compatibility: true,
                aow_damage: true,
                aow_routes: false,
            },
            rules: DataRules {
                standard_max_upgrade: 25,
                somber_max_upgrade: 10,
                separate_upgrade_caps: true,
                scadutree_scaling: false,
                zero_attack_element_uses_weapon_scaling: false,
                extended_scaling_grades: false,
                status_buildup_scales: false,
            },
            weapons,
            reinforce: vec![vec![Some(ReinforceLevel {
                damage_mult: [1.0; crate::model::DAMAGE_TYPE_COUNT],
                scaling_mult: [1.0; COMBAT_STAT_COUNT],
                base_attack_mult: 1.0,
            })]],
            calc_correct: vec![Some(vec![Some(0.0); 149])],
            calc_curve_meta: vec![None],
            attack_element_correct: vec![(
                0,
                AttackElementCorrect {
                    scales: [[false; crate::model::DAMAGE_TYPE_COUNT]; COMBAT_STAT_COUNT],
                },
            )],
            attack_element_correct_ext: HashMap::new(),
            aows: vec![aow],
            aow_attack_rows: HashMap::from([(
                200,
                vec![
                    make_row(200, 1, ""),
                    make_row(200, 2, "Straight Sword"),
                    make_row(200, 3, "Greatsword"),
                ],
            )]),
            aow_weapon_overrides,
            aow_override_weapons,
            native_skill_attack_rows: HashMap::new(),
            aow_route_assignments: HashMap::new(),
            aow_effects: HashMap::new(),
            weapon_passives: HashMap::new(),
            weapon_passive_overlays: HashMap::new(),
            starting_classes: Vec::new(),
            search_index: Default::default(),
        }
    }

    fn base_request() -> OptimizeRequest {
        OptimizeRequest {
            class_name: crate::math::CUSTOM_STATS_CLASS_NAME.into(),
            character_level: 1,
            current_stats: Stats {
                vig: 10,
                mnd: 10,
                end: 10,
                str: 10,
                dex: 10,
                int: 10,
                fai: 10,
                arc: 10,
            },
            min_combat_stats: [0; COMBAT_STAT_COUNT],
            locked_combat_stats: [None; COMBAT_STAT_COUNT],
            standard_max_upgrade: 0,
            somber_max_upgrade: 0,
            exact_upgrade: true,
            two_handing: false,
            dlc_scaling: false,
            scadutree_level: 0,
            weapon_name: None,
            affinity: None,
            aow_name: None,
            weapon_type_key: None,
            somber_filter: SomberFilter::All,
            filters: Vec::new(),
            result_grouping: ResultGrouping::Automatic,
            objective: OptimizeObjective::MaxAr,
            top_k: 5,
            requirements: SearchRequirements::default(),
        }
    }

    #[test]
    fn select_aow_attack_rows_honors_variant_and_explicit_generic_overrides() {
        let normal = make_weapon(1, "Standard", None);
        let gs_override = make_weapon(2, "Standard", None);
        let generic_override = make_weapon(3, "Standard", None);
        let data = make_data(
            vec![
                normal.clone(),
                gs_override.clone(),
                generic_override.clone(),
            ],
            vec![((200, 2), "Greatsword"), ((200, 3), "")],
        );

        let normal_rows: Vec<u16> = select_aow_attack_rows(200, &normal, &data)
            .into_iter()
            .map(|row| row.sheet_row)
            .collect();
        assert_eq!(normal_rows, vec![2]);

        let gs_rows: Vec<u16> = select_aow_attack_rows(200, &gs_override, &data)
            .into_iter()
            .map(|row| row.sheet_row)
            .collect();
        assert_eq!(gs_rows, vec![3]);

        // Explicit "" override must select untyped row 1 and must NOT fall through to Straight Sword row 2.
        let generic_rows: Vec<u16> = select_aow_attack_rows(200, &generic_override, &data)
            .into_iter()
            .map(|row| row.sheet_row)
            .collect();
        assert_eq!(generic_rows, vec![1]);
    }

    #[test]
    fn search_index_shares_row_sets_for_non_overridden_and_same_variant_weapons() {
        let normal_a = make_weapon(1, "Standard", None);
        let normal_b = make_weapon(2, "Standard", None);
        let override_std = make_weapon(3, "Standard", None);
        let override_heavy = make_weapon(4, "Heavy", None);
        let data = make_data(
            vec![
                normal_a.clone(),
                normal_b.clone(),
                override_std.clone(),
                override_heavy.clone(),
            ],
            vec![((200, 3), "Greatsword"), ((200, 4), "Greatsword")],
        );

        let index = data.search_index();
        assert!(!index.weapon_meta(0).has_overrides);
        assert!(!index.weapon_meta(1).has_overrides);
        assert!(index.weapon_meta(2).has_overrides);
        assert!(index.weapon_meta(3).has_overrides);

        let request = base_request();
        let choices_std = resolve_aow_choices_indexed(2, &override_std, &request, &data, index)
            .unwrap()
            .unwrap();
        let choices_heavy = resolve_aow_choices_indexed(3, &override_heavy, &request, &data, index)
            .unwrap()
            .unwrap();
        let std_choice = choices_std
            .iter()
            .find(|choice| choice.skill_id == Some(200))
            .unwrap();
        let heavy_choice = choices_heavy
            .iter()
            .find(|choice| choice.skill_id == Some(200))
            .unwrap();
        assert_eq!(std_choice.row_set_id, heavy_choice.row_set_id);
        assert_eq!(
            index.row_set_rows(std_choice.row_set_id, &data)[0].sheet_row,
            3
        );
    }

    #[test]
    fn native_skill_fallback_honors_aow_weapon_overrides() {
        let weapon_default = make_weapon(1, "Standard", Some(200));
        let weapon_gs = make_weapon(2, "Standard", Some(200));
        let weapon_generic = make_weapon(3, "Standard", Some(200));
        let data = make_data(
            vec![
                weapon_default.clone(),
                weapon_gs.clone(),
                weapon_generic.clone(),
            ],
            vec![((200, 2), "Greatsword"), ((200, 3), "")],
        );

        let index = data.search_index();
        let default_choice = native_skill_choice_indexed(
            &weapon_default,
            index.weapon_meta(0),
            index.weapon_prep_meta(0),
            &data,
        )
        .expect("default native choice");
        let gs_choice = native_skill_choice_indexed(
            &weapon_gs,
            index.weapon_meta(1),
            index.weapon_prep_meta(1),
            &data,
        )
        .expect("gs native choice");
        let generic_choice = native_skill_choice_indexed(
            &weapon_generic,
            index.weapon_meta(2),
            index.weapon_prep_meta(2),
            &data,
        )
        .expect("generic native choice");

        assert_eq!(
            index
                .row_set_rows(default_choice.row_set_id, &data)
                .iter()
                .map(|r| r.sheet_row)
                .collect::<Vec<_>>(),
            vec![2]
        );
        assert_eq!(
            index
                .row_set_rows(gs_choice.row_set_id, &data)
                .iter()
                .map(|r| r.sheet_row)
                .collect::<Vec<_>>(),
            vec![3]
        );
        assert_eq!(
            index
                .row_set_rows(generic_choice.row_set_id, &data)
                .iter()
                .map(|r| r.sheet_row)
                .collect::<Vec<_>>(),
            vec![1]
        );
    }

    #[test]
    fn search_index_isolates_overridden_weapons_with_identical_class_and_affinity() {
        let weapon_gs = make_weapon(1, "Standard", None);
        let weapon_generic = make_weapon(2, "Standard", None);
        let weapon_other_ash = make_weapon(3, "Standard", None);
        let mut data = make_data(
            vec![
                weapon_gs.clone(),
                weapon_generic.clone(),
                weapon_other_ash.clone(),
            ],
            vec![
                ((200, 1), "Greatsword"),
                ((200, 2), ""),
                ((201, 3), "Greatsword"),
            ],
        );
        let mut ash_201 = data.aows[0].clone();
        ash_201.aow_id = 201;
        ash_201.name = "Second Skill".into();
        data.aows.push(ash_201);
        data.aow_attack_rows.insert(
            201,
            vec![make_row(201, 10, ""), make_row(201, 11, "Greatsword")],
        );

        let request = base_request();
        let index = data.search_index();
        let row_for = |weapon_idx: usize, skill_id: u16| -> Vec<u16> {
            let choice = resolve_aow_choices_indexed(
                weapon_idx,
                &data.weapons[weapon_idx],
                &request,
                &data,
                index,
            )
            .unwrap()
            .unwrap()
            .into_iter()
            .find(|choice| choice.skill_id == Some(skill_id))
            .expect("expected ash choice");
            index
                .row_set_rows(choice.row_set_id, &data)
                .iter()
                .map(|r| r.sheet_row)
                .collect()
        };

        assert_eq!(row_for(0, 200), vec![3]);
        assert_eq!(row_for(1, 200), vec![1]);
        assert_eq!(row_for(2, 200), vec![2]);
        assert_eq!(row_for(2, 201), vec![11]);
    }

    #[test]
    fn native_skill_with_exact_rows_takes_precedence_over_transferable_override_without_duplicate()
    {
        let mut weapon = make_weapon(7, "Standard", Some(200));
        weapon.can_change_aow = true;
        let mut data = make_data(vec![weapon.clone()], vec![((200, 7), "Greatsword")]);
        data.native_skill_attack_rows
            .insert(7, vec![make_row(200, 99, "")]);

        let request = base_request();
        let index = data.search_index();
        let native_choice = native_skill_choice_indexed(
            &weapon,
            index.weapon_meta(0),
            index.weapon_prep_meta(0),
            &data,
        )
        .expect("native choice");
        assert_eq!(
            index
                .row_set_rows(native_choice.row_set_id, &data)
                .iter()
                .map(|r| r.sheet_row)
                .collect::<Vec<_>>(),
            vec![99]
        );

        let choices = resolve_aow_choices_indexed(0, &weapon, &request, &data, index)
            .unwrap()
            .unwrap();
        let matching: Vec<_> = choices
            .iter()
            .filter(|choice| choice.skill_id == Some(200))
            .collect();
        assert_eq!(matching.len(), 1);
        assert_eq!(
            index
                .row_set_rows(matching[0].row_set_id, &data)
                .iter()
                .map(|r| r.sheet_row)
                .collect::<Vec<_>>(),
            vec![99]
        );
    }

    #[test]
    fn upgrade_list_single_and_many_match_vec_semantics() {
        let single = UpgradeList::single(25);
        assert!(matches!(single, UpgradeList::Single([25])));
        assert_eq!(single.len(), 1);
        assert_eq!(single[0], 25);
        assert_eq!(single, vec![25]);
        assert!(single.contains(&25));
        assert_eq!(single.last(), Some(&25));

        let single_from_vec = UpgradeList::from_vec(vec![10]);
        assert!(matches!(single_from_vec, UpgradeList::Single([10])));
        assert_eq!(single_from_vec, vec![10]);

        let many = UpgradeList::from_vec(vec![0, 3, 6]);
        assert!(matches!(many, UpgradeList::Many(_)));
        assert_eq!(many.len(), 3);
        assert_eq!(many, vec![0, 3, 6]);
        assert_eq!(
            (&many).into_iter().copied().collect::<Vec<_>>(),
            vec![0, 3, 6]
        );

        let range = UpgradeList::from_vec((0..=25).collect());
        assert!(matches!(range, UpgradeList::Range { start: 0, len: 26 }));
        assert_eq!(range.len(), 26);
        assert_eq!(range[0], 0);
        assert_eq!(range[25], 25);
        assert_eq!(range, (0..=25).collect::<Vec<_>>());
    }
}
