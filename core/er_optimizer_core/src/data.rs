use std::collections::{HashMap, HashSet};
use std::io::Cursor;
use std::path::Path;
use std::sync::OnceLock;

use crate::math::{CUSTOM_STATS_CLASS_NAME, STARTING_CLASSES, StartingClass, effective_str};
use crate::model::Stats;
use crate::model::{
    Aow, AowAttackRow, AowEffect, AowEffectRole, AowRouteAssignment, AttackElementCorrect,
    AttackElementCorrectExt, COMBAT_STAT_COUNT, CalcCurveMeta, DAMAGE_TYPE_COUNT, DataCapabilities,
    DataRules, DisplayPoiseDamage, GameData, MAX_STAT_VALUE, PhysicalAttackAttribute,
    ReinforceLevel, STANCE_MOVE_COUNT, StaminaCostMode, StanceDamage, StanceMove, StatusBuildup,
    StatusCorrectionFlags, StatusCurveIds, StatusEffectSource, Weapon,
};
use crate::snapshot::{
    CLASS_CATALOG_FILE, CLASS_LEVEL_OFFSET, EMBEDDED_MANIFESTS, EMBEDDED_TABLES, SnapshotManifest,
    parse_and_validate_manifest, requires_class_catalog, validate_embedded_snapshot,
    validate_external_snapshot,
};

pub const VANILLA_PROFILE_ID: &str = "vanilla";
pub const CONVERGENCE_PROFILE_ID: &str = "convergence";
/// Calc-correct curves are tabulated through stat 999; ids bound the per-curve allocation.
const MAX_CURVE_STAT_VALUE: usize = 999;

#[derive(Clone, Debug, Default)]
struct AowBuffRow {
    buff_attack_power: [f32; DAMAGE_TYPE_COUNT],
    scaling_status_add: StatusBuildup,
    scaling_status_flags: StatusCorrectionFlags,
    persistent_weapon_status_add: StatusBuildup,
    persistent_on_hit_status_add: StatusBuildup,
    activation_action_id: Option<String>,
}

struct CsvTable {
    headers: HashMap<String, usize>,
    rows: Vec<csv::StringRecord>,
}

impl CsvTable {
    fn from_bytes(source: String, content: &[u8]) -> Result<Self, String> {
        let content = std::str::from_utf8(content)
            .map_err(|error| format!("{source} is not valid UTF-8: {error}"))?;
        Self::from_content(source, content)
    }

    fn from_content(source: String, content: &str) -> Result<Self, String> {
        let mut reader = csv::ReaderBuilder::new()
            .trim(csv::Trim::None)
            .flexible(false)
            .from_reader(Cursor::new(content));
        let raw_headers = reader
            .headers()
            .map_err(|err| format!("{source} has invalid csv headers: {err}"))?;
        if raw_headers.is_empty() {
            return Err(format!("{source} has no headers"));
        }
        let mut indexed_headers = HashMap::with_capacity(raw_headers.len());
        for (index, raw_header) in raw_headers.iter().enumerate() {
            let header = raw_header.trim();
            if indexed_headers.contains_key(header) {
                return Err(format!(
                    "{source} has duplicate csv column header: {header}"
                ));
            }
            indexed_headers.insert(header.to_string(), index);
        }

        let estimated_rows = content
            .as_bytes()
            .iter()
            .filter(|&&byte| byte == b'\n')
            .count()
            .saturating_sub(1);
        let mut rows = Vec::with_capacity(estimated_rows);
        let mut scratch = csv::StringRecord::new();
        while reader
            .read_record(&mut scratch)
            .map_err(|err| format!("{source} has invalid csv row: {err}"))?
        {
            if scratch.iter().any(field_needs_trim) {
                scratch.trim();
            }
            let mut owned =
                csv::StringRecord::with_capacity(scratch.as_slice().len(), scratch.len());
            owned.extend(scratch.iter());
            rows.push(owned);
        }
        Ok(Self {
            headers: indexed_headers,
            rows,
        })
    }

    fn idx(&self, field: &str) -> Result<usize, String> {
        self.headers
            .get(field)
            .copied()
            .ok_or_else(|| format!("missing csv column: {field}"))
    }

    fn columns<const N: usize>(&self, fields: [&str; N]) -> Result<[usize; N], String> {
        let mut columns = [0; N];
        for (slot, field) in columns.iter_mut().zip(fields) {
            *slot = self.idx(field)?;
        }
        Ok(columns)
    }

    fn optional_columns<const N: usize>(&self, fields: [&str; N]) -> [Option<usize>; N] {
        fields.map(|field| self.headers.get(field).copied())
    }
}

fn embedded_manifest(profile_id: &str) -> Option<&'static [u8]> {
    EMBEDDED_MANIFESTS
        .iter()
        .find(|(profile, _)| *profile == profile_id)
        .map(|(_, bytes)| *bytes)
}

fn embedded_tables(profile_id: &str) -> Result<HashMap<&'static str, Vec<u8>>, String> {
    EMBEDDED_TABLES
        .iter()
        .filter(|(profile, _, _)| *profile == profile_id)
        .map(|(_, table, compressed)| {
            let mut bytes = Vec::new();
            brotli_decompressor::BrotliDecompress(&mut &compressed[..], &mut bytes)
                .map_err(|error| format!("embedded {profile_id} {table} is corrupt: {error}"))?;
            Ok((*table, bytes))
        })
        .collect()
}

/// Decompressed embedded tables, so tests read exactly the bytes build.rs embeds.
#[cfg(test)]
fn embedded_csv(profile_id: &str, name: &str) -> Option<&'static str> {
    type Tables = HashMap<&'static str, HashMap<&'static str, &'static str>>;
    static TABLES: std::sync::OnceLock<Tables> = std::sync::OnceLock::new();
    TABLES
        .get_or_init(|| {
            EMBEDDED_MANIFESTS
                .iter()
                .map(|(profile, _)| *profile)
                .map(|profile| {
                    let tables = embedded_tables(profile)
                        .unwrap()
                        .into_iter()
                        .map(|(table, bytes)| (table, &*String::from_utf8(bytes).unwrap().leak()))
                        .collect();
                    (profile, tables)
                })
                .collect()
        })
        .get(profile_id)?
        .get(name)
        .copied()
}

/// A shipped profile's snapshot folder in the repository.
#[cfg(test)]
fn profile_data_dir(profile_id: &str) -> std::path::PathBuf {
    let (_, directory) = crate::snapshot::PROFILE_DIRECTORIES
        .iter()
        .find(|(id, _)| *id == profile_id)
        .expect("shipped profile");
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(directory)
}

#[cfg(test)]
fn embedded_vanilla_csv(name: &str) -> Option<&'static str> {
    embedded_csv(VANILLA_PROFILE_ID, name)
}

#[cfg(test)]
fn embedded_convergence_csv(name: &str) -> Option<&'static str> {
    embedded_csv(CONVERGENCE_PROFILE_ID, name)
}

fn parse_u8(value: &str, field: &str) -> Result<u8, String> {
    value
        .parse::<u8>()
        .map_err(|err| format!("invalid u8 for {field}: {value} ({err})"))
}

fn parse_u16(value: &str, field: &str) -> Result<u16, String> {
    value
        .parse::<u16>()
        .map_err(|err| format!("invalid u16 for {field}: {value} ({err})"))
}

fn parse_u32(value: &str, field: &str) -> Result<u32, String> {
    value
        .parse::<u32>()
        .map_err(|err| format!("invalid u32 for {field}: {value} ({err})"))
}

fn parse_usize(value: &str, field: &str) -> Result<usize, String> {
    value
        .parse::<usize>()
        .map_err(|err| format!("invalid usize for {field}: {value} ({err})"))
}

fn parse_f32(value: &str, field: &str) -> Result<f32, String> {
    let parsed = value
        .parse::<f32>()
        .map_err(|err| format!("invalid f32 for {field}: {value} ({err})"))?;
    if !parsed.is_finite() {
        return Err(format!("{field} must be finite: {value}"));
    }
    Ok(parsed)
}

fn optional_string(row: &csv::StringRecord, index: Option<usize>) -> String {
    index.map_or("", |index| &row[index]).to_string()
}

fn parse_status_buildup(value: &str, field: &str) -> Result<f32, String> {
    let parsed = parse_f32(value, field)?;
    if parsed == -99999.0 {
        return Ok(0.0);
    }
    if parsed < 0.0 {
        return Err(format!(
            "{field} must be a finite non-negative value or the -99999 missing-value sentinel: {value}"
        ));
    }
    Ok(parsed)
}

fn parse_bool_u8(value: &str, field: &str) -> Result<bool, String> {
    match value {
        "0" => Ok(false),
        "1" => Ok(true),
        _ => Err(format!(
            "invalid flag for {field}: {value} (expected 0 or 1)"
        )),
    }
}

fn parse_physical_attack_attribute(value: &str) -> Result<PhysicalAttackAttribute, String> {
    match value.trim() {
        "standard" => Ok(PhysicalAttackAttribute::Standard),
        "strike" => Ok(PhysicalAttackAttribute::Strike),
        "slash" => Ok(PhysicalAttackAttribute::Slash),
        "pierce" => Ok(PhysicalAttackAttribute::Pierce),
        "adaptive_primary" => Ok(PhysicalAttackAttribute::AdaptivePrimary),
        "adaptive_secondary" => Ok(PhysicalAttackAttribute::AdaptiveSecondary),
        other => Err(format!("invalid physical attack attribute: {other}")),
    }
}

fn parse_optional_bool_u8(value: &str, field: &str) -> Result<Option<bool>, String> {
    if value.is_empty() {
        return Ok(None);
    }
    parse_bool_u8(value, field).map(Some)
}

fn parse_stance_damage_row(poise: &DisplayPoiseDamage, hand: &str) -> Result<StanceDamage, String> {
    let mut stance = [None; STANCE_MOVE_COUNT];
    for stance_move in StanceMove::ALL {
        let text = poise.text(stance_move);
        stance[stance_move.index()] = parse_stance_damage(text).map_err(|err| {
            format!(
                "invalid {hand}_{}_poise {text:?}: {err}",
                stance_move.as_str()
            )
        })?;
    }
    Ok(stance)
}

/// Parses a weapons.csv stance display string into thousandths, summing every
/// `" + "`-separated contact so the total assumes all hits land. A number followed by a
/// parenthesized note (`"8 (12 Far)"`) counts the number only; a contact written wholly
/// in parentheses (`"(10 Bullet)"`) counts its leading number. Empty text means no value.
pub(crate) fn parse_stance_damage(text: &str) -> Result<Option<u32>, String> {
    if text.is_empty() {
        return Ok(None);
    }
    let mut parser = StanceTextParser {
        bytes: text.as_bytes(),
        position: 0,
    };
    let mut total = parser.contact()?;
    while parser.position < parser.bytes.len() {
        parser.expect(b" + ")?;
        total = total
            .checked_add(parser.contact()?)
            .ok_or_else(|| "stance total overflows".to_string())?;
    }
    Ok(Some(total))
}

struct StanceTextParser<'a> {
    bytes: &'a [u8],
    position: usize,
}

impl<'a> StanceTextParser<'a> {
    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.position).copied()
    }

    fn digits(&mut self) -> &'a [u8] {
        let start = self.position;
        while self.peek().is_some_and(|byte| byte.is_ascii_digit()) {
            self.position += 1;
        }
        &self.bytes[start..self.position]
    }

    fn expect(&mut self, token: &[u8]) -> Result<(), String> {
        if self.bytes[self.position..].starts_with(token) {
            self.position += token.len();
            Ok(())
        } else {
            Err(format!(
                "expected {:?} at byte {}",
                String::from_utf8_lossy(token),
                self.position
            ))
        }
    }

    fn contact(&mut self) -> Result<u32, String> {
        if self.peek() == Some(b'(') {
            return self.note();
        }
        let value = self.number()?;
        if self.bytes[self.position..].starts_with(b" (") {
            self.position += 1;
            self.note()?;
        }
        Ok(value)
    }

    /// `(number word [note])`, returning the number.
    fn note(&mut self) -> Result<u32, String> {
        self.expect(b"(")?;
        let value = self.number()?;
        self.expect(b" ")?;
        let start = self.position;
        while self.peek().is_some_and(|byte| byte.is_ascii_alphabetic()) {
            self.position += 1;
        }
        if self.position == start {
            return Err(format!("expected a label at byte {start}"));
        }
        if self.bytes[self.position..].starts_with(b" (") {
            self.position += 1;
            self.note()?;
        }
        self.expect(b")")?;
        Ok(value)
    }

    /// A non-negative decimal with at most three fractional digits, in thousandths.
    fn number(&mut self) -> Result<u32, String> {
        let start = self.position;
        let whole = self.digits();
        if whole.is_empty() {
            return Err(format!("expected a number at byte {start}"));
        }
        let mut value = whole.iter().try_fold(0u32, |value, digit| {
            value.checked_mul(10)?.checked_add(u32::from(digit - b'0'))
        });
        let mut scale = 1000u32;
        if self.peek() == Some(b'.') {
            self.position += 1;
            let fraction = self.digits();
            if fraction.is_empty() || fraction.len() > 3 {
                return Err(format!(
                    "expected one to three decimal places at byte {start}"
                ));
            }
            for digit in fraction {
                scale /= 10;
                value = value
                    .and_then(|value| value.checked_mul(10)?.checked_add(u32::from(digit - b'0')));
            }
        }
        value
            .and_then(|value| value.checked_mul(scale))
            .ok_or_else(|| format!("number at byte {start} is too large"))
    }
}

pub fn load_game_data(data_dir: impl AsRef<Path>) -> Result<GameData, String> {
    load_game_data_with_manifest(data_dir).map(|(data, _)| data)
}

pub fn load_game_data_with_manifest(
    data_dir: impl AsRef<Path>,
) -> Result<(GameData, SnapshotManifest), String> {
    let snapshot = validate_external_snapshot(data_dir.as_ref())?;
    load_validated_game_data(snapshot.manifest, |name| {
        snapshot.runtime_files.get(name).map(Vec::as_slice)
    })
}

