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

// Weapons each Rayon thread prepares between cancellation checks. Scaling the chunk with the
// pool keeps one chunk to a few milliseconds of wall time on any thread count, far inside the
// 250 ms cancellation target, while large pools still get enough work per barrier.
pub(super) const PREPARE_WEAPONS_PER_THREAD: usize = 64;

pub(super) fn prepare_weapon_chunk() -> usize {
    PREPARE_WEAPONS_PER_THREAD * rayon::current_num_threads()
}

pub(super) fn prepare_weapons_with_cancel<'a>(
    request: &OptimizeRequest,
    data: &'a GameData,
    constraints: Option<CombatConstraints>,
    should_continue: &mut dyn FnMut() -> bool,
) -> Result<Vec<PreparedWeapon<'a>>, SearchError> {
    // Each weapon prepares independently, so chunks run in parallel. Results keep weapon
    // order and the first error by weapon order wins, exactly as a serial pass would.
    let matching_weapons: Vec<&'a Weapon> = data
        .weapons
        .iter()
        .filter(|weapon| weapon_matches_request(weapon, request, data))
        .collect();
    let templates = ash_templates(
        matching_weapons.iter().copied(),
        request,
        data,
        should_continue,
    )?;
    let mut out = Vec::new();
    for chunk in matching_weapons.chunks(prepare_weapon_chunk()) {
        if !should_continue() {
            return Err(SearchError::Cancelled);
        }
        let prepared: Vec<Result<Vec<PreparedWeapon<'a>>, String>> = chunk
            .par_iter()
            .map(|weapon| prepare_matching_weapon(weapon, request, data, constraints, &templates))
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
    weapon: &'a Weapon,
    request: &OptimizeRequest,
    data: &'a GameData,
    constraints: Option<CombatConstraints>,
    templates: &AshTemplates<'a>,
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
    let Some(aow_choices) = resolve_aow_choices_cached(weapon, request, data, templates)? else {
        return Ok(Vec::new());
    };
    let Some(min_bleed) = request.requirements.min_bleed_buildup else {
        return Ok(vec![prepared_entry(weapon, aow_choices, upgrades, 0, data)]);
    };
    let mut entries =
        split_by_bleed_floor(weapon, request, data, aow_choices, upgrades, min_bleed)?;
    if let Some(constraints) = constraints {
        entries.retain(|entry| {
            weapon_requirements_can_fit(request, constraints, weapon, entry.arc_floor)
        });
    }
    Ok(entries)
}

