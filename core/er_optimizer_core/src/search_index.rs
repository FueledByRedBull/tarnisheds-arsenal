//! Profile-owned, lazy search index for weapon/Ash compatibility, row-set selection,
//! exact 5-bit active-stat descriptors, and lazily compiled scalar route templates.

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use crate::error::SearchError;
use crate::math::correction::Record;
use crate::math::{CompiledScalarRoute, compile_scalar_aow_routes, has_unmodeled_attack_power};
use crate::model::{
    AowAttackRow, COMBAT_STAT_COUNT, DAMAGE_TYPE_COUNT, GameData, STAT_ARC, Weapon,
};

pub(crate) const NO_ROW_SET: u32 = u32::MAX;
pub(crate) const NO_AOW_ORD: u16 = u16::MAX;
pub(crate) const NO_COMPAT_CLASS: u16 = u16::MAX;

#[derive(Debug, Default)]
pub(crate) struct SearchIndexSlot(pub(crate) OnceLock<SearchIndex>);

impl Clone for SearchIndexSlot {
    fn clone(&self) -> Self {
        // Cloning a `GameData` (typically in tests that mutate the clone) starts
        // with an empty slot so a fresh index is built on next access.
        Self(OnceLock::new())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum RowSource {
    Aow(u16),
    NativeWeapon(u32),
}

/// Bitmask descriptor of how a row set activates combat stats beyond a weapon's own
/// base AR and passive bleed. Bit `s` (0..5) corresponds to combat stat `s`; bit `d`
/// (0..5) corresponds to damage type `d`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct RowSetActiveDesc {
    /// Damage types with `motion_values[d] > 0` on some active row (gated by `weapon.base[d] > 0`).
    pub(crate) weapon_mv_dmg_mask: u8,
    /// Damage types with `uses_fixed_attack_base() && attack_base[d] > 0` on some active row.
    pub(crate) weapon_fixed_dmg_mask: u8,
    /// Stats unconditionally activated by an override row with fixed attack base.
    pub(crate) ovr_fixed_always_stats: u8,
    /// Stats activated by an override row with fixed attack base when `weapon.scaling[s] > 0`.
    pub(crate) ovr_fixed_if_pos_stats: u8,
    /// Per damage type, stats unconditionally activated by an override row with `motion_values[d] > 0`.
    pub(crate) ovr_mv_always_by_dmg: [u8; DAMAGE_TYPE_COUNT],
    /// Per damage type, stats activated by an override row with `motion_values[d] > 0` when `weapon.scaling[s] > 0`.
    pub(crate) ovr_mv_if_pos_by_dmg: [u8; DAMAGE_TYPE_COUNT],
    /// `(start, len)` slice into `SearchIndex::slow_ovr_entries` for override terms where
    /// `influence` is `< 1.0` or `NaN` (subnormal underflow, zero, negative, or NaN).
    pub(crate) slow_ovr_range: (u32, u16),
}

const SLOW_ENTRY_FIXED_FLAG: u8 = 0x80;
const SLOW_ENTRY_DMG_MASK: u8 = 0x7f;

#[derive(Clone, Copy, Debug)]
pub(crate) struct RowSetEntry {
    pub(crate) source: RowSource,
    pub(crate) pool_start: u32,
    pub(crate) pool_len: u16,
    pub(crate) has_unmodeled_attack_power: bool,
    pub(crate) has_unsupported_effect: bool,
    pub(crate) active_desc: RowSetActiveDesc,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct WeaponIndexMeta {
    pub(crate) compat_class: u16,
    pub(crate) wtype_ord: u16,
    pub(crate) has_overrides: bool,
    pub(crate) native_compatible: bool,
    pub(crate) native_has_exact_rows: bool,
    pub(crate) native_skill_id: Option<u16>,
    pub(crate) native_aow_ord: u16,
    pub(crate) native_row_set: u32,
    pub(crate) native_unmodeled: bool,
}

/// Per-weapon correction descriptor computed once outside the Ash loop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct WeaponRecordDesc {
    /// Bit `d` iff `weapon.base[d] > 0.0`.
    pub(crate) base_pos_mask: u8,
    /// Bit `s` iff `weapon.scaling[s] > 0.0`.
    pub(crate) scaling_pos_mask: u8,
    /// Per damage type `d`, bit `s` iff `damage_type_stat_can_scale(weapon, data, s, d, None)`.
    pub(crate) by_dmg: [u8; DAMAGE_TYPE_COUNT],
    /// Union of `by_dmg[d]` over damage types with `weapon.base[d] > 0.0`.
    pub(crate) ar_active_mask: u8,
}

impl WeaponRecordDesc {
    pub(crate) fn from_weapon(weapon: &Weapon, data: &GameData) -> Self {
        let mut base_pos_mask = 0_u8;
        let mut scaling_pos_mask = 0_u8;
        for d in 0..DAMAGE_TYPE_COUNT {
            if weapon.base[d] > 0.0 {
                base_pos_mask |= 1 << d;
            }
        }
        for s in 0..COMBAT_STAT_COUNT {
            if weapon.scaling[s] > 0.0 {
                scaling_pos_mask |= 1 << s;
            }
        }
        let id = weapon.attack_element_correct_id;
        let record = data
            .attack_element_ext(id)
            .map(Record::Ext)
            .or_else(|| data.attack_element(id).map(Record::Plain));
        let mut by_dmg = [0_u8; DAMAGE_TYPE_COUNT];
        match record {
            Some(record) => {
                for (d, mask) in by_dmg.iter_mut().enumerate() {
                    let mut m = 0_u8;
                    for s in 0..COMBAT_STAT_COUNT {
                        if record.scales(s, d) && record.ar_scaling(weapon.scaling[s], s, d) > 0.0 {
                            m |= 1 << s;
                        }
                    }
                    *mask = m;
                }
            }
            // Mirrors `damage_type_stat_can_scale`: missing weapon record falls back to
            // `weapon.scaling[s] > 0.0` so active-stat selection remains a superset.
            None => by_dmg.fill(scaling_pos_mask),
        }
        let mut ar_active_mask = 0_u8;
        let mut active_dmgs = base_pos_mask;
        while active_dmgs != 0 {
            let d = active_dmgs.trailing_zeros() as usize;
            ar_active_mask |= by_dmg[d];
            active_dmgs &= active_dmgs - 1;
        }
        Self {
            base_pos_mask,
            scaling_pos_mask,
            by_dmg,
            ar_active_mask,
        }
    }
}

type LazyCompiledRoutes = OnceLock<Result<Option<Box<[CompiledScalarRoute]>>, SearchError>>;
pub(crate) type CompiledRoutesWithSource<'r, 'd> = (&'r [CompiledScalarRoute], &'d [AowAttackRow]);

#[derive(Debug)]
pub(crate) struct SearchIndex {
    /// First-occurrence `aow_id -> ord` into `data.aows`.
    #[cfg_attr(not(test), allow(dead_code))]
    aow_ord_by_id: HashMap<u16, u16>,
    /// Per `aow_ord`, whether the Ash's scaling bleed addition can scale with ARC.
    aow_bleed_scales: Box<[bool]>,
    /// Per `weapon_ord` (`0..data.weapons.len()`), precomputed compatibility and native metadata.
    weapon_ord_meta: Box<[WeaponIndexMeta]>,
    /// Deduplicated compatibility classes: slices of `aow_ord` in `data.aows` table order.
    compat_classes: Box<[Box<[u16]>]>,
    /// Flat deduplicated pool of row indices into `RowSource` slices.
    row_idx_pool: Box<[u16]>,
    /// Metadata for every non-empty row set.
    row_sets: Box<[RowSetEntry]>,
    /// Lazy compiled scalar routes, aligned 1-to-1 with `row_sets`.
    lazy_routes: Box<[LazyCompiledRoutes]>,
    /// Slow override terms `(ext_id, stat_idx, dmg_idx | fixed_flag)` referenced by `RowSetActiveDesc`.
    slow_ovr_entries: Box<[(usize, u8, u8)]>,
    /// Default row set for `(aow_id, wtype_ord)`. Absent entries mean empty (`NO_ROW_SET`).
    default_row_set: HashMap<(u16, u16), u32>,
    /// Sparse per-weapon overrides: `weapon_id -> sorted Vec<(aow_id, row_set_id)>`.
    weapon_overrides: HashMap<u32, Box<[(u16, u32)]>>,
    /// Exact native skill row set for `weapon_id` when `native_skill_attack_rows` is non-empty.
    #[cfg_attr(not(test), allow(dead_code))]
    native_exact_row_set: HashMap<u32, u32>,
    /// Normalized weapon type token -> dense `wtype_ord` (`u16`).
    #[cfg_attr(not(test), allow(dead_code))]
    wtype_ord_by_token: HashMap<String, u16>,
}

struct RowSetBuilder<'a> {
    data: &'a GameData,
    row_idx_pool: Vec<u16>,
    pool_dedup: HashMap<Vec<u16>, u32>,
    row_sets: Vec<RowSetEntry>,
    row_set_dedup: HashMap<(RowSource, u32, u16), u32>,
    slow_ovr_entries: Vec<(usize, u8, u8)>,
}

