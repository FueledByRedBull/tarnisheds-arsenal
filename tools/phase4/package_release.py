from __future__ import annotations

import argparse
import base64
import ctypes
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
if str(ROOT) not in sys.path:
    sys.path.insert(0, str(ROOT))

from tools.phase1.profiles import PROFILE_DIRECTORIES  # noqa: E402
from tools.phase1.snapshot_manifest import sha256_file as sha256  # noqa: E402

EXPECTED_PRODUCT_NAME = "Tarnished’s Arsenal"
EXPECTED_UPGRADE_CODE = "{EC17FDAC-E313-5440-BD56-B985F2F0DA58}"
BUNDLE_TYPE_UNKNOWN = b"__TAURI_BUNDLE_TYPE_VAR_UNK"
BUNDLE_TYPE_MSI = b"__TAURI_BUNDLE_TYPE_VAR_MSI"
SigningCredentials = tuple[str, str, str]
# Used when WINDOWS_SIGNING_TIMESTAMP_URL is unset. RFC 3161 responses are signed, so plain HTTP is usual.
DEFAULT_TIMESTAMP_URL = "http://timestamp.digicert.com"
# Both ship in the ZIP and the MSI; the release workflow requires them.
RELEASE_NOTICES = ("LICENSE", "NOTICE")
# Windows Installer return codes.
ERROR_MORE_DATA = 234
ERROR_NO_MORE_ITEMS = 259
# Imported PFX certificates are listed as "<HasPrivateKey> <Thumbprint>" rows.
IMPORT_CERTIFICATE_SCRIPT = (
    "$password = ConvertTo-SecureString $env:SIGNING_PFX_PASSWORD -AsPlainText -Force\n"
    "Import-PfxCertificate -FilePath $env:SIGNING_PFX_PATH -CertStoreLocation Cert:\\CurrentUser\\My "
    "-Password $password | ForEach-Object { \"$($_.HasPrivateKey) $($_.Thumbprint)\" }\n"
)


def npm_cmd() -> str:
    return "npm.cmd" if os.name == "nt" else "npm"


def node_cmd() -> str:
    return "node.exe" if os.name == "nt" else "node"


def build_environment(tauri_dir: Path) -> dict[str, str]:
    # The variable outranks a `[build] target-dir` in any Cargo config file.
    return {**os.environ, "CARGO_TARGET_DIR": str(tauri_dir / "target")}


def run(cmd: list[str], cwd: Path, *, env: dict[str, str] | None = None) -> None:
    subprocess.run(cmd, cwd=cwd, check=True, env=env)


def write_text(path: Path, text: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    # LF on every host: sha256sum -c reads a CR as part of the file name.
    path.write_text(text, encoding="utf-8", newline="\n")


def newest(path_glob: str, root: Path) -> Path:
    matches = sorted(root.glob(path_glob), key=lambda path: path.stat().st_mtime)
    if not matches:
        raise FileNotFoundError(f"no artifact matched {path_glob} under {root}")
    return matches[-1]


def create_portable_archive(zip_path: Path, release_dir: Path, portable_name: str) -> None:
    # The data-validation report stays beside the package: it is not an end-user file.
    archive_names = [portable_name, "README.md", "build-report.json", *RELEASE_NOTICES]
    missing_names = [name for name in archive_names if not (release_dir / name).is_file()]
    if missing_names:
        raise FileNotFoundError(
            "portable archive is missing required files: " + ", ".join(missing_names)
        )

    checksum = f"{sha256(release_dir / portable_name)}  {portable_name}\n"
    with zipfile.ZipFile(zip_path, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=9) as archive:
        for name in archive_names:
            archive.write(release_dir / name, f"{release_dir.name}/{name}")
        archive.writestr(f"{release_dir.name}/SHA256SUMS.txt", checksum)


def expected_msi_payload_sha256(binary: Path) -> str:
    """Hash the MSI-marked byte variant represented by a portable executable."""
    portable_bytes = binary.read_bytes()
    if portable_bytes.count(BUNDLE_TYPE_UNKNOWN) != 1:
        raise RuntimeError(
            f"portable executable must contain exactly one Tauri unknown bundle marker: "
            f"{binary.name}"
        )
    if portable_bytes.count(BUNDLE_TYPE_MSI):
        raise RuntimeError(
            f"portable executable unexpectedly contains the MSI bundle marker: {binary.name}"
        )
    msi_bytes = portable_bytes.replace(BUNDLE_TYPE_UNKNOWN, BUNDLE_TYPE_MSI, 1)
    return hashlib.sha256(msi_bytes).hexdigest()


def git_commit(root: Path) -> str:
    return subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=root, text=True).strip()


