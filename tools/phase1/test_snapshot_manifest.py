from __future__ import annotations

import hashlib
import json
import tempfile
import unittest
from pathlib import Path
from typing import Any

from tools.phase1.profiles import PROFILE_DIRECTORIES, profile_definition
from tools.phase1.snapshot_manifest import (
    EXTRACTOR_VERSION,
    MODEL_VERSION,
    NAME_SOURCE_CHOICES,
    REQUIRED_TOOL_SOURCES,
    SCHEMA_VERSION,
    check_snapshot_destination,
    runtime_files_for,
    promote_snapshot,
    write_snapshot_manifest,
    validate_snapshot_manifest,
)


ROOT = Path(__file__).resolve().parents[2]


class SnapshotPromotionTests(unittest.TestCase):
    def _create_staging(self, root: Path) -> Path:
        staging = root / "staging"
        staging.mkdir()
        for file_name in runtime_files_for("convergence", True):
            (staging / file_name).write_text(f"{file_name}\n", encoding="utf-8")
        (staging / "listed.csv").write_text("listed\n", encoding="utf-8")
        regulation = root / "regulation.bin"
        regulation.write_bytes(b"regulation")
        anibnd = root / "c0000.anibnd.dcx"
        anibnd.write_bytes(b"anibnd")
        write_snapshot_manifest(
            staging,
            regulation,
            profile=profile_definition("convergence"),
            source_paths={"skillAnimations": anibnd, **self._tool_sources(root)},
            generated_at="2026-08-17",
        )
        return staging

    @staticmethod
    def _tool_sources(root: Path) -> dict[str, Path]:
        sources: dict[str, Path] = {}
        for kind in sorted(REQUIRED_TOOL_SOURCES | {"weaponNamesBase", "artsNamesBase"}):
            path = root / "tools" / kind
            path.parent.mkdir(exist_ok=True)
            path.write_bytes(kind.encode())
            sources[kind] = path
        return sources

    def _create_destination(self, root: Path) -> Path:
        destination = root / "destination"
        destination.mkdir()
        (destination / "stale.csv").write_text("stale\n", encoding="utf-8")
        (destination / "listed.csv").write_text("old\n", encoding="utf-8")
        (destination / "keep.txt").write_text("keep\n", encoding="utf-8")
        (destination / "manifest.json").write_text('{"profile": {"id": "convergence"}}\n', encoding="utf-8")
        return destination

    @staticmethod
    def _files(directory: Path) -> dict[str, bytes]:
        return {
            path.relative_to(directory).as_posix(): path.read_bytes()
            for path in directory.rglob("*")
            if path.is_file()
        }

    @staticmethod
    def _write_manifest(staging: Path, manifest: dict[str, Any]) -> None:
        (staging / "manifest.json").write_text(
            json.dumps(manifest, indent=2) + "\n",
            encoding="utf-8",
        )

    def test_regulation_source_must_match_the_profile_pin(self) -> None:
        for profile_id, directory in PROFILE_DIRECTORIES.items():
            with self.subTest(profile=profile_id):
                validate_snapshot_manifest(ROOT / directory, profile_definition(profile_id))
        with tempfile.TemporaryDirectory() as temporary:
            # The staging regulation is a stand-in, so it cannot match the real pin.
            staging = self._create_staging(Path(temporary))
            with self.assertRaisesRegex(ValueError, "pinned regulation"):
                validate_snapshot_manifest(staging, profile_definition("convergence"))

    def test_manifest_must_be_a_json_object(self) -> None:
        for text in ("[]", "null", '"manifest"', "3"):
            with self.subTest(text=text), tempfile.TemporaryDirectory() as temporary:
                (Path(temporary) / "manifest.json").write_text(text, encoding="utf-8")
                with self.assertRaisesRegex(ValueError, "must be a JSON object"):
                    validate_snapshot_manifest(Path(temporary))

    def test_previous_schema_is_rejected_before_loading_tables(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            staging = self._create_staging(Path(temporary))
            manifest = json.loads((staging / "manifest.json").read_text(encoding="utf-8"))
            manifest["schemaVersion"] = SCHEMA_VERSION - 1
            self._write_manifest(staging, manifest)
            with self.assertRaisesRegex(ValueError, f"expected {SCHEMA_VERSION}"):
                validate_snapshot_manifest(staging)

    def test_promotion_reconciles_csvs_and_preserves_non_csv_files(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            staging = self._create_staging(root)
            destination = self._create_destination(root)

            promote_snapshot(staging, destination)

            self.assertFalse((destination / "stale.csv").exists())
            self.assertEqual((destination / "listed.csv").read_text(), "listed\n")
            self.assertEqual((destination / "keep.txt").read_text(), "keep\n")
            self.assertEqual(
                {path.name for path in destination.glob("*.csv")},
                {path.name for path in staging.glob("*.csv")},
            )

    def test_promotion_refuses_unrelated_non_empty_directory(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            staging = self._create_staging(root)
            destination = root / "unrelated"
            destination.mkdir()
            (destination / "notes.csv").write_bytes(b"keep\n")

            with self.assertRaisesRegex(ValueError, "has no manifest.json"):
                promote_snapshot(staging, destination)
            self.assertEqual(self._files(destination), {"notes.csv": b"keep\n"})
            (destination / "notes.csv").unlink()
            promote_snapshot(staging, destination)
            self.assertTrue((destination / "manifest.json").is_file())

    def test_promotion_refuses_another_profiles_snapshot(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            staging = self._create_staging(root)
            destination = self._create_destination(root)
            (destination / "manifest.json").write_text('{"profile": {"id": "vanilla"}}\n', encoding="utf-8")
            before = self._files(destination)
            with self.assertRaisesRegex(ValueError, "holds the vanilla snapshot"):
                promote_snapshot(staging, destination)
            with self.assertRaisesRegex(ValueError, "holds the vanilla snapshot"):
                check_snapshot_destination(destination, "convergence")
            self.assertEqual(self._files(destination), before)

    def test_malformed_file_record_is_rejected_before_destination_mutation(self) -> None:
        for invalid_path in (None, "nested/listed.csv", r"nested\listed.csv", "C:listed.csv"):
            with self.subTest(invalid_path=invalid_path), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                staging = self._create_staging(root)
                destination = self._create_destination(root)
                before = self._files(destination)
                manifest = json.loads((staging / "manifest.json").read_text(encoding="utf-8"))
                manifest["diagnosticFiles"][0]["path"] = invalid_path
                self._write_manifest(staging, manifest)

                with self.assertRaises(ValueError):
                    promote_snapshot(staging, destination)
                self.assertEqual(self._files(destination), before)

    def test_aow_capable_snapshot_accepts_skill_animations_instead_of_a_workbook(self) -> None:
        capable = profile_definition("convergence")
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            staging = self._create_staging(root)
            regulation = root / "regulation.bin"
            with self.assertRaisesRegex(FileNotFoundError, "workbook source"):
                write_snapshot_manifest(staging, regulation, profile=capable)
            anibnd = root / "c0000.anibnd.dcx"
            anibnd.write_bytes(b"anibnd")
            write_snapshot_manifest(
                staging,
                regulation,
                profile=capable,
                source_paths={"skillAnimations": anibnd, **self._tool_sources(root)},
            )
            manifest = validate_snapshot_manifest(staging)
            self.assertIn("skill animations", manifest["provenance"])
            manifest_data = json.loads((staging / "manifest.json").read_text(encoding="utf-8"))
            manifest_data["sources"] = [
                source for source in manifest_data["sources"] if source["kind"] != "skillAnimations"
            ]
            self._write_manifest(staging, manifest_data)
            with self.assertRaisesRegex(ValueError, "skill animation source"):
                validate_snapshot_manifest(staging)

    def test_manifest_must_record_the_tools_and_name_tables(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            staging = self._create_staging(Path(temporary))
            manifest = json.loads((staging / "manifest.json").read_text(encoding="utf-8"))
            removals = [*sorted(REQUIRED_TOOL_SOURCES), *(choices[0] for choices in NAME_SOURCE_CHOICES)]
            for kind in removals:
                with self.subTest(kind=kind):
                    trimmed = dict(manifest, sources=[s for s in manifest["sources"] if s["kind"] != kind])
                    self._write_manifest(staging, trimmed)
                    with self.assertRaisesRegex(ValueError, kind):
                        validate_snapshot_manifest(staging)

    def test_bundled_source_subdirectory_is_rejected_before_destination_mutation(self) -> None:
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            staging = self._create_staging(root)
            destination = self._create_destination(root)
            before = self._files(destination)

            source = staging / "nested" / "workbook.xlsx"
            source.parent.mkdir()
            source.write_bytes(b"workbook")
            manifest = json.loads((staging / "manifest.json").read_text(encoding="utf-8"))
            manifest["sources"].append(
                {
                    "kind": "workbook",
                    "bundled": True,
                    "path": "nested/workbook.xlsx",
                    "size": source.stat().st_size,
                    "sha256": hashlib.sha256(source.read_bytes()).hexdigest(),
                }
            )
            self._write_manifest(staging, manifest)

            with self.assertRaises(ValueError):
                promote_snapshot(staging, destination)
            self.assertEqual(self._files(destination), before)


class ProfileFactsTests(unittest.TestCase):
    def test_every_profile_has_a_definition_and_a_matching_shipped_manifest(self) -> None:
        for profile_id, directory in PROFILE_DIRECTORIES.items():
            with self.subTest(profile=profile_id):
                self.assertEqual(profile_definition(profile_id).output_dir, directory)
                manifest = json.loads((ROOT / directory / "manifest.json").read_text(encoding="utf-8"))
                self.assertEqual(manifest["profile"]["id"], profile_id)
                self.assertEqual(manifest["schemaVersion"], SCHEMA_VERSION)
                self.assertEqual(manifest["modelVersion"], MODEL_VERSION)
                self.assertEqual(manifest["extractorVersion"], EXTRACTOR_VERSION)


if __name__ == "__main__":
    unittest.main()
