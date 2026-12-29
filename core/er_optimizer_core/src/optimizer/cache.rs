//! Reusable route-bound caches, cross-level DP table reuse, shared parallel cutoffs,
//! and per-slot AR base-bound caches.

use super::*;

/// Prepared weapon, Ash choice, upgrade and route index.
pub(super) type RouteBoundKey = (usize, usize, u8, usize);
/// Exact first-hit and full-sequence upper bounds of one route.
pub(super) type RouteBound = (ExactRational, ExactRational);

/// Pre-sorted UCH hulls recorded at a level range's highest level together with the
/// exact domain invariants needed for sound reuse at lower levels.
#[derive(Debug)]
pub(super) struct RecordedRouteHull {
    pub(super) hulls: RouteUchHulls,
    pub(super) mins: [u8; COMBAT_STAT_COUNT],
    pub(super) active: [bool; COMBAT_STAT_COUNT],
    pub(super) two_handing_bonus: bool,
}

/// Route bounds a level range records at its highest level. Every lower level shares that
/// level's weapons, Ash routes and stat minima, and its stat maxima are no higher, so each
/// recorded bound also bounds the same route there: one below a lower level's threshold
/// prunes the route exactly as that level's own bound would.
#[derive(Debug, Default)]
pub(super) struct RouteBoundRecord {
    pub(super) routes: HashMap<RouteBoundKey, RouteBound>,
    pub(super) route_hulls: HashMap<RouteBoundKey, RecordedRouteHull>,
    /// Skill objectives, by prepared weapon and Ash choice.
    pub(super) ashes: HashMap<(usize, usize), AshRouteBound>,
}

pub(super) type RouteBoundDomainKey = (
    [u16; COMBAT_STAT_COUNT],
    [u16; COMBAT_STAT_COUNT],
    u16,
    u16,
    [u16; COMBAT_STAT_COUNT],
    bool,
);

/// Wrapper around `RouteBoundCache` that tracks weapon and stat-domain keys so hoisting
/// across work units, Rayon workers, and range levels can never serve stale bounds while
/// keeping domain-independent `uch` weapon/upgrade terms and scratch capacities warm.
#[derive(Default)]
pub(super) struct ReusableRouteBoundCache<'a> {
    cache: RouteBoundCache<'a>,
    weapon_id: Option<u32>,
    domain: Option<RouteBoundDomainKey>,
}

impl<'a> ReusableRouteBoundCache<'a> {
    #[inline]
    pub(super) fn prepare(
        &mut self,
        weapon_id: u32,
        domain: RouteBoundDomainKey,
    ) -> &mut RouteBoundCache<'a> {
        if self.weapon_id != Some(weapon_id) {
            self.cache.clear_weapon();
            self.weapon_id = Some(weapon_id);
            self.domain = Some(domain);
        } else if self.domain != Some(domain) {
            self.cache.clear_domain();
            self.domain = Some(domain);
        }
        &mut self.cache
    }
}

pub(super) struct RangeCachePool<'a>(Mutex<Vec<ReusableRouteBoundCache<'a>>>);

impl<'a> RangeCachePool<'a> {
    pub(super) fn new() -> Self {
        Self(Mutex::new(Vec::new()))
    }

    pub(super) fn checkout(&self) -> ReusableRouteBoundCache<'a> {
        self.0
            .lock()
            .ok()
            .and_then(|mut pool| pool.pop())
            .unwrap_or_default()
    }

    fn checkin(&self, cache: ReusableRouteBoundCache<'a>) {
        if let Ok(mut pool) = self.0.lock() {
            pool.push(cache);
        }
    }
}

pub(super) struct CheckedOutRouteCache<'p, 'a> {
    pool: &'p RangeCachePool<'a>,
    cache: Option<ReusableRouteBoundCache<'a>>,
}

impl<'p, 'a> CheckedOutRouteCache<'p, 'a> {
    pub(super) fn checkout(pool: &'p RangeCachePool<'a>) -> Self {
        Self {
            pool,
            cache: Some(pool.checkout()),
        }
    }

    pub(super) fn get_mut(&mut self) -> &mut ReusableRouteBoundCache<'a> {
        self.cache.as_mut().expect("checked out cache present")
    }
}

impl Drop for CheckedOutRouteCache<'_, '_> {
    fn drop(&mut self) {
        if let Some(cache) = self.cache.take() {
            self.pool.checkin(cache);
        }
    }
}

pub(super) enum WorkerRouteCache<'p, 'a> {
    Pooled(CheckedOutRouteCache<'p, 'a>),
    Local(ReusableRouteBoundCache<'a>),
}

impl<'a> WorkerRouteCache<'_, 'a> {
    pub(super) fn get_mut(&mut self) -> &mut ReusableRouteBoundCache<'a> {
        match self {
            Self::Pooled(guard) => guard.get_mut(),
            Self::Local(cache) => cache,
        }
    }
}