def git_status(root: Path, *, include_untracked: bool) -> list[str]:
    result = subprocess.run(
        [
            "git",
            "status",
            "--porcelain=v1",
            f"--untracked-files={'all' if include_untracked else 'no'}",
        ],
        cwd=root,
        check=True,
        capture_output=True,
        text=True,
    )
    return [line for line in result.stdout.splitlines() if line]


def require_clean_source(root: Path) -> str:
    commit = git_commit(root)
    changes = git_status(root, include_untracked=True)
    if changes:
        raise RuntimeError(
            f"refusing to package a dirty source tree ({len(changes)} changed or untracked paths)"
        )
    return commit


def git_changed_paths(root: Path) -> list[str]:
    result = subprocess.run(
        ["git", "diff", "--name-only", "HEAD", "--"],
        cwd=root,
        check=True,
        capture_output=True,
        text=True,
    )
    return [line for line in result.stdout.splitlines() if line]


def safe_path_summary(paths: list[str]) -> str:
    safe_entries: list[str] = []
    secret_markers = (
        ".env",
        "secret",
        "token",
        "credential",
        "private",
        "password",
        ".pem",
        ".key",
    )
    for path in paths[:5]:
        safe_path = (
            "<redacted>" if any(marker in path.lower() for marker in secret_markers) else path
        )
        safe_entries.append(safe_path)
    if len(paths) > len(safe_entries):
        safe_entries.append(f"... and {len(paths) - len(safe_entries)} more")
    return ", ".join(safe_entries)


def public_manifest_diff(root: Path, changed_paths: list[str]) -> str:
    manifest = "apps/desktop/src-tauri/Cargo.toml"
    if changed_paths != [manifest]:
        return ""
    result = subprocess.run(
        [
            "git",
            "diff",
            "--unified=1",
            "HEAD",
            "--",
            manifest,
        ],
        cwd=root,
        check=True,
        capture_output=True,
        text=True,
    )
    return result.stdout.strip()


def require_unchanged_tracked_source(root: Path, expected_commit: str, *, stage: str) -> None:
    if git_commit(root) != expected_commit:
        raise RuntimeError(f"source commit changed during {stage}")
    changed_paths = git_changed_paths(root)
    if changed_paths:
        message = f"{stage} modified tracked source: {safe_path_summary(changed_paths)}"
        manifest_diff = public_manifest_diff(root, changed_paths)
        if manifest_diff:
            message += f"\n{manifest_diff}"
        raise RuntimeError(message)


def require_replaceable(path: Path) -> None:
    if not path.exists():
        return
    try:
        with path.open("rb+"):
            pass
    except PermissionError as exc:
        raise PermissionError(
            f"release artifact is in use; close the running app or file viewer: {path}"
        ) from exc


def find_signtool() -> Path:
    direct = shutil.which("signtool")
    if direct:
        return Path(direct)
    kits = Path(os.environ.get("ProgramFiles(x86)", "C:/Program Files (x86)")) / "Windows Kits/10/bin"
    candidates = sorted(kits.glob("*/x64/signtool.exe"), reverse=True)
    if not candidates:
        raise FileNotFoundError("Windows signing credentials are configured but signtool.exe was not found")
    return candidates[0]