fn prepared_entry<'a>(
    weapon: &'a Weapon,
    aow_choices: Vec<AowChoice<'a>>,
    upgrades: UpgradeList,
    arc_floor: u8,
    data: &GameData,
) -> PreparedWeapon<'a> {
    let inputs_dominated_by_next = upgrades
        .windows(2)
        .map(|pair| crate::math::exact::upgrade_inputs_dominated(weapon, pair[0], pair[1], data))
        .collect();
    PreparedWeapon {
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
fn split_by_bleed_floor<'a>(
    weapon: &'a Weapon,
    request: &OptimizeRequest,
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
                weapon,
                choices.clone(),
                entry_upgrades,
                floor,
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum UpgradeList {
    Single([u8; 1]),
    Many(Vec<u8>),
}

impl UpgradeList {
    pub(super) fn single(level: u8) -> Self {
        Self::Single([level])
    }

    pub(super) fn from_vec(levels: Vec<u8>) -> Self {
        if levels.len() == 1 {
            Self::Single([levels[0]])
        } else {
            Self::Many(levels)
        }
    }
}

impl std::ops::Deref for UpgradeList {
    type Target = [u8];

    fn deref(&self) -> &Self::Target {
        match self {
            Self::Single(level) => level.as_slice(),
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

    let out: Vec<u8> = levels
        .iter()
        .enumerate()
        .filter_map(|(level, value)| {
            (value.is_some() && level <= usize::from(cap)).then_some(level as u8)
        })
        .collect();
    (!out.is_empty()).then(|| UpgradeList::from_vec(out))
}

pub(super) struct LazyScalarRoutes<'a> {
    attack_rows: Arc<[&'a AowAttackRow]>,
    two_handing: bool,
    compiled: OnceLock<Result<Option<Vec<ScalarAowRoute<'a>>>, SearchError>>,
}

impl<'a> std::fmt::Debug for LazyScalarRoutes<'a> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LazyScalarRoutes")
            .field("row_count", &self.attack_rows.len())
            .field("two_handing", &self.two_handing)
            .field("compiled", &self.compiled.get().is_some())
            .finish()
    }
}

impl<'a> LazyScalarRoutes<'a> {
    pub(super) fn new(attack_rows: Arc<[&'a AowAttackRow]>, two_handing: bool) -> Self {
        Self {
            attack_rows,
            two_handing,
            compiled: OnceLock::new(),
        }
    }

    pub(super) fn get(
        &self,
        data: &'a GameData,
    ) -> Result<Option<&[ScalarAowRoute<'a>]>, SearchError> {
        let result = self
            .compiled
            .get_or_init(|| handled_scalar_routes(&self.attack_rows, data, self.two_handing));
        match result {
            Ok(routes) => Ok(routes.as_deref()),
            Err(error) => Err(error.clone()),
        }
    }
}

type AshTemplate<'a> = Vec<(
    &'a Aow,
    Arc<[&'a AowAttackRow]>,
    Option<SharedScalarRoutes<'a>>,
    bool,
)>;

/// Applicable Ashes, in table order, with the attack rows and handled routes each uses.
/// Compatibility reads only whether the weapon can change Ashes, its affinity and its type
/// keys; rows and routes read its type name (which also fixes forced two-handing), any
/// per-weapon variant override, and the request's handling. One list per distinct key
/// serves every matching weapon and thread; non-overridden weapons share `None`.
/// Routes are compiled only for Ashes the request can select by name. The flag marks rows
/// with per-hit attack power, which no objective can score yet.
pub(super) struct AshTemplates<'a> {
    ashes: HashMap<(bool, &'a str, &'a str, &'a str, Option<u32>), AshTemplate<'a>>,
    native: HashMap<(u16, &'a str, Option<&'a str>, bool), OnceLock<NativeSkillRows<'a>>>,
}

/// What a native skill resolves to for every weapon of one type (and override variant) that
/// has no rows of its own, derived by whichever thread first needs it.
struct NativeSkillRows<'a> {
    attack_rows: Arc<[&'a AowAttackRow]>,
    scalar_routes: Option<SharedScalarRoutes<'a>>,
    aow: Option<&'a Aow>,
    unmodeled: bool,
}

fn rows_have_unmodeled_attack_power(rows: &[&AowAttackRow], data: &GameData) -> bool {
    rows.iter()
        .any(|row| !row.is_lacking_fp && has_unmodeled_attack_power(row, data))
}

fn ash_template_key<'a>(
    weapon: &'a Weapon,
    data: &GameData,
) -> (bool, &'a str, &'a str, &'a str, Option<u32>) {
    (
        weapon.can_change_aow,
        weapon.affinity.as_str(),
        weapon.weapon_type_keys.as_str(),
        weapon.weapon_type_name.as_str(),
        data.has_aow_weapon_override(weapon.weapon_id)
            .then_some(weapon.weapon_id),
    )
}

/// Maps `items` in parallel one chunk at a time, polling `should_continue` before each
/// chunk so a cancellation lands within one chunk's work. Results keep item order.
fn par_map_cancellable<T: Send, R: Send>(
    items: Vec<T>,
    should_continue: &mut dyn FnMut() -> bool,
    map: impl Fn(T) -> R + Sync + Send,
) -> Result<Vec<R>, SearchError> {
    let chunk = prepare_weapon_chunk();
    let mut out = Vec::with_capacity(items.len());
    let mut items = items.into_iter();
    loop {
        if !should_continue() {
            return Err(SearchError::Cancelled);
        }
        let batch: Vec<T> = items.by_ref().take(chunk).collect();
        if batch.is_empty() {
            return Ok(out);
        }
        out.par_extend(batch.into_par_iter().map(&map));
    }
}

pub(super) fn ash_templates<'a>(
    weapons: impl Iterator<Item = &'a Weapon>,
    request: &OptimizeRequest,
    data: &'a GameData,
    should_continue: &mut dyn FnMut() -> bool,
) -> Result<AshTemplates<'a>, SearchError> {
    let mut representatives = HashMap::new();
    let mut compat_representatives = HashMap::new();
    let mut native = HashMap::new();
    for weapon in weapons {
        let template_key = ash_template_key(weapon, data);
        representatives.entry(template_key).or_insert(weapon);
        compat_representatives
            .entry((
                template_key.0,
                template_key.1,
                template_key.2,
                template_key.3,
            ))
            .or_insert(weapon);
        if let Some(skill_id) = weapon.native_skill_id
            && data.native_skill_attack_rows(weapon.weapon_id).is_empty()
        {
            native
                .entry((
                    skill_id,
                    weapon.weapon_type_name.as_str(),
                    data.aow_weapon_override(skill_id, weapon.weapon_id),
                    weapon_uses_two_handing(request, weapon),
                ))
                .or_insert_with(OnceLock::new);
        }
    }
    // Compatibility per (can_change_aow, affinity, type_keys, type_name), then rows and
    // routes per distinct (aow_id, type_name, override_variant).
    let compatible: HashMap<_, Vec<&Aow>> = par_map_cancellable(
        compat_representatives.into_iter().collect(),
        should_continue,
        |(key, weapon)| {
            let aows = data
                .aows
                .iter()
                .filter(|aow| data.aow_compatible_with_weapon(aow, weapon))
                .collect();
            (key, aows)
        },
    )?
    .into_iter()
    .collect();
    let mut needed = HashMap::new();
    for weapon in representatives.values().copied() {
        let aows = &compatible[&(
            weapon.can_change_aow,
            weapon.affinity.as_str(),
            weapon.weapon_type_keys.as_str(),
            weapon.weapon_type_name.as_str(),
        )];
        for aow in aows {
            needed
                .entry((
                    aow.aow_id,
                    weapon.weapon_type_name.as_str(),
                    data.aow_weapon_override(aow.aow_id, weapon.weapon_id),
                ))
                .or_insert((*aow, weapon));
        }
    }
    let selected: HashMap<_, _> = par_map_cancellable(
        needed.into_iter().collect(),
        should_continue,
        |((aow_id, type_name, override_variant), (aow, weapon))| {
            let rows: Arc<[_]> = select_aow_attack_rows(aow_id, weapon, data).into();
            let selectable = request
                .aow_name
                .as_deref()
                .is_none_or(|name| aow.name.eq_ignore_ascii_case(name));
            let routes = selectable.then(|| {
                let two_handing = weapon_uses_two_handing(request, weapon);
                Arc::new(LazyScalarRoutes::new(rows.clone(), two_handing))
            });
            let unmodeled = rows_have_unmodeled_attack_power(&rows, data);
            (
                (aow_id, type_name, override_variant),
                (rows, routes, unmodeled),
            )
        },
    )?
    .into_iter()
    .collect();
    let ashes = representatives
        .into_iter()
        .map(|(key, weapon)| {
            let aows = &compatible[&(key.0, key.1, key.2, key.3)];
            let template = aows
                .iter()
                .map(|aow| {
                    let (rows, routes, unmodeled) = &selected[&(
                        aow.aow_id,
                        weapon.weapon_type_name.as_str(),
                        data.aow_weapon_override(aow.aow_id, weapon.weapon_id),
                    )];
                    (*aow, rows.clone(), routes.clone(), *unmodeled)
                })
                .collect();
            (key, template)
        })
        .collect();
    Ok(AshTemplates { ashes, native })
}

