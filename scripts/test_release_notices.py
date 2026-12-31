"""Offline regression checks for notice generation. No native build needed."""
import hashlib
from pathlib import Path
import tempfile
import shutil
import unittest
from unittest.mock import patch

import generate_inventory
import help_runtime
import windows_sources as win


class ReleaseNotices(unittest.TestCase):
    def test_help_runtime_needs_the_full_notices_and_no_weights(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            binary = root / help_runtime.BINARY
            binary.write_bytes(b"test binary")
            binary.chmod(0o755)
            notices = root / "licenses/ask-studio"
            shutil.copytree(help_runtime.NOTICES, notices)
            help_runtime.verify(root, root)
            model = root / "nested/model.GGUF.part"
            model.parent.mkdir()
            model.touch()
            with self.assertRaisesRegex(ValueError, "model files"):
                help_runtime.verify(root, root)
            model.unlink()
            (notices / help_runtime.TERMS).write_bytes(b"summary")
            with self.assertRaisesRegex(ValueError, help_runtime.TERMS):
                help_runtime.verify(root, root)
            (notices / "llama.cpp-MIT.txt").unlink()
            shutil.copyfile(help_runtime.NOTICES / help_runtime.TERMS, notices / help_runtime.TERMS)
            with self.assertRaisesRegex(ValueError, "llama.cpp-MIT"):
                help_runtime.verify(root, root)

    def test_split_packages_and_tilde_versions(self):
        combinations = [
            ("libx264", "x264", "0.165.r3222.b35605a-3"),
            ("libgcc", "gcc", "16.2.0-2"),
            ("libgomp", "gcc", "16.2.0-2"),
            ("libstdc++", "gcc", "16.2.0-2"),
            ("gettext-runtime", "gettext", "0.26-1"),
            ("libwinpthread", "winpthreads", "12.0.0-1"),
            ("vulkan-loader", "vulkan-loader", "1~1.4.370.0-1"),
        ]
        with tempfile.TemporaryDirectory() as tmp:
            for suffix, base, version in combinations:
                package = "mingw-w64-ucrt-x86_64-" + suffix
                owner = f"{package} {version}"
                meta = Path(tmp) / f"{package}-{version}" / "desc"
                meta.parent.mkdir()
                meta.write_text(f"%NAME%\n{package}\n\n%BASE%\nmingw-w64-{base}\n\n"
                                f"%VERSION%\n{version}\n\n%LICENSE%\ncustom\n")
                source, licenses = win.installed_package(Path(tmp), owner)
                self.assertEqual(licenses, ["custom"])
                record = win.source_record(owner, source, self.fail)
                self.assertEqual(record[2], f"{win.BASE}mingw-w64-{base}-{version}.src.tar.zst")
                if suffix == "libx264":
                    self.assertIn("SHA256 6a4d3620201074edec84681aeb25ffa1eceaa9451f7347ca1448f532634eed55", record)
                meta.write_text(f"%NAME%\n{package}\n\n%VERSION%\n{version}\n")
                with self.assertRaisesRegex(ValueError, "base"):
                    win.installed_package(Path(tmp), owner)

    def test_unknown_loader_fails_and_known_loader_includes_license(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / win.LOADER).write_bytes(b"unknown loader")
            with self.assertRaisesRegex(ValueError, "loader changed"):
                win.include_loader(root)
            with patch.object(win, "LOADER_SHA256", hashlib.sha256(b"unknown loader").hexdigest()):
                info = win.include_loader(root)
                self.assertEqual(win.file_hash(root / info["notice"]), win.LOADER_NOTICE_SHA256)
                with self.assertRaisesRegex(ValueError, "owners"):
                    win.package_runtime(root, root, {})

    def test_unreviewed_registry_package_cannot_emit_empty_notice(self):
        with tempfile.TemporaryDirectory() as tmp:
            package = {"source": "registry+test", "license": "MIT",
                       "manifest_path": str(Path(tmp) / "Cargo.toml")}
            with self.assertRaisesRegex(ValueError, "unreviewed"):
                generate_inventory.cargo_notices({("unreviewed", "0.0.1"): package})


if __name__ == "__main__":
    unittest.main()