def msi_property(path: Path, property_name: str) -> str:
    if os.name != "nt":
        raise RuntimeError("MSI metadata validation requires Windows")

    handle_type = ctypes.c_uint
    msi = ctypes.WinDLL("msi.dll", use_last_error=True)
    msi.MsiOpenDatabaseW.argtypes = [
        ctypes.c_wchar_p,
        ctypes.c_wchar_p,
        ctypes.POINTER(handle_type),
    ]
    msi.MsiOpenDatabaseW.restype = handle_type
    msi.MsiDatabaseOpenViewW.argtypes = [
        handle_type,
        ctypes.c_wchar_p,
        ctypes.POINTER(handle_type),
    ]
    msi.MsiDatabaseOpenViewW.restype = handle_type
    msi.MsiViewExecute.argtypes = [handle_type, handle_type]
    msi.MsiViewExecute.restype = handle_type
    msi.MsiViewFetch.argtypes = [handle_type, ctypes.POINTER(handle_type)]
    msi.MsiViewFetch.restype = handle_type
    msi.MsiRecordGetStringW.argtypes = [
        handle_type,
        ctypes.c_uint,
        ctypes.POINTER(ctypes.c_wchar),
        ctypes.POINTER(ctypes.c_uint),
    ]
    msi.MsiRecordGetStringW.restype = handle_type
    msi.MsiCloseHandle.argtypes = [handle_type]
    msi.MsiCloseHandle.restype = handle_type

    database = handle_type()
    result = msi.MsiOpenDatabaseW(str(path), None, ctypes.byref(database))
    if result:
        raise RuntimeError(f"cannot open MSI {path} (Windows Installer error {result})")

    view = handle_type()
    try:
        query = f"SELECT `Value` FROM `Property` WHERE `Property` = '{property_name}'"
        result = msi.MsiDatabaseOpenViewW(database, query, ctypes.byref(view))
        if result:
            raise RuntimeError(f"cannot query MSI {path} (Windows Installer error {result})")
        result = msi.MsiViewExecute(view, 0)
        if result:
            raise RuntimeError(f"cannot read MSI {path} (Windows Installer error {result})")

        record = handle_type()
        try:
            result = msi.MsiViewFetch(view, ctypes.byref(record))
            if result == ERROR_NO_MORE_ITEMS:
                raise RuntimeError(f"MSI {path} has no {property_name} property")
            if result:
                raise RuntimeError(f"cannot fetch MSI {path} (Windows Installer error {result})")

            capacity = 256
            while True:
                buffer = ctypes.create_unicode_buffer(capacity)
                length = ctypes.c_uint(capacity - 1)
                result = msi.MsiRecordGetStringW(record, 1, buffer, ctypes.byref(length))
                if result == ERROR_MORE_DATA:
                    capacity = length.value + 1
                    continue
                if result:
                    raise RuntimeError(
                        f"cannot read MSI {property_name} (Windows Installer error {result})"
                    )
                return buffer.value
        finally:
            if record.value:
                msi.MsiCloseHandle(record)
    finally:
        if view.value:
            msi.MsiCloseHandle(view)
        msi.MsiCloseHandle(database)


def verify_msi_identity(
    path: Path,
    product_name: str,
    upgrade_code: str,
    product_version: str,
) -> None:
    actual_product_name = msi_property(path, "ProductName")
    actual_upgrade_code = msi_property(path, "UpgradeCode")
    actual_product_version = msi_property(path, "ProductVersion")
    if actual_product_name != product_name:
        raise RuntimeError(
            f"MSI ProductName is {actual_product_name!r}; expected {product_name!r}"
        )
    if actual_upgrade_code != upgrade_code:
        raise RuntimeError(
            f"MSI UpgradeCode is {actual_upgrade_code!r}; expected {upgrade_code!r}"
        )
    if actual_product_version != product_version:
        raise RuntimeError(
            f"MSI ProductVersion is {actual_product_version!r}; expected {product_version!r}"
        )


def verify_msi_payload(
    path: Path,
    portable_exe: Path,
    workspace: Path,
    *,
    expected_payload: bytes | None = None,
) -> None:
    """Extract and verify the MSI executable payload.

    Tauri intentionally patches the embedded executable's bundle-type marker to
    ``MSI`` and restores the portable executable's ``UNK`` marker after bundling.
    Unsigned builds therefore compare equal after that one documented marker
    replacement. Signed builds compare byte-for-byte with the exact post-patch
    executable captured by Tauri's signing hook.
    """
    if os.name != "nt":
        raise RuntimeError("MSI payload validation requires Windows")
    msiexec = shutil.which("msiexec.exe") or str(
        Path(os.environ.get("WINDIR", "C:/Windows")) / "System32" / "msiexec.exe"
    )
    if not Path(msiexec).is_file():
        raise FileNotFoundError("msiexec.exe was not found for MSI payload validation")

    workspace.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="tarnisheds-msi-verify-", dir=workspace) as directory:
        destination = Path(directory)
        result = subprocess.run(
            [msiexec, "/a", str(path), "/qn", f"TARGETDIR={destination}"],
            check=False,
            capture_output=True,
            text=True,
            timeout=180,
        )
        if result.returncode != 0:
            detail = (result.stderr or result.stdout or "msiexec returned an error").strip()
            raise RuntimeError(
                f"MSI administrative extraction failed for {path.name} "
                f"(exit {result.returncode}): {detail}"
            )

        embedded = list(destination.rglob(portable_exe.name))
        if len(embedded) != 1:
            raise RuntimeError(
                f"MSI administrative extraction found {len(embedded)} copies of "
                f"{portable_exe.name}; expected exactly one"
            )
        portable_bytes = portable_exe.read_bytes()
        embedded_bytes = embedded[0].read_bytes()
        if portable_bytes.count(BUNDLE_TYPE_UNKNOWN) != 1:
            raise RuntimeError(
                f"portable executable must contain exactly one Tauri unknown bundle marker: "
                f"{portable_exe.name}"
            )
        if portable_bytes.count(BUNDLE_TYPE_MSI):
            raise RuntimeError(
                f"portable executable unexpectedly contains the MSI bundle marker: "
                f"{portable_exe.name}"
            )
        if embedded_bytes.count(BUNDLE_TYPE_MSI) != 1:
            raise RuntimeError(
                f"MSI payload executable must contain exactly one Tauri MSI bundle marker: "
                f"{portable_exe.name}"
            )
        if embedded_bytes.count(BUNDLE_TYPE_UNKNOWN):
            raise RuntimeError(
                f"MSI payload executable unexpectedly contains the unknown bundle marker: "
                f"{portable_exe.name}"
            )
        if expected_payload is not None:
            payload_matches = embedded_bytes == expected_payload
        else:
            expected_embedded = portable_bytes.replace(BUNDLE_TYPE_UNKNOWN, BUNDLE_TYPE_MSI, 1)
            payload_matches = embedded_bytes == expected_embedded
        if not payload_matches:
            raise RuntimeError(
                f"MSI payload executable differs from the expected post-patch executable: "
                f"{portable_exe.name}"
            )


