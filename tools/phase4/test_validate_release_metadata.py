from __future__ import annotations

import subprocess
import tempfile
import unittest
from pathlib import Path

from tools.phase4.validate_release_metadata import (
    cargo_version_errors,
    markdown_link_errors,
    release_notes_errors,
    release_notes_link_errors,
    requirements_errors,
    toolchain_reference_errors,
    tracked_markdown,
)

URL = "https://github.com/FueledByRedBull/tarnisheds-arsenal/releases/tag/"


class ReleaseNotesTests(unittest.TestCase):
    def errors(self, notes: str | None, index: str) -> list[str]:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            notes_dir = root / "docs" / "release-notes"
            notes_dir.mkdir(parents=True)
            (notes_dir / "README.md").write_text(index, encoding="utf-8")
            if notes is not None:
                (notes_dir / "v0.17.2.md").write_text(notes, encoding="utf-8")
            return release_notes_errors(root, "v0.17.2")

    def test_complete_notes_pass(self) -> None:
        self.assertEqual(self.errors("# v0.17.2\n", f"- [v0.17.2]({URL}v0.17.2).\n"), [])

    def test_missing_or_empty_notes_fail(self) -> None:
        index = f"- [v0.17.2]({URL}v0.17.2)\n"
        for notes in (None, "", "  \n"):
            with self.subTest(notes=notes):
                self.assertIn("missing or empty release notes", self.errors(notes, index)[0])

    def test_longer_tag_does_not_satisfy_the_index(self) -> None:
        errors = self.errors("# Notes\n", f"- [v0.17.20]({URL}v0.17.20)\n- v0.17.2-beta\n")
        self.assertEqual(len(errors), 2)
        self.assertIn("does not mention v0.17.2", errors[0])
        self.assertIn("must link v0.17.2", errors[1])


class RequirementsTests(unittest.TestCase):
    def test_hashed_exact_pins_pass_and_anything_else_fails(self) -> None:
        digest = "--hash=sha256:" + "a" * 64
        valid = f"# helpers\npyright==1.1.411 \\\n    {digest} \\\n    {digest}\nruff==0.15.7 {digest}  # lint\n"
        self.assertEqual(requirements_errors(valid), [])
        for text, message in (
            (valid + "nodeenv==1.11.0\n", "not an exact pin with sha256 hashes: nodeenv==1.11.0"),
            (valid + f"nodeenv>=1.6 {digest}\n", "not an exact pin"),
            (valid + "nodeenv==1.11.0 --hash=sha256:abc\n", "not an exact pin"),
            (f"ruff==0.15.7 {digest}\n", "does not pin pyright exactly"),
        ):
            with self.subTest(text=text):
                errors = requirements_errors(text)
                self.assertEqual(len(errors), 1, errors)
                self.assertIn(message, errors[0])

    def test_repository_requirements_are_hashed(self) -> None:
        root = Path(__file__).resolve().parents[2]
        self.assertEqual(requirements_errors((root / "requirements-validation.txt").read_text(encoding="utf-8")), [])


class ToolchainReferenceTests(unittest.TestCase):
    def errors(self, workflow: str, readme: str) -> list[str]:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / ".github" / "workflows").mkdir(parents=True)
            (root / ".github" / "workflows" / "ci.yml").write_text(workflow, encoding="utf-8")
            (root / "README.md").write_text(readme, encoding="utf-8")
            return toolchain_reference_errors(root, "1.97.0", "22.23.1", "3.12.10", "v0.17.2")

    def test_matching_references_pass(self) -> None:
        readme = "**Rust 1.97.0**, **Node.js 22.23.1**, **Python 3.12.10**. [New](docs/release-notes/v0.17.2.md)\n"
        workflow = "rustup toolchain install --profile minimal\nRUSTUP_TOOLCHAIN: \"1.97.0\"\nnode-version-file: .node-version\n"
        self.assertEqual(self.errors(workflow, readme), [])

    def test_drifted_references_fail(self) -> None:
        readme = "Rust 1.96.0, Node.js 22.23.1, Python 3.12.10. [New](docs/release-notes/v0.17.1.md)\n"
        workflow = "rustup toolchain install 1.96.0\nRUSTUP_TOOLCHAIN: \"1.96.0\"\npython-version: '3.12'\n"
        errors = self.errors(workflow, readme)
        self.assertEqual(len(errors), 5, errors)
        self.assertIn("installs Rust by literal version", errors[0])
        self.assertIn("sets RUSTUP_TOOLCHAIN 1.96.0", errors[1])
        self.assertIn("literal version", errors[2])
        self.assertIn("pinned Rust 1.97.0", errors[3])
        self.assertIn("links v0.17.1 release notes", errors[4])