fn load_validated_game_data<'a>(
    manifest: SnapshotManifest,
    content_for_file: impl Fn(&str) -> Option<&'a [u8]> + Sync,
) -> Result<(GameData, SnapshotManifest), String> {
    // The manifest requires every runtime table. Parse the same immutable bytes
    // that were verified, including tables whose supported row set can be empty.
    let table = |name: &str| {
        let bytes = content_for_file(name)
            .ok_or_else(|| format!("missing verified runtime CSV: {name}"))?;
        CsvTable::from_bytes(name.to_string(), bytes)
    };
    // The tables parse independently, side by side. Their results are then read in table
    // order, so a snapshot with several bad tables reports the same first error as a serial
    // pass; only the Ash tables depend on each other.
    let (
        (weapons, reinforce, calc_correct, attack_element_correct, attack_element_correct_ext),
        (
            (aow_effects, aows),
            (
                aow_attack_rows,
                aow_weapon_overrides,
                native_skill_attack_rows,
                aow_route_assignments,
                weapon_passives,
                weapon_passive_overlays,
                starting_classes,
            ),
        ),
    ) = rayon::join(
        || {
            (
                table("weapons.csv").and_then(load_weapons),
                table("reinforce.csv").and_then(load_reinforce),
                table("calc_correct.csv").and_then(load_calc_correct),
                table("attack_element_correct.csv").and_then(load_attack_element_correct),
                table("attack_element_correct_ext.csv").and_then(load_attack_element_correct_ext),
            )
        },
        || {
            rayon::join(
                || {
                    let aow_effects = table("aow_effect_data.csv").and_then(load_aow_effects);
                    let aows = aow_effects.as_ref().ok().map(|aow_effects| {
                        let aow_buffs = derive_aow_buffs(aow_effects)?;
                        load_aows(table("aow.csv")?, &aow_buffs)
                    });
                    (aow_effects, aows)
                },
                || {
                    (
                        table("aow_attack_data.csv").and_then(load_aow_attack_rows),
                        table("aow_weapon_overrides.csv").and_then(load_aow_weapon_overrides),
                        table("native_skill_attack_data.csv")
                            .and_then(load_native_skill_attack_rows),
                        table("aow_route_assignments.csv").and_then(load_aow_route_assignments),
                        table("weapon_passives.csv").and_then(load_weapon_passives),
                        table("weapon_passive_overlays.csv").and_then(load_weapon_passive_overlays),
                        if !manifest.capabilities.class_budget {
                            Ok(Vec::new())
                        } else if requires_class_catalog(&manifest) {
                            table(CLASS_CATALOG_FILE).and_then(load_starting_classes)
                        } else {
                            Ok(STARTING_CLASSES.to_vec())
                        },
                    )
                },
            )
        },
    );
    let weapons = weapons?;
    let reinforce = reinforce?;
    let calc_correct = calc_correct?;
    let attack_element_correct = attack_element_correct?;
    let attack_element_correct_ext = attack_element_correct_ext?;
    let aow_effects = aow_effects?;
    let aows = aows.expect("Ash rows are parsed once their effects load")?;
    let aow_attack_rows = aow_attack_rows?;
    let (aow_weapon_overrides, aow_override_weapons) = aow_weapon_overrides?;
    let native_skill_attack_rows = native_skill_attack_rows?;
    let aow_route_assignments = aow_route_assignments?;
    let weapon_passives = weapon_passives?;
    let weapon_passive_overlays = weapon_passive_overlays?;
    let starting_classes = starting_classes?;

    let calc_curve_meta = calc_correct
        .iter()
        .map(|curve| curve.as_deref().map(CalcCurveMeta::from_curve))
        .collect();
    let data = GameData {
        dataset_version: manifest.dataset_version.clone(),
        model_version: crate::runtime_model_version(&manifest.model_version),
        profile_id: manifest.profile.id.clone(),
        profile_display_name: manifest.profile.display_name.clone(),
        capabilities: DataCapabilities {
            weapon_ar: manifest.capabilities.weapon_ar,
            weapon_ar_for_ammunition: manifest.capabilities.weapon_ar_for_ammunition,
            class_budget: manifest.capabilities.class_budget,
            status_buildup: manifest.capabilities.status_buildup,
            weapon_passives: manifest.capabilities.weapon_passives,
            aow_compatibility: manifest.capabilities.aow_compatibility,
            aow_damage: manifest.capabilities.aow_damage,
            aow_routes: manifest.capabilities.aow_routes,
        },
        rules: DataRules {
            standard_max_upgrade: manifest.rules.standard_max_upgrade,
            somber_max_upgrade: manifest.rules.somber_max_upgrade,
            separate_upgrade_caps: manifest.rules.separate_upgrade_caps,
            scadutree_scaling: manifest.rules.scadutree_scaling,
            zero_attack_element_uses_weapon_scaling: manifest
                .rules
                .zero_attack_element_uses_weapon_scaling,
            extended_scaling_grades: manifest.rules.extended_scaling_grades,
            status_buildup_scales: manifest.rules.status_buildup_scales,
        },
        weapons,
        reinforce,
        calc_correct,
        calc_curve_meta,
        attack_element_correct,
        attack_element_correct_ext,
        aows,
        aow_attack_rows,
        aow_weapon_overrides,
        aow_override_weapons,
        native_skill_attack_rows,
        aow_route_assignments,
        aow_effects,
        weapon_passives,
        weapon_passive_overlays,
        starting_classes,
        search_index: Default::default(),
    };
    validate_cross_table_references(&data)?;
    Ok((data, manifest))
}

/// Highest stat value the scoring math reads this weapon's curves at: the maximum attribute,
/// or one and a half times it for Strength when two-handing is allowed.
fn reachable_curve_end(weapon: &Weapon) -> u16 {
    effective_str(MAX_STAT_VALUE, true, weapon.disable_two_hand_bonus)
        .max(u16::from(MAX_STAT_VALUE))
}

/// The smallest key `is_known` rejects, so a snapshot with several dangling rows always
/// reports the same one.
fn field_needs_trim(field: &str) -> bool {
    let bytes = field.as_bytes();
    if bytes.is_empty() {
        return false;
    }
    let first = bytes[0];
    let last = bytes[bytes.len() - 1];
    if first <= b' ' || last <= b' ' || first >= 0x80 || last >= 0x80 {
        field.trim().len() != field.len()
    } else {
        false
    }
}

fn first_unknown<K: Ord + Copy>(
    keys: impl Iterator<Item = K>,
    is_known: impl Fn(K) -> bool,
) -> Option<K> {
    keys.filter(|key| !is_known(*key)).min()
}

/// Rejects ambiguous keys, dangling references and capability/table disagreement at load time
/// instead of failing per weapon during a search.
fn validate_cross_table_references(data: &GameData) -> Result<(), String> {
    // The extractor applies this rule by rewriting row 0, and the math reads only the tables.
    if data.rules.zero_attack_element_uses_weapon_scaling
        && !data
            .attack_element(0)
            .is_some_and(|row| row.scales.iter().flatten().all(|scales| *scales))
    {
        return Err(
            "zeroAttackElementUsesWeaponScaling requires attack-element row 0 to scale every \
             stat and damage type"
                .into(),
        );
    }
    let mut weapon_ids = HashSet::with_capacity(data.weapons.len());
    let mut checked_curve_end = HashMap::<usize, u16>::new();
    for weapon in &data.weapons {
        let id = weapon.weapon_id;
        if !weapon_ids.insert(id) {
            return Err(format!("duplicate weapon_id: {id}"));
        }
        if data
            .reinforce
            .get(usize::from(weapon.reinforce_type))
            .is_none_or(Vec::is_empty)
        {
            return Err(format!(
                "weapon {id} references missing reinforce_type {}",
                weapon.reinforce_type
            ));
        }
        if data
            .attack_element(weapon.attack_element_correct_id)
            .is_none()
        {
            return Err(format!(
                "weapon {id} references missing attack_element_correct_id {}",
                weapon.attack_element_correct_id
            ));
        }
        let status = weapon.status_curve_ids;
        let last_stat_value = reachable_curve_end(weapon);
        for curve_id in weapon.damage_curve_ids.into_iter().chain([
            status.poison,
            status.blood,
            status.sleep,
            status.madness,
        ]) {
            if data.calc_correct.get(curve_id).is_none_or(Option::is_none) {
                return Err(format!(
                    "weapon {id} references missing curve_id {curve_id}"
                ));
            }
            if checked_curve_end
                .get(&curve_id)
                .is_some_and(|end| *end >= last_stat_value)
            {
                continue;
            }
            if let Some(stat_value) = (0..=last_stat_value)
                .find(|stat_value| data.calc_curve_value(curve_id, *stat_value).is_none())
            {
                return Err(format!(
                    "weapon {id} curve_id {curve_id} has no entry for stat value {stat_value}"
                ));
            }
            checked_curve_end.insert(curve_id, last_stat_value);
        }
    }
    // A missing passive row would otherwise read as zero status buildup.
    if data.capabilities.status_buildup && !data.capabilities.weapon_passives {
        return Err("manifest statusBuildup requires weaponPassives".to_string());
    }
    if data.capabilities.weapon_passives {
        if let Some(weapon) = data
            .weapons
            .iter()
            .find(|weapon| !data.weapon_passives.contains_key(&weapon.weapon_id))
        {
            return Err(format!(
                "weapon {} has no weapon_passives.csv row",
                weapon.weapon_id
            ));
        }
    } else if !data.weapon_passives.is_empty() || !data.weapon_passive_overlays.is_empty() {
        return Err(
            "manifest weaponPassives=false disagrees with weapon passive tables".to_string(),
        );
    }
    let mut aow_ids = HashSet::with_capacity(data.aows.len());
    if let Some(aow) = data.aows.iter().find(|aow| !aow_ids.insert(aow.aow_id)) {
        return Err(format!("duplicate aow_id: {}", aow.aow_id));
    }
    if data.capabilities.aow_damage == data.aow_attack_rows.is_empty() {
        return Err(format!(
            "manifest aowDamage={} disagrees with aow_attack_data.csv",
            data.capabilities.aow_damage
        ));
    }
    if !data.capabilities.aow_damage && !data.aow_weapon_overrides.is_empty() {
        return Err("manifest aowDamage=false disagrees with aow_weapon_overrides.csv".to_string());
    }
    if data.capabilities.aow_routes == data.aow_route_assignments.is_empty() {
        return Err(format!(
            "manifest aowRoutes={} disagrees with aow_route_assignments.csv",
            data.capabilities.aow_routes
        ));
    }
    // A weapon's native skill is referenced by an id that need not be in the Ash table.
    let ash_ids = aow_ids
        .iter()
        .copied()
        .chain(
            data.weapons
                .iter()
                .filter_map(|weapon| weapon.native_skill_id),
        )
        .collect::<HashSet<_>>();
    let known_ash = |aow_id: u16| ash_ids.contains(&aow_id);
    let known_weapon = |weapon_id: u32| weapon_ids.contains(&weapon_id);
    if let Some(aow_id) = first_unknown(data.aow_attack_rows.keys().copied(), known_ash) {
        return Err(format!(
            "aow_attack_data.csv references unknown aow_id {aow_id}"
        ));
    }
    if let Some((aow_id, weapon_id)) =
        first_unknown(data.aow_weapon_overrides.keys().copied(), |(aow_id, _)| {
            known_ash(aow_id)
        })
    {
        return Err(format!(
            "aow_weapon_overrides.csv references unknown aow_id {aow_id} (weapon_id {weapon_id})"
        ));
    }
    if let Some((aow_id, weapon_id)) = first_unknown(
        data.aow_weapon_overrides.keys().copied(),
        |(_, weapon_id)| known_weapon(weapon_id),
    ) {
        return Err(format!(
            "aow_weapon_overrides.csv references unknown weapon_id {weapon_id} (aow_id {aow_id})"
        ));
    }
    if let Some((aow_id, weapon_id)) = first_unknown(
        data.aow_weapon_overrides.keys().copied(),
        |(aow_id, weapon_id)| {
            let variant = data.aow_weapon_overrides[&(aow_id, weapon_id)].as_str();
            data.aow_attack_rows(aow_id)
                .iter()
                .any(|row| row.variant_weapon_type == variant)
        },
    ) {
        let variant = &data.aow_weapon_overrides[&(aow_id, weapon_id)];
        return Err(format!(
            "aow_weapon_overrides.csv references unknown variant_weapon_type {variant:?} for aow_id {aow_id} weapon_id {weapon_id}"
        ));
    }
    if let Some((aow_id, sheet_row)) =
        first_unknown(data.aow_effects.keys().copied(), |key| known_ash(key.0))
    {
        return Err(format!(
            "aow_effect_data.csv references unknown aow_id {aow_id} (sheet_row {sheet_row})"
        ));
    }
    if let Some((aow_id, sheet_row)) =
        first_unknown(data.aow_route_assignments.keys().copied(), |key| {
            known_ash(key.0)
        })
    {
        return Err(format!(
            "aow_route_assignments.csv references unknown aow_id {aow_id} (sheet_row {sheet_row})"
        ));
    }
    if let Some(weapon_id) =
        first_unknown(data.native_skill_attack_rows.keys().copied(), known_weapon)
    {
        return Err(format!(
            "native_skill_attack_data.csv references unknown weapon_id {weapon_id}"
        ));
    }
    if let Some((weapon_id, aow_id)) = first_unknown(
        data.native_skill_attack_rows
            .iter()
            .flat_map(|(weapon_id, rows)| rows.iter().map(|row| (*weapon_id, row.aow_id))),
        |(_, aow_id)| known_ash(aow_id),
    ) {
        return Err(format!(
            "native_skill_attack_data.csv weapon {weapon_id} references unknown aow_id {aow_id}"
        ));
    }
    if let Some(weapon_id) = first_unknown(data.weapon_passives.keys().copied(), known_weapon) {
        return Err(format!(
            "weapon_passives.csv references unknown weapon_id {weapon_id}"
        ));
    }
    if let Some(weapon_id) =
        first_unknown(data.weapon_passive_overlays.keys().copied(), known_weapon)
    {
        return Err(format!(
            "weapon_passive_overlays.csv references unknown weapon_id {weapon_id}"
        ));
    }
    Ok(())
}

pub fn load_embedded_game_profile(profile_id: &str) -> Result<GameData, String> {
    load_embedded_game_profile_with_manifest(profile_id).map(|(data, _)| data)
}

pub fn load_embedded_game_profile_manifest(profile_id: &str) -> Result<SnapshotManifest, String> {
    let manifest_bytes = embedded_manifest(profile_id)
        .ok_or_else(|| format!("unknown embedded game profile: {profile_id}"))?;
    let manifest = parse_and_validate_manifest(manifest_bytes)?;
    if manifest.profile.id != profile_id {
        return Err(format!(
            "embedded profile id mismatch: requested {profile_id}, manifest contains {}",
            manifest.profile.id
        ));
    }
    Ok(manifest)
}

pub fn load_embedded_game_profile_with_manifest(
    profile_id: &str,
) -> Result<(GameData, SnapshotManifest), String> {
    let manifest_bytes = embedded_manifest(profile_id)
        .ok_or_else(|| format!("unknown embedded game profile: {profile_id}"))?;
    let tables = embedded_tables(profile_id)?;
    let content = |name: &str| tables.get(name).map(Vec::as_slice);
    let manifest = validate_embedded_snapshot(manifest_bytes, content)?;
    if manifest.profile.id != profile_id {
        return Err(format!(
            "embedded profile id mismatch: requested {profile_id}, manifest contains {}",
            manifest.profile.id
        ));
    }
    load_validated_game_data(manifest, content)
}

fn load_starting_classes(table: CsvTable) -> Result<Vec<StartingClass>, String> {
    let [
        name_idx,
        level_idx,
        vig,
        mnd,
        end,
        str_idx,
        dex,
        int,
        fai,
        arc,
    ] = table.columns([
        "name",
        "base_level",
        "vig",
        "mnd",
        "end",
        "str",
        "dex",
        "int",
        "fai",
        "arc",
    ])?;
    table.idx("class_id")?;
    let mut classes: Vec<StartingClass> = Vec::with_capacity(table.rows.len());
    for row in &table.rows {
        let stat = |index: usize, field: &str| -> Result<u8, String> {
            let value = parse_u8(&row[index], field)?;
            if !(1..=MAX_STAT_VALUE).contains(&value) {
                return Err(format!(
                    "{CLASS_CATALOG_FILE} {field} must be 1..{MAX_STAT_VALUE}: {value}"
                ));
            }
            Ok(value)
        };
        let base_stats = Stats {
            vig: stat(vig, "vig")?,
            mnd: stat(mnd, "mnd")?,
            end: stat(end, "end")?,
            str: stat(str_idx, "str")?,
            dex: stat(dex, "dex")?,
            int: stat(int, "int")?,
            fai: stat(fai, "fai")?,
            arc: stat(arc, "arc")?,
        };
        let name = row[name_idx].to_string();
        let base_level = parse_u16(&row[level_idx], "base_level")?;
        let base_total = base_stats.sum_all_8();
        if base_level.checked_add(CLASS_LEVEL_OFFSET) != Some(base_total) {
            return Err(format!(
                "{CLASS_CATALOG_FILE} class {name} level {base_level} does not match its attribute total {base_total}"
            ));
        }
        if name.is_empty()
            || name.eq_ignore_ascii_case(CUSTOM_STATS_CLASS_NAME)
            || classes
                .iter()
                .any(|class_info| class_info.name.eq_ignore_ascii_case(&name))
        {
            return Err(format!(
                "{CLASS_CATALOG_FILE} class name is empty, reserved, or duplicated: {name:?}"
            ));
        }
        classes.push(StartingClass {
            name: name.into(),
            base_level,
            base_total,
            base_stats,
        });
    }
    if classes.is_empty() {
        return Err(format!("{CLASS_CATALOG_FILE} contains no classes"));
    }
    Ok(classes)
}