#[cfg(test)]
pub(super) fn resolve_aow_choices<'a>(
    weapon: &'a Weapon,
    request: &OptimizeRequest,
    data: &'a GameData,
) -> Result<Option<Vec<AowChoice<'a>>>, SearchError> {
    let templates = ash_templates(std::iter::once(weapon), request, data, &mut || true)?;
    Ok(resolve_aow_choices_cached(
        weapon, request, data, &templates,
    )?)
}

pub(super) fn resolve_aow_choices_cached<'a>(
    weapon: &'a Weapon,
    request: &OptimizeRequest,
    data: &'a GameData,
    templates: &AshTemplates<'a>,
) -> Result<Option<Vec<AowChoice<'a>>>, String> {
    // Every objective's fixed-stat evaluation scores the chosen Ash's route, and no route
    // with per-hit attack power can be scored yet, so those choices are skipped for every
    // objective instead of failing the whole search; template rows carry the check.
    let (native, native_unmodeled) =
        match native_skill_choice(weapon, data, Some(request), Some(templates)) {
            Some((choice, unmodeled)) => (Some(choice), unmodeled),
            None => (None, false),
        };
    let mut choices: Vec<_> = native
        .clone()
        .filter(|_| !native_unmodeled)
        .into_iter()
        .collect();
    if native.is_none() && weapon.affinity.eq_ignore_ascii_case(STANDARD_AFFINITY) {
        choices.push(AowChoice {
            no_applied_ash: true,
            aow: None,
            skill_id: None,
            skill_name: None,
            attack_rows: Arc::from([]),
            scalar_routes: None,
        });
    }
    let template = templates
        .ashes
        .get(&ash_template_key(weapon, data))
        .ok_or("weapon preparation has no Ash template")?;
    for (aow, rows, routes, unmodeled) in template {
        if let Some(choice) = native
            .as_ref()
            .filter(|choice| choice.skill_id == Some(aow.aow_id))
        {
            if choice.no_applied_ash && !native_unmodeled {
                let mut applied = choice.clone();
                applied.no_applied_ash = false;
                choices.push(applied);
            }
        } else if !unmodeled {
            choices.push(AowChoice {
                no_applied_ash: false,
                aow: Some(aow),
                skill_id: Some(aow.aow_id),
                skill_name: Some(aow.name.as_str()),
                attack_rows: rows.clone(),
                scalar_routes: routes.clone(),
            });
        }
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
    let mut seen_skills = HashSet::new();
    choices.retain(|choice| {
        if request.objective.scores_skill() && choice.attack_rows.is_empty() {
            return false;
        }
        if request.objective.scores_skill()
            && choice.attack_rows.iter().any(|row| {
                !row.is_lacking_fp
                    && data
                        .aow_effects(row.aow_id, row.sheet_row)
                        .iter()
                        .chain(data.aow_effects(row.aow_id, 0))
                        .any(|effect| !effect.is_supported)
            })
        {
            return false;
        }
        (request.filters.is_empty()
            || filter_dimension_matches(request, FilterDimension::Aow, |id| {
                if id.eq_ignore_ascii_case("aow:none") {
                    choice.no_applied_ash
                } else {
                    choice
                        .skill_id
                        .is_some_and(|skill| id.eq_ignore_ascii_case(&format!("aow:{skill}")))
                }
            }))
            && seen_skills.insert(choice.skill_id)
    });
    Ok((!choices.is_empty()).then_some(choices))
}