impl<'a> RowSetBuilder<'a> {
    fn new(data: &'a GameData) -> Self {
        Self {
            data,
            row_idx_pool: Vec::new(),
            pool_dedup: HashMap::new(),
            row_sets: Vec::new(),
            row_set_dedup: HashMap::new(),
            slow_ovr_entries: Vec::new(),
        }
    }

    fn intern(&mut self, source: RowSource, indices: Vec<u16>) -> u32 {
        if indices.is_empty() {
            return NO_ROW_SET;
        }
        let pool_len = u16::try_from(indices.len()).expect("row set length fits in u16");
        let pool_start = match self.pool_dedup.get(&indices) {
            Some(&start) => start,
            None => {
                let start =
                    u32::try_from(self.row_idx_pool.len()).expect("row index pool fits in u32");
                self.row_idx_pool.extend_from_slice(&indices);
                self.pool_dedup.insert(indices, start);
                start
            }
        };
        let key = (source, pool_start, pool_len);
        if let Some(&existing) = self.row_set_dedup.get(&key) {
            return existing;
        }
        let source_rows = match source {
            RowSource::Aow(aow_id) => self.data.aow_attack_rows(aow_id),
            RowSource::NativeWeapon(weapon_id) => self.data.native_skill_attack_rows(weapon_id),
        };
        let slice =
            &self.row_idx_pool[pool_start as usize..pool_start as usize + pool_len as usize];
        let mut unmodeled = false;
        let mut unsupported = false;
        for &row_idx in slice {
            let row = &source_rows[usize::from(row_idx)];
            if row.is_lacking_fp {
                continue;
            }
            if !unmodeled && has_unmodeled_attack_power(row, self.data) {
                unmodeled = true;
            }
            if !unsupported
                && self
                    .data
                    .aow_effects(row.aow_id, row.sheet_row)
                    .iter()
                    .chain(self.data.aow_effects(row.aow_id, 0))
                    .any(|effect| !effect.is_supported)
            {
                unsupported = true;
            }
            if unmodeled && unsupported {
                break;
            }
        }
        let active_desc =
            build_active_desc(source_rows, slice, self.data, &mut self.slow_ovr_entries);
        let id = u32::try_from(self.row_sets.len()).expect("row set count fits in u32");
        self.row_sets.push(RowSetEntry {
            source,
            pool_start,
            pool_len,
            has_unmodeled_attack_power: unmodeled,
            has_unsupported_effect: unsupported,
            active_desc,
        });
        self.row_set_dedup.insert(key, id);
        id
    }
}

fn build_active_desc(
    source_rows: &[AowAttackRow],
    indices: &[u16],
    data: &GameData,
    slow_out: &mut Vec<(usize, u8, u8)>,
) -> RowSetActiveDesc {
    let mut desc = RowSetActiveDesc::default();
    // Deduplicate `(ext_id, stat_idx, dmg_idx)` -> `is_fixed` (true subsumes false).
    let mut slow_local: Vec<(usize, u8, u8)> = Vec::new();
    let mut seen_overrides: Vec<(usize, u8, u8)> = Vec::new(); // (ext_id, mv_mask, fixed_mask)

    for &row_idx in indices {
        let row = &source_rows[usize::from(row_idx)];
        if row.is_lacking_fp || !row.is_damaging() || row.has_fixed_damage(&data.profile_id) {
            continue;
        }
        let mut mv_mask = 0_u8;
        let mut fixed_mask = 0_u8;
        let uses_fixed = row.uses_fixed_attack_base();
        for d in 0..DAMAGE_TYPE_COUNT {
            if row.motion_values[d] > 0.0 {
                mv_mask |= 1 << d;
            }
            if uses_fixed && row.attack_base[d] > 0.0 {
                fixed_mask |= 1 << d;
            }
        }
        let Some(ext_id) = row.overwrite_attack_element_correct_id else {
            desc.weapon_mv_dmg_mask |= mv_mask;
            desc.weapon_fixed_dmg_mask |= fixed_mask;
            continue;
        };
        if let Some(entry) = seen_overrides.iter_mut().find(|entry| entry.0 == ext_id) {
            entry.1 |= mv_mask;
            entry.2 |= fixed_mask;
        } else {
            seen_overrides.push((ext_id, mv_mask, fixed_mask));
        }
    }

    for (ext_id, mv_mask, fixed_mask) in seen_overrides {
        let Some(ext) = data.attack_element_ext(ext_id) else {
            // Mirrors `damage_type_stat_can_scale`: missing override ext contributes nothing.
            continue;
        };
        let combined = mv_mask | fixed_mask;
        for d in 0..DAMAGE_TYPE_COUNT {
            let d_bit = 1_u8 << d;
            if (combined & d_bit) == 0 {
                continue;
            }
            let is_fixed = (fixed_mask & d_bit) != 0;
            let is_mv = (mv_mask & d_bit) != 0;
            for s in 0..COMBAT_STAT_COUNT {
                if !ext.stat_scales(s, d) {
                    continue;
                }
                let s_bit = 1_u8 << s;
                match ext.overwrite_rate(s, d) {
                    Some(ow) => {
                        if ow > 0.0 {
                            if is_fixed {
                                desc.ovr_fixed_always_stats |= s_bit;
                            }
                            if is_mv {
                                desc.ovr_mv_always_by_dmg[d] |= s_bit;
                            }
                        }
                    }
                    None => {
                        let inf = ext.influence_rate(s, d);
                        if inf >= 1.0 {
                            // For `inf >= 1.0` (including +inf), IEEE-754 `w * inf > 0.0`
                            // is bit-exact with `w > 0.0` (no subnormal underflow possible).
                            if is_fixed {
                                desc.ovr_fixed_if_pos_stats |= s_bit;
                            }
                            if is_mv {
                                desc.ovr_mv_if_pos_by_dmg[d] |= s_bit;
                            }
                        } else {
                            // `inf < 1.0` or `inf.is_nan()` (covers subnormal underflow,
                            // 0.0, negative influence, and NaN). Evaluate exactly at query time.
                            let flag = if is_fixed { SLOW_ENTRY_FIXED_FLAG } else { 0 };
                            let s_u8 = s as u8;
                            let d_u8 = d as u8;
                            if let Some(existing) = slow_local.iter_mut().find(|entry| {
                                entry.0 == ext_id
                                    && entry.1 == s_u8
                                    && (entry.2 & SLOW_ENTRY_DMG_MASK) == d_u8
                            }) {
                                existing.2 |= flag;
                            } else {
                                slow_local.push((ext_id, s_u8, d_u8 | flag));
                            }
                        }
                    }
                }
            }
        }
    }

    if !slow_local.is_empty() {
        let start = u32::try_from(slow_out.len()).expect("slow override pool fits in u32");
        let len = u16::try_from(slow_local.len()).expect("row set slow overrides fit in u16");
        slow_out.extend_from_slice(&slow_local);
        desc.slow_ovr_range = (start, len);
    }

    desc
}