def take_signing_credentials() -> SigningCredentials | None:
    """Remove signing secrets from the environment before any build subprocess starts."""
    encoded_certificate = os.environ.pop("WINDOWS_SIGNING_CERTIFICATE_BASE64", "").strip()
    password = os.environ.pop("WINDOWS_SIGNING_CERTIFICATE_PASSWORD", "")
    timestamp_url = os.environ.pop("WINDOWS_SIGNING_TIMESTAMP_URL", "").strip() or DEFAULT_TIMESTAMP_URL
    if not encoded_certificate and not password:
        return None
    # A half-configured setup fails rather than quietly producing unsigned artifacts.
    if not encoded_certificate or not password:
        raise RuntimeError("Windows signing requires both certificate and password credentials")
    return encoded_certificate, password, timestamp_url


def run_pwsh(script: str, env: dict[str, str] | None = None) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        ["pwsh.exe", "-NoLogo", "-NoProfile", "-NonInteractive", "-Command", script],
        check=False,
        capture_output=True,
        text=True,
        env=env,
    )


def import_signing_certificate(certificate: Path, password: str) -> tuple[str, list[str]]:
    """Import the PFX into the user's store so signtool signs by thumbprint.

    The password reaches only this PowerShell child, through its environment, never a
    command line. Returns the signing thumbprint and every imported thumbprint.
    """
    result = run_pwsh(
        IMPORT_CERTIFICATE_SCRIPT,
        {**os.environ, "SIGNING_PFX_PATH": str(certificate), "SIGNING_PFX_PASSWORD": password},
    )
    rows = re.findall(r"^(True|False) ([0-9A-F]{40})$", result.stdout, re.MULTILINE)
    imported = [thumbprint for _, thumbprint in rows]
    signing = [thumbprint for has_key, thumbprint in rows if has_key == "True"]
    if result.returncode or len(signing) != 1:
        remove_signing_certificates(imported)
        raise RuntimeError("Windows signing certificate import did not yield exactly one private key")
    return signing[0], imported


def remove_signing_certificates(thumbprints: list[str]) -> None:
    if not thumbprints:
        return
    result = run_pwsh(
        "; ".join(
            f'Remove-Item -LiteralPath "Cert:\\CurrentUser\\My\\{thumbprint}" -DeleteKey -ErrorAction Stop'
            for thumbprint in thumbprints
        )
    )
    if result.returncode:
        raise RuntimeError("could not remove the imported Windows signing certificates")


def sign_windows_binary(
    signtool: Path,
    thumbprint: str,
    timestamp_url: str,
    binary: Path,
) -> None:
    command = [
        str(signtool),
        "sign",
        "/fd",
        "SHA256",
        "/td",
        "SHA256",
        "/tr",
        timestamp_url,
        "/sha1",
        thumbprint,
        "/s",
        "My",
        str(binary),
    ]
    try:
        subprocess.run(command, check=True, capture_output=True, text=True)
        verify_windows_binary(signtool, binary)
    except subprocess.CalledProcessError as error:
        detail = (error.stderr or error.stdout or "signtool returned an error").strip()
        raise RuntimeError(f"Authenticode signing failed for {binary.name}: {detail}") from None


