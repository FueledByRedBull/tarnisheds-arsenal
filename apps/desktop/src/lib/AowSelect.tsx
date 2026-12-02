import { useCallback, useEffect, useLayoutEffect, useRef } from "react";
import { api } from "./api";
import { useWeaponProfileResource } from "./hooks";
import { useKeyedResource } from "./keyed-resource";
import { SearchableSelect, openOption } from "./SearchableSelect";
import { WeaponProfileDto } from "./types";
import { withoutHistory } from "./query-history";

/** The option value that stands for "use the selected build's skill" (allowMatchSelected). */
export const MATCH_SELECTED_AOW = "__match_selected__";

/** The empty choice: Search picks the best skill the weapon can legally use. */
export const AUTOMATIC_SKILL_LABEL = "Choose best legal skill";

export function resolveAowSelection(
  profile: Pick<WeaponProfileDto, "canChangeAow" | "nativeSkillName" | "compatibleAows">,
  value: string | null,
  weaponChanged: boolean,
): string | null {
  if (!profile.canChangeAow) return value === null && !weaponChanged ? null : profile.nativeSkillName;
  if (weaponChanged && (value === null || value === MATCH_SELECTED_AOW)) {
    return profile.nativeSkillName && profile.compatibleAows.includes(profile.nativeSkillName)
      ? profile.nativeSkillName : null;
  }
  return value && value !== MATCH_SELECTED_AOW && !profile.compatibleAows.includes(value) ? null : value;
}

export function AowSelect(props: {
  label: string;
  profileId: string;
  weaponName: string | null;
  affinity: string | null;
  catalogNames?: string[];
  value: string | null;
  allowMatchSelected?: boolean;
  onChange: (value: string | null) => void;
  defaultNativeSkill?: boolean;
  onWeaponResolved?: () => void;
}) {
  const { profileId, weaponName, affinity, catalogNames } = props;
  const current = useRef(props);
  useLayoutEffect(() => { current.current = props; });
  const previousWeapon = useRef(weaponName ? JSON.stringify([profileId, weaponName]) : null);
  const weaponResource = useWeaponProfileResource(profileId, weaponName, affinity);
  const profile = weaponResource.profile;
  const loadNames = useCallback(() => affinity
    ? api.compatibleAowNamesForAffinity(profileId, affinity)
    : Promise.resolve(catalogNames ?? []), [profileId, affinity, catalogNames]);
  const namesResource = useKeyedResource(
    weaponName ? null : JSON.stringify([profileId, affinity, catalogNames]), loadNames,
  );
  const resource = weaponName ? weaponResource : namesResource;
  const names = profile?.compatibleAows ?? namesResource.data ?? [];

  useEffect(() => {
    if (resource.status !== "ready") return;
    const weaponKey = weaponName ? JSON.stringify([profileId, weaponName]) : null;
    if (profile) {
      const next = resolveAowSelection(profile, current.current.value,
        current.current.defaultNativeSkill ?? weaponKey !== previousWeapon.current);
      if (next !== current.current.value) withoutHistory(() => current.current.onChange(next));
    }
    previousWeapon.current = weaponKey;
    current.current.onWeaponResolved?.();
  }, [profileId, weaponName, profile, resource.status, props.defaultNativeSkill]);

  const ready = resource.status === "ready";
  const fixed = ready && profile?.canChangeAow === false;
  const nativeSkill = profile?.nativeSkillName ?? null;
  return (
    <>
    <SearchableSelect
      label={fixed ? `${props.label} (fixed)` : props.label}
      value={fixed ? nativeSkill : props.value}
      options={fixed ? [{ value: nativeSkill, label: nativeSkill ?? "Native skill" }] : [
        ...(props.allowMatchSelected ? [{ value: MATCH_SELECTED_AOW, label: "Same skill as baseline" }] : []),
        openOption(AUTOMATIC_SKILL_LABEL),
        ...(ready ? names : []).map((name) => ({ value: name, label: name })),
      ]}
      disabled={!ready || fixed}
      placeholder={ready ? AUTOMATIC_SKILL_LABEL : resource.error !== null ? "Skills unavailable" : "Loading skills…"}
      onChange={props.onChange}
    />
    {resource.status === "error" ? (
      <div role="alert">
        <small>Skills unavailable: {resource.error}</small>
        <button type="button" onClick={resource.retry}>Retry {props.label} skills</button>
      </div>
    ) : null}
    </>
  );
}