/// An Ash's largest route bound over every upgrade the highest level solved it at (every
/// upgrade it did not skip as dominated), kept only when each of those upgrades bounded
/// every route. A lower level solves it at no other upgrade when it compares upgrades for
/// this Ash: dominance there needs nothing more, as its ARC interval is no wider. So when
/// this bound is below a lower level's threshold, every route it would solve is pruned.
#[derive(Debug)]
pub(super) struct AshRouteBound {
    pub(super) largest: ExactRational,
    /// Solved at every upgrade, so no dominance was needed.
    pub(super) every_upgrade: bool,
    /// Every route has positive corrections, which comparing upgrades requires of each Ash
    /// in a work unit.
    pub(super) positive_routes: bool,
}

#[derive(Clone, Debug, Default)]
pub(super) enum RangeRouteBounds {
    #[default]
    Off,
    Record(Arc<Mutex<RouteBoundRecord>>),
    Recorded(Arc<RouteBoundRecord>),
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) struct DpSearchShape {
    pub(super) mins: [u8; COMBAT_STAT_COUNT],
    pub(super) maxs: [u8; COMBAT_STAT_COUNT],
    pub(super) active: [bool; COMBAT_STAT_COUNT],
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) struct PrimaryDpCacheKey {
    shape: DpSearchShape,
    prepared_idx: usize,
    upgrade: u8,
    effect_key: [u32; 9],
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(super) enum DpCacheStage {
    /// A skill route's first-stage table, which restricts its final one.
    RoutePrimary { route_id: Arc<str> },
    Final {
        route_id: Option<Arc<str>>,
        allowed: bool,
    },
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(super) struct RouteDpCacheKey {
    shape: DpSearchShape,
    prepared_idx: usize,
    aow_idx: usize,
    upgrade: u8,
    stage: DpCacheStage,
}

pub(super) type DpAdditions = exact_dp::DpAdditions;

pub(super) struct CachedDpResult {
    combat: Vec<Option<[u8; COMBAT_STAT_COUNT]>>,
    additions: Arc<DpAdditions>,
    ranks: Arc<Vec<Option<usize>>>,
}

pub(super) enum DpSolve {
    Owned(exact_dp::CompactDpResult),
    Shared(Arc<CachedDpResult>),
}

impl DpSolve {
    pub(super) fn combat(&self) -> &[Option<[u8; COMBAT_STAT_COUNT]>] {
        match self {
            Self::Owned(result) => &result.combat,
            Self::Shared(result) => &result.combat,
        }
    }

    pub(super) fn additions(&self) -> &DpAdditions {
        match self {
            Self::Owned(result) => &result.additions,
            Self::Shared(result) => result.additions.as_ref(),
        }
    }

    pub(super) fn ranks(&self) -> &[Option<usize>] {
        match self {
            Self::Owned(result) => &result.ranks,
            Self::Shared(result) => result.ranks.as_ref(),
        }
    }

    pub(super) fn into_shared_parts(self) -> (Arc<DpAdditions>, Arc<Vec<Option<usize>>>) {
        match self {
            Self::Owned(result) => (Arc::new(result.additions), Arc::new(result.ranks)),
            Self::Shared(result) => (result.additions.clone(), result.ranks.clone()),
        }
    }
}

/// Tables shared by the levels and workers of one range. Every entry is a pure function of its
/// key, so a lookup that races with an insert at worst solves the same table twice.
pub(super) struct DpReuse {
    max_searches: HashMap<DpSearchShape, RelevantStatSearch>,
    pub(super) solved_primary: Mutex<HashMap<PrimaryDpCacheKey, Arc<CachedDpResult>>>,
    pub(super) primary_prep: Mutex<HashMap<PrimaryDpCacheKey, Arc<PrimaryPreparation>>>,
    pub(super) solved_route: Mutex<HashMap<RouteDpCacheKey, Arc<CachedDpResult>>>,
}

/// A poisoned lock means a worker panicked, so it is an error here as everywhere else.
pub(super) fn locked<T>(mutex: &Mutex<T>) -> Result<std::sync::MutexGuard<'_, T>, String> {
    mutex
        .lock()
        .map_err(|_| "failed to lock shared DP tables".to_string())
}

impl DpReuse {
    pub(super) fn from_plan(plan: &PreparedSearchPlan<'_>) -> Self {
        let mut max_searches = HashMap::new();
        for group in &plan.groups {
            max_searches
                .entry(group.search.shape())
                .and_modify(|current: &mut RelevantStatSearch| {
                    if group.search.remaining_free > current.remaining_free {
                        *current = group.search;
                    }
                })
                .or_insert(group.search);
        }
        Self {
            max_searches,
            solved_primary: Mutex::new(HashMap::new()),
            primary_prep: Mutex::new(HashMap::new()),
            solved_route: Mutex::new(HashMap::new()),
        }
    }

    pub(super) fn cached_primary(
        &self,
        key: &PrimaryDpCacheKey,
    ) -> Result<Option<Arc<CachedDpResult>>, String> {
        Ok(locked(&self.solved_primary)?.get(key).cloned())
    }

    pub(super) fn cached_primary_prep(
        &self,
        key: &PrimaryDpCacheKey,
    ) -> Result<Option<Arc<PrimaryPreparation>>, String> {
        Ok(locked(&self.primary_prep)?.get(key).cloned())
    }

    pub(super) fn insert_primary_prep(
        &self,
        key: PrimaryDpCacheKey,
        prep: Arc<PrimaryPreparation>,
    ) -> Result<(), String> {
        locked(&self.primary_prep)?.insert(key, prep);
        Ok(())
    }

    pub(super) fn cached_route(
        &self,
        key: &RouteDpCacheKey,
    ) -> Result<Option<Arc<CachedDpResult>>, String> {
        Ok(locked(&self.solved_route)?.get(key).cloned())
    }

    pub(super) fn max_search(&self, search: &RelevantStatSearch) -> Option<RelevantStatSearch> {
        let max_search = self.max_searches.get(&search.shape())?;
        (max_search.remaining_free >= search.remaining_free).then_some(*max_search)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn solve_primary<const N: usize>(
        &self,
        key: PrimaryDpCacheKey,
        base: &[ExactRational; N],
        deltas: &[Vec<[ExactRational; N]>; COMBAT_STAT_COUNT],
        mins: [u8; COMBAT_STAT_COUNT],
        active: [bool; COMBAT_STAT_COUNT],
        budget: usize,
        should_continue: &mut dyn FnMut() -> bool,
    ) -> Result<Arc<CachedDpResult>, SearchError> {
        if let Some(result) = self.cached_primary(&key)? {
            if !should_continue() {
                return Err(SearchError::Cancelled);
            }
            return Ok(result);
        }
        let result = exact_dp::solve_exact_compact(
            base,
            deltas,
            mins,
            active,
            budget,
            true,
            None,
            true,
            should_continue,
        )?;
        let result = Arc::new(CachedDpResult {
            combat: result.combat,
            additions: Arc::new(result.additions),
            ranks: Arc::new(result.ranks),
        });
        Ok(Arc::clone(
            locked(&self.solved_primary)?.entry(key).or_insert(result),
        ))
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn solve_route<const N: usize>(
        &self,
        key: RouteDpCacheKey,
        base: &[ExactRational; N],
        deltas: &[Vec<[ExactRational; N]>; COMBAT_STAT_COUNT],
        mins: [u8; COMBAT_STAT_COUNT],
        active: [bool; COMBAT_STAT_COUNT],
        budget: usize,
        primary_only: bool,
        allowed: Option<&DpAdditions>,
        should_continue: &mut dyn FnMut() -> bool,
    ) -> Result<Arc<CachedDpResult>, SearchError> {
        if let Some(result) = self.cached_route(&key)? {
            if !should_continue() {
                return Err(SearchError::Cancelled);
            }
            return Ok(result);
        }
        let result = exact_dp::solve_exact_compact(
            base,
            deltas,
            mins,
            active,
            budget,
            primary_only,
            allowed,
            true,
            should_continue,
        )?;
        let result = Arc::new(CachedDpResult {
            combat: result.combat,
            additions: Arc::new(result.additions),
            ranks: Arc::new(result.ranks),
        });
        Ok(Arc::clone(
            locked(&self.solved_route)?.entry(key).or_insert(result),
        ))
    }
}

pub(super) fn primary_dp_cache_key(
    reuse: Option<&DpReuse>,
    search: &RelevantStatSearch,
    prepared_idx: usize,
    upgrade: u8,
    effect_key: [u32; 9],
) -> Option<PrimaryDpCacheKey> {
    reuse
        .and_then(|reuse| reuse.max_search(search))
        .map(|_| PrimaryDpCacheKey {
            shape: search.shape(),
            prepared_idx,
            upgrade,
            effect_key,
        })
}

pub(super) fn route_dp_cache_key(
    reuse: Option<&DpReuse>,
    search: &RelevantStatSearch,
    prepared_idx: usize,
    aow_idx: usize,
    upgrade: u8,
    stage: DpCacheStage,
) -> Option<RouteDpCacheKey> {
    reuse
        .and_then(|reuse| reuse.max_search(search))
        .map(|_| RouteDpCacheKey {
            shape: search.shape(),
            prepared_idx,
            aow_idx,
            upgrade,
            stage,
        })
}

#[allow(clippy::too_many_arguments)]
pub(super) fn solve_primary_with_reuse<const N: usize>(
    reuse: Option<&DpReuse>,
    key: Option<PrimaryDpCacheKey>,
    base: &[ExactRational; N],
    deltas: &[Vec<[ExactRational; N]>; COMBAT_STAT_COUNT],
    mins: [u8; COMBAT_STAT_COUNT],
    active: [bool; COMBAT_STAT_COUNT],
    budget: usize,
    need_ranks: bool,
    should_continue: &mut dyn FnMut() -> bool,
) -> Result<DpSolve, SearchError> {
    match (reuse, key) {
        (Some(reuse), Some(key)) => Ok(DpSolve::Shared(reuse.solve_primary(
            key,
            base,
            deltas,
            mins,
            active,
            budget,
            should_continue,
        )?)),
        _ => {
            let result = exact_dp::solve_exact_compact(
                base,
                deltas,
                mins,
                active,
                budget,
                true,
                None,
                need_ranks,
                should_continue,
            )?;
            Ok(DpSolve::Owned(result))
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn solve_route_with_reuse<const N: usize>(
    reuse: Option<&DpReuse>,
    key: Option<RouteDpCacheKey>,
    base: &[ExactRational; N],
    deltas: &[Vec<[ExactRational; N]>; COMBAT_STAT_COUNT],
    mins: [u8; COMBAT_STAT_COUNT],
    active: [bool; COMBAT_STAT_COUNT],
    budget: usize,
    primary_only: bool,
    allowed: Option<&DpAdditions>,
    need_ranks: bool,
    should_continue: &mut dyn FnMut() -> bool,
) -> Result<DpSolve, SearchError> {
    match (reuse, key) {
        (Some(reuse), Some(key)) => Ok(DpSolve::Shared(reuse.solve_route(
            key,
            base,
            deltas,
            mins,
            active,
            budget,
            primary_only,
            allowed,
            should_continue,
        )?)),
        _ => {
            let result = exact_dp::solve_exact_compact(
                base,
                deltas,
                mins,
                active,
                budget,
                primary_only,
                allowed,
                need_ranks,
                should_continue,
            )?;
            Ok(DpSolve::Owned(result))
        }
    }
}

pub(super) struct SharedCutoff<'a> {
    pub(super) candidates: &'a Mutex<Vec<ScoredCandidate>>,
    pub(super) version: &'a AtomicU64,
}

impl SharedCutoff<'_> {
    pub(super) fn refresh(
        &self,
        plan: &PreparedSearchPlan<'_>,
        unit: SearchWorkUnit,
        group_mode: ResultGroupMode,
        local_version: &mut u64,
        cutoff: &mut Option<ObjectiveKey>,
    ) -> Result<(), String> {
        let current_version = self.version.load(Ordering::Acquire);
        if current_version == *local_version {
            return Ok(());
        }
        let shared = self
            .candidates
            .lock()
            .map_err(|_| "failed to lock parallel top-K candidates".to_string())?;
        if let Some(next) = score_cutoff(plan, unit, &shared, group_mode)
            && cutoff.as_ref().is_none_or(|existing| next > existing)
        {
            *cutoff = Some(next.clone());
        }
        *local_version = current_version;
        Ok(())
    }
}

pub(super) struct CachedArBound {
    pub(super) box_base: OnceLock<Result<ExactRational, String>>,
    pub(super) uch_base: OnceLock<Option<ScaledBound>>,
}

pub(super) struct ArBoundCache {
    offsets: Vec<usize>,
    slots: Vec<CachedArBound>,
}

impl ArBoundCache {
    pub(super) fn new(plan: &PreparedSearchPlan<'_>) -> Self {
        let mut offsets = Vec::with_capacity(plan.groups.len());
        let mut total = 0_usize;
        for group in &plan.groups {
            offsets.push(total);
            total += plan.weapons[group.prepared_idx].upgrades.len();
        }
        let slots = (0..total)
            .map(|_| CachedArBound {
                box_base: OnceLock::new(),
                uch_base: OnceLock::new(),
            })
            .collect();
        Self { offsets, slots }
    }

    pub(super) fn slot(&self, group_idx: usize, upgrade_idx: usize) -> &CachedArBound {
        &self.slots[self.offsets[group_idx] + upgrade_idx]
    }
}