def verify_windows_binary(signtool: Path, binary: Path) -> None:
    try:
        subprocess.run(
            [str(signtool), "verify", "/pa", "/v", str(binary)],
            check=True,
            capture_output=True,
            text=True,
        )
    except subprocess.CalledProcessError as error:
        detail = (error.stderr or error.stdout or "signtool verification returned an error").strip()
        raise RuntimeError(f"Authenticode verification failed for {binary.name}: {detail}") from None


def write_tauri_signing_config(
    directory: Path,
    executable_name: str,
) -> Path:
    script = directory / "sign-msi-payload.ps1"
    script.write_text(
        f"""$ErrorActionPreference = \"Stop\"
$binary = $args[0]
$expectedName = {json.dumps(executable_name)}
$isPayload = [IO.Path]::GetFileName($binary) -eq $expectedName
if (-not $isPayload -and [IO.Path]::GetExtension($binary) -notin @(".dll", ".msi")) {{
  throw "unexpected Tauri signing target: $binary"
}}
if ($isPayload) {{
  $bytes = [IO.File]::ReadAllBytes($binary)
  $text = [Text.Encoding]::ASCII.GetString($bytes)
  $msiMarker = \"{BUNDLE_TYPE_MSI.decode('ascii')}\"
  $unknownMarker = \"{BUNDLE_TYPE_UNKNOWN.decode('ascii')}\"
  $firstMsi = $text.IndexOf($msiMarker, [StringComparison]::Ordinal)
  if ($firstMsi -lt 0 -or $text.IndexOf($msiMarker, $firstMsi + $msiMarker.Length, [StringComparison]::Ordinal) -ge 0 -or $text.Contains($unknownMarker, [StringComparison]::Ordinal)) {{
    throw \"Tauri signing target does not contain exactly one MSI bundle marker\"
  }}
  $actualHash = (Get-FileHash -LiteralPath $binary -Algorithm SHA256).Hash.ToLowerInvariant()
  if ($actualHash -ne $env:TAURI_RELEASE_EXPECTED_MSI_PAYLOAD_SHA256.ToLowerInvariant()) {{
    throw \"Tauri changed bytes other than the documented MSI bundle marker\"
  }}
  if (Test-Path -LiteralPath $env:TAURI_RELEASE_SIGNED_MSI_PAYLOAD) {{
    throw \"Tauri signing hook was invoked more than once for the MSI payload\"
  }}
}}
& $env:TAURI_RELEASE_SIGNTOOL sign /fd SHA256 /td SHA256 /tr $env:TAURI_RELEASE_TIMESTAMP_URL /sha1 $env:TAURI_RELEASE_CERTIFICATE_THUMBPRINT /s My $binary
if ($LASTEXITCODE -ne 0) {{ exit $LASTEXITCODE }}
& $env:TAURI_RELEASE_SIGNTOOL verify /pa /v $binary
if ($LASTEXITCODE -ne 0) {{ exit $LASTEXITCODE }}
if ($isPayload) {{
  Copy-Item -LiteralPath $binary -Destination $env:TAURI_RELEASE_SIGNED_MSI_PAYLOAD
}}
""",
        encoding="utf-8",
    )
    config = directory / "tauri-signing.json"
    config.write_text(
        json.dumps(
            {
                "bundle": {
                    "windows": {
                        "signCommand": {
                            "cmd": "pwsh.exe",
                            "args": [
                                "-NoLogo",
                                "-NoProfile",
                                "-NonInteractive",
                                "-ExecutionPolicy",
                                "Bypass",
                                "-File",
                                str(script),
                                "%1",
                            ],
                        }
                    }
                }
            }
        ),
        encoding="utf-8",
    )
    return config


def sign_release_binaries_if_configured(
    app_dir: Path,
    tauri_dir: Path,
    credentials: SigningCredentials | None,
) -> tuple[Path, Path, bool, bytes | None]:
    exe = newest("target/release/tarnisheds-arsenal-desktop.exe", tauri_dir)
    if credentials is None:
        return exe, newest("target/release/bundle/msi/*.msi", tauri_dir), False, None
    encoded_certificate, password, timestamp_url = credentials

    signtool = find_signtool()
    workspace = tauri_dir.parents[2] / "dist"
    workspace.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="tarnisheds-signing-", dir=workspace) as directory:
        certificate = Path(directory) / "certificate.pfx"
        try:
            certificate.write_bytes(base64.b64decode(encoded_certificate, validate=True))
        except ValueError as error:
            raise RuntimeError("Windows signing certificate is not valid base64") from error
        thumbprint, imported = import_signing_certificate(certificate, password)
        certificate.unlink()
        try:
            return _sign_with_thumbprint(
                app_dir, tauri_dir, exe, signtool, thumbprint, timestamp_url, Path(directory)
            )
        finally:
            remove_signing_certificates(imported)