class MarkdownLinkTests(unittest.TestCase):
    def test_missing_files_and_headings_fail(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "docs").mkdir()
            (root / "docs" / "guide.md").write_text("# Guide\n## Convergence 3.0.0.1 beta\n## Setup\n## Setup\n", encoding="utf-8")
            (root / "README.md").write_text(
                "[ok](docs/guide.md#convergence-3001-beta) [again](docs/guide.md#setup-1) [web](https://x.test/a)\n"
                "[self](#readme) `[code](missing.md)`\n# README\n"
                "[gone](docs/missing.md) [heading](docs/guide.md#nowhere)\n",
                encoding="utf-8",
            )
            self.assertEqual(markdown_link_errors(root, ["README.md", "docs/guide.md"]), [
                "README.md links missing docs/missing.md",
                "README.md links missing heading docs/guide.md#nowhere",
            ])

    def test_version_notes_allow_only_absolute_and_same_page_links(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            notes = root / "docs" / "release-notes"
            notes.mkdir(parents=True)
            (notes / "v1.2.3.md").write_text(
                f"[ok]({URL}v1.2.3) [here](#downloads) `[code](../x.md)`\n"
                "[guide](../releasing.md) [index](README.md#list)\n",
                encoding="utf-8",
            )
            (notes / "README.md").write_text("[guide](../releasing.md)\n", encoding="utf-8")
            files = ["docs/release-notes/v1.2.3.md", "docs/release-notes/README.md"]
            self.assertEqual(release_notes_link_errors(root, files), [
                "docs/release-notes/v1.2.3.md links ../releasing.md; release notes need absolute GitHub URLs",
                "docs/release-notes/v1.2.3.md links README.md#list; release notes need absolute GitHub URLs",
            ])

    def test_tracked_markdown_keeps_names_with_spaces_whole(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            subprocess.run(["git", "init", "-q"], cwd=root, check=True)
            for name in ("a b.md", "plain.md", "skip.txt"):
                (root / name).write_text("x\n", encoding="utf-8")
            subprocess.run(["git", "add", "."], cwd=root, check=True)
            self.assertEqual(sorted(tracked_markdown(root)), ["a b.md", "plain.md"])


class CargoVersionTests(unittest.TestCase):
    def write_fixture(
        self,
        root: Path,
        *,
        version: str = "0.26.0",
        wasm_toml_version: str | None = None,
        wasm_lock_wasm_version: str | None = None,
        wasm_lock_core_version: str | None = None,
    ) -> None:
        tauri_dir = root / "apps" / "desktop" / "src-tauri"
        core_dir = root / "core" / "er_optimizer_core"
        wasm_dir = root / "core" / "er_optimizer_wasm"
        for directory in (tauri_dir, core_dir, wasm_dir):
            directory.mkdir(parents=True, exist_ok=True)
        (tauri_dir / "Cargo.toml").write_text(
            f'[package]\nname = "tarnisheds-arsenal-desktop"\nversion = "{version}"\n',
            encoding="utf-8",
        )
        (tauri_dir / "Cargo.lock").write_text(
            f'[[package]]\nname = "tarnisheds-arsenal-desktop"\nversion = "{version}"\n'
            f'\n[[package]]\nname = "er_optimizer_core"\nversion = "{version}"\n',
            encoding="utf-8",
        )
        (core_dir / "Cargo.toml").write_text(
            f'[package]\nname = "er_optimizer_core"\nversion = "{version}"\n',
            encoding="utf-8",
        )
        (core_dir / "Cargo.lock").write_text(
            f'[[package]]\nname = "er_optimizer_core"\nversion = "{version}"\n',
            encoding="utf-8",
        )
        (wasm_dir / "Cargo.toml").write_text(
            f'[package]\nname = "er_optimizer_wasm"\nversion = "{wasm_toml_version or version}"\n',
            encoding="utf-8",
        )
        (wasm_dir / "Cargo.lock").write_text(
            f'[[package]]\nname = "er_optimizer_wasm"\nversion = "{wasm_lock_wasm_version or version}"\n'
            f'\n[[package]]\nname = "er_optimizer_core"\nversion = "{wasm_lock_core_version or version}"\n',
            encoding="utf-8",
        )

    def test_matching_versions_pass(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            self.write_fixture(root)
            self.assertEqual(cargo_version_errors(root, "0.26.0"), [])

    def test_wasm_mismatches_fail(self) -> None:
        cases = (
            (
                {"wasm_toml_version": "0.25.0"},
                "core/er_optimizer_wasm/Cargo.toml version is '0.25.0'; expected '0.26.0'",
            ),
            (
                {"wasm_lock_wasm_version": "0.25.0"},
                "core/er_optimizer_wasm/Cargo.lock wasm package version is '0.25.0'; expected '0.26.0'",
            ),
            (
                {"wasm_lock_core_version": "0.25.0"},
                "core/er_optimizer_wasm/Cargo.lock core package version is '0.25.0'; expected '0.26.0'",
            ),
        )
        for overrides, expected in cases:
            with self.subTest(overrides=overrides), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                self.write_fixture(root, **overrides)
                self.assertEqual(cargo_version_errors(root, "0.26.0"), [expected])


if __name__ == "__main__":
    unittest.main()