fn load_weapons(table: CsvTable) -> Result<Vec<Weapon>, String> {
    let [
        native_skill_name,
        one_hand_light_poise,
        one_hand_heavy_poise,
        one_hand_charged_heavy_poise,
        one_hand_jumping_light_poise,
        one_hand_jumping_heavy_poise,
        two_hand_light_poise,
        two_hand_heavy_poise,
        two_hand_charged_heavy_poise,
        two_hand_jumping_light_poise,
        two_hand_jumping_heavy_poise,
    ] = table.optional_columns([
        "native_skill_name",
        "one_hand_light_poise",
        "one_hand_heavy_poise",
        "one_hand_charged_heavy_poise",
        "one_hand_jumping_light_poise",
        "one_hand_jumping_heavy_poise",
        "two_hand_light_poise",
        "two_hand_heavy_poise",
        "two_hand_charged_heavy_poise",
        "two_hand_jumping_light_poise",
        "two_hand_jumping_heavy_poise",
    ]);
    let [
        base_physical,
        base_magic,
        base_fire,
        base_lightning,
        base_holy,
        str_scaling,
        dex_scaling,
        int_scaling,
        fai_scaling,
        arc_scaling,
        req_str,
        req_dex,
        req_int,
        req_fai,
        req_arc,
        curve_id_physical,
        curve_id_magic,
        curve_id_fire,
        curve_id_lightning,
        curve_id_holy,
        weapon_id,
        name,
        affinity,
        native_skill_id,
        weapon_type_id,
        weapon_type_name,
        weapon_type_keys,
        weight,
        base_poise,
        critical_damage_percent,
        stamina_consumption_rate,
        move_count,
        physical_attribute_primary,
        physical_attribute_secondary,
        reinforce_type,
        attack_element_correct_id,
        curve_id_poison,
        curve_id_blood,
        curve_id_sleep,
        curve_id_madness,
        can_change_aow,
        disable_gem_attr,
        is_somber,
        disable_two_hand_bonus,
    ] = table.columns([
        "base_physical",
        "base_magic",
        "base_fire",
        "base_lightning",
        "base_holy",
        "str_scaling",
        "dex_scaling",
        "int_scaling",
        "fai_scaling",
        "arc_scaling",
        "req_str",
        "req_dex",
        "req_int",
        "req_fai",
        "req_arc",
        "curve_id_physical",
        "curve_id_magic",
        "curve_id_fire",
        "curve_id_lightning",
        "curve_id_holy",
        "weapon_id",
        "name",
        "affinity",
        "native_skill_id",
        "weapon_type_id",
        "weapon_type_name",
        "weapon_type_keys",
        "weight",
        "base_poise",
        "critical_damage_percent",
        "stamina_consumption_rate",
        "move_count",
        "physical_attribute_primary",
        "physical_attribute_secondary",
        "reinforce_type",
        "attack_element_correct_id",
        "curve_id_poison",
        "curve_id_blood",
        "curve_id_sleep",
        "curve_id_madness",
        "can_change_aow",
        "disable_gem_attr",
        "is_somber",
        "disable_two_hand_bonus",
    ])?;
    let mut out = Vec::with_capacity(table.rows.len());

    for row in &table.rows {
        let base = [
            parse_f32(&row[base_physical], "base_physical")?,
            parse_f32(&row[base_magic], "base_magic")?,
            parse_f32(&row[base_fire], "base_fire")?,
            parse_f32(&row[base_lightning], "base_lightning")?,
            parse_f32(&row[base_holy], "base_holy")?,
        ];
        let scaling = [
            parse_f32(&row[str_scaling], "str_scaling")?,
            parse_f32(&row[dex_scaling], "dex_scaling")?,
            parse_f32(&row[int_scaling], "int_scaling")?,
            parse_f32(&row[fai_scaling], "fai_scaling")?,
            parse_f32(&row[arc_scaling], "arc_scaling")?,
        ];
        let requirements = [
            parse_u8(&row[req_str], "req_str")?,
            parse_u8(&row[req_dex], "req_dex")?,
            parse_u8(&row[req_int], "req_int")?,
            parse_u8(&row[req_fai], "req_fai")?,
            parse_u8(&row[req_arc], "req_arc")?,
        ];
        let damage_curve_ids = [
            parse_usize(&row[curve_id_physical], "curve_id_physical")?,
            parse_usize(&row[curve_id_magic], "curve_id_magic")?,
            parse_usize(&row[curve_id_fire], "curve_id_fire")?,
            parse_usize(&row[curve_id_lightning], "curve_id_lightning")?,
            parse_usize(&row[curve_id_holy], "curve_id_holy")?,
        ];
        // Validated as part of the snapshot contract even though no runtime rule reads it.
        parse_bool_u8(&row[disable_gem_attr], "disable_gem_attr")?;
        let one_handed_poise = DisplayPoiseDamage {
            light: optional_string(row, one_hand_light_poise),
            heavy: optional_string(row, one_hand_heavy_poise),
            charged_heavy: optional_string(row, one_hand_charged_heavy_poise),
            jumping_light: optional_string(row, one_hand_jumping_light_poise),
            jumping_heavy: optional_string(row, one_hand_jumping_heavy_poise),
        };
        let two_handed_poise = DisplayPoiseDamage {
            light: optional_string(row, two_hand_light_poise),
            heavy: optional_string(row, two_hand_heavy_poise),
            charged_heavy: optional_string(row, two_hand_charged_heavy_poise),
            jumping_light: optional_string(row, two_hand_jumping_light_poise),
            jumping_heavy: optional_string(row, two_hand_jumping_heavy_poise),
        };
        let one_handed_stance = parse_stance_damage_row(&one_handed_poise, "one_hand")?;
        let two_handed_stance = parse_stance_damage_row(&two_handed_poise, "two_hand")?;
        out.push(Weapon {
            weapon_id: parse_u32(&row[weapon_id], "weapon_id")?,
            name: row[name].to_string(),
            affinity: row[affinity].to_string(),
            native_skill_id: {
                let value = &row[native_skill_id];
                if value.is_empty() {
                    None
                } else {
                    Some(parse_u16(value, "native_skill_id")?)
                }
            },
            native_skill_name: native_skill_name
                .and_then(|index| (!row[index].is_empty()).then(|| row[index].to_string())),
            weapon_type_id: parse_u16(&row[weapon_type_id], "weapon_type_id")?,
            weapon_type_name: row[weapon_type_name].to_string(),
            weapon_type_keys: row[weapon_type_keys].to_string(),
            weight: parse_f32(&row[weight], "weight")?,
            base_poise: parse_f32(&row[base_poise], "base_poise")?,
            critical_damage_percent: parse_u16(
                &row[critical_damage_percent],
                "critical_damage_percent",
            )?,
            stamina_consumption_rate: parse_f32(
                &row[stamina_consumption_rate],
                "stamina_consumption_rate",
            )?,
            move_count: parse_u16(&row[move_count], "move_count")?,
            one_handed_poise,
            two_handed_poise,
            one_handed_stance,
            two_handed_stance,
            physical_attributes: [
                parse_physical_attack_attribute(&row[physical_attribute_primary])?,
                parse_physical_attack_attribute(&row[physical_attribute_secondary])?,
            ],
            base,
            scaling,
            requirements,
            reinforce_type: parse_u16(&row[reinforce_type], "reinforce_type")?,
            attack_element_correct_id: parse_usize(
                &row[attack_element_correct_id],
                "attack_element_correct_id",
            )?,
            damage_curve_ids,
            status_curve_ids: StatusCurveIds {
                poison: parse_usize(&row[curve_id_poison], "curve_id_poison")?,
                blood: parse_usize(&row[curve_id_blood], "curve_id_blood")?,
                sleep: parse_usize(&row[curve_id_sleep], "curve_id_sleep")?,
                madness: parse_usize(&row[curve_id_madness], "curve_id_madness")?,
            },
            can_change_aow: parse_bool_u8(&row[can_change_aow], "can_change_aow")?,
            is_somber: parse_bool_u8(&row[is_somber], "is_somber")?,
            disable_two_hand_bonus: parse_bool_u8(
                &row[disable_two_hand_bonus],
                "disable_two_hand_bonus",
            )?,
        });
    }
    Ok(out)
}

fn load_reinforce(table: CsvTable) -> Result<Vec<Vec<Option<ReinforceLevel>>>, String> {
    let [
        reinforce_type,
        level,
        physical_damage_mult,
        magic_damage_mult,
        fire_damage_mult,
        lightning_damage_mult,
        holy_damage_mult,
        str_scaling_mult,
        dex_scaling_mult,
        int_scaling_mult,
        fai_scaling_mult,
        arc_scaling_mult,
        base_attack_mult,
    ] = table.columns([
        "reinforce_type",
        "level",
        "physical_damage_mult",
        "magic_damage_mult",
        "fire_damage_mult",
        "lightning_damage_mult",
        "holy_damage_mult",
        "str_scaling_mult",
        "dex_scaling_mult",
        "int_scaling_mult",
        "fai_scaling_mult",
        "arc_scaling_mult",
        "base_attack_mult",
    ])?;
    let mut entries = Vec::with_capacity(table.rows.len());
    let mut max_type = 0usize;
    let mut max_level_by_type: HashMap<usize, usize> = HashMap::new();

    for row in &table.rows {
        let reinforce_type = usize::from(parse_u16(&row[reinforce_type], "reinforce_type")?);
        let level = usize::from(parse_u8(&row[level], "level")?);
        let damage_mult = [
            parse_f32(&row[physical_damage_mult], "physical_damage_mult")?,
            parse_f32(&row[magic_damage_mult], "magic_damage_mult")?,
            parse_f32(&row[fire_damage_mult], "fire_damage_mult")?,
            parse_f32(&row[lightning_damage_mult], "lightning_damage_mult")?,
            parse_f32(&row[holy_damage_mult], "holy_damage_mult")?,
        ];
        let scaling_mult = [
            parse_f32(&row[str_scaling_mult], "str_scaling_mult")?,
            parse_f32(&row[dex_scaling_mult], "dex_scaling_mult")?,
            parse_f32(&row[int_scaling_mult], "int_scaling_mult")?,
            parse_f32(&row[fai_scaling_mult], "fai_scaling_mult")?,
            parse_f32(&row[arc_scaling_mult], "arc_scaling_mult")?,
        ];
        max_type = max_type.max(reinforce_type);
        max_level_by_type
            .entry(reinforce_type)
            .and_modify(|value| *value = (*value).max(level))
            .or_insert(level);
        entries.push((
            reinforce_type,
            level,
            ReinforceLevel {
                damage_mult,
                scaling_mult,
                base_attack_mult: parse_f32(&row[base_attack_mult], "base_attack_mult")?,
            },
        ));
    }

    let mut reinforce = vec![Vec::<Option<ReinforceLevel>>::new(); max_type + 1];
    for (reinforce_type, max_level) in &max_level_by_type {
        reinforce[*reinforce_type] = vec![None; *max_level + 1];
    }
    // Every entry's type and level fit the vectors sized above from the per-type maxima.
    for (reinforce_type, level, value) in entries {
        if reinforce[reinforce_type][level].replace(value).is_some() {
            return Err(format!(
                "duplicate reinforce entry reinforce_type={reinforce_type} level={level}"
            ));
        }
    }
    Ok(reinforce)
}

fn load_calc_correct(table: CsvTable) -> Result<Vec<Option<Vec<Option<f32>>>>, String> {
    let [curve_id, stat_value, multiplier] =
        table.columns(["curve_id", "stat_value", "multiplier"])?;
    let mut entries = Vec::with_capacity(table.rows.len());
    let mut max_curve_id = 0usize;

    for row in &table.rows {
        let curve_id = usize::from(parse_u16(&row[curve_id], "curve_id")?);
        let stat_value = usize::from(parse_u16(&row[stat_value], "stat_value")?);
        if stat_value > MAX_CURVE_STAT_VALUE {
            return Err(format!(
                "calc-correct stat_value {stat_value} exceeds {MAX_CURVE_STAT_VALUE}"
            ));
        }
        let multiplier = parse_f32(&row[multiplier], "multiplier")?;
        max_curve_id = max_curve_id.max(curve_id);
        entries.push((curve_id, stat_value, multiplier));
    }

    let max_stat_value = entries
        .iter()
        .map(|(_, stat_value, _)| *stat_value)
        .max()
        .unwrap_or(0);
    let mut out = vec![None; max_curve_id + 1];
    for (curve_id, stat_value, multiplier) in entries {
        let curve = out[curve_id].get_or_insert_with(|| vec![None; max_stat_value + 1]);
        if curve[stat_value].replace(multiplier).is_some() {
            return Err(format!(
                "duplicate calc-correct entry curve_id={curve_id} stat_value={stat_value}"
            ));
        }
    }
    Ok(out)
}

fn load_attack_element_correct(
    table: CsvTable,
) -> Result<Vec<(usize, AttackElementCorrect)>, String> {
    let [attack_element_correct_id] = table.columns(["attack_element_correct_id"])?;
    let mut entries = Vec::with_capacity(table.rows.len());

    let fields = [
        [
            "str_scales_physical",
            "str_scales_magic",
            "str_scales_fire",
            "str_scales_lightning",
            "str_scales_holy",
        ],
        [
            "dex_scales_physical",
            "dex_scales_magic",
            "dex_scales_fire",
            "dex_scales_lightning",
            "dex_scales_holy",
        ],
        [
            "int_scales_physical",
            "int_scales_magic",
            "int_scales_fire",
            "int_scales_lightning",
            "int_scales_holy",
        ],
        [
            "fai_scales_physical",
            "fai_scales_magic",
            "fai_scales_fire",
            "fai_scales_lightning",
            "fai_scales_holy",
        ],
        [
            "arc_scales_physical",
            "arc_scales_magic",
            "arc_scales_fire",
            "arc_scales_lightning",
            "arc_scales_holy",
        ],
    ];

    let mut columns = [[0; DAMAGE_TYPE_COUNT]; COMBAT_STAT_COUNT];
    for (indices, names) in columns.iter_mut().zip(fields) {
        *indices = table.columns(names)?;
    }

    for row in &table.rows {
        let row_id = parse_usize(&row[attack_element_correct_id], "attack_element_correct_id")?;
        let mut scales = [[false; DAMAGE_TYPE_COUNT]; COMBAT_STAT_COUNT];
        for stat_idx in 0..COMBAT_STAT_COUNT {
            for damage_idx in 0..DAMAGE_TYPE_COUNT {
                scales[stat_idx][damage_idx] = parse_bool_u8(
                    &row[columns[stat_idx][damage_idx]],
                    fields[stat_idx][damage_idx],
                )?;
            }
        }
        entries.push((row_id, AttackElementCorrect { scales }));
    }

    entries.sort_by_key(|(row_id, _)| *row_id);
    if let Some(pair) = entries.windows(2).find(|pair| pair[0].0 == pair[1].0) {
        return Err(format!(
            "duplicate attack-element-correct entry id={}",
            pair[0].0
        ));
    }
    Ok(entries)
}