def _sign_with_thumbprint(
    app_dir: Path,
    tauri_dir: Path,
    exe: Path,
    signtool: Path,
    thumbprint: str,
    timestamp_url: str,
    directory: Path,
) -> tuple[Path, Path, bool, bytes | None]:
    expected_msi_hash = expected_msi_payload_sha256(exe)
    snapshot = directory / "signed-msi-payload.exe"
    config = write_tauri_signing_config(directory, exe.name)
    signing_env = build_environment(tauri_dir)
    signing_env.update(
        {
            "TAURI_RELEASE_SIGNTOOL": str(signtool),
            "TAURI_RELEASE_CERTIFICATE_THUMBPRINT": thumbprint,
            "TAURI_RELEASE_TIMESTAMP_URL": timestamp_url,
            "TAURI_RELEASE_SIGNED_MSI_PAYLOAD": str(snapshot),
            "TAURI_RELEASE_EXPECTED_MSI_PAYLOAD_SHA256": expected_msi_hash,
        }
    )
    run(
        [
            npm_cmd(),
            "run",
            "tauri",
            "--",
            "bundle",
            "--bundles",
            "msi",
            "--config",
            str(config),
        ],
        cwd=app_dir,
        env=signing_env,
    )
    if not snapshot.is_file():
        raise RuntimeError("Tauri signing hook did not capture the signed MSI payload")
    expected_payload = snapshot.read_bytes()
    verify_windows_binary(signtool, snapshot)
    msi = newest("target/release/bundle/msi/*.msi", tauri_dir)
    sign_windows_binary(signtool, thumbprint, timestamp_url, exe)
    verify_windows_binary(signtool, msi)
    return exe, msi, True, expected_payload