impl SearchIndex {
    pub(crate) fn build(data: &GameData) -> Self {
        let mut aow_ord_by_id = HashMap::with_capacity(data.aows.len());
        let mut aow_bleed_scales = Vec::with_capacity(data.aows.len());
        for (idx, aow) in data.aows.iter().enumerate() {
            let ord = u16::try_from(idx).expect("aow count fits in u16");
            aow_ord_by_id.entry(aow.aow_id).or_insert(ord);
            aow_bleed_scales.push(
                aow.scaling_status_add.bleed > 0.0
                    && crate::math::uses_status_correction(aow.scaling_status_flags.bleed),
            );
        }

        // Intern distinct weapon affinities and non-empty weapon_type_keys into u64 bitmasks
        // when each fits within 64 tokens; otherwise fall back to `data.aow_compatible_with_weapon`.
        let mut affinity_bits: HashMap<&str, u64> = HashMap::new();
        let mut wtype_key_bits: HashMap<&str, u64> = HashMap::new();
        let mut fits_u64 = true;
        for weapon in &data.weapons {
            if !affinity_bits.contains_key(weapon.affinity.as_str()) {
                let idx = affinity_bits.len();
                if idx >= 64 {
                    fits_u64 = false;
                    break;
                }
                affinity_bits.insert(weapon.affinity.as_str(), 1_u64 << idx);
            }
            for key in weapon.weapon_type_keys.split('|').filter(|k| !k.is_empty()) {
                if !wtype_key_bits.contains_key(key) {
                    let idx = wtype_key_bits.len();
                    if idx >= 64 {
                        fits_u64 = false;
                        break;
                    }
                    wtype_key_bits.insert(key, 1_u64 << idx);
                }
            }
            if !fits_u64 {
                break;
            }
        }

        let aow_masks: Vec<(u64, u64)> = if fits_u64 {
            data.aows
                .iter()
                .map(|aow| {
                    let mut aff = 0_u64;
                    for tok in aow.valid_affinities.split('|') {
                        if let Some(&bit) = affinity_bits.get(tok) {
                            aff |= bit;
                        }
                    }
                    let mut keys = 0_u64;
                    for tok in aow.valid_weapon_types.split('|').filter(|k| !k.is_empty()) {
                        if let Some(&bit) = wtype_key_bits.get(tok) {
                            keys |= bit;
                        }
                    }
                    (aff, keys)
                })
                .collect()
        } else {
            Vec::new()
        };

        // Intern normalized weapon type names into dense `wtype_ord`.
        let mut wtype_ord_by_token: HashMap<String, u16> = HashMap::new();
        let mut weapon_wtype_ords: Vec<u16> = Vec::with_capacity(data.weapons.len());
        for weapon in &data.weapons {
            let norm = normalize_type_token(&weapon.weapon_type_name);
            let ord = if let Some(&existing) = wtype_ord_by_token.get(&norm) {
                existing
            } else {
                let next =
                    u16::try_from(wtype_ord_by_token.len()).expect("weapon type count fits in u16");
                wtype_ord_by_token.insert(norm, next);
                next
            };
            weapon_wtype_ords.push(ord);
        }

        // Deduplicate compatibility classes `(can_change_aow, affinity, weapon_type_keys)`.
        let mut compat_class_map: HashMap<(bool, &str, &str), u16> = HashMap::new();
        let mut compat_classes: Vec<Box<[u16]>> = Vec::new();
        let mut weapon_compat_classes: Vec<u16> = Vec::with_capacity(data.weapons.len());
        for weapon in &data.weapons {
            if !weapon.can_change_aow {
                weapon_compat_classes.push(NO_COMPAT_CLASS);
                continue;
            }
            let key = (
                weapon.can_change_aow,
                weapon.affinity.as_str(),
                weapon.weapon_type_keys.as_str(),
            );
            let class_id = if let Some(&existing) = compat_class_map.get(&key) {
                existing
            } else {
                let aows: Vec<u16> = if fits_u64 {
                    let w_aff = affinity_bits[weapon.affinity.as_str()];
                    let mut w_keys = 0_u64;
                    for tok in weapon.weapon_type_keys.split('|').filter(|k| !k.is_empty()) {
                        w_keys |= wtype_key_bits[tok];
                    }
                    aow_masks
                        .iter()
                        .enumerate()
                        .filter(|&(_, &(a_aff, a_keys))| {
                            (a_aff & w_aff) != 0 && (a_keys & w_keys) != 0
                        })
                        .map(|(ord, _)| ord as u16)
                        .collect()
                } else {
                    data.aows
                        .iter()
                        .enumerate()
                        .filter(|&(_, aow)| data.aow_compatible_with_weapon(aow, weapon))
                        .map(|(ord, _)| ord as u16)
                        .collect()
                };
                let id = u16::try_from(compat_classes.len())
                    .expect("compatibility class count fits in u16");
                compat_classes.push(aows.into_boxed_slice());
                compat_class_map.insert(key, id);
                id
            };
            weapon_compat_classes.push(class_id);
        }

        let mut builder = RowSetBuilder::new(data);
        let mut default_row_set: HashMap<(u16, u16), u32> = HashMap::new();
        let mut override_row_set: HashMap<(u16, &str), u32> = HashMap::new();
        let mut native_exact_row_set: HashMap<u32, u32> = HashMap::new();

        // Precompute default row sets for every `(aow_id, wtype_ord)` used by any compatible
        // weapon or non-exact native skill.
        for (weapon_ord, weapon) in data.weapons.iter().enumerate() {
            let wtype_ord = weapon_wtype_ords[weapon_ord];
            let norm_wtype = normalize_type_token(&weapon.weapon_type_name);
            let class_id = weapon_compat_classes[weapon_ord];
            if class_id != NO_COMPAT_CLASS {
                for &aow_ord in &compat_classes[usize::from(class_id)] {
                    let aow_id = data.aows[usize::from(aow_ord)].aow_id;
                    let key = (aow_id, wtype_ord);
                    default_row_set.entry(key).or_insert_with(|| {
                        let rows = data.aow_attack_rows(aow_id);
                        let indices = select_row_indices(rows, &norm_wtype);
                        builder.intern(RowSource::Aow(aow_id), indices)
                    });
                }
            }
            if let Some(skill_id) = weapon.native_skill_id {
                let exact_rows = data.native_skill_attack_rows(weapon.weapon_id);
                if exact_rows.is_empty() {
                    let key = (skill_id, wtype_ord);
                    default_row_set.entry(key).or_insert_with(|| {
                        let rows = data.aow_attack_rows(skill_id);
                        let indices = select_row_indices(rows, &norm_wtype);
                        builder.intern(RowSource::Aow(skill_id), indices)
                    });
                } else {
                    native_exact_row_set
                        .entry(weapon.weapon_id)
                        .or_insert_with(|| {
                            let indices = select_row_indices(exact_rows, &norm_wtype);
                            builder.intern(RowSource::NativeWeapon(weapon.weapon_id), indices)
                        });
                }
            }
        }

        // Build sparse sorted per-weapon overrides.
        let mut overrides_by_weapon: HashMap<u32, Vec<(u16, u32)>> = HashMap::new();
        for (&(aow_id, weapon_id), variant) in &data.aow_weapon_overrides {
            let rs = *override_row_set
                .entry((aow_id, variant.as_str()))
                .or_insert_with(|| {
                    let rows = data.aow_attack_rows(aow_id);
                    let indices: Vec<u16> = rows
                        .iter()
                        .enumerate()
                        .filter(|(_, row)| row.variant_weapon_type == variant.as_str())
                        .map(|(i, _)| u16::try_from(i).expect("row index fits in u16"))
                        .collect();
                    builder.intern(RowSource::Aow(aow_id), indices)
                });
            overrides_by_weapon
                .entry(weapon_id)
                .or_default()
                .push((aow_id, rs));
        }
        let weapon_overrides: HashMap<u32, Box<[(u16, u32)]>> = overrides_by_weapon
            .into_iter()
            .map(|(weapon_id, mut entries)| {
                entries.sort_by_key(|&(aow_id, _)| aow_id);
                (weapon_id, entries.into_boxed_slice())
            })
            .collect();

        // Build per-weapon metadata.
        let mut weapon_ord_meta = Vec::with_capacity(data.weapons.len());
        for (weapon_ord, weapon) in data.weapons.iter().enumerate() {
            let compat_class = weapon_compat_classes[weapon_ord];
            let wtype_ord = weapon_wtype_ords[weapon_ord];
            let has_overrides = weapon_overrides.contains_key(&weapon.weapon_id);
            let native_compatible = data.native_skill_compatible_with_weapon(weapon);
            let native_skill_id = weapon.native_skill_id;
            let native_aow_ord = native_skill_id
                .and_then(|id| aow_ord_by_id.get(&id).copied())
                .unwrap_or(NO_AOW_ORD);
            let native_has_exact_rows = native_skill_id
                .is_some_and(|_| !data.native_skill_attack_rows(weapon.weapon_id).is_empty());
            let native_row_set = if !native_compatible {
                NO_ROW_SET
            } else if let Some(skill_id) = native_skill_id {
                if native_has_exact_rows {
                    native_exact_row_set
                        .get(&weapon.weapon_id)
                        .copied()
                        .unwrap_or(NO_ROW_SET)
                } else if let Some(ovr_entries) = weapon_overrides.get(&weapon.weapon_id)
                    && let Ok(pos) = ovr_entries.binary_search_by_key(&skill_id, |&(id, _)| id)
                {
                    ovr_entries[pos].1
                } else {
                    default_row_set
                        .get(&(skill_id, wtype_ord))
                        .copied()
                        .unwrap_or(NO_ROW_SET)
                }
            } else {
                NO_ROW_SET
            };
            let native_unmodeled = native_row_set != NO_ROW_SET
                && builder.row_sets[native_row_set as usize].has_unmodeled_attack_power;
            weapon_ord_meta.push(WeaponIndexMeta {
                compat_class,
                wtype_ord,
                has_overrides,
                native_compatible,
                native_has_exact_rows,
                native_skill_id,
                native_aow_ord,
                native_row_set,
                native_unmodeled,
            });
        }

        let lazy_routes: Box<[LazyCompiledRoutes]> = (0..builder.row_sets.len())
            .map(|_| OnceLock::new())
            .collect();

        Self {
            aow_ord_by_id,
            aow_bleed_scales: aow_bleed_scales.into_boxed_slice(),
            weapon_ord_meta: weapon_ord_meta.into_boxed_slice(),
            compat_classes: compat_classes.into_boxed_slice(),
            row_idx_pool: builder.row_idx_pool.into_boxed_slice(),
            row_sets: builder.row_sets.into_boxed_slice(),
            lazy_routes,
            slow_ovr_entries: builder.slow_ovr_entries.into_boxed_slice(),
            default_row_set,
            weapon_overrides,
            native_exact_row_set,
            wtype_ord_by_token,
        }
    }

    pub(crate) fn weapon_meta(&self, weapon_ord: usize) -> &WeaponIndexMeta {
        &self.weapon_ord_meta[weapon_ord]
    }