fn load_aows(table: CsvTable, buff_rows: &HashMap<u16, AowBuffRow>) -> Result<Vec<Aow>, String> {
    let [
        aow_id,
        name,
        bleed_buildup_add,
        frost_buildup_add,
        poison_buildup_add,
        scarlet_rot_buildup_add,
        valid_weapon_types,
        valid_affinities,
    ] = table.columns([
        "aow_id",
        "name",
        "bleed_buildup_add",
        "frost_buildup_add",
        "poison_buildup_add",
        "scarlet_rot_buildup_add",
        "valid_weapon_types",
        "valid_affinities",
    ])?;
    let mut out = Vec::with_capacity(table.rows.len());

    for row in &table.rows {
        let aow_id = parse_u16(&row[aow_id], "aow_id")?;
        let buff_row = buff_rows.get(&aow_id).cloned().unwrap_or_default();
        out.push(Aow {
            aow_id,
            name: row[name].to_string(),
            bleed_buildup_add: parse_status_buildup(&row[bleed_buildup_add], "bleed_buildup_add")?,
            frost_buildup_add: parse_status_buildup(&row[frost_buildup_add], "frost_buildup_add")?,
            poison_buildup_add: parse_status_buildup(
                &row[poison_buildup_add],
                "poison_buildup_add",
            )?,
            scarlet_rot_buildup_add: parse_status_buildup(
                &row[scarlet_rot_buildup_add],
                "scarlet_rot_buildup_add",
            )?,
            valid_weapon_types: row[valid_weapon_types].to_string(),
            valid_affinities: row[valid_affinities].to_string(),
            buff_attack_power: buff_row.buff_attack_power,
            scaling_status_add: buff_row.scaling_status_add,
            scaling_status_flags: buff_row.scaling_status_flags,
            persistent_weapon_status_add: buff_row.persistent_weapon_status_add,
            persistent_on_hit_status_add: buff_row.persistent_on_hit_status_add,
            buff_activation_action_id: buff_row.activation_action_id,
            buff_exact: OnceLock::new(),
        });
    }
    Ok(out)
}

fn parse_aow_effect_role(value: &str) -> Result<AowEffectRole, String> {
    match value {
        "persistent_setup" => Ok(AowEffectRole::PersistentSetup),
        "persistent_weapon_buff" => Ok(AowEffectRole::PersistentWeaponBuff),
        "persistent_on_hit" => Ok(AowEffectRole::PersistentOnHit),
        "per_hit_status" => Ok(AowEffectRole::PerHitStatus),
        "per_hit_attack_power" => Ok(AowEffectRole::PerHitAttackPower),
        "self_buff" => Ok(AowEffectRole::SelfBuff),
        "self_mechanic" => Ok(AowEffectRole::SelfMechanic),
        "replacement_or_chained" => Ok(AowEffectRole::ReplacementOrChained),
        "visual_or_non_gameplay" => Ok(AowEffectRole::VisualOrNonGameplay),
        other => Err(format!("invalid AoW effect role: {other}")),
    }
}

fn parse_pipe_u32(value: &str, field: &str) -> Result<Vec<u32>, String> {
    if value.is_empty() {
        return Ok(Vec::new());
    }
    value
        .split('|')
        .map(|part| parse_u32(part.trim(), field))
        .collect()
}

fn load_aow_effects(table: CsvTable) -> Result<HashMap<(u16, u16), Vec<AowEffect>>, String> {
    let [
        record_id,
        aow_id,
        sheet_row,
        parent_effect_id,
        _,
        source_param_ids,
        effect_id,
        effect_name,
        _,
        role,
        activation_action_id,
        activation_timing,
        _,
        is_canonical,
        is_supported,
        reason,
        duration_seconds,
        physical_attack_power,
        magic_attack_power,
        fire_attack_power,
        lightning_attack_power,
        holy_attack_power,
        bleed_buildup,
        frost_buildup,
        poison_buildup,
        scarlet_rot_buildup,
        sleep_buildup,
        madness_buildup,
        death_buildup,
        uses_status_correction,
        uses_attack_correction,
    ] = table.columns([
        "record_id",
        "aow_id",
        "sheet_row",
        "parent_effect_id",
        "source_kind",
        "source_param_ids",
        "effect_id",
        "effect_name",
        "link_kind",
        "role",
        "activation_action_id",
        "activation_timing",
        "hand_variant",
        "is_canonical",
        "is_supported",
        "reason",
        "duration_seconds",
        "physical_attack_power",
        "magic_attack_power",
        "fire_attack_power",
        "lightning_attack_power",
        "holy_attack_power",
        "bleed_buildup",
        "frost_buildup",
        "poison_buildup",
        "scarlet_rot_buildup",
        "sleep_buildup",
        "madness_buildup",
        "death_buildup",
        "uses_status_correction",
        "uses_attack_correction",
    ])?;
    let mut out: HashMap<(u16, u16), Vec<AowEffect>> = HashMap::new();
    let mut record_ids = HashSet::with_capacity(table.rows.len());
    for row in &table.rows {
        let record_id = parse_u32(&row[record_id], "record_id")?;
        if !record_ids.insert(record_id) {
            return Err(format!("duplicate AoW effect record_id: {record_id}"));
        }
        let aow_id = parse_u16(&row[aow_id], "aow_id")?;
        let sheet_row = parse_u16(&row[sheet_row], "sheet_row")?;
        // Unused by the model, but still validated so malformed snapshots fail closed.
        parse_u32(&row[parent_effect_id], "parent_effect_id")?;
        parse_pipe_u32(&row[source_param_ids], "source_param_ids")?;
        parse_f32(&row[duration_seconds], "duration_seconds")?;
        parse_bool_u8(&row[uses_attack_correction], "uses_attack_correction")?;
        out.entry((aow_id, sheet_row)).or_default().push(AowEffect {
            record_id,
            aow_id,
            sheet_row,
            effect_id: parse_u32(&row[effect_id], "effect_id")?,
            effect_name: row[effect_name].to_string(),
            role: parse_aow_effect_role(&row[role])?,
            activation_action_id: row[activation_action_id].to_string(),
            activation_timing: row[activation_timing].to_string(),
            is_canonical: parse_optional_bool_u8(&row[is_canonical], "is_canonical")?,
            is_supported: parse_bool_u8(&row[is_supported], "is_supported")?,
            reason: row[reason].to_string(),
            attack_power: [
                parse_f32(&row[physical_attack_power], "physical_attack_power")?,
                parse_f32(&row[magic_attack_power], "magic_attack_power")?,
                parse_f32(&row[fire_attack_power], "fire_attack_power")?,
                parse_f32(&row[lightning_attack_power], "lightning_attack_power")?,
                parse_f32(&row[holy_attack_power], "holy_attack_power")?,
            ],
            status_buildup: StatusBuildup {
                bleed: parse_status_buildup(&row[bleed_buildup], "bleed_buildup")?,
                frost: parse_status_buildup(&row[frost_buildup], "frost_buildup")?,
                poison: parse_status_buildup(&row[poison_buildup], "poison_buildup")?,
                scarlet_rot: parse_status_buildup(
                    &row[scarlet_rot_buildup],
                    "scarlet_rot_buildup",
                )?,
                sleep: parse_status_buildup(&row[sleep_buildup], "sleep_buildup")?,
                madness: parse_status_buildup(&row[madness_buildup], "madness_buildup")?,
                death: parse_status_buildup(&row[death_buildup], "death_buildup")?,
            },
            uses_status_correction: parse_bool_u8(
                &row[uses_status_correction],
                "uses_status_correction",
            )?,
        });
    }
    for effects in out.values_mut() {
        effects.sort_by_key(|effect| effect.record_id);
    }
    Ok(out)
}

fn derive_aow_buffs(
    effects_by_hit: &HashMap<(u16, u16), Vec<AowEffect>>,
) -> Result<HashMap<u16, AowBuffRow>, String> {
    let mut out = HashMap::<u16, AowBuffRow>::new();
    for ((aow_id, sheet_row), effects) in effects_by_hit {
        if *sheet_row != 0 {
            continue;
        }
        for effect in effects
            .iter()
            .filter(|effect| effect.is_supported && effect.is_canonical == Some(true))
        {
            let row = out.entry(*aow_id).or_default();
            if !effect.activation_action_id.is_empty() {
                match &row.activation_action_id {
                    Some(existing) if existing != &effect.activation_action_id => {
                        return Err(format!(
                            "conflicting activation actions for AoW {aow_id}: {existing} vs {}",
                            effect.activation_action_id
                        ));
                    }
                    None => row.activation_action_id = Some(effect.activation_action_id.clone()),
                    _ => {}
                }
            }
            match effect.role {
                AowEffectRole::PersistentWeaponBuff => {
                    for (total, value) in row.buff_attack_power.iter_mut().zip(effect.attack_power)
                    {
                        *total += value;
                    }
                    row.persistent_weapon_status_add = row
                        .persistent_weapon_status_add
                        .combined_with(effect.status_buildup);
                }
                AowEffectRole::PersistentOnHit => {
                    row.persistent_on_hit_status_add = row
                        .persistent_on_hit_status_add
                        .combined_with(effect.status_buildup);
                }
                AowEffectRole::PersistentSetup => continue,
                _ => {
                    return Err(format!(
                        "unexpected canonical persistent role for AoW {aow_id}: {:?}",
                        effect.role
                    ));
                }
            }
            row.scaling_status_add = row.scaling_status_add.combined_with(effect.status_buildup);
            merge_status_correction_flags(
                &mut row.scaling_status_flags,
                effect.status_buildup,
                effect.uses_status_correction,
            );
        }
    }
    Ok(out)
}

fn merge_status_correction_flags(
    flags: &mut StatusCorrectionFlags,
    status: StatusBuildup,
    uses_correction: bool,
) {
    let merge = |slot: &mut Option<bool>, value: f32| {
        if value > 0.0 {
            *slot = Some(slot.unwrap_or(false) || uses_correction);
        }
    };
    merge(&mut flags.bleed, status.bleed);
    merge(&mut flags.frost, status.frost);
    merge(&mut flags.poison, status.poison);
    merge(&mut flags.scarlet_rot, status.scarlet_rot);
    merge(&mut flags.sleep, status.sleep);
    merge(&mut flags.madness, status.madness);
    merge(&mut flags.death, status.death);
}

fn load_attack_element_correct_ext(
    table: CsvTable,
) -> Result<HashMap<usize, AttackElementCorrectExt>, String> {
    let [attack_element_correct_id] = table.columns(["attack_element_correct_id"])?;
    let mut out = HashMap::with_capacity(table.rows.len());
    let mut columns = Vec::with_capacity(COMBAT_STAT_COUNT * DAMAGE_TYPE_COUNT);
    for stat_key in ["str", "dex", "int", "fai", "arc"] {
        for damage_key in ["physical", "magic", "fire", "lightning", "holy"] {
            let names = [
                format!("{stat_key}_scales_{damage_key}"),
                format!("{stat_key}_overwrite_{damage_key}"),
                format!("{stat_key}_influence_{damage_key}"),
            ];
            let indices = table.columns(names.each_ref().map(String::as_str))?;
            columns.push((names, indices));
        }
    }
    for row in &table.rows {
        let row_id = parse_usize(&row[attack_element_correct_id], "attack_element_correct_id")?;
        let mut scales = [[false; DAMAGE_TYPE_COUNT]; COMBAT_STAT_COUNT];
        let mut overwrite = [[None; DAMAGE_TYPE_COUNT]; COMBAT_STAT_COUNT];
        let mut influence = [[100.0_f32; DAMAGE_TYPE_COUNT]; COMBAT_STAT_COUNT];
        for (position, (names, indices)) in columns.iter().enumerate() {
            let stat_idx = position / DAMAGE_TYPE_COUNT;
            let damage_idx = position % DAMAGE_TYPE_COUNT;
            scales[stat_idx][damage_idx] = parse_bool_u8(&row[indices[0]], &names[0])?;
            let overwrite_value = parse_f32(&row[indices[1]], &names[1])?;
            if overwrite_value >= 0.0 {
                overwrite[stat_idx][damage_idx] = Some(overwrite_value / 100.0);
            }
            influence[stat_idx][damage_idx] = parse_f32(&row[indices[2]], &names[2])? / 100.0;
        }
        if out
            .insert(
                row_id,
                AttackElementCorrectExt {
                    scales,
                    overwrite,
                    influence,
                },
            )
            .is_some()
        {
            return Err(format!(
                "duplicate attack-element-correct-ext entry id={row_id}"
            ));
        }
    }
    Ok(out)
}

fn load_aow_attack_rows(table: CsvTable) -> Result<HashMap<u16, Vec<AowAttackRow>>, String> {
    let attack_columns = aow_attack_columns(&table)?;
    let [aow_id] = table.columns(["aow_id"])?;
    let mut out: HashMap<u16, Vec<AowAttackRow>> = HashMap::new();
    let mut seen = HashSet::new();
    for row in &table.rows {
        let aow_id = parse_u16(&row[aow_id], "aow_id")?;
        let attack = parse_aow_attack_row(&attack_columns, row, aow_id)?;
        if !seen.insert((aow_id, attack.sheet_row)) {
            return Err(format!(
                "duplicate AoW attack entry aow_id={aow_id} sheet_row={}",
                attack.sheet_row
            ));
        }
        out.entry(aow_id).or_default().push(attack);
    }

    for rows in out.values_mut() {
        rows.sort_by_key(|row| row.sheet_row);
    }
    Ok(out)
}

type AowWeaponOverrides = (HashMap<(u16, u32), String>, HashSet<u32>);

fn load_aow_weapon_overrides(table: CsvTable) -> Result<AowWeaponOverrides, String> {
    let [aow_id, weapon_id, variant_weapon_type] =
        table.columns(["aow_id", "weapon_id", "variant_weapon_type"])?;
    if table.headers.len() != 3 {
        return Err(format!(
            "aow_weapon_overrides.csv has unexpected extra columns (expected 3, found {})",
            table.headers.len()
        ));
    }
    let mut overrides = HashMap::with_capacity(table.rows.len());
    let mut weapons = HashSet::new();
    for row in &table.rows {
        let aow_id = parse_u16(&row[aow_id], "aow_id")?;
        let weapon_id = parse_u32(&row[weapon_id], "weapon_id")?;
        let variant = row[variant_weapon_type].to_string();
        if overrides.insert((aow_id, weapon_id), variant).is_some() {
            return Err(format!(
                "duplicate AoW weapon override entry aow_id={aow_id} weapon_id={weapon_id}"
            ));
        }
        weapons.insert(weapon_id);
    }
    Ok((overrides, weapons))
}

fn load_native_skill_attack_rows(
    table: CsvTable,
) -> Result<HashMap<u32, Vec<AowAttackRow>>, String> {
    let attack_columns = aow_attack_columns(&table)?;
    let [weapon_id, aow_id] = table.columns(["weapon_id", "aow_id"])?;
    let mut out: HashMap<u32, Vec<AowAttackRow>> = HashMap::new();
    let mut seen = HashSet::new();
    for row in &table.rows {
        let weapon_id = parse_u32(&row[weapon_id], "weapon_id")?;
        let aow_id = parse_u16(&row[aow_id], "aow_id")?;
        let attack = parse_aow_attack_row(&attack_columns, row, aow_id)?;
        if !seen.insert((weapon_id, attack.sheet_row)) {
            return Err(format!(
                "duplicate native skill attack entry weapon_id={weapon_id} sheet_row={}",
                attack.sheet_row
            ));
        }
        out.entry(weapon_id).or_default().push(attack);
    }

    for rows in out.values_mut() {
        rows.sort_by_key(|row| row.sheet_row);
    }
    Ok(out)
}

fn aow_attack_columns(table: &CsvTable) -> Result<[usize; 32], String> {
    table.columns([
        "poise_base",
        "overwrite_attack_element_correct_id",
        "sheet_row",
        "aow_name",
        "raw_name",
        "variant_weapon_type",
        "sequence_variant",
        "hit_kind",
        "hit_order",
        "is_lacking_fp",
        "atk_id",
        "is_disable_both_hands_bonus",
        "is_add_base_atk",
        "is_arrow_attack",
        "is_bullet_attack",
        "is_throw_attack",
        "physical_attack_attribute",
        "physical_mv",
        "magic_mv",
        "fire_mv",
        "lightning_mv",
        "holy_mv",
        "attack_base_physical",
        "attack_base_magic",
        "attack_base_fire",
        "attack_base_lightning",
        "attack_base_holy",
        "status_mv",
        "weapon_buff_mv",
        "poise_mv",
        "stamina_cost",
        "stamina_cost_mode",
    ])
}

