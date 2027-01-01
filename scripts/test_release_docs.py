"""Offline regressions for Studio releases. No installers or network needed."""
from io import BytesIO
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
from zipfile import ZipFile, ZIP_DEFLATED, ZIP_STORED

import help_runtime
import release_docs as docs
import verify_published_docs as public


class ReleaseDocs(unittest.TestCase):
    def test_previous_release_skips_current_and_future_tags(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / ".git").mkdir()
            with patch("subprocess.check_output", return_value="v2.0.0\nv0.10.0\nv0.9.1\nv0.8.0\n"):
                self.assertEqual(docs.previous_tag(root, "0.10.0"), "v0.9.1")

    def test_unsupported_package_version_has_an_actionable_message(self):
        with patch("pathlib.Path.read_text", return_value='[workspace.package]\nversion = "0.9.0-beta.1"'):
            with self.assertRaisesRegex(SystemExit, "prereleases on GitHub"):
                docs.check_versions.workspace_version()

    def test_version_and_markup_alone_are_not_new_highlights(self):
        for name in docs.HIGHLIGHTS:
            with self.subTest(name=name):
                source = (docs.ROOT / name).read_text(encoding="utf-8")
                summary = docs.highlights(name, source)
                self.assertTrue(summary)
                relabeled = source.replace(docs.check_versions.workspace_version(), "8.9.9")
                self.assertEqual(docs.highlights(name, relabeled), summary)
                literal = source.replace("@studio_version@", "0.8.0")
                self.assertEqual(docs.highlights(name, literal), summary)

    def test_install_instructions_are_current_but_history_can_stay(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            path = root / "README.md"
            version = docs.check_versions.workspace_version()
            text = (docs.ROOT / path.name).read_text(encoding="utf-8")
            path.write_text(text + "\nReaders before 0.1.0 need an upgrade.\n", encoding="utf-8")
            def readme_errors():
                return [e for e in docs.source_errors(root, version) if e.startswith("README.md ")]
            self.assertEqual(readme_errors(), [])
            path.write_text(text.replace(f"ovp-studio_{version}-", "ovp-studio_0.1.0-"), encoding="utf-8")
            self.assertTrue(readme_errors())
            path.write_text(text.replace("releases/tag/v0.9.0" if "[Source preview " in text else f"releases/tag/v{version}", "releases/tag/v0.1.0"), encoding="utf-8")
            self.assertTrue(readme_errors())

    def test_guide_comparison_checks_zip_contents_not_compressor(self):
        def archive(text, method):
            data = BytesIO()
            with ZipFile(data, "w", method) as z:
                z.writestr("Studio-Help.html", text)
            return data.getvalue()
        expected = archive("new", ZIP_DEFLATED)
        self.assertTrue(public.matches("help.zip", expected, archive("new", ZIP_STORED)))
        self.assertFalse(public.matches("help.zip", expected, archive("old", ZIP_STORED)))
        self.assertFalse(public.matches("help.zip", expected, b"not a zip"))

    def test_published_runtime_source_must_match_the_package_pin(self):
        names = {"OVP-Studio-1.0.0-arm64.dmg", "OVP-Studio-1.0.0-windows-x64.zip",
                 "ovp-studio_1.0.0-1_amd64.deb", "OVP-Studio-1.0.0-source.tar.gz",
                 "SHA256SUMS", *(Path(file).name for file in public.DELIVERABLES)}
        data = dict(tag_name="v1.0.0", draft=False, body="Test",
                    assets=[dict(name=f, size=1, state="uploaded", browser_download_url=f) for f in names])
        with patch("subprocess.check_output", side_effect=lambda *_a, **_k: json.dumps(data)):
            with self.assertRaisesRegex(SystemExit, "llama.cpp-"):
                public.release("1.0.0")
            source = dict(name=help_runtime.SOURCE_NAME, size=1, state="uploaded", digest="wrong")
            data["assets"].append(source)
            with self.assertRaisesRegex(SystemExit, "source archive digest"):
                public.release("1.0.0")
            source["digest"] = "sha256:" + help_runtime.RUNTIME["sha256"]
            assets, _ = public.release("1.0.0")
            self.assertIn(help_runtime.SOURCE_NAME, assets)

    def test_release_needs_notes_and_downloads_even_for_a_preview(self):
        data = dict(tag_name="v1.0.0", draft=False, prerelease=True, body="", assets=[])
        with patch("subprocess.check_output", side_effect=lambda *_a, **_k: json.dumps(data)):
            with self.assertRaisesRegex(SystemExit, "notes"):
                public.release("1.0.0")
            data["body"] = "New tools"
            with self.assertRaisesRegex(SystemExit, "Studio-Help.zip"):
                public.release("1.0.0")


if __name__ == "__main__":
    unittest.main()
