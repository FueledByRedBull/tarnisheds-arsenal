/// <reference types="vite/client" />

interface ImportMetaEnv {
  readonly VITE_WASM_BACKEND?: string;
  readonly VITE_WASM_BENCH?: string;
}

interface ImportMeta {
  readonly env: ImportMetaEnv;
}

declare module "*er_optimizer_wasm.js" {
  export type InitInput =
    | RequestInfo
    | URL
    | Response
    | BufferSource
    | WebAssembly.Module;

  export default function init(
    moduleOrPath?: InitInput | { module_or_path: InitInput },
  ): Promise<unknown>;

  export function init_engine(): void;
  export function get_profiles(): string;
  export function get_data_manifest(profileId: string): string;
  export function get_catalog(profileId: string): string;
  export function get_weapon_profile(requestJson: string): string;
  export function compatible_aow_names_for_affinity(requestJson: string): string;
  export function run_search(
    requestJson: string,
    jobId: string,
    onProgress?: (progressJson: string) => void,
  ): string;
  export function solve_build(requestJson: string): string;
  export function build_upgrade_series(requestJson: string): string;
  export function ar_bleed_frontier(requestJson: string): string;
  export function run_path_preview(
    requestJson: string,
    jobId: string,
    onProgress?: (progressJson: string) => void,
  ): string;
  export function run_affinity_watch(
    requestJson: string,
    jobId: string,
    onProgress?: (progressJson: string) => void,
  ): string;
}