fn parse_aow_attack_row(
    columns: &[usize; 32],
    row: &csv::StringRecord,
    aow_id: u16,
) -> Result<AowAttackRow, String> {
    let [
        poise_base,
        overwrite_attack_element_correct_id,
        sheet_row,
        aow_name,
        raw_name,
        variant_weapon_type,
        _,
        _,
        hit_order,
        is_lacking_fp,
        atk_id,
        is_disable_both_hands_bonus,
        is_add_base_atk,
        is_arrow_attack,
        is_bullet_attack,
        is_throw_attack,
        physical_attack_attribute,
        physical_mv,
        magic_mv,
        fire_mv,
        lightning_mv,
        holy_mv,
        attack_base_physical,
        attack_base_magic,
        attack_base_fire,
        attack_base_lightning,
        attack_base_holy,
        status_mv,
        weapon_buff_mv,
        poise_mv,
        stamina_cost,
        stamina_cost_mode,
    ] = *columns;
    let poise_base = parse_f32(&row[poise_base], "poise_base")?;
    if poise_base < 0.0 {
        return Err("poise_base must be nonnegative".into());
    }
    let overwrite_raw = row[overwrite_attack_element_correct_id]
        .parse::<i32>()
        .map_err(|err| {
            format!(
                "invalid i32 for overwrite_attack_element_correct_id: {} ({err})",
                &row[overwrite_attack_element_correct_id]
            )
        })?;
    Ok(AowAttackRow {
        sheet_row: parse_u16(&row[sheet_row], "sheet_row")?,
        aow_id,
        aow_name: row[aow_name].to_string(),
        raw_name: row[raw_name].to_string(),
        variant_weapon_type: row[variant_weapon_type].to_string(),
        hit_order: parse_u16(&row[hit_order], "hit_order")?,
        is_lacking_fp: parse_bool_u8(&row[is_lacking_fp], "is_lacking_fp")?,
        atk_id: parse_u32(&row[atk_id], "atk_id")?,
        overwrite_attack_element_correct_id: (overwrite_raw > 0).then_some(overwrite_raw as usize),
        is_disable_both_hands_bonus: parse_bool_u8(
            &row[is_disable_both_hands_bonus],
            "is_disable_both_hands_bonus",
        )?,
        is_add_base_atk: parse_bool_u8(&row[is_add_base_atk], "is_add_base_atk")?,
        is_arrow_attack: parse_bool_u8(&row[is_arrow_attack], "is_arrow_attack")?,
        is_bullet_attack: parse_bool_u8(&row[is_bullet_attack], "is_bullet_attack")?,
        is_throw_attack: parse_bool_u8(&row[is_throw_attack], "is_throw_attack")?,
        physical_attack_attribute: parse_physical_attack_attribute(
            &row[physical_attack_attribute],
        )?,
        motion_values: [
            parse_f32(&row[physical_mv], "physical_mv")?,
            parse_f32(&row[magic_mv], "magic_mv")?,
            parse_f32(&row[fire_mv], "fire_mv")?,
            parse_f32(&row[lightning_mv], "lightning_mv")?,
            parse_f32(&row[holy_mv], "holy_mv")?,
        ],
        attack_base: [
            parse_f32(&row[attack_base_physical], "attack_base_physical")?,
            parse_f32(&row[attack_base_magic], "attack_base_magic")?,
            parse_f32(&row[attack_base_fire], "attack_base_fire")?,
            parse_f32(&row[attack_base_lightning], "attack_base_lightning")?,
            parse_f32(&row[attack_base_holy], "attack_base_holy")?,
        ],
        status_mv: parse_f32(&row[status_mv], "status_mv")?,
        weapon_buff_mv: parse_f32(&row[weapon_buff_mv], "weapon_buff_mv")?,
        poise_mv: parse_f32(&row[poise_mv], "poise_mv")?,
        poise_base,
        stamina_cost: parse_f32(&row[stamina_cost], "stamina_cost")?,
        stamina_cost_mode: match &row[stamina_cost_mode] {
            "weapon_scaled" => StaminaCostMode::WeaponScaled,
            "precalculated" => StaminaCostMode::Precalculated,
            other => return Err(format!("invalid stamina_cost_mode: {other}")),
        },
    })
}

fn load_aow_route_assignments(
    table: CsvTable,
) -> Result<HashMap<(u16, u16), Vec<AowRouteAssignment>>, String> {
    let [
        aow_id,
        sheet_row,
        hit_count,
        route_id,
        route_label,
        route_priority,
        action_id,
        action_order,
        hit_order,
    ] = table.columns([
        "aow_id",
        "sheet_row",
        "hit_count",
        "route_id",
        "route_label",
        "route_priority",
        "action_id",
        "action_order",
        "hit_order",
    ])?;
    let mut out: HashMap<(u16, u16), Vec<AowRouteAssignment>> = HashMap::new();
    let mut seen = HashSet::new();
    for row in &table.rows {
        let aow_id = parse_u16(&row[aow_id], "aow_id")?;
        let sheet_row = parse_u16(&row[sheet_row], "sheet_row")?;
        let hit_count = parse_u16(&row[hit_count], "hit_count")?;
        if hit_count == 0 {
            return Err("route hit_count must be positive".into());
        }
        // A row's hits enter a route once; repeats are expressed by hit_count.
        if !seen.insert((aow_id, sheet_row, &row[route_id])) {
            return Err(format!(
                "duplicate AoW route assignment aow_id={aow_id} sheet_row={sheet_row} route_id={}",
                &row[route_id]
            ));
        }
        out.entry((aow_id, sheet_row))
            .or_default()
            .push(AowRouteAssignment {
                route_id: row[route_id].to_string(),
                route_label: row[route_label].to_string(),
                route_priority: parse_u16(&row[route_priority], "route_priority")?,
                action_id: row[action_id].to_string(),
                action_order: parse_u16(&row[action_order], "action_order")?,
                hit_order: parse_u16(&row[hit_order], "hit_order")?,
                hit_count,
            });
    }
    for assignments in out.values_mut() {
        assignments.sort_by(|left, right| {
            left.route_priority
                .cmp(&right.route_priority)
                .then_with(|| left.route_id.cmp(&right.route_id))
                .then_with(|| left.action_order.cmp(&right.action_order))
                .then_with(|| left.hit_order.cmp(&right.hit_order))
        });
    }
    Ok(out)
}

fn load_weapon_passives(table: CsvTable) -> Result<HashMap<u32, StatusEffectSource>, String> {
    let status_columns = status_effect_columns(&table)?;
    let [weapon_id] = table.columns(["weapon_id"])?;
    let mut out = HashMap::with_capacity(table.rows.len());
    for row in &table.rows {
        let weapon_id = parse_u32(&row[weapon_id], "weapon_id")?;
        if out
            .insert(weapon_id, parse_status_effect_source(&status_columns, row)?)
            .is_some()
        {
            return Err(format!(
                "duplicate weapon passive entry weapon_id={weapon_id}"
            ));
        }
    }
    Ok(out)
}

fn status_effect_columns(table: &CsvTable) -> Result<[usize; 14], String> {
    table.columns([
        "bleed",
        "frost",
        "poison",
        "scarlet_rot",
        "sleep",
        "madness",
        "death",
        "bleed_uses_status_correction",
        "frost_uses_status_correction",
        "poison_uses_status_correction",
        "scarlet_rot_uses_status_correction",
        "sleep_uses_status_correction",
        "madness_uses_status_correction",
        "death_uses_status_correction",
    ])
}

fn parse_status_effect_source(
    columns: &[usize; 14],
    row: &csv::StringRecord,
) -> Result<StatusEffectSource, String> {
    let [
        bleed,
        frost,
        poison,
        scarlet_rot,
        sleep,
        madness,
        death,
        bleed_uses_status_correction,
        frost_uses_status_correction,
        poison_uses_status_correction,
        scarlet_rot_uses_status_correction,
        sleep_uses_status_correction,
        madness_uses_status_correction,
        death_uses_status_correction,
    ] = *columns;
    Ok(StatusEffectSource {
        buildup: StatusBuildup {
            bleed: parse_status_buildup(&row[bleed], "bleed")?,
            frost: parse_status_buildup(&row[frost], "frost")?,
            poison: parse_status_buildup(&row[poison], "poison")?,
            scarlet_rot: parse_status_buildup(&row[scarlet_rot], "scarlet_rot")?,
            sleep: parse_status_buildup(&row[sleep], "sleep")?,
            madness: parse_status_buildup(&row[madness], "madness")?,
            death: parse_status_buildup(&row[death], "death")?,
        },
        correction_flags: StatusCorrectionFlags {
            bleed: parse_optional_bool_u8(
                &row[bleed_uses_status_correction],
                "bleed_uses_status_correction",
            )?,
            frost: parse_optional_bool_u8(
                &row[frost_uses_status_correction],
                "frost_uses_status_correction",
            )?,
            poison: parse_optional_bool_u8(
                &row[poison_uses_status_correction],
                "poison_uses_status_correction",
            )?,
            scarlet_rot: parse_optional_bool_u8(
                &row[scarlet_rot_uses_status_correction],
                "scarlet_rot_uses_status_correction",
            )?,
            sleep: parse_optional_bool_u8(
                &row[sleep_uses_status_correction],
                "sleep_uses_status_correction",
            )?,
            madness: parse_optional_bool_u8(
                &row[madness_uses_status_correction],
                "madness_uses_status_correction",
            )?,
            death: parse_optional_bool_u8(
                &row[death_uses_status_correction],
                "death_uses_status_correction",
            )?,
        },
    })
}