    pub(crate) fn compat_class_aows(&self, class_id: u16) -> &[u16] {
        if class_id == NO_COMPAT_CLASS {
            &[]
        } else {
            &self.compat_classes[usize::from(class_id)]
        }
    }

    #[cfg(test)]
    pub(crate) fn aow_ord_by_id(&self, aow_id: u16) -> Option<u16> {
        self.aow_ord_by_id.get(&aow_id).copied()
    }

    pub(crate) fn aow_bleed_scales(&self, aow_ord: u16) -> bool {
        if aow_ord == NO_AOW_ORD {
            false
        } else {
            self.aow_bleed_scales[usize::from(aow_ord)]
        }
    }

    pub(crate) fn row_set_for_weapon_aow(
        &self,
        weapon_id: u32,
        meta: &WeaponIndexMeta,
        aow_id: u16,
    ) -> u32 {
        if meta.has_overrides
            && let Some(entries) = self.weapon_overrides.get(&weapon_id)
            && let Ok(pos) = entries.binary_search_by_key(&aow_id, |&(id, _)| id)
        {
            return entries[pos].1;
        }
        self.default_row_set
            .get(&(aow_id, meta.wtype_ord))
            .copied()
            .unwrap_or(NO_ROW_SET)
    }

    #[cfg(test)]
    pub(crate) fn weapon_override_row_set(&self, weapon_id: u32, aow_id: u16) -> Option<u32> {
        let entries = self.weapon_overrides.get(&weapon_id)?;
        entries
            .binary_search_by_key(&aow_id, |&(id, _)| id)
            .ok()
            .map(|pos| entries[pos].1)
    }

    #[cfg(test)]
    pub(crate) fn default_row_set(&self, aow_id: u16, wtype_ord: u16) -> u32 {
        self.default_row_set
            .get(&(aow_id, wtype_ord))
            .copied()
            .unwrap_or(NO_ROW_SET)
    }

    #[cfg(test)]
    pub(crate) fn native_exact_row_set(&self, weapon_id: u32) -> u32 {
        self.native_exact_row_set
            .get(&weapon_id)
            .copied()
            .unwrap_or(NO_ROW_SET)
    }

    #[cfg(test)]
    pub(crate) fn wtype_ord(&self, weapon_type_name: &str) -> Option<u16> {
        self.wtype_ord_by_token
            .get(&normalize_type_token(weapon_type_name))
            .copied()
    }

    pub(crate) fn row_set_entry(&self, row_set_id: u32) -> Option<&RowSetEntry> {
        if row_set_id == NO_ROW_SET {
            None
        } else {
            self.row_sets.get(row_set_id as usize)
        }
    }

    pub(crate) fn row_set_indices(&self, row_set_id: u32) -> &[u16] {
        if row_set_id == NO_ROW_SET {
            return &[];
        }
        let entry = &self.row_sets[row_set_id as usize];
        let start = entry.pool_start as usize;
        &self.row_idx_pool[start..start + usize::from(entry.pool_len)]
    }

    pub(crate) fn source_rows<'d>(
        &self,
        source: RowSource,
        data: &'d GameData,
    ) -> &'d [AowAttackRow] {
        match source {
            RowSource::Aow(aow_id) => data.aow_attack_rows(aow_id),
            RowSource::NativeWeapon(weapon_id) => data.native_skill_attack_rows(weapon_id),
        }
    }

    pub(crate) fn row_set_source_and_indices<'d>(
        &self,
        row_set_id: u32,
        data: &'d GameData,
    ) -> Option<(&'d [AowAttackRow], &[u16])> {
        let entry = self.row_set_entry(row_set_id)?;
        let source_rows = self.source_rows(entry.source, data);
        let start = entry.pool_start as usize;
        let indices = &self.row_idx_pool[start..start + usize::from(entry.pool_len)];
        Some((source_rows, indices))
    }

    pub(crate) fn row_set_rows<'d>(
        &self,
        row_set_id: u32,
        data: &'d GameData,
    ) -> Vec<&'d AowAttackRow> {
        let Some((source_rows, indices)) = self.row_set_source_and_indices(row_set_id, data) else {
            return Vec::new();
        };
        indices
            .iter()
            .map(|&idx| &source_rows[usize::from(idx)])
            .collect()
    }

    #[cfg(test)]
    pub(crate) fn row_set_count(&self) -> usize {
        self.row_sets.len()
    }

    pub(crate) fn compiled_routes_with_source<'d>(
        &self,
        row_set_id: u32,
        data: &'d GameData,
    ) -> Result<Option<CompiledRoutesWithSource<'_, 'd>>, SearchError> {
        if row_set_id == NO_ROW_SET {
            return Ok(Some((&[], &[])));
        }
        let idx = row_set_id as usize;
        let entry = &self.row_sets[idx];
        let source_rows = self.source_rows(entry.source, data);
        let result = self.lazy_routes[idx].get_or_init(|| {
            let indices = self.row_set_indices(row_set_id);
            let rows: Vec<&AowAttackRow> = indices
                .iter()
                .map(|&row_idx| &source_rows[usize::from(row_idx)])
                .collect();
            compile_scalar_aow_routes(data, &rows, indices)
        });
        match result {
            Ok(Some(routes)) => Ok(Some((routes.as_ref(), source_rows))),
            Ok(None) => Ok(None),
            Err(error) => Err(error.clone()),
        }
    }

    #[cfg(test)]
    pub(crate) fn compiled_routes(
        &self,
        row_set_id: u32,
        data: &GameData,
    ) -> Result<Option<&[CompiledScalarRoute]>, SearchError> {
        self.compiled_routes_with_source(row_set_id, data)
            .map(|opt| opt.map(|(routes, _)| routes))
    }

    /// Exact 5-bit active combat stat mask for `(weapon, aow_ord, row_set_id)`, matching
    /// `preparation::active_stats_for_choice_with_base` bit-for-bit.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn active_mask_for_choice(
        &self,
        weapon_desc: &WeaponRecordDesc,
        weapon_scaling: &[f32; COMBAT_STAT_COUNT],
        mut active: u8,
        weapon_bleed: bool,
        aow_ord: u16,
        row_set_id: u32,
        data: &GameData,
    ) -> u8 {
        const ALL_STATS: u8 = (1 << COMBAT_STAT_COUNT) - 1;
        if (active & (1 << STAT_ARC)) == 0
            && !weapon_bleed
            && data.rules.status_buildup_scales
            && (weapon_desc.scaling_pos_mask & (1 << STAT_ARC)) != 0
            && self.aow_bleed_scales(aow_ord)
        {
            active |= 1 << STAT_ARC;
        }
        if active == ALL_STATS || row_set_id == NO_ROW_SET {
            return active;
        }
        let desc = &self.row_sets[row_set_id as usize].active_desc;

        let mut weapon_dmgs =
            (desc.weapon_mv_dmg_mask & weapon_desc.base_pos_mask) | desc.weapon_fixed_dmg_mask;
        while weapon_dmgs != 0 {
            let d = weapon_dmgs.trailing_zeros() as usize;
            active |= weapon_desc.by_dmg[d];
            weapon_dmgs &= weapon_dmgs - 1;
        }

        active |= desc.ovr_fixed_always_stats;
        active |= desc.ovr_fixed_if_pos_stats & weapon_desc.scaling_pos_mask;

        let mut mv_dmgs = weapon_desc.base_pos_mask;
        while mv_dmgs != 0 {
            let d = mv_dmgs.trailing_zeros() as usize;
            active |= desc.ovr_mv_always_by_dmg[d]
                | (desc.ovr_mv_if_pos_by_dmg[d] & weapon_desc.scaling_pos_mask);
            mv_dmgs &= mv_dmgs - 1;
        }

        if desc.slow_ovr_range.1 != 0 && active != ALL_STATS {
            let start = desc.slow_ovr_range.0 as usize;
            let end = start + usize::from(desc.slow_ovr_range.1);
            for &(ext_id, stat_idx, dmg_and_flag) in &self.slow_ovr_entries[start..end] {
                let s = usize::from(stat_idx);
                let bit = 1_u8 << s;
                if (active & bit) != 0 {
                    continue;
                }
                let d = usize::from(dmg_and_flag & SLOW_ENTRY_DMG_MASK);
                let always = (dmg_and_flag & SLOW_ENTRY_FIXED_FLAG) != 0;
                if (always || (weapon_desc.base_pos_mask & (1 << d)) != 0)
                    && let Some(ext) = data.attack_element_ext(ext_id)
                    && weapon_scaling[s] * ext.influence_rate(s, d) > 0.0
                {
                    active |= bit;
                }
            }
        }

        active
    }
}