#[cfg(test)]
pub(super) fn native_skill_choice_for_weapon<'a>(
    weapon: &'a Weapon,
    data: &'a GameData,
) -> Option<AowChoice<'a>> {
    native_skill_choice(weapon, data, None, None).map(|(choice, _)| choice)
}

/// The weapon's native skill choice and whether its rows carry unmodeled per-hit attack power.
/// With `templates`, a weapon without rows of its own shares its type's selection.
fn native_skill_choice<'a>(
    weapon: &'a Weapon,
    data: &'a GameData,
    request: Option<&OptimizeRequest>,
    templates: Option<&AshTemplates<'a>>,
) -> Option<(AowChoice<'a>, bool)> {
    if !data.native_skill_compatible_with_weapon(weapon) {
        return None;
    }
    let native_skill_id = weapon.native_skill_id?;
    let exact_rows = data.native_skill_attack_rows(weapon.weapon_id);
    let source_rows = if exact_rows.is_empty() {
        data.aow_attack_rows(native_skill_id)
    } else {
        exact_rows
    };
    let two_handing = request.map(|req| weapon_uses_two_handing(req, weapon));
    let derive = || {
        let attack_rows: Arc<[_]> = if exact_rows.is_empty() {
            select_aow_attack_rows(native_skill_id, weapon, data).into()
        } else {
            select_attack_rows(exact_rows, weapon).into()
        };
        let scalar_routes =
            two_handing.map(|th| Arc::new(LazyScalarRoutes::new(attack_rows.clone(), th)));
        NativeSkillRows {
            unmodeled: rows_have_unmodeled_attack_power(&attack_rows, data),
            aow: data.aows.iter().find(|aow| aow.aow_id == native_skill_id),
            attack_rows,
            scalar_routes,
        }
    };
    let owned;
    let rows = match templates
        .filter(|_| exact_rows.is_empty())
        .zip(two_handing)
        .and_then(|(templates, th)| {
            templates.native.get(&(
                native_skill_id,
                weapon.weapon_type_name.as_str(),
                data.aow_weapon_override(native_skill_id, weapon.weapon_id),
                th,
            ))
        }) {
        Some(shared) => shared.get_or_init(derive),
        None => {
            owned = derive();
            &owned
        }
    };
    let (attack_rows, scalar_routes, aow, unmodeled) = (
        rows.attack_rows.clone(),
        rows.scalar_routes.clone(),
        rows.aow,
        rows.unmodeled,
    );
    let skill_name = weapon
        .native_skill_name
        .as_deref()
        .or_else(|| aow.map(|aow| aow.name.as_str()))
        .or_else(|| source_rows.first().map(|row| row.aow_name.as_str()))
        .filter(|name| !name.is_empty());
    let choice = AowChoice {
        no_applied_ash: weapon.affinity.eq_ignore_ascii_case(STANDARD_AFFINITY),
        aow,
        skill_id: Some(native_skill_id),
        skill_name,
        attack_rows,
        scalar_routes,
    };
    Some((choice, unmodeled))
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
    distribution_counts: &mut HashMap<DistributionCountKey, u64>,
) -> Option<RelevantStatSearch> {
    let active = active_stats_for_choice(prepared, aow_choice, data);
    RelevantStatSearch::new(request, constraints, prepared, active, distribution_counts)
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) struct DistributionCountKey {
    pub(super) mins: [u8; COMBAT_STAT_COUNT],
    pub(super) maxs: [u8; COMBAT_STAT_COUNT],
    pub(super) active: [bool; COMBAT_STAT_COUNT],
    pub(super) remaining_free: u16,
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
        distribution_counts: &mut HashMap<DistributionCountKey, u64>,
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

        let count_key = DistributionCountKey {
            mins,
            maxs,
            active,
            remaining_free,
        };
        let candidate_count = *distribution_counts
            .entry(count_key)
            .or_insert_with(|| count_relevant_distributions(&mins, &maxs, &active, remaining_free));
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

pub(super) fn count_relevant_distributions(
    mins: &[u8; COMBAT_STAT_COUNT],
    maxs: &[u8; COMBAT_STAT_COUNT],
    active: &[bool; COMBAT_STAT_COUNT],
    remaining_free: u16,
) -> u64 {
    let budget = usize::from(remaining_free);
    let inactive_capacity: usize = (0..COMBAT_STAT_COUNT)
        .filter(|&stat| !active[stat])
        .map(|stat| usize::from(maxs[stat] - mins[stat]))
        .sum();
    let mut counts = vec![0u64; budget + 1];
    counts[0] = 1;
    for stat in 0..COMBAT_STAT_COUNT {
        if !active[stat] {
            continue;
        }
        let cap = usize::from(maxs[stat] - mins[stat]);
        let mut next = vec![0u64; budget + 1];
        let mut window = 0u64;
        for spent in 0..=budget {
            // Five u8 stat domains contain at most 256^5 distributions.
            window += counts[spent];
            if spent > cap {
                window -= counts[spent - cap - 1];
            }
            next[spent] = window;
        }
        counts = next;
    }
    counts[budget.saturating_sub(inactive_capacity)..]
        .iter()
        .sum()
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

pub(super) fn weapon_base_active_stats(
    prepared: &PreparedWeapon<'_>,
    data: &GameData,
) -> ([bool; COMBAT_STAT_COUNT], bool) {
    let weapon_bleed = weapon_can_scale_bleed(prepared, data);
    let active = std::array::from_fn(|idx| {
        weapon_stat_can_increase_ar(prepared.weapon, data, idx) || (idx == STAT_ARC && weapon_bleed)
    });
    (active, weapon_bleed)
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

pub(super) fn active_stats_for_choice_with_base(
    prepared: &PreparedWeapon<'_>,
    aow_choice: &AowChoice<'_>,
    data: &GameData,
    mut active: [bool; COMBAT_STAT_COUNT],
    weapon_bleed: bool,
) -> [bool; COMBAT_STAT_COUNT] {
    if !active[STAT_ARC]
        && !weapon_bleed
        && data.rules.status_buildup_scales
        && prepared.weapon.scaling[STAT_ARC] > 0.0
    {
        active[STAT_ARC] = aow_choice.aow.is_some_and(|aow| {
            bleed_source_stat_can_scale(aow_status_source(aow), prepared.weapon, STAT_ARC)
        });
    }
    if active.iter().all(|stat| *stat) {
        return active;
    }
    // Rows mostly repeat the same element override and damage types; checking each distinct
    // pair once gives the same answer as checking every row for every stat.
    let mut pairs = Vec::new();
    for row in aow_choice.attack_rows.iter() {
        for pair in attack_row_damage_pairs(prepared.weapon, row, data) {
            if !pairs.contains(&pair) {
                pairs.push(pair);
            }
        }
    }
    for (idx, stat) in active.iter_mut().enumerate() {
        *stat = *stat
            || pairs.iter().any(|&(override_id, damage_type)| {
                damage_type_stat_can_scale(prepared.weapon, data, idx, damage_type, override_id)
            });
    }
    active
}

#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn active_stats_for_choice(
    prepared: &PreparedWeapon<'_>,
    aow_choice: &AowChoice<'_>,
    data: &GameData,
) -> [bool; COMBAT_STAT_COUNT] {
    let (base_active, weapon_bleed) = weapon_base_active_stats(prepared, data);
    active_stats_for_choice_with_base(prepared, aow_choice, data, base_active, weapon_bleed)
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
    fn ash_templates_share_none_key_for_non_overridden_weapons_and_rows_by_variant() {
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

        assert_eq!(ash_template_key(&normal_a, &data).4, None);
        assert_eq!(ash_template_key(&normal_b, &data).4, None);
        assert_eq!(
            ash_template_key(&normal_a, &data),
            ash_template_key(&normal_b, &data)
        );
        assert_eq!(ash_template_key(&override_std, &data).4, Some(3));
        assert_eq!(ash_template_key(&override_heavy, &data).4, Some(4));

        let request = base_request();
        let templates = ash_templates(data.weapons.iter(), &request, &data, &mut || true).unwrap();
        let choices_std = resolve_aow_choices_cached(&override_std, &request, &data, &templates)
            .unwrap()
            .unwrap();
        let choices_heavy =
            resolve_aow_choices_cached(&override_heavy, &request, &data, &templates)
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
        assert_eq!(std_choice.attack_rows[0].sheet_row, 3);
        assert!(Arc::ptr_eq(
            &std_choice.attack_rows,
            &heavy_choice.attack_rows
        ));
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

        let request = base_request();
        let templates = ash_templates(data.weapons.iter(), &request, &data, &mut || true).unwrap();
        let (default_choice, _) =
            native_skill_choice(&weapon_default, &data, Some(&request), Some(&templates))
                .expect("default native choice");
        let (gs_choice, _) =
            native_skill_choice(&weapon_gs, &data, Some(&request), Some(&templates))
                .expect("gs native choice");
        let (generic_choice, _) =
            native_skill_choice(&weapon_generic, &data, Some(&request), Some(&templates))
                .expect("generic native choice");

        assert_eq!(
            default_choice
                .attack_rows
                .iter()
                .map(|r| r.sheet_row)
                .collect::<Vec<_>>(),
            vec![2]
        );
        assert_eq!(
            gs_choice
                .attack_rows
                .iter()
                .map(|r| r.sheet_row)
                .collect::<Vec<_>>(),
            vec![3]
        );
        assert_eq!(
            generic_choice
                .attack_rows
                .iter()
                .map(|r| r.sheet_row)
                .collect::<Vec<_>>(),
            vec![1]
        );
    }

    #[test]
    fn ash_templates_isolate_overridden_weapons_with_identical_class_and_affinity() {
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
        let templates = ash_templates(data.weapons.iter(), &request, &data, &mut || true).unwrap();
        let row_for = |weapon_idx: usize, skill_id: u16| -> Vec<u16> {
            resolve_aow_choices_cached(&data.weapons[weapon_idx], &request, &data, &templates)
                .unwrap()
                .unwrap()
                .into_iter()
                .find(|choice| choice.skill_id == Some(skill_id))
                .expect("expected ash choice")
                .attack_rows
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
        let templates = ash_templates(data.weapons.iter(), &request, &data, &mut || true).unwrap();
        let (native_choice, _) =
            native_skill_choice(&weapon, &data, Some(&request), Some(&templates))
                .expect("native choice");
        assert!(native_choice.scalar_routes.is_some());
        assert_eq!(
            native_choice
                .attack_rows
                .iter()
                .map(|r| r.sheet_row)
                .collect::<Vec<_>>(),
            vec![99]
        );

        let choices = resolve_aow_choices_cached(&weapon, &request, &data, &templates)
            .unwrap()
            .unwrap();
        let matching: Vec<_> = choices
            .iter()
            .filter(|choice| choice.skill_id == Some(200))
            .collect();
        assert_eq!(matching.len(), 1);
        assert_eq!(
            matching[0]
                .attack_rows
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
    }
}