fn load_weapon_passive_overlays(
    table: CsvTable,
) -> Result<HashMap<u32, Vec<Option<StatusEffectSource>>>, String> {
    let status_columns = status_effect_columns(&table)?;
    let [weapon_id, level] = table.columns(["weapon_id", "level"])?;
    let mut max_level_by_weapon = HashMap::<u32, usize>::new();
    let mut entries = Vec::<(u32, usize, StatusEffectSource)>::with_capacity(table.rows.len());
    for row in &table.rows {
        let weapon_id = parse_u32(&row[weapon_id], "weapon_id")?;
        let level = usize::from(parse_u8(&row[level], "level")?);
        let source = parse_status_effect_source(&status_columns, row)?;
        max_level_by_weapon
            .entry(weapon_id)
            .and_modify(|value| *value = (*value).max(level))
            .or_insert(level);
        entries.push((weapon_id, level, source));
    }

    let mut out =
        HashMap::<u32, Vec<Option<StatusEffectSource>>>::with_capacity(max_level_by_weapon.len());
    for (weapon_id, max_level) in max_level_by_weapon {
        out.insert(weapon_id, vec![None; max_level + 1]);
    }
    for (weapon_id, level, source) in entries {
        let levels = out
            .get_mut(&weapon_id)
            .expect("every entry's weapon was sized from the per-weapon maxima above");
        if levels[level].replace(source).is_some() {
            return Err(format!(
                "duplicate weapon passive overlay entry weapon_id={weapon_id} level={level}"
            ));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use std::fs;

    mod csv_contract {
        use super::super::*;
        use sha2::{Digest, Sha256};
        use std::collections::BTreeMap;

        fn load_table(name: &str, table: CsvTable) -> Result<(), String> {
            match name {
                "weapons.csv" => load_weapons(table).map(drop),
                "reinforce.csv" => load_reinforce(table).map(drop),
                "calc_correct.csv" => load_calc_correct(table).map(drop),
                "attack_element_correct.csv" => load_attack_element_correct(table).map(drop),
                "attack_element_correct_ext.csv" => {
                    load_attack_element_correct_ext(table).map(drop)
                }
                "aow.csv" => load_aows(table, &HashMap::new()).map(drop),
                "aow_effect_data.csv" => load_aow_effects(table).map(drop),
                "aow_attack_data.csv" => load_aow_attack_rows(table).map(drop),
                "aow_weapon_overrides.csv" => load_aow_weapon_overrides(table).map(drop),
                "native_skill_attack_data.csv" => load_native_skill_attack_rows(table).map(drop),
                "aow_route_assignments.csv" => load_aow_route_assignments(table).map(drop),
                "weapon_passives.csv" => load_weapon_passives(table).map(drop),
                "weapon_passive_overlays.csv" => load_weapon_passive_overlays(table).map(drop),
                _ => panic!("unknown test table: {name}"),
            }
        }

        fn without_columns(content: &str, removed: &[&str], headers_only: bool) -> String {
            let mut reader = csv::Reader::from_reader(content.as_bytes());
            let headers = reader.headers().unwrap().clone();
            let indices = headers
                .iter()
                .enumerate()
                .filter(|(_, field)| !removed.contains(field))
                .map(|(index, _)| index)
                .collect::<Vec<_>>();
            let mut writer = csv::Writer::from_writer(Vec::new());
            writer
                .write_record(indices.iter().map(|index| &headers[*index]))
                .unwrap();
            if !headers_only {
                for row in reader.records() {
                    let row = row.unwrap();
                    writer
                        .write_record(indices.iter().map(|index| &row[*index]))
                        .unwrap();
                }
            }
            String::from_utf8(writer.into_inner().unwrap()).unwrap()
        }

        #[test]
        fn required_headers_are_checked_even_without_rows_for_both_profiles() {
            for embedded in [embedded_vanilla_csv, embedded_convergence_csv] {
                for name in crate::snapshot::RUNTIME_DATA_FILES {
                    let content = embedded(name).unwrap();
                    let header = content.lines().next().unwrap();
                    let field = header.split(',').next().unwrap();
                    let valid_empty =
                        CsvTable::from_content(name.into(), &format!("{header}\n")).unwrap();
                    load_table(name, valid_empty).unwrap();
                    let invalid = without_columns(content, &[field], true);
                    let table = CsvTable::from_content(name.into(), &invalid).unwrap();
                    let error = load_table(name, table)
                        .expect_err("empty rows must not hide missing required headers");
                    assert!(error.contains(field), "{name}: {error}");
                }
            }
        }

        #[test]
        fn weapon_numeric_and_handling_headers_never_become_defaults() {
            for embedded in [embedded_vanilla_csv, embedded_convergence_csv] {
                let content = embedded("weapons.csv").unwrap();
                for field in [
                    "disable_gem_attr",
                    "disable_two_hand_bonus",
                    "native_skill_id",
                    "weight",
                    "base_poise",
                    "move_count",
                ] {
                    let invalid = without_columns(content, &[field], false);
                    let table = CsvTable::from_content("weapons.csv".into(), &invalid).unwrap();
                    let error = match load_weapons(table) {
                        Ok(_) => panic!("required field {field} must not be fabricated"),
                        Err(error) => error,
                    };
                    assert!(error.contains(field), "{field}: {error}");
                }
            }
        }

        #[test]
        fn malformed_current_schema_fails_after_its_hash_is_verified() {
            for (embedded, manifest_bytes) in [
                (
                    embedded_vanilla_csv as fn(&str) -> Option<&'static str>,
                    embedded_manifest(VANILLA_PROFILE_ID).unwrap(),
                ),
                (
                    embedded_convergence_csv,
                    embedded_manifest(CONVERGENCE_PROFILE_ID).unwrap(),
                ),
            ] {
                let invalid = without_columns(
                    embedded("weapons.csv").unwrap(),
                    &["disable_two_hand_bonus"],
                    false,
                );
                let invalid: &'static [u8] = Box::leak(invalid.into_bytes().into_boxed_slice());
                let mut manifest: serde_json::Value =
                    serde_json::from_slice(manifest_bytes).unwrap();
                let record = manifest["runtimeFiles"]
                    .as_array_mut()
                    .unwrap()
                    .iter_mut()
                    .find(|file| file["path"] == "weapons.csv")
                    .unwrap();
                record["size"] = invalid.len().into();
                record["sha256"] = crate::snapshot::lower_hex(&Sha256::digest(invalid)).into();
                let content = |name: &str| {
                    if name == "weapons.csv" {
                        Some(invalid)
                    } else {
                        embedded(name).map(str::as_bytes)
                    }
                };
                let verified =
                    validate_embedded_snapshot(&serde_json::to_vec(&manifest).unwrap(), content)
                        .unwrap();
                let error = match load_validated_game_data(verified, content) {
                    Ok(_) => panic!("verified hash must not substitute for required headers"),
                    Err(error) => error,
                };
                assert!(error.contains("disable_two_hand_bonus"), "{error}");
            }
        }

        #[test]
        fn weapon_missing_from_passives_fails_closed_instead_of_zero_status() {
            let passives = embedded_vanilla_csv("weapon_passives.csv").unwrap();
            let mut lines = passives.lines();
            let header = lines.next().unwrap();
            let dropped = lines.next().unwrap();
            let weapon_id = dropped.split(',').next().unwrap();
            let rest = lines.collect::<Vec<_>>().join("\n");
            let invalid: &'static [u8] = Box::leak(
                format!("{header}\n{rest}\n")
                    .into_bytes()
                    .into_boxed_slice(),
            );
            let mut manifest: serde_json::Value =
                serde_json::from_slice(embedded_manifest(VANILLA_PROFILE_ID).unwrap()).unwrap();
            let record = manifest["runtimeFiles"]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .find(|file| file["path"] == "weapon_passives.csv")
                .unwrap();
            record["size"] = invalid.len().into();
            record["sha256"] = crate::snapshot::lower_hex(&Sha256::digest(invalid)).into();
            let content = |name: &str| {
                if name == "weapon_passives.csv" {
                    Some(invalid)
                } else {
                    embedded_vanilla_csv(name).map(str::as_bytes)
                }
            };
            let verified =
                validate_embedded_snapshot(&serde_json::to_vec(&manifest).unwrap(), content)
                    .unwrap();
            let error = match load_validated_game_data(verified, content) {
                Ok(_) => panic!("a weapon without passive data must not load as zero status"),
                Err(error) => error,
            };
            assert!(
                error.contains(weapon_id) && error.contains("weapon_passives.csv"),
                "{error}"
            );
        }

        #[test]
        fn weapon_passive_capability_must_agree_with_status_and_tables() {
            let mut data = load_embedded_game_profile(VANILLA_PROFILE_ID).unwrap();
            validate_cross_table_references(&data).unwrap();
            data.capabilities.weapon_passives = false;
            assert!(validate_cross_table_references(&data).is_err());
            data.capabilities.status_buildup = false;
            let error = validate_cross_table_references(&data).unwrap_err();
            assert!(error.contains("weaponPassives=false"), "{error}");
            data.weapon_passives.clear();
            data.weapon_passive_overlays.clear();
            validate_cross_table_references(&data).unwrap();
        }

        #[test]
        fn unused_effect_columns_still_fail_closed() {
            let content = embedded_vanilla_csv("aow_effect_data.csv").unwrap();
            let mut lines = content.lines();
            let header = lines.next().unwrap();
            let first = lines.next().unwrap();
            for field in [
                "parent_effect_id",
                "source_param_ids",
                "duration_seconds",
                "uses_attack_correction",
            ] {
                let index = header.split(',').position(|name| name == field).unwrap();
                let mut row = first.split(',').collect::<Vec<_>>();
                row[index] = "x";
                let invalid = format!("{header}\n{}\n", row.join(","));
                let table = CsvTable::from_content("aow_effect_data.csv".into(), &invalid).unwrap();
                let error = load_aow_effects(table).unwrap_err();
                assert!(error.contains(field), "{field}: {error}");
            }
        }

        #[test]
        fn embedded_tables_are_exactly_the_manifest_runtime_files() {
            for (profile, _) in EMBEDDED_MANIFESTS {
                let mut names = EMBEDDED_TABLES
                    .iter()
                    .filter(|(embedded, _, _)| embedded == profile)
                    .map(|(_, table, _)| *table)
                    .collect::<Vec<_>>();
                let manifest: SnapshotManifest =
                    serde_json::from_slice(embedded_manifest(profile).unwrap()).unwrap();
                let mut expected = manifest
                    .runtime_files
                    .iter()
                    .map(|file| file.path.as_str())
                    .collect::<Vec<_>>();
                names.sort_unstable();
                expected.sort_unstable();
                assert_eq!(names, expected, "{profile}");
            }
        }

        #[test]
        fn weapon_scaling_rule_for_attack_element_zero_must_match_row_zero() {
            let mut data = load_embedded_game_profile(VANILLA_PROFILE_ID).unwrap();
            data.rules.zero_attack_element_uses_weapon_scaling = true;
            let error = validate_cross_table_references(&data).unwrap_err();
            assert!(
                error.contains("zeroAttackElementUsesWeaponScaling"),
                "{error}"
            );
            let row_zero = data
                .attack_element_correct
                .iter_mut()
                .find(|(id, _)| *id == 0)
                .unwrap();
            row_zero.1.scales = [[true; DAMAGE_TYPE_COUNT]; COMBAT_STAT_COUNT];
            validate_cross_table_references(&data).unwrap();
            data.attack_element_correct.retain(|(id, _)| *id != 0);
            assert!(validate_cross_table_references(&data).is_err());
        }

        #[test]
        fn attack_element_lookup_sorts_rows_and_misses_cleanly() {
            let content = embedded_vanilla_csv("attack_element_correct.csv").unwrap();
            let mut lines = content.lines();
            let header = lines.next().unwrap();
            let mut rows = lines.collect::<Vec<_>>();
            rows.reverse();
            let table =
                CsvTable::from_content("aec".into(), &format!("{header}\n{}\n", rows.join("\n")))
                    .unwrap();
            let entries = load_attack_element_correct(table).unwrap();
            assert!(entries.windows(2).all(|pair| pair[0].0 < pair[1].0));
            let mut data = load_embedded_game_profile(VANILLA_PROFILE_ID).unwrap();
            data.attack_element_correct = entries;
            for id in rows
                .iter()
                .map(|row| row.split(',').next().unwrap().parse::<usize>().unwrap())
            {
                assert!(data.attack_element(id).is_some(), "{id}");
            }
            assert!(data.attack_element(usize::MAX).is_none());
        }

        #[test]
        fn duplicate_empty_headers_and_short_rows_fail_before_loading() {
            for content in ["weapon_id,weapon_id\n", "weapon_id,name\n1\n"] {
                assert!(CsvTable::from_content("weapons.csv".into(), content).is_err());
            }
        }

        #[test]
        fn descriptive_weapon_columns_remain_explicitly_optional() {
            let optional = [
                "native_skill_name",
                "one_hand_light_poise",
                "one_hand_heavy_poise",
                "one_hand_charged_heavy_poise",
                "one_hand_jumping_light_poise",
                "one_hand_jumping_heavy_poise",
                "two_hand_light_poise",
                "two_hand_heavy_poise",
                "two_hand_charged_heavy_poise",
                "two_hand_jumping_light_poise",
                "two_hand_jumping_heavy_poise",
            ];
            for embedded in [embedded_vanilla_csv, embedded_convergence_csv] {
                let content = embedded("weapons.csv").unwrap();
                let table = CsvTable::from_content("weapons.csv".into(), content).unwrap();
                let mut expected = load_weapons(table).unwrap();
                for weapon in &mut expected {
                    weapon.native_skill_name = None;
                    weapon.one_handed_poise = DisplayPoiseDamage::default();
                    weapon.two_handed_poise = DisplayPoiseDamage::default();
                    weapon.one_handed_stance = [None; STANCE_MOVE_COUNT];
                    weapon.two_handed_stance = [None; STANCE_MOVE_COUNT];
                }
                let content = without_columns(content, &optional, false);
                let actual =
                    load_weapons(CsvTable::from_content("weapons.csv".into(), &content).unwrap())
                        .unwrap();
                assert_eq!(format!("{actual:?}"), format!("{expected:?}"));
            }
        }

        #[test]
        #[ignore = "explicit cold-process loader measurement; run without competing work"]
        fn cold_process_loader_probe() {
            let profile = std::env::var("ER_LOADER_PROFILE").unwrap_or_else(|_| "vanilla".into());
            let path = profile_data_dir(&profile);
            let start = std::time::Instant::now();
            let data = load_game_data(path).unwrap();
            let elapsed = start.elapsed().as_secs_f64() * 1000.0;
            let mut hash = Sha256::new();
            for part in [
                format!(
                    "{:?}",
                    (
                        &data.dataset_version,
                        &data.model_version,
                        &data.profile_id,
                        &data.profile_display_name,
                        &data.capabilities,
                        &data.rules
                    )
                ),
                format!(
                    "{:?}",
                    (
                        &data.weapons,
                        &data.reinforce,
                        &data.calc_correct,
                        &data.attack_element_correct,
                        &data.aows
                    )
                ),
                format!(
                    "{:?}",
                    data.attack_element_correct_ext
                        .iter()
                        .collect::<BTreeMap<_, _>>()
                ),
                format!(
                    "{:?}",
                    data.aow_attack_rows.iter().collect::<BTreeMap<_, _>>()
                ),
                format!(
                    "{:?}",
                    data.aow_weapon_overrides.iter().collect::<BTreeMap<_, _>>()
                ),
                format!(
                    "{:?}",
                    data.aow_override_weapons
                        .iter()
                        .collect::<std::collections::BTreeSet<_>>()
                ),
                format!(
                    "{:?}",
                    data.native_skill_attack_rows
                        .iter()
                        .collect::<BTreeMap<_, _>>()
                ),
                format!(
                    "{:?}",
                    data.aow_route_assignments
                        .iter()
                        .collect::<BTreeMap<_, _>>()
                ),
                format!("{:?}", data.aow_effects.iter().collect::<BTreeMap<_, _>>()),
                format!(
                    "{:?}",
                    data.weapon_passives.iter().collect::<BTreeMap<_, _>>()
                ),
                format!(
                    "{:?}",
                    data.weapon_passive_overlays
                        .iter()
                        .collect::<BTreeMap<_, _>>()
                ),
            ] {
                hash.update(part.as_bytes());
            }
            println!(
                "LOADER {}",
                serde_json::json!({"profile":profile,"loadMs":elapsed,"fingerprint":crate::snapshot::lower_hex(&hash.finalize())})
            );
        }
    }

    use super::{
        CONVERGENCE_PROFILE_ID, CsvTable, GameData, VANILLA_PROFILE_ID, embedded_manifest,
        load_attack_element_correct, load_attack_element_correct_ext, load_calc_correct,
        load_embedded_game_profile, load_game_data, load_reinforce, load_weapon_passive_overlays,
        load_weapon_passives, parse_f32, parse_status_effect_source, profile_data_dir,
        reachable_curve_end, validate_cross_table_references,
    };
    use crate::model::{AowEffectRole, StanceMove};

    #[test]
    fn route_counts_are_required_positive_integers() {
        let header = "aow_id,sheet_row,route_id,route_label,route_priority,action_id,action_order,hit_order,hit_count\n";
        for value in ["", "0", "-1", "1.5", "65536"] {
            let csv = format!("{header}200,1224,full,Full,0,cast,1,0,{value}\n");
            let table = CsvTable::from_content("test".into(), &csv).unwrap();
            assert!(super::load_aow_route_assignments(table).is_err(), "{value}");
        }
        let csv = format!("{header}200,1224,full,Full,0,cast,1,0,4\n");
        let table = CsvTable::from_content("test".into(), &csv).unwrap();
        assert_eq!(
            super::load_aow_route_assignments(table).unwrap()[&(200, 1224)][0].hit_count,
            4
        );
    }

    #[test]
    fn class_level_overflow_fails_closed() {
        // 65465 + 79 wraps to 8, the all-ones attribute total, without checked arithmetic.
        let csv = "class_id,name,base_level,vig,mnd,end,str,dex,int,fai,arc\n\
                   1,Wrapped,65465,1,1,1,1,1,1,1,1\n";
        let table = CsvTable::from_content("classes.csv".into(), csv).unwrap();
        let error = super::load_starting_classes(table).unwrap_err();
        assert!(
            error.contains("does not match its attribute total"),
            "{error}"
        );
    }

    fn duplicate_first_data_row(content: &str) -> String {
        let mut lines = content.lines();
        let header = lines.next().expect("CSV header");
        let row = lines.next().expect("CSV data row");
        format!("{header}\n{row}\n{row}\n")
    }

    fn assert_duplicate_row_rejected<T>(
        name: &str,
        content: &str,
        load: impl FnOnce(CsvTable) -> Result<T, String>,
        expected_error: &str,
    ) {
        let path = std::env::temp_dir().join(format!(
            "tarnisheds-arsenal-duplicate-{name}-{}.csv",
            std::process::id()
        ));
        fs::write(&path, duplicate_first_data_row(content)).unwrap();
        let table = CsvTable::from_bytes(name.to_string(), &fs::read(&path).unwrap()).unwrap();
        let error = match load(table) {
            Ok(_) => panic!("duplicate {name} row must fail"),
            Err(error) => error,
        };
        fs::remove_file(path).unwrap();
        assert!(error.contains(expected_error), "unexpected error: {error}");
    }

    #[test]
    fn external_snapshot_parses_verified_bytes_after_files_are_replaced() {
        let original = profile_data_dir(VANILLA_PROFILE_ID);
        let manifest = crate::snapshot::validate_external_snapshot(&original)
            .unwrap()
            .manifest;
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let directory =
            std::env::temp_dir().join(format!("verified-snapshot-{}-{unique}", std::process::id()));
        fs::create_dir(&directory).unwrap();
        let names = std::iter::once("manifest.json")
            .chain(manifest.runtime_files.iter().map(|file| file.path.as_str()))
            .chain(
                manifest
                    .diagnostic_files
                    .iter()
                    .map(|file| file.path.as_str()),
            )
            .chain(
                manifest
                    .sources
                    .iter()
                    .filter(|source| source.bundled)
                    .map(|source| source.path.as_str()),
            )
            .collect::<Vec<_>>();
        for name in &names {
            fs::copy(original.join(name), directory.join(name)).unwrap();
        }
        let verified = crate::snapshot::validate_external_snapshot(&directory).unwrap();
        for record in &verified.manifest.runtime_files {
            fs::write(directory.join(&record.path), b"replaced,invalid\n1,2\n").unwrap();
        }
        fs::write(directory.join("manifest.json"), b"replaced manifest").unwrap();
        let result = super::load_validated_game_data(verified.manifest, |name| {
            verified.runtime_files.get(name).map(Vec::as_slice)
        });
        for name in &names {
            fs::remove_file(directory.join(name)).unwrap();
        }
        fs::remove_dir(&directory).unwrap();
        let (data, loaded_manifest) = result.expect("parse only the originally verified bytes");
        assert_eq!(loaded_manifest.id, manifest.id);
        assert_eq!(data.profile_id, super::VANILLA_PROFILE_ID);
        assert!(data.weapons.len() > 3000);
        assert!(data.aows.len() > 100);
        assert!(!data.aow_effects.is_empty());
    }

    #[test]
    fn explicit_embedded_snapshot_loads_all_runtime_tables() {
        let data = load_embedded_game_profile(VANILLA_PROFILE_ID).expect("embedded snapshot loads");
        assert!(data.weapons.len() > 3000);
        assert!(
            data.weapons
                .iter()
                .any(|weapon| weapon.name == "Reverse-Bladed Sword")
        );
        let dagger = data
            .weapons
            .iter()
            .find(|weapon| weapon.weapon_id == 1_000_000)
            .expect("standard Dagger");
        assert_eq!(dagger.one_handed_poise.light, "3.0");
        assert_eq!(dagger.one_handed_poise.jumping_light, "4.5");
        assert_eq!(
            dagger.stance_thousandths(StanceMove::Light, false),
            Some(3_000)
        );
        assert_eq!(
            dagger.stance_thousandths(StanceMove::JumpingLight, false),
            Some(4_500)
        );
        assert_eq!(dagger.base_poise, 3.0);
        assert!(data.aows.len() > 100);
        assert!(!data.aow_effects.is_empty());
    }

    #[test]
    fn stance_text_sums_every_contact_in_thousandths() {
        let cases = [
            ("", None),
            ("5", Some(5_000)),
            ("5 + 5", Some(10_000)),
            ("11.25 + 22.25", Some(33_500)),
            ("3.125 + 0.5 + 1 + 2", Some(6_625)),
            ("8 (12 Far)", Some(8_000)),
            ("8.25 (0 Fire)", Some(8_250)),
            ("6 + (4 Bullet)", Some(10_000)),
            ("6 + (4 Bullet (2 Far))", Some(10_000)),
            ("(4 Bullet) + (4 Bullet)", Some(8_000)),
            ("(7 Projectile)", Some(7_000)),
            ("9 + (3 AoE)", Some(12_000)),
        ];
        for (text, expected) in cases {
            assert_eq!(super::parse_stance_damage(text), Ok(expected), "{text:?}");
        }
        for text in [
            " ", "5 +", "5+5", "x", "1.2345", "5.", "(5)", "(5 Far", "5 (Far)", "-5", "5 + ",
            "99999999",
        ] {
            assert!(super::parse_stance_damage(text).is_err(), "{text:?}");
        }
    }

    #[test]
    fn every_shipped_stance_string_parses() {
        for id in [VANILLA_PROFILE_ID, CONVERGENCE_PROFILE_ID] {
            let data = load_embedded_game_profile(id).expect("embedded snapshot loads");
            let with_stance = data
                .weapons
                .iter()
                .filter(|weapon| {
                    weapon.one_handed_stance.iter().any(Option::is_some)
                        && weapon.two_handed_stance.iter().any(Option::is_some)
                })
                .count();
            assert!(with_stance > 1000, "{id}: {with_stance}");
            for weapon in &data.weapons {
                for stance_move in StanceMove::ALL {
                    for (two_handed, poise) in [
                        (false, &weapon.one_handed_poise),
                        (true, &weapon.two_handed_poise),
                    ] {
                        assert_eq!(
                            weapon.stance_thousandths(stance_move, two_handed).is_some(),
                            !poise.text(stance_move).is_empty(),
                            "{id} {} {}",
                            weapon.name,
                            stance_move.as_str()
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn shipped_profiles_match_the_profile_facts() {
        let ids = crate::snapshot::PROFILE_DIRECTORIES.map(|(id, _)| id);
        assert_eq!(ids, [VANILLA_PROFILE_ID, CONVERGENCE_PROFILE_ID]);
        for id in ids {
            let on_disk = fs::read(profile_data_dir(id).join("manifest.json")).unwrap();
            assert_eq!(embedded_manifest(id).unwrap(), on_disk.as_slice(), "{id}");
        }
    }

    /// The smallest key, so a test that copies "some row" copies the same one every run.
    fn smallest_key<K: Ord + Copy, V>(map: &std::collections::HashMap<K, V>) -> K {
        *map.keys().min().expect("table has rows")
    }

    #[test]
    fn dangling_references_are_rejected_for_every_table() {
        let base = load_embedded_game_profile(VANILLA_PROFILE_ID).unwrap();
        validate_cross_table_references(&base).expect("shipped data has no dangling reference");
        // Native skills are not in the Ash table, yet their effects and rows are valid.
        assert!(
            base.aow_effects
                .keys()
                .any(|(id, _)| !base.aows.iter().any(|aow| aow.aow_id == *id))
        );
        let ash = u16::MAX;
        assert!(!base.aows.iter().any(|aow| aow.aow_id == ash));
        let weapon = u32::MAX;
        assert!(
            !base
                .weapons
                .iter()
                .any(|candidate| candidate.weapon_id == weapon)
        );

        type Case = (&'static str, fn(&mut GameData, u16, u32));
        let cases: [Case; 7] = [
            (
                "aow_attack_data.csv references unknown aow_id",
                |data, ash, _| {
                    let rows = data.aow_attack_rows[&smallest_key(&data.aow_attack_rows)].clone();
                    data.aow_attack_rows.insert(ash, rows);
                },
            ),
            (
                "aow_effect_data.csv references unknown aow_id",
                |data, ash, _| {
                    let effects = data.aow_effects[&smallest_key(&data.aow_effects)].clone();
                    data.aow_effects.insert((ash, 0), effects);
                },
            ),
            (
                "aow_route_assignments.csv references unknown aow_id",
                |data, ash, _| {
                    let routes = data.aow_route_assignments
                        [&smallest_key(&data.aow_route_assignments)]
                        .clone();
                    data.aow_route_assignments.insert((ash, 0), routes);
                },
            ),
            (
                "native_skill_attack_data.csv references unknown weapon_id",
                |data, _, weapon| {
                    let rows = data.native_skill_attack_rows
                        [&smallest_key(&data.native_skill_attack_rows)]
                        .clone();
                    data.native_skill_attack_rows.insert(weapon, rows);
                },
            ),
            ("native_skill_attack_data.csv weapon", |data, ash, _| {
                let key = smallest_key(&data.native_skill_attack_rows);
                let rows = data.native_skill_attack_rows.get_mut(&key).unwrap();
                rows[0].aow_id = ash;
            }),
            (
                "weapon_passives.csv references unknown weapon_id",
                |data, _, weapon| {
                    let passive = data.weapon_passives[&smallest_key(&data.weapon_passives)];
                    data.weapon_passives.insert(weapon, passive);
                },
            ),
            (
                "weapon_passive_overlays.csv references unknown weapon_id",
                |data, _, weapon| {
                    let overlay = data.weapon_passive_overlays
                        [&smallest_key(&data.weapon_passive_overlays)]
                        .clone();
                    data.weapon_passive_overlays.insert(weapon, overlay);
                },
            ),
        ];
        for (expected, mutate) in cases {
            let mut data = base.clone();
            mutate(&mut data, ash, weapon);
            let error = validate_cross_table_references(&data).unwrap_err();
            assert!(error.contains(expected), "{expected}: {error}");
        }
    }

    #[test]
    fn curve_entries_the_math_can_reach_must_exist_at_load() {
        let base = load_embedded_game_profile(VANILLA_PROFILE_ID).unwrap();
        let weapon = base
            .weapons
            .iter()
            .find(|weapon| !weapon.disable_two_hand_bonus)
            .unwrap();
        let curve_id = weapon.damage_curve_ids[0];
        for stat_value in [0, 99, 148] {
            let mut data = base.clone();
            data.calc_curve_mut(curve_id).unwrap()[stat_value] = None;
            let error = validate_cross_table_references(&data).unwrap_err();
            assert!(
                error.contains(&format!("curve_id {curve_id} has no entry for stat value")),
                "{stat_value}: {error}"
            );
        }
        // Only a two-handed Strength reads past 99.
        let mut single_handed = weapon.clone();
        single_handed.disable_two_hand_bonus = true;
        assert_eq!(reachable_curve_end(weapon), 148);
        assert_eq!(reachable_curve_end(&single_handed), 99);
    }

    #[test]
    fn calc_correct_holes_are_missing_and_duplicates_fail() {
        let path = std::env::temp_dir().join(format!(
            "tarnisheds-arsenal-calc-correct-{}.csv",
            std::process::id()
        ));
        fs::write(&path, "curve_id,stat_value,multiplier\n1,0,0\n1,2,0.5\n").unwrap();
        let curves = load_calc_correct(
            CsvTable::from_bytes("calc_correct.csv".into(), &fs::read(&path).unwrap()).unwrap(),
        )
        .unwrap();
        assert!(curves[0].is_none());
        assert!(curves[1].as_ref().unwrap()[1].is_none());

        fs::write(&path, "curve_id,stat_value,multiplier\n1,0,0\n1,0,0.5\n").unwrap();
        let error = load_calc_correct(
            CsvTable::from_bytes("calc_correct.csv".into(), &fs::read(&path).unwrap()).unwrap(),
        )
        .unwrap_err();
        fs::remove_file(path).unwrap();
        assert!(error.contains("duplicate calc-correct entry"));
    }

    #[test]
    fn duplicate_trimmed_csv_headers_fail_closed() {
        let error = match CsvTable::from_content("test.csv".to_string(), "id, id \n1,2\n") {
            Ok(_) => panic!("duplicate trimmed headers must fail"),
            Err(error) => error,
        };
        assert!(error.contains("duplicate csv column header: id"));
    }

    #[test]
    fn keyed_csv_loaders_reject_duplicate_rows() {
        assert_duplicate_row_rejected(
            "reinforce",
            super::embedded_vanilla_csv("reinforce.csv").unwrap(),
            load_reinforce,
            "duplicate reinforce entry",
        );
        assert_duplicate_row_rejected(
            "attack-element-correct",
            super::embedded_vanilla_csv("attack_element_correct.csv").unwrap(),
            load_attack_element_correct,
            "duplicate attack-element-correct entry",
        );
        assert_duplicate_row_rejected(
            "attack-element-correct-ext",
            super::embedded_vanilla_csv("attack_element_correct_ext.csv").unwrap(),
            load_attack_element_correct_ext,
            "duplicate attack-element-correct-ext entry",
        );
        assert_duplicate_row_rejected(
            "weapon-passives",
            super::embedded_vanilla_csv("weapon_passives.csv").unwrap(),
            load_weapon_passives,
            "duplicate weapon passive entry",
        );
        assert_duplicate_row_rejected(
            "weapon-passive-overlays",
            super::embedded_vanilla_csv("weapon_passive_overlays.csv").unwrap(),
            load_weapon_passive_overlays,
            "duplicate weapon passive overlay entry",
        );
        assert_duplicate_row_rejected(
            "aow-attack-data",
            super::embedded_vanilla_csv("aow_attack_data.csv").unwrap(),
            super::load_aow_attack_rows,
            "duplicate AoW attack entry",
        );
        assert_duplicate_row_rejected(
            "native-skill-attack-data",
            super::embedded_vanilla_csv("native_skill_attack_data.csv").unwrap(),
            super::load_native_skill_attack_rows,
            "duplicate native skill attack entry",
        );
        assert_duplicate_row_rejected(
            "aow-route-assignments",
            super::embedded_vanilla_csv("aow_route_assignments.csv").unwrap(),
            super::load_aow_route_assignments,
            "duplicate AoW route assignment",
        );
    }

    #[test]
    fn convergence_snapshot_is_isolated_and_declares_partial_aow_coverage() {
        let data = load_embedded_game_profile(CONVERGENCE_PROFILE_ID)
            .expect("Convergence embedded snapshot loads");
        assert_eq!(data.profile_id, CONVERGENCE_PROFILE_ID);
        assert_eq!(data.dataset_version, "convergence-3.0.3.0-r5");
        assert_eq!(data.rules.standard_max_upgrade, 15);
        assert_eq!(data.rules.somber_max_upgrade, 15);
        assert!(!data.rules.separate_upgrade_caps);
        assert!(!data.capabilities.weapon_ar_for_ammunition);
        assert!(data.capabilities.class_budget);
        assert!(data.rules.scadutree_scaling);
        assert!(!data.rules.zero_attack_element_uses_weapon_scaling);
        let dagger = data
            .weapons
            .iter()
            .find(|weapon| weapon.name == "Dagger" && weapon.affinity == "Standard")
            .expect("Convergence has a Standard Dagger");
        assert_eq!(dagger.base_poise, 3.0);
        assert_eq!(dagger.move_count, 10);
        assert_eq!(dagger.one_handed_poise.light, "3.0");
        assert_eq!(dagger.two_handed_poise.charged_heavy, "19.8");
        // The regulation's own classes, never Vanilla's, plus the exact Custom stats entry.
        assert_eq!(data.starting_classes.len(), 29);
        let retainer = data.class_by_name("Retainer").expect("Convergence class");
        assert_eq!((retainer.base_level, retainer.base_total), (9, 88));
        assert!(data.class_by_name("Samurai").is_none());
        assert!(data.offers_custom_stats());
        // Every player weapon reads its AttackElementCorrect row; row 0 stays raw.
        assert!(
            data.weapons
                .iter()
                .all(|weapon| matches!(weapon.attack_element_correct_id, 10_000 | 16_000))
        );
        assert!(data.rules.extended_scaling_grades);
        assert!(!data.rules.status_buildup_scales);
        assert_eq!(data.weapons.len(), 3305);
        assert!(data.weapons.iter().any(|weapon| weapon.affinity == "Glint"));
        assert!(data.weapons.iter().any(|weapon| {
            weapon.weapon_id == 10_200_000 && weapon.name == "Galvanic Culling Blade [Twinblade]"
        }));
        let galvanic = data
            .weapons
            .iter()
            .find(|weapon| weapon.weapon_id == 10_200_000)
            .expect("Galvanic twinblade");
        let inseparable = data
            .weapons
            .iter()
            .find(|weapon| weapon.weapon_id == 2_090_000)
            .expect("Inseparable Sword");
        let three_finger = data
            .weapons
            .iter()
            .find(|weapon| weapon.weapon_id == 8_090_000)
            .expect("Three Finger Blade");
        assert!(inseparable.is_somber);
        assert!(three_finger.is_somber);
        // Somber identity follows the upgrade stones, not the reinforce type: the mod puts
        // Smithing Stone weapons on type 2200 and a Somber shield on type 2900.
        let somber = |weapon_id: u32| {
            data.weapons
                .iter()
                .find(|weapon| weapon.weapon_id == weapon_id)
                .map(|weapon| (weapon.reinforce_type, weapon.is_somber))
        };
        assert_eq!(somber(33_000_000), Some((2400, false)), "Glintstone Staff");
        assert_eq!(somber(31_350_000), Some((2900, true)), "Aegis of Hadea");
        assert_eq!(
            somber(2_530_000),
            Some((1500, false)),
            "Carian Sorcery Sword"
        );
        assert_eq!(data.rules.somber_max_upgrade, 15);
        let plus_thirteen = data
            .reinforce_level(galvanic.reinforce_type, 13)
            .expect("Galvanic +13 reinforcement");
        assert!((galvanic.scaling[0] * plus_thirteen.scaling_mult[0] - 1.089).abs() < 0.001);
        assert!((galvanic.scaling[1] * plus_thirteen.scaling_mult[1] - 1.386).abs() < 0.001);
        assert!((galvanic.scaling[2] * plus_thirteen.scaling_mult[2] - 2.277).abs() < 0.001);
        assert!(
            !data
                .weapons
                .iter()
                .any(|weapon| weapon.weapon_id == 10_205_000)
        );
        assert!(
            data.aows
                .iter()
                .any(|aow| aow.aow_id == 121 && aow.name == "Storm Stomp")
        );
        assert!(data.weapons.iter().any(|weapon| {
            weapon.native_skill_id == Some(815)
                && weapon.native_skill_name.as_deref() == Some("Ancient Thunderclap")
        }));
        assert!(data.capabilities.aow_damage);
        assert!(data.capabilities.aow_routes);
        let universal = data
            .attack_element(16_000)
            .expect("Convergence universal scaling row");
        assert!(universal.scales.iter().flatten().all(|enabled| *enabled));
        let raw_zero = data.attack_element(0).expect("raw row 0");
        assert!(raw_zero.scales.iter().flatten().all(|enabled| !*enabled));
        // Skill rows come from the mod's own animations: Storm Stomp resolves damage,
        // and every Ash with rows keeps at least one route.
        assert!(
            data.aow_attack_rows(121)
                .iter()
                .any(|row| !row.is_lacking_fp && row.is_damaging())
        );
        assert!(data.aow_attack_rows.values().flatten().all(|row| {
            row.is_lacking_fp
                || !row.is_damaging()
                || !data
                    .aow_route_assignments(row.aow_id, row.sheet_row)
                    .is_empty()
        }));
        // Schema 7 weapon overrides stay isolated to Convergence (Vanilla stays empty).
        assert!(!data.aow_weapon_overrides.is_empty());
        let (&(sample_aow_id, sample_weapon_id), sample_variant) = data
            .aow_weapon_overrides
            .iter()
            .min_by_key(|(key, _)| *key)
            .expect("Convergence has at least one AoW weapon override");
        assert!(data.has_aow_weapon_override(sample_weapon_id));
        assert_eq!(
            data.aow_weapon_override(sample_aow_id, sample_weapon_id),
            Some(sample_variant.as_str())
        );
        assert!(
            data.aow_attack_rows(sample_aow_id)
                .iter()
                .any(|row| row.variant_weapon_type == *sample_variant),
            "Convergence override ({sample_aow_id}, {sample_weapon_id}) -> {sample_variant:?} resolves to a real variant row"
        );
        let vanilla = load_embedded_game_profile(VANILLA_PROFILE_ID)
            .expect("Vanilla embedded snapshot loads");
        assert!(vanilla.aow_weapon_overrides.is_empty());
        // Convergence transferable persistent weapon buffs resolve directly from the mod's roots.
        for (aow_id, expected_action_id) in
            [(201_u16, "slot_00"), (214, "slot_10"), (807, "slot_00")]
        {
            let aow = data
                .aows
                .iter()
                .find(|entry| entry.aow_id == aow_id)
                .unwrap_or_else(|| panic!("Convergence AoW {aow_id} exists"));
            assert_eq!(
                aow.buff_activation_action_id.as_deref(),
                Some(expected_action_id),
                "Convergence AoW {aow_id} buff activation action"
            );
            assert!(
                aow.buff_attack_power.iter().any(|value| *value > 0.0),
                "Convergence AoW {aow_id} carries persistent weapon buff AR"
            );
        }
        // Homing phalanx routes keep their deterministic multi-hit contact counts.
        assert!(
            data.aow_route_assignments
                .iter()
                .filter(|((aow_id, _), _)| *aow_id == 200)
                .flat_map(|(_, rows)| rows.iter())
                .any(|row| row.hit_count == 4),
            "Convergence Glintblade Phalanx retains 4-hit phalanx contact count"
        );
    }

    #[test]
    fn missing_runtime_snapshot_fails_closed() {
        let error = match load_game_data("__missing_phase1_data_dir__") {
            Ok(_) => panic!("missing external snapshot must not fall back to embedded data"),
            Err(error) => error,
        };
        assert!(error.contains("failed reading"));
        assert!(error.contains("manifest.json"));
    }

    #[test]
    fn status_buildup_normalizes_only_the_known_missing_sentinel() {
        let table = CsvTable::from_content(
            "test.csv".to_string(),
            "bleed,frost,poison,scarlet_rot,sleep,madness,death,bleed_uses_status_correction,frost_uses_status_correction,poison_uses_status_correction,scarlet_rot_uses_status_correction,sleep_uses_status_correction,madness_uses_status_correction,death_uses_status_correction\n-99999,0,0,0,0,0,0,,,,,,,\n-0.5,0,0,0,0,0,0,,,,,,,\n",
        )
        .expect("status CSV parses");
        let source = parse_status_effect_source(
            &super::status_effect_columns(&table).unwrap(),
            &table.rows[0],
        )
        .expect("known missing-value sentinel must load");
        assert_eq!(source.buildup.bleed, 0.0);

        let error = parse_status_effect_source(
            &super::status_effect_columns(&table).unwrap(),
            &table.rows[1],
        )
        .expect_err("negative buildup must fail closed");
        assert!(error.contains("bleed"));
        assert!(error.contains("finite non-negative"));
    }

    #[test]
    fn numeric_csv_fields_reject_non_finite_values() {
        for value in ["NaN", "inf", "-inf"] {
            let error = parse_f32(value, "test_value").expect_err("non-finite value must fail");
            assert!(error.contains("test_value must be finite"));
        }
    }

    #[test]
    fn persistent_status_effect_roles_remain_separate() {
        let data = load_embedded_game_profile(VANILLA_PROFILE_ID).expect("embedded snapshot loads");
        let chilling_mist = data
            .aows
            .iter()
            .find(|aow| aow.aow_id == 227)
            .expect("Chilling Mist");
        assert_eq!(chilling_mist.scaling_status_add.frost, 0.0);
        for (role, expected) in [
            (AowEffectRole::PersistentWeaponBuff, 30.0),
            (AowEffectRole::PersistentOnHit, 60.0),
        ] {
            let effect = data
                .aow_effects(227, 0)
                .iter()
                .find(|effect| effect.role == role && effect.is_canonical == Some(true))
                .unwrap();
            assert_eq!(effect.status_buildup.frost, expected);
            assert!(!effect.is_supported);
            assert!(effect.reason.contains("overlap"));
        }
        assert_eq!(
            chilling_mist.buff_activation_action_id.as_deref(),
            Some("activation")
        );

        let projectile = data
            .aow_effects(227, 1485)
            .iter()
            .find(|effect| effect.effect_id == 881)
            .expect("Chilling Mist projectile status");
        assert_eq!(projectile.role, AowEffectRole::PerHitStatus);
        assert_eq!(projectile.status_buildup.frost, 60.0);
    }

    #[test]
    fn conditional_replacement_effects_are_explicitly_unsupported() {
        let data = load_embedded_game_profile(VANILLA_PROFILE_ID).expect("embedded snapshot loads");
        let poison_moth_replacement = data
            .aow_effects(119, 1442)
            .iter()
            .find(|effect| effect.effect_id == 1622)
            .expect("Poison Moth replacement effect");
        assert_eq!(
            poison_moth_replacement.role,
            AowEffectRole::ReplacementOrChained
        );
        assert!(!poison_moth_replacement.is_supported);
        assert_eq!(poison_moth_replacement.status_buildup.poison, 250.0);
    }

    #[test]
    fn branch_specific_status_effects_stay_attached_to_their_hits() {
        let data = load_embedded_game_profile(VANILLA_PROFILE_ID).expect("embedded snapshot loads");
        let hoarfrost_spike = data
            .aow_effects(501, 1498)
            .iter()
            .find(|effect| effect.effect_id == 1800)
            .expect("Hoarfrost spike");
        let hoarfrost_shatter = data
            .aow_effects(501, 1499)
            .iter()
            .find(|effect| effect.effect_id == 1801)
            .expect("Hoarfrost shatter");
        assert_eq!(hoarfrost_spike.status_buildup.frost, 70.0);
        assert_eq!(hoarfrost_shatter.status_buildup.frost, 110.0);

        let ghostflame_r1 = data
            .aow_effects(4220, 1491)
            .iter()
            .find(|effect| effect.effect_id == 20_001_091)
            .expect("Ghostflame R1");
        let ghostflame_r2 = data
            .aow_effects(4220, 1494)
            .iter()
            .find(|effect| effect.effect_id == 20_001_092)
            .expect("Ghostflame R2");
        assert_eq!(ghostflame_r1.status_buildup.frost, 20.0);
        assert_eq!(ghostflame_r2.status_buildup.frost, 80.0);
    }

    #[test]
    fn csv_table_trims_only_needed_fields_and_matches_trim_all() {
        let csv = " id , name , note \n\
                   1,Plain,ASCII\n\
                   2,  leading , trailing\t\n\
                   3,\" quoted \",\u{00A0}nbsp\u{00A0}\n\
                   4,,empty\n";
        let table = CsvTable::from_content("trim.csv".into(), csv).expect("valid csv");
        assert_eq!(table.idx("id").unwrap(), 0);
        assert_eq!(table.idx("name").unwrap(), 1);
        assert_eq!(table.idx("note").unwrap(), 2);
        assert_eq!(table.rows.len(), 4);
        assert_eq!(&table.rows[0][1], "Plain");
        assert_eq!(&table.rows[1][1], "leading");
        assert_eq!(&table.rows[1][2], "trailing");
        assert_eq!(&table.rows[2][1], "quoted");
        assert_eq!(&table.rows[2][2], "nbsp");
        assert_eq!(&table.rows[3][1], "");
        assert_eq!(&table.rows[3][2], "empty");

        let dup = CsvTable::from_content("dup.csv".into(), " a ,a\n1,2\n");
        assert!(dup.is_err());
    }

    fn synthetic_override_game_data() -> GameData {
        use crate::model::{
            Aow, AowAttackRow, AttackElementCorrect, COMBAT_STAT_COUNT, DAMAGE_TYPE_COUNT,
            DataCapabilities, DataRules, DisplayPoiseDamage, PhysicalAttackAttribute,
            ReinforceLevel, STANCE_MOVE_COUNT, StaminaCostMode, StatusCurveIds, Weapon,
        };
        use std::collections::{HashMap, HashSet};

        let weapon = Weapon {
            weapon_id: 1000,
            name: "Test Sword".into(),
            affinity: "Standard".into(),
            native_skill_id: None,
            native_skill_name: None,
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
        };
        let row = |sheet_row: u16, variant: &str| AowAttackRow {
            sheet_row,
            aow_id: 200,
            aow_name: "Test Skill".into(),
            raw_name: "Test Skill".into(),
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
            attack_base: [0.0; DAMAGE_TYPE_COUNT],
            status_mv: 0.0,
            weapon_buff_mv: 0.0,
            poise_mv: 0.0,
            poise_base: 0.0,
            stamina_cost: 0.0,
            stamina_cost_mode: StaminaCostMode::WeaponScaled,
        };
        let aow = Aow {
            aow_id: 200,
            name: "Test Skill".into(),
            bleed_buildup_add: 0.0,
            frost_buildup_add: 0.0,
            poison_buildup_add: 0.0,
            scarlet_rot_buildup_add: 0.0,
            valid_weapon_types: "straight_sword".into(),
            valid_affinities: "Standard".into(),
            buff_attack_power: [0.0; DAMAGE_TYPE_COUNT],
            scaling_status_add: crate::model::StatusBuildup::default(),
            scaling_status_flags: crate::model::StatusCorrectionFlags::default(),
            persistent_weapon_status_add: crate::model::StatusBuildup::default(),
            persistent_on_hit_status_add: crate::model::StatusBuildup::default(),
            buff_activation_action_id: None,
            buff_exact: std::sync::OnceLock::new(),
        };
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
            weapons: vec![weapon],
            reinforce: vec![vec![Some(ReinforceLevel {
                damage_mult: [1.0; DAMAGE_TYPE_COUNT],
                scaling_mult: [1.0; COMBAT_STAT_COUNT],
                base_attack_mult: 1.0,
            })]],
            calc_correct: vec![Some(vec![Some(0.0); 149])],
            calc_curve_meta: vec![None],
            attack_element_correct: vec![(
                0,
                AttackElementCorrect {
                    scales: [[false; DAMAGE_TYPE_COUNT]; COMBAT_STAT_COUNT],
                },
            )],
            attack_element_correct_ext: HashMap::new(),
            aows: vec![aow],
            aow_attack_rows: HashMap::from([(200, vec![row(1, ""), row(2, "Greatsword")])]),
            aow_weapon_overrides: HashMap::new(),
            aow_override_weapons: HashSet::new(),
            native_skill_attack_rows: HashMap::new(),
            aow_route_assignments: HashMap::new(),
            aow_effects: HashMap::new(),
            weapon_passives: HashMap::new(),
            weapon_passive_overlays: HashMap::new(),
            starting_classes: Vec::new(),
            search_index: Default::default(),
        }
    }

    #[test]
    fn aow_weapon_overrides_loader_handles_valid_empty_and_duplicate_rows() {
        let valid_csv = "aow_id,weapon_id,variant_weapon_type\n\
                         200,1000,Greatsword\n\
                         201,1001,\n";
        let table = CsvTable::from_content("aow_weapon_overrides.csv".into(), valid_csv).unwrap();
        let (overrides, weapons) = super::load_aow_weapon_overrides(table).unwrap();
        assert_eq!(
            overrides.get(&(200, 1000)).map(String::as_str),
            Some("Greatsword")
        );
        assert_eq!(overrides.get(&(201, 1001)).map(String::as_str), Some(""));
        assert_eq!(weapons.len(), 2);
        assert!(weapons.contains(&1000));
        assert!(weapons.contains(&1001));

        let empty_valid = CsvTable::from_content(
            "aow_weapon_overrides.csv".into(),
            "aow_id,weapon_id,variant_weapon_type\n",
        )
        .unwrap();
        let (empty_overrides, empty_weapons) =
            super::load_aow_weapon_overrides(empty_valid).unwrap();
        assert!(empty_overrides.is_empty());
        assert!(empty_weapons.is_empty());

        for (bad_header, missing) in [
            ("aow_id,weapon_id\n", "variant_weapon_type"),
            ("aow_id,weapon_id,variant_type\n", "variant_weapon_type"),
            ("weapon_id,variant_weapon_type\n", "aow_id"),
            (
                "aow_id,weapon_id,variant_weapon_type,extra\n",
                "unexpected extra columns",
            ),
        ] {
            let table =
                CsvTable::from_content("aow_weapon_overrides.csv".into(), bad_header).unwrap();
            let err = super::load_aow_weapon_overrides(table).unwrap_err();
            assert!(err.contains(missing), "{bad_header:?}: {err}");
        }

        for (bad_row, field) in [
            (
                "aow_id,weapon_id,variant_weapon_type\nabc,1000,\n",
                "aow_id",
            ),
            (
                "aow_id,weapon_id,variant_weapon_type\n200,not_a_num,\n",
                "weapon_id",
            ),
        ] {
            let table = CsvTable::from_content("aow_weapon_overrides.csv".into(), bad_row).unwrap();
            let err = super::load_aow_weapon_overrides(table).unwrap_err();
            assert!(err.contains(field), "{bad_row:?}: {err}");
        }

        let dup_csv = "aow_id,weapon_id,variant_weapon_type\n\
                       200,1000,Greatsword\n\
                       200,1000,\n";
        let dup_table = CsvTable::from_content("aow_weapon_overrides.csv".into(), dup_csv).unwrap();
        let dup_err = super::load_aow_weapon_overrides(dup_table).unwrap_err();
        assert!(
            dup_err.contains("duplicate AoW weapon override entry aow_id=200 weapon_id=1000"),
            "{dup_err}"
        );
    }

    #[test]
    fn aow_weapon_overrides_cross_table_validation_fails_closed() {
        let mut base = synthetic_override_game_data();
        validate_cross_table_references(&base).expect("empty overrides valid");

        base.aow_weapon_overrides
            .insert((200, 1000), "Greatsword".into());
        base.aow_override_weapons.insert(1000);
        validate_cross_table_references(&base).expect("exact variant override valid");

        let mut generic = synthetic_override_game_data();
        generic
            .aow_weapon_overrides
            .insert((200, 1000), String::new());
        generic.aow_override_weapons.insert(1000);
        validate_cross_table_references(&generic).expect("explicit empty generic override valid");

        let mut unknown_ash = synthetic_override_game_data();
        unknown_ash
            .aow_weapon_overrides
            .insert((999, 1000), "Greatsword".into());
        unknown_ash
            .aow_weapon_overrides
            .insert((998, 1000), "Greatsword".into());
        unknown_ash.aow_override_weapons.insert(1000);
        let err = validate_cross_table_references(&unknown_ash).unwrap_err();
        assert!(
            err.contains("aow_weapon_overrides.csv references unknown aow_id 998"),
            "{err}"
        );

        let mut unknown_weapon = synthetic_override_game_data();
        unknown_weapon
            .aow_weapon_overrides
            .insert((200, 9999), "Greatsword".into());
        unknown_weapon.aow_override_weapons.insert(9999);
        let err = validate_cross_table_references(&unknown_weapon).unwrap_err();
        assert!(
            err.contains("aow_weapon_overrides.csv references unknown weapon_id 9999"),
            "{err}"
        );

        let mut unknown_variant = synthetic_override_game_data();
        unknown_variant
            .aow_weapon_overrides
            .insert((200, 1000), "Katana".into());
        unknown_variant.aow_override_weapons.insert(1000);
        let err = validate_cross_table_references(&unknown_variant).unwrap_err();
        assert!(
            err.contains("unknown variant_weapon_type \"Katana\""),
            "{err}"
        );

        let mut disabled_aow_damage = synthetic_override_game_data();
        disabled_aow_damage.capabilities.aow_damage = false;
        disabled_aow_damage.aow_attack_rows.clear();
        disabled_aow_damage
            .aow_weapon_overrides
            .insert((200, 1000), "Greatsword".into());
        disabled_aow_damage.aow_override_weapons.insert(1000);
        let err = validate_cross_table_references(&disabled_aow_damage).unwrap_err();
        assert!(
            err.contains("manifest aowDamage=false disagrees with aow_weapon_overrides.csv"),
            "{err}"
        );
    }
}