def main() -> int:
    parser = argparse.ArgumentParser(description="Build the Windows release package.")
    parser.add_argument(
        "--preview", action="store_true",
        help="Label inspection artifacts with the source commit SHA.",
    )
    parser.add_argument(
        "--skip-validation",
        action="store_true",
        help="Skip source tests and lint when exact-commit CI already validated this commit.",
    )
    parser.add_argument(
        "--replace-output",
        action="store_true",
        help="Deliberately refresh only the known files in an existing version output.",
    )
    args = parser.parse_args()
    # Build outputs are read from src-tauri/target; a redirected target directory would let an
    # older binary there be packaged and labelled with the current commit.
    redirected = [name for name in ("CARGO_TARGET_DIR", "CARGO_BUILD_TARGET_DIR") if os.environ.get(name)]
    if redirected:
        raise RuntimeError(
            f"unset {' and '.join(redirected)}: packaging reads build output from "
            "apps/desktop/src-tauri/target"
        )
    signing_credentials = take_signing_credentials()

    root = Path(__file__).resolve().parents[2]
    app_dir = root / "apps" / "desktop"
    tauri_dir = app_dir / "src-tauri"
    tauri_config = json.loads((tauri_dir / "tauri.conf.json").read_text(encoding="utf-8"))
    product_name = tauri_config["productName"]
    version = tauri_config["version"]
    completed_gates: list[str] = []
    validation_report = root / "build_release" / "data-validation.json"
    validation_completed = False
    source_commit = require_clean_source(root)
    missing_notices = [name for name in RELEASE_NOTICES if not (root / name).is_file()]
    if missing_notices:
        raise FileNotFoundError("release requires " + " and ".join(missing_notices) + " at the repository root")
    artifact_version = f"{version}-preview-{source_commit}" if args.preview else version
    release_dir = root / "dist" / f"TarnishedsArsenal_{artifact_version}"
    zip_path = root / "dist" / f"TarnishedsArsenal_{artifact_version}.zip"

    if release_dir.exists():
        if not args.replace_output:
            raise FileExistsError(
                "release output already exists; pass --replace-output to refresh its known files: "
                f"{release_dir}"
            )
        if not release_dir.is_dir():
            raise NotADirectoryError(f"release output is not a directory: {release_dir}")
        expected_names = {
            "LICENSE",
            "NOTICE",
            "README.md",
            "SHA256SUMS.txt",
            "build-report.json",
            "data-validation.json",
            f"TarnishedsArsenal_{artifact_version}_portable.exe",
            f"TarnishedsArsenal_{artifact_version}_x64_en-US.msi",
        }
        unexpected_names = {path.name for path in release_dir.iterdir()} - expected_names
        if unexpected_names:
            raise RuntimeError(
                "refusing to refresh a release directory with unexpected entries: "
                + ", ".join(sorted(unexpected_names))
            )
        for name in expected_names:
            require_replaceable(release_dir / name)
        if args.skip_validation and (release_dir / "data-validation.json").exists():
            raise RuntimeError(
                "refusing to retain a stale data-validation.json while validation is skipped; "
                "run validation or use a fresh output directory"
            )
    if zip_path.exists():
        if not args.replace_output:
            raise FileExistsError(
                f"release archive already exists; pass --replace-output to refresh it: {zip_path}"
            )
        require_replaceable(zip_path)

    if not args.skip_validation:
        run(
            [
                sys.executable,
                "tools/phase4/validate_release_metadata.py",
                "--tag",
                f"v{version}",
            ],
            cwd=root,
        )
        for test_dir in ("tools/phase1", "tools/phase4"):
            run(
                [
                    sys.executable,
                    "-m",
                    "unittest",
                    "discover",
                    "-s",
                    test_dir,
                    "-p",
                    "test_*.py",
                ],
                cwd=root,
            )
        run([sys.executable, "-m", "ruff", "check", "tools"], cwd=root)
        run([sys.executable, "-m", "pyright", "tools"], cwd=root)
        run(
            [
                "cargo",
                "fmt",
                "--all",
                "--manifest-path",
                str(root / "core/er_optimizer_core/Cargo.toml"),
                "--",
                "--check",
            ],
            cwd=root,
        )
        run(
            [
                "cargo",
                "fmt",
                "--all",
                "--manifest-path",
                str(tauri_dir / "Cargo.toml"),
                "--",
                "--check",
            ],
            cwd=root,
        )
        for manifest in [root / "core/er_optimizer_core/Cargo.toml", tauri_dir / "Cargo.toml"]:
            run(
                [
                    "cargo",
                    "clippy",
                    "--locked",
                    "--manifest-path",
                    str(manifest),
                    "--all-targets",
                    "--",
                    "-D",
                    "warnings",
                ],
                cwd=root,
            )
        test_env = {
            **os.environ,
            "CARGO_PROFILE_TEST_OPT_LEVEL": "1",
            "CARGO_PROFILE_TEST_DEBUG_ASSERTIONS": "true",
            "CARGO_PROFILE_TEST_OVERFLOW_CHECKS": "true",
        }
        run(
            [
                "cargo",
                "test",
                "--locked",
                "--manifest-path",
                str(root / "core/er_optimizer_core/Cargo.toml"),
            ],
            cwd=root,
            env=test_env,
        )
        run(
            ["cargo", "test", "--locked", "--manifest-path", str(tauri_dir / "Cargo.toml")],
            cwd=root,
            env=test_env,
        )
        run(
            [
                sys.executable,
                "tools/phase4/validate_phase4.py",
                "--report",
                str(validation_report),
            ],
            cwd=root,
        )
        validation_completed = True
        completed_gates.extend(
            [
                "release-metadata",
                "python-unit-tests",
                "ruff",
                "pyright",
                "rustfmt",
                "clippy",
                "core-tests",
                "tauri-tests",
                "data-snapshot-validation",
            ]
        )
    require_unchanged_tracked_source(root, source_commit, stage="release validation")
    run([npm_cmd(), "ci", "--prefer-offline", "--no-audit", "--fund=false"], cwd=app_dir)
    require_unchanged_tracked_source(root, source_commit, stage="npm ci")
    if not args.skip_validation:
        run([npm_cmd(), "run", "lint"], cwd=app_dir)
        run([npm_cmd(), "run", "test:contracts"], cwd=app_dir)
        require_unchanged_tracked_source(root, source_commit, stage="frontend lint and DTO contracts")
        run(
            [
                node_cmd(),
                "./node_modules/@playwright/test/cli.js",
                "install",
                "chromium",
            ],
            cwd=app_dir,
        )
        require_unchanged_tracked_source(root, source_commit, stage="Playwright browser install")
        run([npm_cmd(), "test"], cwd=app_dir)
        require_unchanged_tracked_source(root, source_commit, stage="frontend tests")
        run([npm_cmd(), "run", "test:e2e"], cwd=app_dir)
        require_unchanged_tracked_source(root, source_commit, stage="frontend E2E tests")
    build_command = [npm_cmd(), "run", "tauri", "--", "build"]
    if signing_credentials is not None:
        build_command.append("--no-bundle")
    build_command.extend(["--", "--locked"])
    run(build_command, cwd=app_dir, env=build_environment(tauri_dir))
    require_unchanged_tracked_source(root, source_commit, stage="Tauri build")
    packaged_exe, packaged_msi, code_signed, expected_msi_payload = sign_release_binaries_if_configured(
        app_dir,
        tauri_dir,
        signing_credentials,
    )
    if code_signed:
        completed_gates.append("windows-code-signing")
    verify_msi_identity(packaged_msi, EXPECTED_PRODUCT_NAME, EXPECTED_UPGRADE_CODE, version)
    verify_msi_payload(
        packaged_msi,
        packaged_exe,
        root / "dist",
        expected_payload=expected_msi_payload,
    )
    completed_gates.append("windows-msi-identity")
    run(
        [node_cmd(), "./scripts/smoke-packaged.mjs", str(packaged_exe)],
        cwd=app_dir,
    )
    require_unchanged_tracked_source(root, source_commit, stage="packaged app smoke")
    completed_gates.extend(["frontend-build", "tauri-release-build", "packaged-app-smoke"])
    if not args.skip_validation:
        completed_gates.extend(["frontend-lint", "dto-contracts", "playwright-browser", "frontend-tests", "frontend-e2e"])

    release_dir.mkdir(parents=True, exist_ok=args.replace_output)
    if validation_completed:
        shutil.copy2(validation_report, release_dir / "data-validation.json")

    exe = packaged_exe
    msi = packaged_msi
    exe_out = release_dir / f"TarnishedsArsenal_{artifact_version}_portable.exe"
    msi_out = release_dir / f"TarnishedsArsenal_{artifact_version}_x64_en-US.msi"
    shutil.copy2(exe, exe_out)
    shutil.copy2(msi, msi_out)
    for notice in RELEASE_NOTICES:
        shutil.copy2(root / notice, release_dir / notice)

    write_text(
        release_dir / "README.md",
        "\n".join(
            [
                f"# {product_name} {artifact_version}",
                "",
                "Windows desktop release built with Tauri.",
                "",
                "## Included",
                f"- `{exe_out.name}` portable executable",
                "- `SHA256SUMS.txt` integrity hashes",
                "- `build-report.json` build provenance",
                "- `LICENSE`",
                "- `NOTICE` third-party notices",
                "",
                "## Install",
                "Launch the standalone executable directly.",
                "The portable executable requires Microsoft Edge WebView2 to be installed.",
                "The MSI installer is published separately with this release.",
                "",
                "## Runtime Data",
                "The executable contains the compile-time Vanilla and Convergence runtime snapshots.",
                "No adjacent data directory, regulation.bin, or source workbook is required.",
            ]
        )
        + "\n",
    )

    artifacts = [exe_out, msi_out]
    artifact_rows = [
        {
            "name": artifact.name,
            "bytes": artifact.stat().st_size,
            "sha256": sha256(artifact),
        }
        for artifact in artifacts
    ]
    write_text(
        release_dir / "SHA256SUMS.txt",
        "".join(f"{row['sha256']}  {row['name']}\n" for row in artifact_rows),
    )
    data_manifests = [
        json.loads((root / folder / "manifest.json").read_text(encoding="utf-8"))
        for folder in PROFILE_DIRECTORIES.values()
    ]
    data_manifest_ids = {
        manifest["profile"]["id"]: manifest["id"] for manifest in data_manifests
    }
    if set(data_manifest_ids) != set(PROFILE_DIRECTORIES):
        raise RuntimeError(f"release profile manifests are incomplete: {data_manifest_ids}")
    write_text(
        release_dir / "build-report.json",
        json.dumps(
            {
                "version": version,
                "commit": source_commit,
                "sourceDirty": False,
                "dataManifestIds": data_manifest_ids,
                "dataValidationReport": "data-validation.json" if validation_completed else None,
                "artifacts": artifact_rows,
                "validationSkipped": args.skip_validation,
                "codeSigned": code_signed,
                "completedGates": completed_gates,
            },
            indent=2,
        )
        + "\n",
    )
    create_portable_archive(
        zip_path,
        release_dir,
        exe_out.name,
    )
    # The archive carries the build report, so its row is added only once it exists.
    with (release_dir / "SHA256SUMS.txt").open("a", encoding="utf-8", newline="\n") as checksums:
        checksums.write(f"{sha256(zip_path)}  {zip_path.name}\n")

    print(f"Release packaged: {release_dir}")
    print(f"Installer: {msi_out}")
    print(f"Executable: {exe_out}")
    print(f"Checksums: {release_dir / 'SHA256SUMS.txt'}")
    print(f"Build report: {release_dir / 'build-report.json'}")
    print(f"Archive: {zip_path}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
