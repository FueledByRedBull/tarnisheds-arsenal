import { spawnSync } from "node:child_process";
import { existsSync, readFileSync, rmSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const scriptsDir = path.dirname(fileURLToPath(import.meta.url));
const desktopRoot = path.resolve(scriptsDir, "..");
const repoRoot = path.resolve(desktopRoot, "..", "..");
const wasmCrateDir = path.join(repoRoot, "core", "er_optimizer_wasm");
const wasmManifestPath = path.join(wasmCrateDir, "Cargo.toml");
const wasmPkgDir = path.join(desktopRoot, "src", "wasm-pkg");
const viteBin = path.join(desktopRoot, "node_modules", "vite", "bin", "vite.js");
const prepareScript = path.join(scriptsDir, "prepare-web-dist.mjs");

const isPrivate = process.argv.includes("--private");

function readPinnedWasmBindgenVersion() {
  const toml = readFileSync(wasmManifestPath, "utf8");
  const match = toml.match(/^\s*wasm-bindgen\s*=\s*"=?([^"]+)"/m);
  return match ? match[1] : null;
}

function resolveCargoTargetDir() {
  if (process.env.CARGO_TARGET_DIR) {
    return path.resolve(desktopRoot, process.env.CARGO_TARGET_DIR);
  }
  const metadata = spawnSync(
    "cargo",
    ["metadata", "--no-deps", "--format-version", "1", "--manifest-path", wasmManifestPath],
    { encoding: "utf8", cwd: desktopRoot },
  );
  if (metadata.status === 0 && metadata.stdout) {
    try {
      const parsed = JSON.parse(metadata.stdout);
      if (typeof parsed.target_directory === "string" && parsed.target_directory.length > 0) {
        return parsed.target_directory;
      }
    } catch {
      // Fall back to crate-local target directory below.
    }
  }
  return path.join(wasmCrateDir, "target");
}

function runStep(label, command, args, options = {}) {
  console.log(`\n==> ${label}`);
  const result = spawnSync(command, args, {
    stdio: "inherit",
    cwd: desktopRoot,
    ...options,
  });
  if (result.error) {
    throw result.error;
  }
  if (result.status !== 0) {
    throw new Error(`${label} failed with exit code ${result.status ?? "unknown"}.`);
  }
}

const pinnedVersion = readPinnedWasmBindgenVersion();
const wasmBindgenBin = process.env.WASM_BINDGEN_BIN || "wasm-bindgen";
const installHint = pinnedVersion
  ? `Install the pinned version with: cargo install wasm-bindgen-cli --locked --version =${pinnedVersion}`
  : "Install wasm-bindgen-cli matching core/er_optimizer_wasm/Cargo.toml.";

runStep(
  "Build er_optimizer_wasm (release, wasm32-unknown-unknown)",
  "cargo",
  ["build", "--locked", "--manifest-path", wasmManifestPath, "--target", "wasm32-unknown-unknown", "--release"],
);

const targetDir = resolveCargoTargetDir();
const wasmPath = path.join(targetDir, "wasm32-unknown-unknown", "release", "er_optimizer_wasm.wasm");
if (!existsSync(wasmPath)) {
  throw new Error(`Expected compiled WASM artifact at ${wasmPath}`);
}

console.log(`\n==> Generate bindings with ${wasmBindgenBin}`);
rmSync(wasmPkgDir, { recursive: true, force: true });
const bindgenResult = spawnSync(
  wasmBindgenBin,
  ["--target", "web", "--out-dir", wasmPkgDir, wasmPath],
  { stdio: "inherit", cwd: desktopRoot },
);
if (bindgenResult.error) {
  if (/** @type {NodeJS.ErrnoException} */ (bindgenResult.error).code === "ENOENT") {
    throw new Error(`Could not find "${wasmBindgenBin}" on PATH. ${installHint}`);
  }
  throw bindgenResult.error;
}
if (bindgenResult.status !== 0) {
  throw new Error(
    `wasm-bindgen failed with exit code ${bindgenResult.status ?? "unknown"}. ${installHint}`,
  );
}

/** @type {NodeJS.ProcessEnv} */
const viteEnv = {
  ...process.env,
  VITE_WASM_BACKEND: "1",
};

runStep(
  "Build web bundle with Vite (dist-web)",
  process.execPath,
  [viteBin, "build", "--outDir", "dist-web"],
  { env: viteEnv },
);

const prepareArgs = [prepareScript];
if (isPrivate) prepareArgs.push("--private");
runStep(
  "Prepare Cloudflare Pages headers and robots.txt",
  process.execPath,
  prepareArgs,
);

console.log("\nWeb build completed in apps/desktop/dist-web");