pub(crate) fn normalize_type_token(value: &str) -> String {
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

fn is_placeholder_variant(variant: &str) -> bool {
    let normalized = normalize_type_token(variant);
    normalized.starts_with("var")
        && normalized.get(3..).is_some_and(|suffix| {
            !suffix.is_empty() && suffix.chars().all(|ch| ch.is_ascii_digit())
        })
}

fn raw_name_without_variant_prefix(raw_name: &str) -> &str {
    if let Some(remainder) = raw_name
        .strip_prefix('[')
        .and_then(|tail| tail.split_once(']').map(|(_, remainder)| remainder.trim()))
    {
        return remainder;
    }
    raw_name
}

fn select_row_indices(rows: &[AowAttackRow], normalized_weapon_type: &str) -> Vec<u16> {
    if rows.is_empty() {
        return Vec::new();
    }

    let matched: Vec<u16> = rows
        .iter()
        .enumerate()
        .filter(|(_, row)| {
            !row.variant_weapon_type.is_empty()
                && normalize_type_token(&row.variant_weapon_type) == normalized_weapon_type
        })
        .map(|(idx, _)| u16::try_from(idx).expect("row index fits in u16"))
        .collect();
    if !matched.is_empty() {
        return matched;
    }

    let generic: Vec<u16> = rows
        .iter()
        .enumerate()
        .filter(|(_, row)| row.variant_weapon_type.is_empty())
        .map(|(idx, _)| u16::try_from(idx).expect("row index fits in u16"))
        .collect();
    if !generic.is_empty() {
        return generic;
    }

    let placeholder: Vec<(u16, &AowAttackRow)> = rows
        .iter()
        .enumerate()
        .filter(|(_, row)| is_placeholder_variant(&row.variant_weapon_type))
        .map(|(idx, row)| (u16::try_from(idx).expect("row index fits in u16"), row))
        .collect();
    if placeholder.is_empty() {
        return Vec::new();
    }

    let mut seen = HashSet::new();
    let mut deduped = Vec::new();
    for (idx, row) in placeholder {
        let key = raw_name_without_variant_prefix(&row.raw_name).to_ascii_lowercase();
        if seen.insert(key) {
            deduped.push(idx);
        }
    }
    deduped
}

#[cfg(test)]
pub(crate) fn bools_to_mask(flags: [bool; COMBAT_STAT_COUNT]) -> u8 {
    let mut mask = 0_u8;
    for (s, flag) in flags.into_iter().enumerate() {
        if flag {
            mask |= 1 << s;
        }
    }
    mask
}

pub(crate) fn mask_to_bools(mask: u8) -> [bool; COMBAT_STAT_COUNT] {
    std::array::from_fn(|s| (mask & (1 << s)) != 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::{CONVERGENCE_PROFILE_ID, VANILLA_PROFILE_ID, load_embedded_game_profile};
    use crate::math::{
        RouteHandling, has_unmodeled_attack_power as math_has_unmodeled_attack_power,
        prepare_scalar_aow_routes,
    };
    use crate::model::{
        Aow, AowEffect, AowEffectRole, AttackElementCorrect, AttackElementCorrectExt,
        DataCapabilities, DataRules, DisplayPoiseDamage, PhysicalAttackAttribute, ReinforceLevel,
        STANCE_MOVE_COUNT, StaminaCostMode, StatusBuildup, StatusCorrectionFlags, StatusCurveIds,
        StatusEffectSource,
    };

    fn assert_send_sync_static<T: Send + Sync + 'static>() {}

    #[test]
    fn search_index_is_send_sync_static() {
        assert_send_sync_static::<SearchIndex>();
        assert_send_sync_static::<SearchIndexSlot>();
    }

    fn legacy_select_attack_rows<'a>(
        rows: &'a [AowAttackRow],
        weapon: &Weapon,
    ) -> Vec<&'a AowAttackRow> {
        if rows.is_empty() {
            return Vec::new();
        }
        let target = normalize_type_token(&weapon.weapon_type_name);
        let matched: Vec<&AowAttackRow> = rows
            .iter()
            .filter(|row| {
                !row.variant_weapon_type.is_empty()
                    && normalize_type_token(&row.variant_weapon_type) == target
            })
            .collect();
        if !matched.is_empty() {
            return matched;
        }
        let generic: Vec<&AowAttackRow> = rows
            .iter()
            .filter(|row| row.variant_weapon_type.is_empty())
            .collect();
        if !generic.is_empty() {
            return generic;
        }
        let placeholder: Vec<&AowAttackRow> = rows
            .iter()
            .filter(|row| is_placeholder_variant(&row.variant_weapon_type))
            .collect();
        if placeholder.is_empty() {
            return Vec::new();
        }
        let mut seen = HashSet::new();
        let mut deduped = Vec::new();
        for row in placeholder {
            let key = raw_name_without_variant_prefix(&row.raw_name).to_ascii_lowercase();
            if seen.insert(key) {
                deduped.push(row);
            }
        }
        deduped
    }

    fn legacy_select_aow_rows<'a>(
        aow_id: u16,
        weapon: &Weapon,
        data: &'a GameData,
    ) -> Vec<&'a AowAttackRow> {
        let rows = data.aow_attack_rows(aow_id);
        if let Some(ovr) = data.aow_weapon_override(aow_id, weapon.weapon_id) {
            return rows
                .iter()
                .filter(|row| row.variant_weapon_type == ovr)
                .collect();
        }
        legacy_select_attack_rows(rows, weapon)
    }

    fn legacy_unmodeled(rows: &[&AowAttackRow], data: &GameData) -> bool {
        rows.iter()
            .any(|row| !row.is_lacking_fp && math_has_unmodeled_attack_power(row, data))
    }

    fn legacy_unsupported(rows: &[&AowAttackRow], data: &GameData) -> bool {
        rows.iter().any(|row| {
            !row.is_lacking_fp
                && data
                    .aow_effects(row.aow_id, row.sheet_row)
                    .iter()
                    .chain(data.aow_effects(row.aow_id, 0))
                    .any(|effect| !effect.is_supported)
        })
    }

    fn legacy_active_stats(
        weapon: &Weapon,
        aow: Option<&Aow>,
        attack_rows: &[&AowAttackRow],
        data: &GameData,
        base_active: [bool; COMBAT_STAT_COUNT],
        weapon_bleed: bool,
    ) -> [bool; COMBAT_STAT_COUNT] {
        let mut active = base_active;
        if !active[STAT_ARC]
            && !weapon_bleed
            && data.rules.status_buildup_scales
            && weapon.scaling[STAT_ARC] > 0.0
        {
            active[STAT_ARC] = aow.is_some_and(|aow| {
                aow.scaling_status_add.bleed > 0.0
                    && crate::math::uses_status_correction(aow.scaling_status_flags.bleed)
            });
        }
        if active.iter().all(|s| *s) {
            return active;
        }
        let mut pairs = Vec::new();
        for row in attack_rows {
            let scales =
                !row.is_lacking_fp && row.is_damaging() && !row.has_fixed_damage(&data.profile_id);
            for damage_idx in 0..DAMAGE_TYPE_COUNT {
                if scales
                    && (weapon.base[damage_idx] > 0.0 && row.motion_values[damage_idx] > 0.0
                        || row.uses_fixed_attack_base() && row.attack_base[damage_idx] > 0.0)
                {
                    let pair = (row.overwrite_attack_element_correct_id, damage_idx);
                    if !pairs.contains(&pair) {
                        pairs.push(pair);
                    }
                }
            }
        }
        for (stat_idx, slot) in active.iter_mut().enumerate() {
            *slot = *slot
                || pairs.iter().any(|&(override_id, damage_idx)| {
                    let id = override_id.unwrap_or(weapon.attack_element_correct_id);
                    let record = match (data.attack_element_ext(id), override_id) {
                        (Some(ext), _) => Record::Ext(ext),
                        (None, Some(_)) => return false,
                        (None, None) => match data.attack_element(id) {
                            Some(plain) => Record::Plain(plain),
                            None => return weapon.scaling[stat_idx] > 0.0,
                        },
                    };
                    record.scales(stat_idx, damage_idx)
                        && record.ar_scaling(weapon.scaling[stat_idx], stat_idx, damage_idx) > 0.0
                });
        }
        active
    }

    fn legacy_weapon_base_active(
        weapon: &Weapon,
        data: &GameData,
    ) -> ([bool; COMBAT_STAT_COUNT], bool) {
        let weapon_bleed = if !data.rules.status_buildup_scales
            || weapon.scaling[STAT_ARC] <= 0.0
            || weapon.scaling[STAT_ARC].is_nan()
        {
            false
        } else {
            let levels = data
                .reinforce
                .get(usize::from(weapon.reinforce_type))
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            levels.iter().enumerate().any(|(lvl, entry)| {
                if entry.is_none() {
                    return false;
                }
                let mut source = data.weapon_passive(weapon.weapon_id);
                if let Some(overlay) = data.weapon_passive_overlay(weapon.weapon_id, lvl as u8) {
                    crate::math::merge_status_value(
                        &mut source.buildup.bleed,
                        &mut source.correction_flags.bleed,
                        overlay.buildup.bleed,
                        overlay.correction_flags.bleed,
                    );
                }
                source.buildup.bleed > 0.0
                    && crate::math::uses_status_correction(source.correction_flags.bleed)
            })
        };
        let active = std::array::from_fn(|s| {
            (s == STAT_ARC && weapon_bleed)
                || (0..DAMAGE_TYPE_COUNT).any(|d| {
                    if weapon.base[d] <= 0.0 {
                        return false;
                    }
                    let id = weapon.attack_element_correct_id;
                    let record = match data.attack_element_ext(id) {
                        Some(ext) => Record::Ext(ext),
                        None => match data.attack_element(id) {
                            Some(plain) => Record::Plain(plain),
                            None => return weapon.scaling[s] > 0.0,
                        },
                    };
                    record.scales(s, d) && record.ar_scaling(weapon.scaling[s], s, d) > 0.0
                })
        });
        (active, weapon_bleed)
    }

    fn row_ptrs(rows: &[&AowAttackRow]) -> Vec<*const AowAttackRow> {
        rows.iter().map(|&r| r as *const AowAttackRow).collect()
    }

    fn assert_row_set_matches(
        index: &SearchIndex,
        data: &GameData,
        row_set_id: u32,
        expected: &[&AowAttackRow],
        context: &str,
    ) {
        let actual = index.row_set_rows(row_set_id, data);
        assert_eq!(
            row_ptrs(&actual),
            row_ptrs(expected),
            "rows mismatch: {context}"
        );
        let (actual_unmodeled, actual_unsupported) = match index.row_set_entry(row_set_id) {
            Some(entry) => (
                entry.has_unmodeled_attack_power,
                entry.has_unsupported_effect,
            ),
            None => (false, false),
        };
        assert_eq!(
            actual_unmodeled,
            legacy_unmodeled(expected, data),
            "unmodeled mismatch: {context}"
        );
        assert_eq!(
            actual_unsupported,
            legacy_unsupported(expected, data),
            "unsupported mismatch: {context}"
        );
    }

    #[test]
    fn search_index_compat_and_row_selection_matches_legacy_on_both_profiles() {
        for profile in [VANILLA_PROFILE_ID, CONVERGENCE_PROFILE_ID] {
            let data = load_embedded_game_profile(profile).expect("profile");
            let index = data.search_index();
            assert_eq!(index.weapon_ord_meta.len(), data.weapons.len());

            let mut checked_pairs = 0_usize;
            let mut checked_natives = 0_usize;
            for (weapon_ord, weapon) in data.weapons.iter().enumerate() {
                let meta = index.weapon_meta(weapon_ord);
                assert_eq!(
                    meta.has_overrides,
                    data.has_aow_weapon_override(weapon.weapon_id)
                );
                assert_eq!(
                    meta.native_compatible,
                    data.native_skill_compatible_with_weapon(weapon)
                );
                assert_eq!(meta.native_skill_id, weapon.native_skill_id);
                assert_eq!(
                    meta.wtype_ord,
                    index
                        .wtype_ord(&weapon.weapon_type_name)
                        .expect("wtype_ord present")
                );

                let expected_compat: Vec<u16> = data
                    .aows
                    .iter()
                    .enumerate()
                    .filter(|&(_, aow)| data.aow_compatible_with_weapon(aow, weapon))
                    .map(|(i, _)| i as u16)
                    .collect();
                assert_eq!(
                    index.compat_class_aows(meta.compat_class),
                    expected_compat.as_slice(),
                    "{profile} weapon {}",
                    weapon.weapon_id
                );

                for &aow_ord in index.compat_class_aows(meta.compat_class) {
                    let aow = &data.aows[usize::from(aow_ord)];
                    assert_eq!(index.aow_ord_by_id(aow.aow_id), Some(aow_ord));
                    let rs = index.row_set_for_weapon_aow(weapon.weapon_id, meta, aow.aow_id);
                    let expected_rows = legacy_select_aow_rows(aow.aow_id, weapon, &data);
                    assert_row_set_matches(
                        index,
                        &data,
                        rs,
                        &expected_rows,
                        &format!("{profile} weapon={} aow={}", weapon.weapon_id, aow.aow_id),
                    );
                    if data
                        .aow_weapon_override(aow.aow_id, weapon.weapon_id)
                        .is_some()
                    {
                        assert_eq!(
                            index.weapon_override_row_set(weapon.weapon_id, aow.aow_id),
                            Some(rs)
                        );
                    } else {
                        assert_eq!(
                            index.weapon_override_row_set(weapon.weapon_id, aow.aow_id),
                            None
                        );
                        assert_eq!(rs, index.default_row_set(aow.aow_id, meta.wtype_ord));
                    }
                    checked_pairs += 1;
                }

                if meta.native_compatible {
                    let skill_id = weapon.native_skill_id.expect("native skill id");
                    let exact = data.native_skill_attack_rows(weapon.weapon_id);
                    assert_eq!(meta.native_has_exact_rows, !exact.is_empty());
                    let expected_rows = if exact.is_empty() {
                        legacy_select_aow_rows(skill_id, weapon, &data)
                    } else {
                        assert_eq!(
                            meta.native_row_set,
                            index.native_exact_row_set(weapon.weapon_id)
                        );
                        legacy_select_attack_rows(exact, weapon)
                    };
                    assert_row_set_matches(
                        index,
                        &data,
                        meta.native_row_set,
                        &expected_rows,
                        &format!(
                            "{profile} native weapon={} skill={skill_id}",
                            weapon.weapon_id
                        ),
                    );
                    assert_eq!(
                        meta.native_unmodeled,
                        legacy_unmodeled(&expected_rows, &data)
                    );
                    checked_natives += 1;
                } else {
                    assert_eq!(meta.native_row_set, NO_ROW_SET);
                    assert!(!meta.native_unmodeled);
                }
            }
            assert!(checked_pairs > 1_000, "{profile}: {checked_pairs}");
            assert!(checked_natives > 100, "{profile}: {checked_natives}");
        }
    }

    #[test]
    fn active_stats_desc_matches_legacy_on_every_shipped_pair() {
        for profile in [VANILLA_PROFILE_ID, CONVERGENCE_PROFILE_ID] {
            let data = load_embedded_game_profile(profile).expect("profile");
            let index = data.search_index();
            let mut checked = 0_usize;

            for (weapon_ord, weapon) in data.weapons.iter().enumerate() {
                let meta = index.weapon_meta(weapon_ord);
                let weapon_desc = WeaponRecordDesc::from_weapon(weapon, &data);
                let (base_active, weapon_bleed) = legacy_weapon_base_active(weapon, &data);
                let base_mask = bools_to_mask(base_active);
                let expected_ar_mask = bools_to_mask(std::array::from_fn(|s| {
                    (0..DAMAGE_TYPE_COUNT).any(|d| {
                        weapon.base[d] > 0.0
                            && match data.attack_element_ext(weapon.attack_element_correct_id) {
                                Some(ext) => {
                                    ext.stat_scales(s, d)
                                        && Record::Ext(ext).ar_scaling(weapon.scaling[s], s, d)
                                            > 0.0
                                }
                                None => match data.attack_element(weapon.attack_element_correct_id)
                                {
                                    Some(plain) => {
                                        plain.scales[s][d]
                                            && Record::Plain(plain).ar_scaling(
                                                weapon.scaling[s],
                                                s,
                                                d,
                                            ) > 0.0
                                    }
                                    None => weapon.scaling[s] > 0.0,
                                },
                            }
                    })
                }));
                assert_eq!(weapon_desc.ar_active_mask, expected_ar_mask);

                for &aow_ord in index.compat_class_aows(meta.compat_class) {
                    let aow = &data.aows[usize::from(aow_ord)];
                    let rs = index.row_set_for_weapon_aow(weapon.weapon_id, meta, aow.aow_id);
                    let rows = index.row_set_rows(rs, &data);
                    let expected = legacy_active_stats(
                        weapon,
                        Some(aow),
                        &rows,
                        &data,
                        base_active,
                        weapon_bleed,
                    );
                    let actual = index.active_mask_for_choice(
                        &weapon_desc,
                        &weapon.scaling,
                        base_mask,
                        weapon_bleed,
                        aow_ord,
                        rs,
                        &data,
                    );
                    assert_eq!(
                        mask_to_bools(actual),
                        expected,
                        "{profile} weapon={} aow={}",
                        weapon.weapon_id,
                        aow.aow_id
                    );
                    checked += 1;
                }

                if meta.native_compatible {
                    let aow = (meta.native_aow_ord != NO_AOW_ORD)
                        .then(|| &data.aows[usize::from(meta.native_aow_ord)]);
                    let rows = index.row_set_rows(meta.native_row_set, &data);
                    let expected =
                        legacy_active_stats(weapon, aow, &rows, &data, base_active, weapon_bleed);
                    let actual = index.active_mask_for_choice(
                        &weapon_desc,
                        &weapon.scaling,
                        base_mask,
                        weapon_bleed,
                        meta.native_aow_ord,
                        meta.native_row_set,
                        &data,
                    );
                    assert_eq!(
                        mask_to_bools(actual),
                        expected,
                        "{profile} native weapon={}",
                        weapon.weapon_id
                    );
                    checked += 1;
                }
            }
            assert!(checked > 1_000, "{profile}: {checked}");
        }
    }

    fn make_synthetic_weapon(id: u32, affinity: &str, type_key: &str, scaling: [f32; 5]) -> Weapon {
        Weapon {
            weapon_id: id,
            name: format!("W{id}"),
            affinity: affinity.into(),
            native_skill_id: None,
            native_skill_name: None,
            weapon_type_id: 1,
            weapon_type_name: "Straight Sword".into(),
            weapon_type_keys: type_key.into(),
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
            scaling,
            requirements: [0; COMBAT_STAT_COUNT],
            reinforce_type: 0,
            attack_element_correct_id: 10,
            damage_curve_ids: [0; DAMAGE_TYPE_COUNT],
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

    fn make_synthetic_row(
        aow_id: u16,
        sheet_row: u16,
        ovr_id: Option<usize>,
        mv: [f32; 5],
        fixed: [f32; 5],
    ) -> AowAttackRow {
        AowAttackRow {
            sheet_row,
            aow_id,
            aow_name: "Synth".into(),
            raw_name: format!("R{sheet_row}"),
            variant_weapon_type: String::new(),
            hit_order: 0,
            is_lacking_fp: false,
            atk_id: u32::from(sheet_row),
            overwrite_attack_element_correct_id: ovr_id,
            is_disable_both_hands_bonus: false,
            is_add_base_atk: fixed.iter().any(|&v| v > 0.0),
            is_arrow_attack: false,
            is_bullet_attack: false,
            is_throw_attack: false,
            physical_attack_attribute: PhysicalAttackAttribute::Standard,
            motion_values: mv,
            attack_base: fixed,
            status_mv: 0.0,
            weapon_buff_mv: 0.0,
            poise_mv: 0.0,
            poise_base: 0.0,
            stamina_cost: 0.0,
            stamina_cost_mode: StaminaCostMode::WeaponScaled,
        }
    }

    fn make_synthetic_game_data(
        weapons: Vec<Weapon>,
        aows: Vec<Aow>,
        aow_attack_rows: HashMap<u16, Vec<AowAttackRow>>,
        attack_element_correct: Vec<(usize, AttackElementCorrect)>,
        attack_element_correct_ext: HashMap<usize, AttackElementCorrectExt>,
    ) -> GameData {
        GameData {
            dataset_version: "test".into(),
            model_version: "test".into(),
            profile_id: "test".into(),
            profile_display_name: "Test".into(),
            capabilities: DataCapabilities {
                weapon_ar: true,
                weapon_ar_for_ammunition: true,
                class_budget: false,
                status_buildup: true,
                weapon_passives: true,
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
                status_buildup_scales: true,
            },
            weapons,
            reinforce: vec![vec![Some(ReinforceLevel {
                damage_mult: [1.0; DAMAGE_TYPE_COUNT],
                scaling_mult: [1.0; COMBAT_STAT_COUNT],
                base_attack_mult: 1.0,
            })]],
            calc_correct: vec![Some(vec![Some(0.0); 149])],
            calc_curve_meta: vec![None],
            attack_element_correct,
            attack_element_correct_ext,
            aows,
            aow_attack_rows,
            aow_weapon_overrides: HashMap::new(),
            aow_override_weapons: HashSet::new(),
            native_skill_attack_rows: HashMap::new(),
            aow_route_assignments: HashMap::new(),
            aow_effects: HashMap::new(),
            weapon_passives: HashMap::new(),
            weapon_passive_overlays: HashMap::new(),
            starting_classes: Vec::new(),
            search_index: SearchIndexSlot::default(),
        }
    }

    #[test]
    fn active_stats_desc_handles_synthetic_override_edge_cases_and_gt64_fallback() {
        let make_aow = |id: u16, affs: &str, keys: &str| Aow {
            aow_id: id,
            name: format!("Aow{id}"),
            bleed_buildup_add: 0.0,
            frost_buildup_add: 0.0,
            poison_buildup_add: 0.0,
            scarlet_rot_buildup_add: 0.0,
            valid_weapon_types: keys.into(),
            valid_affinities: affs.into(),
            buff_attack_power: [0.0; DAMAGE_TYPE_COUNT],
            scaling_status_add: StatusBuildup::default(),
            scaling_status_flags: StatusCorrectionFlags::default(),
            persistent_weapon_status_add: StatusBuildup::default(),
            persistent_on_hit_status_add: StatusBuildup::default(),
            buff_activation_action_id: None,
            buff_exact: OnceLock::new(),
        };

        let mut ext_edge = AttackElementCorrectExt {
            scales: [[false; DAMAGE_TYPE_COUNT]; COMBAT_STAT_COUNT],
            overwrite: [[None; DAMAGE_TYPE_COUNT]; COMBAT_STAT_COUNT],
            influence: [[1.0; DAMAGE_TYPE_COUNT]; COMBAT_STAT_COUNT],
        };
        // stat 0: explicit overwrite > 0 on zero-scaling weapon
        ext_edge.scales[0][0] = true;
        ext_edge.overwrite[0][0] = Some(0.5);
        // stat 1: explicit overwrite = Some(0.0) suppressing positive scaling
        ext_edge.scales[1][0] = true;
        ext_edge.overwrite[1][0] = Some(0.0);
        // stat 2: subnormal scaling * influence underflowing to 0.0
        ext_edge.scales[2][0] = true;
        ext_edge.influence[2][0] = 0.25;
        // stat 3: influence = 0.0 (on magic fixed base)
        ext_edge.scales[3][1] = true;
        ext_edge.influence[3][1] = 0.0;
        // stat 4: influence = -0.5 (with negative scaling test)
        ext_edge.scales[4][1] = true;
        ext_edge.influence[4][1] = -0.5;

        let mut ext_nan = AttackElementCorrectExt {
            scales: [[false; DAMAGE_TYPE_COUNT]; COMBAT_STAT_COUNT],
            overwrite: [[None; DAMAGE_TYPE_COUNT]; COMBAT_STAT_COUNT],
            influence: [[1.0; DAMAGE_TYPE_COUNT]; COMBAT_STAT_COUNT],
        };
        ext_nan.scales[0][2] = true;
        ext_nan.influence[0][2] = f32::NAN;
        ext_nan.scales[1][2] = true;
        ext_nan.influence[1][2] = 2.0; // >= 1.0 fast path

        let mut weapons = vec![
            // weapon 0: zero scaling on 0, positive on 1, subnormal min on 2, pos on 3, pos on 4
            make_synthetic_weapon(1, "Aff0", "Key0", [0.0, 1.0, f32::from_bits(1), 1.0, 1.0]),
            // weapon 1: negative scaling on 4 so (-0.5) * (-0.5) > 0
            make_synthetic_weapon(2, "Aff0", "Key0", [0.0, 0.0, 0.0, 0.0, -0.5]),
            // weapon 2: missing plain record (id 999)
            {
                let mut w = make_synthetic_weapon(3, "Aff0", "Key0", [0.5, 0.0, 0.0, 0.0, 0.0]);
                w.attack_element_correct_id = 999;
                w
            },
        ];
        // Push >64 distinct affinities & weapon_type_keys to force non-bitmask fallback!
        for i in 1..=66 {
            weapons.push(make_synthetic_weapon(
                100 + i,
                &format!("Aff{i}"),
                &format!("Key{i}"),
                [0.5, 0.5, 0.0, 0.0, 0.0],
            ));
        }

        let aows = vec![
            make_aow(10, "Aff0|Aff66", "Key0|Key66"),
            make_aow(11, "Aff0", "Key0"),
            make_aow(12, "Aff0", "Key0"),
        ];
        let mut rows = HashMap::new();
        rows.insert(
            10,
            vec![make_synthetic_row(
                10,
                1,
                Some(100),
                [100.0, 0.0, 0.0, 0.0, 0.0],
                [0.0, 50.0, 0.0, 0.0, 0.0],
            )],
        );
        rows.insert(
            11,
            vec![make_synthetic_row(
                11,
                2,
                Some(101),
                [0.0, 0.0, 0.0, 0.0, 0.0],
                [0.0, 0.0, 50.0, 0.0, 0.0],
            )],
        );
        rows.insert(
            12,
            // Missing ext record 777
            vec![make_synthetic_row(
                12,
                3,
                Some(777),
                [100.0, 0.0, 0.0, 0.0, 0.0],
                [0.0; 5],
            )],
        );

        let mut ext_map = HashMap::new();
        ext_map.insert(100, ext_edge);
        ext_map.insert(101, ext_nan);
        let data = make_synthetic_game_data(
            weapons,
            aows,
            rows,
            vec![(
                10,
                AttackElementCorrect {
                    scales: [[false; DAMAGE_TYPE_COUNT]; COMBAT_STAT_COUNT],
                },
            )],
            ext_map,
        );
        let index = data.search_index();

        // Check >64 fallback compatibility on Aff66/Key66
        let w66_ord = data.weapons.len() - 1;
        let w66_meta = index.weapon_meta(w66_ord);
        assert_eq!(index.compat_class_aows(w66_meta.compat_class), &[0]);

        for (weapon_ord, weapon) in data.weapons.iter().enumerate() {
            let meta = index.weapon_meta(weapon_ord);
            let weapon_desc = WeaponRecordDesc::from_weapon(weapon, &data);
            let (base_active, weapon_bleed) = legacy_weapon_base_active(weapon, &data);
            let base_mask = bools_to_mask(base_active);
            for &aow_ord in index.compat_class_aows(meta.compat_class) {
                let aow = &data.aows[usize::from(aow_ord)];
                let rs = index.row_set_for_weapon_aow(weapon.weapon_id, meta, aow.aow_id);
                let actual = index.active_mask_for_choice(
                    &weapon_desc,
                    &weapon.scaling,
                    base_mask,
                    weapon_bleed,
                    aow_ord,
                    rs,
                    &data,
                );
                let expected = legacy_active_stats(
                    weapon,
                    Some(aow),
                    &index.row_set_rows(rs, &data),
                    &data,
                    base_active,
                    weapon_bleed,
                );
                assert_eq!(
                    mask_to_bools(actual),
                    expected,
                    "weapon={} aow={}",
                    weapon.weapon_id,
                    aow.aow_id
                );
            }
        }

        // Explicitly confirm the exact edge expectations on weapon 0 + aow 10:
        // stat 0 active (overwrite 0.5 > 0), stat 1 inactive (overwrite 0.0),
        // stat 2 inactive (subnormal underflow), stat 3 inactive (inf 0.0), stat 4 inactive (inf -0.5).
        let w0_desc = WeaponRecordDesc::from_weapon(&data.weapons[0], &data);
        let w0_rs10 = index.row_set_for_weapon_aow(1, index.weapon_meta(0), 10);
        assert_eq!(
            mask_to_bools(index.active_mask_for_choice(
                &w0_desc,
                &data.weapons[0].scaling,
                0,
                false,
                0,
                w0_rs10,
                &data
            )),
            [true, false, false, false, false]
        );
        // Weapon 1 has scaling[4] = -0.5, inf = -0.5 -> product +0.25 > 0 -> stat 4 active!
        let w1_desc = WeaponRecordDesc::from_weapon(&data.weapons[1], &data);
        let w1_rs10 = index.row_set_for_weapon_aow(2, index.weapon_meta(1), 10);
        assert_eq!(
            mask_to_bools(index.active_mask_for_choice(
                &w1_desc,
                &data.weapons[1].scaling,
                0,
                false,
                0,
                w1_rs10,
                &data
            )),
            [true, false, false, false, true]
        );
        // Verify weapon 2 (missing plain record) falls back to weapon.scaling[s] > 0.0.
        let w2_desc = WeaponRecordDesc::from_weapon(&data.weapons[2], &data);
        assert_eq!(
            mask_to_bools(w2_desc.ar_active_mask),
            [true, false, false, false, false]
        );
    }

    #[test]
    fn compiled_routes_match_prepare_scalar_aow_routes_on_both_profiles() {
        for profile in [VANILLA_PROFILE_ID, CONVERGENCE_PROFILE_ID] {
            let data = load_embedded_game_profile(profile).expect("profile");
            let index = data.search_index();
            let mut compared = 0_usize;

            for rs in 0..index.row_set_count() as u32 {
                let entry = index.row_set_entry(rs).expect("entry");
                let source_rows = index.source_rows(entry.source, &data);
                let indices = index.row_set_indices(rs);
                let rows: Vec<&AowAttackRow> = indices
                    .iter()
                    .map(|&i| &source_rows[usize::from(i)])
                    .collect();
                let aow_id = rows[0].aow_id;

                let legacy = prepare_scalar_aow_routes(&rows, &data);
                let compiled = index.compiled_routes(rs, &data);

                match (legacy, compiled) {
                    (Ok(None), Ok(None)) => {}
                    (Ok(Some(legacy_routes)), Ok(Some(compiled_routes))) => {
                        assert_eq!(
                            compiled_routes.len(),
                            legacy_routes.len(),
                            "{profile} rs={rs} aow={aow_id}"
                        );
                        for (c_route, l_route) in compiled_routes.iter().zip(&legacy_routes) {
                            assert_eq!(c_route.route_id.as_ref(), l_route.route_id.as_str());
                            assert_eq!(c_route.route_priority, l_route.route_priority);
                            for two_handing in [false, true] {
                                let legacy_matches = match l_route.route_id.split('_').next() {
                                    Some("1h") => !two_handing,
                                    Some("2h") => two_handing,
                                    _ => true,
                                };
                                assert_eq!(
                                    c_route.handling.matches(two_handing),
                                    legacy_matches,
                                    "{profile} route={}",
                                    c_route.route_id
                                );
                            }
                            assert_eq!(
                                c_route.handling,
                                RouteHandling::from_route_id(&l_route.route_id)
                            );
                            let l_hits = l_route.test_hits();
                            assert_eq!(c_route.hits.len(), l_hits.len());
                            for (c_hit, &(l_row, l_ao, l_ho, l_buff, l_bap)) in
                                c_route.hits.iter().zip(&l_hits)
                            {
                                let c_row = &source_rows[usize::from(c_hit.row_idx)];
                                assert!(std::ptr::eq(c_row, l_row));
                                assert_eq!(c_hit.action_order, l_ao);
                                assert_eq!(c_hit.hit_order, l_ho);
                                assert_eq!(c_hit.buff_active, l_buff);
                                assert_eq!(
                                    c_hit.buff_attack_power.map(f32::to_bits),
                                    l_bap.map(f32::to_bits)
                                );
                            }
                        }
                        compared += 1;
                    }
                    (Err(l_err), Err(c_err)) => {
                        assert_eq!(format!("{c_err:?}"), format!("{l_err:?}"));
                    }
                    (l, c) => panic!(
                        "{profile} rs={rs} mismatch: legacy={} compiled={}",
                        l.is_ok(),
                        c.is_ok()
                    ),
                }
            }
            assert!(compared > 100, "{profile}: {compared}");
            assert_eq!(
                index
                    .compiled_routes(NO_ROW_SET, &data)
                    .unwrap()
                    .unwrap()
                    .len(),
                0
            );
        }
    }

    #[test]
    fn search_index_slot_resets_on_clone() {
        let weapon =
            make_synthetic_weapon(1, "Standard", "straight_sword", [0.5, 0.0, 0.0, 0.0, 0.0]);
        let aow = Aow {
            aow_id: 200,
            name: "First".into(),
            bleed_buildup_add: 0.0,
            frost_buildup_add: 0.0,
            poison_buildup_add: 0.0,
            scarlet_rot_buildup_add: 0.0,
            valid_weapon_types: "straight_sword".into(),
            valid_affinities: "Standard".into(),
            buff_attack_power: [0.0; DAMAGE_TYPE_COUNT],
            scaling_status_add: StatusBuildup::default(),
            scaling_status_flags: StatusCorrectionFlags::default(),
            persistent_weapon_status_add: StatusBuildup::default(),
            persistent_on_hit_status_add: StatusBuildup::default(),
            buff_activation_action_id: None,
            buff_exact: OnceLock::new(),
        };
        let data = make_synthetic_game_data(
            vec![weapon],
            vec![aow.clone()],
            HashMap::from([(
                200,
                vec![make_synthetic_row(
                    200,
                    1,
                    None,
                    [100.0, 0.0, 0.0, 0.0, 0.0],
                    [0.0; 5],
                )],
            )]),
            vec![(
                10,
                AttackElementCorrect {
                    scales: [[false; DAMAGE_TYPE_COUNT]; COMBAT_STAT_COUNT],
                },
            )],
            HashMap::new(),
        );
        data.warm_search_index();
        assert!(data.search_index.0.get().is_some());
        assert_eq!(data.search_index().aow_ord_by_id(200), Some(0));
        assert_eq!(data.search_index().aow_ord_by_id(201), None);

        let mut cloned = data.clone();
        assert!(cloned.search_index.0.get().is_none());
        let mut second = aow;
        second.aow_id = 201;
        cloned.aows.push(second);
        cloned.aow_effects.insert(
            (200, 1),
            vec![AowEffect {
                record_id: 1,
                aow_id: 200,
                sheet_row: 1,
                effect_id: 1,
                effect_name: "Test".into(),
                role: AowEffectRole::PerHitAttackPower,
                activation_action_id: String::new(),
                activation_timing: String::new(),
                is_canonical: None,
                is_supported: true,
                reason: String::new(),
                attack_power: [0.0; DAMAGE_TYPE_COUNT],
                status_buildup: StatusBuildup::default(),
                uses_status_correction: false,
            }],
        );
        cloned
            .weapon_passives
            .insert(1, StatusEffectSource::default());

        assert_eq!(cloned.search_index().aow_ord_by_id(201), Some(1));
        let rs = cloned.search_index().row_set_for_weapon_aow(
            1,
            cloned.search_index().weapon_meta(0),
            200,
        );
        assert!(
            cloned
                .search_index()
                .row_set_entry(rs)
                .unwrap()
                .has_unmodeled_attack_power
        );
        // Original index remains untouched.
        assert_eq!(data.search_index().aow_ord_by_id(201), None);
        let orig_rs =
            data.search_index()
                .row_set_for_weapon_aow(1, data.search_index().weapon_meta(0), 200);
        assert!(
            !data
                .search_index()
                .row_set_entry(orig_rs)
                .unwrap()
                .has_unmodeled_attack_power
        );
    }
}
